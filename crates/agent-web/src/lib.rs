//! Toggleable LAN web server for viewing and interacting with fastIde agents from a phone or
//! desktop browser over HTTP + Server-Sent Events (SSE). Zero async runtime dependencies.

mod http;
mod workspace_api;

use std::collections::hash_map::RandomState;
use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use terminal::TermScreen;
use workspace::AgentHarness;

/// Configuration for [`AgentWebServer::start`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WebConfig {
    /// TCP port to bind. `0` selects an OS-assigned ephemeral port (useful for tests).
    pub port: u16,
    /// When `true`, binds `0.0.0.0` so devices on the local network can connect.
    /// When `false`, binds `127.0.0.1` (loopback only).
    pub bind_lan: bool,
}

impl Default for WebConfig {
    fn default() -> Self {
        Self {
            port: 7842,
            bind_lan: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebWorkspace {
    pub id: u64,
    pub name: String,
    pub cwd: String,
    pub active_agent_id: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebSpan {
    pub col: u16,
    pub cols: u16,
    pub text: String,
    pub fg: Option<String>,
    pub bg: Option<String>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebScreen {
    pub rows: Vec<Vec<WebSpan>>,
    pub cursor: Option<(u16, u16)>,
    pub cols: u16,
    pub lines: u16,
    pub scrollback: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebAgent {
    pub id: u64,
    pub workspace_id: u64,
    pub name: String,
    pub harness_key: String,
    pub harness_label: String,
    pub harness_badge: String,
    pub cwd: String,
    pub status_key: String,
    pub status_label: String,
    pub needs_attention: bool,
    pub alive: bool,
    pub screen: Option<WebScreen>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebEditorTab {
    pub id: u64,
    pub title: String,
    pub path: Option<String>,
    pub relative_path: Option<String>,
    pub dirty: bool,
    pub read_only: bool,
    pub language: String,
    pub line_count: usize,
    pub cursor_line: usize,
    pub cursor_col: usize,
    pub content_version: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebEditorContent {
    pub id: u64,
    pub title: String,
    pub path: Option<String>,
    pub dirty: bool,
    pub read_only: bool,
    pub language: String,
    pub line_count: usize,
    pub cursor_line: usize,
    pub cursor_col: usize,
    pub content_version: u64,
    pub content: String,
    pub truncated: bool,
}

impl WebEditorContent {
    pub fn to_json_value(&self) -> Value {
        json!({
            "id": self.id,
            "title": self.title,
            "path": self.path,
            "dirty": self.dirty,
            "read_only": self.read_only,
            "language": self.language,
            "line_count": self.line_count,
            "cursor_line": self.cursor_line,
            "cursor_col": self.cursor_col,
            "content_version": self.content_version,
            "content": self.content,
            "truncated": self.truncated,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditorSaveOutcome {
    Saved {
        content_version: u64,
        dirty: bool,
        line_count: usize,
    },
    Conflict {
        current_version: u64,
    },
    NotFound,
    ReadOnly,
    Error(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WebSnapshot {
    pub revision: u64,
    pub active_workspace_id: Option<u64>,
    pub active_agent_id: Option<u64>,
    pub active_editor_id: Option<u64>,
    pub workspaces: Vec<WebWorkspace>,
    pub agents: Vec<WebAgent>,
    pub editors: Vec<WebEditorTab>,
}

impl WebSnapshot {
    pub fn to_json_string(&self) -> String {
        let workspaces: Vec<Value> = self
            .workspaces
            .iter()
            .map(|ws| {
                json!({
                    "id": ws.id,
                    "name": ws.name,
                    "cwd": ws.cwd,
                    "active_agent_id": ws.active_agent_id,
                })
            })
            .collect();
        let agents: Vec<Value> = self
            .agents
            .iter()
            .map(|a| {
                let screen = a.screen.as_ref().map(|s| {
                    let rows: Vec<Value> = s
                        .rows
                        .iter()
                        .map(|row| {
                            let spans: Vec<Value> = row
                                .iter()
                                .map(|sp| {
                                    json!({
                                        "col": sp.col,
                                        "cols": sp.cols,
                                        "t": sp.text,
                                        "fg": sp.fg,
                                        "bg": sp.bg,
                                        "b": sp.bold,
                                        "i": sp.italic,
                                        "u": sp.underline,
                                    })
                                })
                                .collect();
                            Value::Array(spans)
                        })
                        .collect();
                    json!({
                        "rows": rows,
                        "cursor": s.cursor.map(|(r, c)| [r, c]),
                        "cols": s.cols,
                        "lines": s.lines,
                        "scrollback": s.scrollback,
                    })
                });
                json!({
                    "id": a.id,
                    "workspace_id": a.workspace_id,
                    "name": a.name,
                    "harness_key": a.harness_key,
                    "harness_label": a.harness_label,
                    "harness_badge": a.harness_badge,
                    "cwd": a.cwd,
                    "status_key": a.status_key,
                    "status_label": a.status_label,
                    "needs_attention": a.needs_attention,
                    "alive": a.alive,
                    "screen": screen,
                })
            })
            .collect();
        let editors: Vec<Value> = self
            .editors
            .iter()
            .map(|ed| {
                json!({
                    "id": ed.id,
                    "title": ed.title,
                    "path": ed.path,
                    "relative_path": ed.relative_path,
                    "dirty": ed.dirty,
                    "read_only": ed.read_only,
                    "language": ed.language,
                    "line_count": ed.line_count,
                    "cursor_line": ed.cursor_line,
                    "cursor_col": ed.cursor_col,
                    "content_version": ed.content_version,
                })
            })
            .collect();
        json!({
            "revision": self.revision,
            "active_workspace_id": self.active_workspace_id,
            "active_agent_id": self.active_agent_id,
            "active_editor_id": self.active_editor_id,
            "workspaces": workspaces,
            "agents": agents,
            "editors": editors,
        })
        .to_string()
    }
}

/// Commands submitted by authenticated web clients to be executed on the UI thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebCommand {
    SendInput {
        agent_id: u64,
        bytes: Vec<u8>,
    },
    FocusAgent {
        agent_id: u64,
    },
    SelectWorkspace {
        workspace_id: u64,
    },
    RestartAgent {
        agent_id: u64,
    },
    CloseAgent {
        agent_id: u64,
    },
    LaunchAgent {
        workspace_id: u64,
        harness: AgentHarness,
        name: Option<String>,
    },
    ScrollAgent {
        agent_id: u64,
        delta: isize,
    },
    FocusEditor {
        editor_id: u64,
    },
    SaveEditor {
        request_id: u64,
        editor_id: u64,
        content: String,
        base_version: u64,
        force: bool,
        save_to_disk: bool,
    },
    NotifyFileSaved {
        path: String,
    },
    NotifyGitChanged {
        repo_root: String,
    },
}

/// Converts a [`TermScreen`] snapshot and `(rows, cols)` into a JSON-ready [`WebScreen`].
pub fn screen_to_web(screen: &TermScreen, size: (u16, u16)) -> WebScreen {
    let rows = screen
        .rows
        .iter()
        .map(|row| {
            row.iter()
                .map(|span| WebSpan {
                    col: span.col,
                    cols: span.cols,
                    text: span.text.clone(),
                    fg: span.fg.map(rgb_to_hex),
                    bg: span.bg.map(rgb_to_hex),
                    bold: span.bold,
                    italic: span.italic,
                    underline: span.underline,
                })
                .collect()
        })
        .collect();
    WebScreen {
        rows,
        cursor: Some(screen.cursor),
        lines: size.0,
        cols: size.1,
        scrollback: screen.scrollback,
    }
}

fn rgb_to_hex(rgb: u32) -> String {
    format!("#{:06x}", rgb & 0x00ff_ffff)
}

/// Best-effort detection of the host's primary LAN IPv4 address using a non-transmitting UDP
/// route lookup. Returns `None` if no non-loopback route is available.
pub fn detect_lan_ip() -> Option<IpAddr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect("8.8.8.8:80").ok()?;
    let addr = socket.local_addr().ok()?.ip();
    if addr.is_loopback() || addr.is_unspecified() {
        None
    } else {
        Some(addr)
    }
}

pub(crate) const MAX_ACTIVE_CONNECTIONS: usize = 32;
const MAX_FAILED_AUTH_ATTEMPTS: u32 = 5;
const AUTH_LOCKOUT_DURATION: Duration = Duration::from_secs(30);
const MAX_TRACKED_AUTH_IPS: usize = 256;
const MAX_COMMAND_QUEUE: usize = 256;

#[derive(Default)]
struct IpAuthState {
    failed_attempts: u32,
    locked_until: Option<Instant>,
}

#[derive(Default)]
pub(crate) struct AuthRateLimit {
    entries: HashMap<IpAddr, IpAuthState>,
}

impl AuthRateLimit {
    fn prune(&mut self, now: Instant) {
        self.entries.retain(|_, state| {
            if let Some(until) = state.locked_until {
                now < until
            } else {
                state.failed_attempts > 0
            }
        });
        if self.entries.len() >= MAX_TRACKED_AUTH_IPS {
            // Drop unlocked entries first so active lockouts stay enforced.
            self.entries.retain(|_, state| state.locked_until.is_some());
            if self.entries.len() >= MAX_TRACKED_AUTH_IPS {
                self.entries.clear();
            }
        }
    }

    pub(crate) fn check_locked(&mut self, ip: IpAddr) -> Option<u64> {
        let now = Instant::now();
        let state = self.entries.get_mut(&ip)?;
        let until = state.locked_until?;
        if now < until {
            Some(until.duration_since(now).as_secs().max(1))
        } else {
            self.entries.remove(&ip);
            None
        }
    }

    pub(crate) fn record_failure(&mut self, ip: IpAddr) {
        let now = Instant::now();
        if self.entries.len() >= MAX_TRACKED_AUTH_IPS && !self.entries.contains_key(&ip) {
            self.prune(now);
        }
        let state = self.entries.entry(ip).or_default();
        state.failed_attempts = state.failed_attempts.saturating_add(1);
        if state.failed_attempts >= MAX_FAILED_AUTH_ATTEMPTS {
            state.locked_until = Some(now + AUTH_LOCKOUT_DURATION);
        }
    }

    pub(crate) fn record_success(&mut self, ip: IpAddr) {
        self.entries.remove(&ip);
    }
}

struct ConnectionGuard {
    shared: Arc<SharedState>,
}

impl ConnectionGuard {
    fn try_acquire(shared: &Arc<SharedState>) -> Option<Self> {
        let mut current = shared.active_connections.load(Ordering::Acquire);
        loop {
            if current >= MAX_ACTIVE_CONNECTIONS {
                return None;
            }
            match shared.active_connections.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    return Some(Self {
                        shared: Arc::clone(shared),
                    })
                }
                Err(actual) => current = actual,
            }
        }
    }
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.shared.active_connections.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Shared state read by HTTP/SSE handler threads.
pub(crate) struct SharedState {
    pub(crate) pin: String,
    pub(crate) token: String,
    pub(crate) snapshot_json: RwLock<(u64, Arc<String>)>,
    pub(crate) workspaces: RwLock<HashMap<u64, PathBuf>>,
    pub(crate) editor_contents: RwLock<HashMap<u64, Arc<WebEditorContent>>>,
    pub(crate) pending_editor_saves: Mutex<HashMap<u64, SyncSender<EditorSaveOutcome>>>,
    pub(crate) next_request_id: AtomicU64,
    pub(crate) revision_notify: (Mutex<u64>, Condvar),
    pub(crate) shutdown: AtomicBool,
    pub(crate) clients: AtomicUsize,
    pub(crate) active_connections: AtomicUsize,
    pub(crate) auth_limit: Mutex<AuthRateLimit>,
    pub(crate) cmd_tx: Mutex<SyncSender<WebCommand>>,
}

/// Running local HTTP/SSE server bridging fastIde's agents to web/mobile clients.
pub struct AgentWebServer {
    shared: Arc<SharedState>,
    cmd_rx: Receiver<WebCommand>,
    port: u16,
    bind_lan: bool,
    lan_ip: Option<IpAddr>,
    accept_thread: Option<JoinHandle<()>>,
    next_revision: AtomicU64,
}

impl AgentWebServer {
    /// Starts the local web server on `config.port` (`0` picks an ephemeral port).
    pub fn start(config: WebConfig) -> Result<Self, String> {
        let bind_ip: IpAddr = if config.bind_lan {
            IpAddr::V4(Ipv4Addr::UNSPECIFIED)
        } else {
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        };
        let listener = TcpListener::bind(SocketAddr::new(bind_ip, config.port))
            .map_err(|e| format!("Could not bind port {}: {e}", config.port))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("Could not read bound address: {e}"))?
            .port();

        let (pin, token) = generate_credentials();
        let (cmd_tx, cmd_rx) = mpsc::sync_channel(MAX_COMMAND_QUEUE);
        let initial_json = Arc::new(WebSnapshot::default().to_json_string());
        let shared = Arc::new(SharedState {
            pin,
            token,
            snapshot_json: RwLock::new((0, initial_json)),
            workspaces: RwLock::new(HashMap::new()),
            editor_contents: RwLock::new(HashMap::new()),
            pending_editor_saves: Mutex::new(HashMap::new()),
            next_request_id: AtomicU64::new(1),
            revision_notify: (Mutex::new(0), Condvar::new()),
            shutdown: AtomicBool::new(false),
            clients: AtomicUsize::new(0),
            active_connections: AtomicUsize::new(0),
            auth_limit: Mutex::new(AuthRateLimit::default()),
            cmd_tx: Mutex::new(cmd_tx),
        });

        let accept_shared = Arc::clone(&shared);
        let accept_thread = thread::Builder::new()
            .name("fastide-agent-web".to_owned())
            .spawn(move || {
                for incoming in listener.incoming() {
                    if accept_shared.shutdown.load(Ordering::Acquire) {
                        break;
                    }
                    let Ok(stream) = incoming else {
                        if accept_shared.shutdown.load(Ordering::Acquire) {
                            break;
                        }
                        thread::sleep(Duration::from_millis(50));
                        continue;
                    };
                    let Some(conn_guard) = ConnectionGuard::try_acquire(&accept_shared) else {
                        http::write_service_unavailable(stream);
                        continue;
                    };
                    let conn_shared = Arc::clone(&accept_shared);
                    let _ = thread::Builder::new()
                        .name("fastide-agent-web-conn".to_owned())
                        .spawn(move || {
                            let _guard = conn_guard;
                            http::handle_connection(stream, conn_shared);
                        });
                }
            })
            .map_err(|e| format!("Could not spawn web server thread: {e}"))?;

        let lan_ip = if config.bind_lan {
            detect_lan_ip()
        } else {
            None
        };

        Ok(Self {
            shared,
            cmd_rx,
            port,
            bind_lan: config.bind_lan,
            lan_ip,
            accept_thread: Some(accept_thread),
            next_revision: AtomicU64::new(1),
        })
    }

    /// Publishes a fresh snapshot and wakes all connected SSE clients.
    pub fn update_snapshot(&self, mut snapshot: WebSnapshot) {
        let ws_map: HashMap<u64, PathBuf> = snapshot
            .workspaces
            .iter()
            .map(|ws| (ws.id, PathBuf::from(&ws.cwd)))
            .collect();
        if let Ok(mut guard) = self.shared.workspaces.write() {
            *guard = ws_map;
        }
        let rev = self.next_revision.fetch_add(1, Ordering::Relaxed);
        snapshot.revision = rev;
        let encoded = Arc::new(snapshot.to_json_string());
        if let Ok(mut guard) = self.shared.snapshot_json.write() {
            *guard = (rev, encoded);
        }
        let (lock, cvar) = &self.shared.revision_notify;
        if let Ok(mut notified) = lock.lock() {
            *notified = rev;
            cvar.notify_all();
        }
    }

    /// Replaces the cached live editor contents served by `GET /api/editors/<id>`.
    pub fn update_editor_contents(&self, contents: HashMap<u64, WebEditorContent>) {
        let mapped: HashMap<u64, Arc<WebEditorContent>> = contents
            .into_iter()
            .map(|(id, c)| (id, Arc::new(c)))
            .collect();
        if let Ok(mut guard) = self.shared.editor_contents.write() {
            *guard = mapped;
        }
    }

    /// Completes a pending `WebCommand::SaveEditor` request from a web client.
    pub fn resolve_editor_save(&self, request_id: u64, outcome: EditorSaveOutcome) {
        if let Ok(mut pending) = self.shared.pending_editor_saves.lock() {
            if let Some(tx) = pending.remove(&request_id) {
                let _ = tx.send(outcome);
            }
        }
    }

    /// Drains all queued commands from web clients without blocking.
    pub fn drain_commands(&self) -> Vec<WebCommand> {
        let mut out = Vec::new();
        while let Ok(cmd) = self.cmd_rx.try_recv() {
            out.push(cmd);
        }
        out
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn bind_lan(&self) -> bool {
        self.bind_lan
    }

    pub fn pin(&self) -> &str {
        &self.shared.pin
    }

    pub fn token(&self) -> &str {
        &self.shared.token
    }

    pub fn local_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn lan_url(&self) -> String {
        match self.lan_ip {
            Some(ip) => format!("http://{ip}:{}", self.port),
            None => self.local_url(),
        }
    }

    pub fn auth_url(&self) -> String {
        format!("{}/?token={}", self.lan_url(), self.shared.token)
    }

    pub fn client_count(&self) -> usize {
        self.shared.clients.load(Ordering::Relaxed)
    }

    /// Stops the listener and wakes any waiting SSE streams.
    pub fn stop(&mut self) {
        if self.shared.shutdown.swap(true, Ordering::AcqRel) {
            return;
        }
        let (lock, cvar) = &self.shared.revision_notify;
        if let Ok(mut notified) = lock.lock() {
            *notified = notified.wrapping_add(1);
            cvar.notify_all();
        }
        // Unblock `TcpListener::incoming()` cleanly.
        let _ = TcpStream::connect_timeout(
            &SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), self.port),
            Duration::from_millis(200),
        );
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for AgentWebServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn random_u64(salt: u64) -> u64 {
    #[cfg(unix)]
    {
        use std::io::Read;
        if let Ok(mut file) = std::fs::File::open("/dev/urandom") {
            let mut bytes = [0u8; 8];
            if file.read_exact(&mut bytes).is_ok() {
                return u64::from_ne_bytes(bytes);
            }
        }
    }
    let state = RandomState::new();
    let mut hasher = state.build_hasher();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    hasher.write_u64(nanos);
    hasher.write_u32(std::process::id());
    hasher.write_u64(salt);
    hasher.finish()
}

fn generate_credentials() -> (String, String) {
    let pin_num = random_u64(1) % 1_000_000;
    let pin = format!("{pin_num:06}");
    let hi = random_u64(2);
    let lo = random_u64(3);
    let token = format!("{hi:016x}{lo:016x}");
    (pin, token)
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpStream;

    use terminal::TermSpan;

    use super::*;

    fn http_request(port: u16, raw: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        stream.write_all(raw.as_bytes()).unwrap();
        let mut resp = String::new();
        let _ = stream.read_to_string(&mut resp);
        resp
    }

    #[test]
    fn screen_to_web_converts_colors_and_styles() {
        let screen = TermScreen {
            rows: vec![vec![TermSpan {
                col: 2,
                cols: 5,
                is_ascii: true,
                text: "hello".to_owned(),
                fg: Some(0x00ff_8800),
                bg: Some(0x001e_1e1e),
                bold: true,
                italic: false,
                underline: true,
            }]],
            cursor: (0, 7),
            scrollback: 12,
            viewport_top: 0,
        };
        let web = screen_to_web(&screen, (24, 80));
        assert_eq!(web.lines, 24);
        assert_eq!(web.cols, 80);
        assert_eq!(web.cursor, Some((0, 7)));
        assert_eq!(web.scrollback, 12);
        assert_eq!(web.rows[0][0].fg.as_deref(), Some("#ff8800"));
        assert_eq!(web.rows[0][0].bg.as_deref(), Some("#1e1e1e"));
        assert!(web.rows[0][0].bold);
        assert!(!web.rows[0][0].italic);
        assert!(web.rows[0][0].underline);
    }

    #[test]
    fn unauthenticated_api_returns_401_and_valid_pin_sets_cookie() {
        let mut server = AgentWebServer::start(WebConfig {
            port: 0,
            bind_lan: false,
        })
        .unwrap();
        let port = server.port();

        let unauth = http_request(
            port,
            "GET /api/state HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(unauth.starts_with("HTTP/1.1 401 "), "{unauth}");

        let bad_body = r#"{"pin":"000000"}"#;
        let bad_pin = if server.pin() == "000000" {
            r#"{"pin":"111111"}"#
        } else {
            bad_body
        };
        let bad_resp = http_request(
            port,
            &format!(
                "POST /api/auth HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                bad_pin.len(),
                bad_pin
            ),
        );
        assert!(bad_resp.starts_with("HTTP/1.1 401 "), "{bad_resp}");

        let ok_body = format!(r#"{{"pin":"{}"}}"#, server.pin());
        let ok_resp = http_request(
            port,
            &format!(
                "POST /api/auth HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                ok_body.len(),
                ok_body
            ),
        );
        assert!(ok_resp.starts_with("HTTP/1.1 200 "), "{ok_resp}");
        assert!(ok_resp.contains("Set-Cookie: fastide_web="), "{ok_resp}");
        assert!(ok_resp.contains("HttpOnly; SameSite=Strict"), "{ok_resp}");

        // Token query login sets cookie and redirects to /.
        let token_resp = http_request(
            port,
            &format!(
                "GET /?token={} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
                server.token()
            ),
        );
        assert!(token_resp.starts_with("HTTP/1.1 302 "), "{token_resp}");
        assert!(token_resp.contains("Location: /"), "{token_resp}");
        assert!(token_resp.contains("Set-Cookie: fastide_web="), "{token_resp}");

        server.stop();
    }

    #[test]
    fn authenticated_state_commands_and_sse_updates_work_end_to_end() {
        let mut server = AgentWebServer::start(WebConfig {
            port: 0,
            bind_lan: false,
        })
        .unwrap();
        let port = server.port();
        let cookie = format!("fastide_web={}", server.token());

        server.update_snapshot(WebSnapshot {
            revision: 0,
            active_workspace_id: Some(1),
            active_agent_id: Some(42),
            active_editor_id: None,
            workspaces: vec![WebWorkspace {
                id: 1,
                name: "fastIde".to_owned(),
                cwd: "/proj".to_owned(),
                active_agent_id: Some(42),
            }],
            agents: vec![WebAgent {
                id: 42,
                workspace_id: 1,
                name: "Pi".to_owned(),
                harness_key: "pi".to_owned(),
                harness_label: "Pi".to_owned(),
                harness_badge: "PI".to_owned(),
                cwd: "/proj".to_owned(),
                status_key: "working".to_owned(),
                status_label: "working".to_owned(),
                needs_attention: false,
                alive: true,
                screen: None,
            }],
            editors: vec![],
        });

        let state_resp = http_request(
            port,
            &format!(
                "GET /api/state HTTP/1.1\r\nHost: localhost\r\nCookie: {cookie}\r\nConnection: close\r\n\r\n"
            ),
        );
        assert!(state_resp.starts_with("HTTP/1.1 200 "), "{state_resp}");
        assert!(state_resp.contains("\"name\":\"Pi\""), "{state_resp}");

        // Dispatch input, action, and launch commands.
        let input_body = r#"{"text":"hello","enter":true}"#;
        let input_resp = http_request(
            port,
            &format!(
                "POST /api/agents/42/input HTTP/1.1\r\nHost: localhost\r\nCookie: {cookie}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                input_body.len(),
                input_body
            ),
        );
        assert!(input_resp.starts_with("HTTP/1.1 200 "), "{input_resp}");

        let key_body = r#"{"key":"ctrl_c"}"#;
        let key_resp = http_request(
            port,
            &format!(
                "POST /api/agents/42/input HTTP/1.1\r\nHost: localhost\r\nCookie: {cookie}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                key_body.len(),
                key_body
            ),
        );
        assert!(key_resp.starts_with("HTTP/1.1 200 "), "{key_resp}");

        let launch_body = r#"{"workspace_id":1,"harness":"claude","name":"Reviewer"}"#;
        let launch_resp = http_request(
            port,
            &format!(
                "POST /api/agents/launch HTTP/1.1\r\nHost: localhost\r\nCookie: {cookie}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                launch_body.len(),
                launch_body
            ),
        );
        assert!(launch_resp.starts_with("HTTP/1.1 200 "), "{launch_resp}");

        let cmds = server.drain_commands();
        assert_eq!(
            cmds,
            vec![
                WebCommand::SendInput {
                    agent_id: 42,
                    bytes: b"hello\r".to_vec(),
                },
                WebCommand::SendInput {
                    agent_id: 42,
                    bytes: vec![0x03],
                },
                WebCommand::LaunchAgent {
                    workspace_id: 1,
                    harness: AgentHarness::Claude,
                    name: Some("Reviewer".to_owned()),
                },
            ]
        );

        // Open SSE stream, read initial state, push update, verify pushed event.
        let mut sse = TcpStream::connect(("127.0.0.1", port)).unwrap();
        sse.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        sse.write_all(
            format!(
                "GET /api/events HTTP/1.1\r\nHost: localhost\r\nCookie: {cookie}\r\n\r\n"
            )
            .as_bytes(),
        )
        .unwrap();
        let mut reader = BufReader::new(sse);
        let mut line = String::new();
        // Read response headers until empty line.
        let mut status_line = String::new();
        reader.read_line(&mut status_line).unwrap();
        assert!(status_line.starts_with("HTTP/1.1 200 "), "{status_line}");
        loop {
            line.clear();
            reader.read_line(&mut line).unwrap();
            if line == "\r\n" || line == "\n" || line.is_empty() {
                break;
            }
        }
        // Read initial SSE event.
        let mut event_line = String::new();
        let mut data_line = String::new();
        reader.read_line(&mut event_line).unwrap();
        reader.read_line(&mut data_line).unwrap();
        assert_eq!(event_line.trim(), "event: state");
        assert!(data_line.contains("\"name\":\"Pi\""), "{data_line}");
        // Blank separator line.
        line.clear();
        reader.read_line(&mut line).unwrap();

        // Push a new snapshot and verify SSE delivers it.
        server.update_snapshot(WebSnapshot {
            revision: 0,
            active_workspace_id: Some(1),
            active_agent_id: Some(42),
            active_editor_id: None,
            workspaces: vec![],
            agents: vec![WebAgent {
                id: 42,
                workspace_id: 1,
                name: "Pi Updated".to_owned(),
                harness_key: "pi".to_owned(),
                harness_label: "Pi".to_owned(),
                harness_badge: "PI".to_owned(),
                cwd: "/proj".to_owned(),
                status_key: "blocked".to_owned(),
                status_label: "blocked".to_owned(),
                needs_attention: true,
                alive: true,
                screen: None,
            }],
            editors: vec![],
        });

        event_line.clear();
        data_line.clear();
        reader.read_line(&mut event_line).unwrap();
        reader.read_line(&mut data_line).unwrap();
        assert_eq!(event_line.trim(), "event: state");
        assert!(data_line.contains("\"name\":\"Pi Updated\""), "{data_line}");

        drop(reader);
        server.stop();
    }

    #[test]
    fn slow_sse_client_does_not_block_update_snapshot() {
        let mut server = AgentWebServer::start(WebConfig {
            port: 0,
            bind_lan: false,
        })
        .unwrap();
        let port = server.port();
        let auth_hdr = format!("Authorization: Bearer {}\r\n", server.token());

        // Connect an SSE client and intentionally stop reading from it so its TCP
        // receive buffer can fill up under large snapshots.
        let mut sse = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(
            sse,
            "GET /api/events HTTP/1.1\r\nHost: 127.0.0.1\r\n{auth_hdr}\r\n"
        )
        .unwrap();
        sse.flush().unwrap();

        // Wait briefly for the server to register the SSE client.
        for _ in 0..50 {
            if server.client_count() >= 1 {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }

        // Push two ~200 KiB snapshots; update_snapshot must never wait on the stalled socket.
        let big_text = "x".repeat(200_000);
        let start = std::time::Instant::now();
        for i in 0..2 {
            server.update_snapshot(WebSnapshot {
                revision: 0,
                active_workspace_id: Some(1),
                active_agent_id: Some(1),
                active_editor_id: None,
                workspaces: vec![],
                agents: vec![WebAgent {
                    id: 1,
                    workspace_id: 1,
                    name: format!("Big {i} {big_text}"),
                    harness_key: "pi".to_owned(),
                    harness_label: "Pi".to_owned(),
                    harness_badge: "PI".to_owned(),
                    cwd: "/proj".to_owned(),
                    status_key: "working".to_owned(),
                    status_label: "working".to_owned(),
                    needs_attention: false,
                    alive: true,
                    screen: None,
                }],
                editors: vec![],
            });
        }
        assert!(
            start.elapsed() < Duration::from_millis(500),
            "update_snapshot stalled for {:?}",
            start.elapsed()
        );

        drop(sse);
        server.stop();
    }

    #[test]
    fn repeated_bad_pins_trigger_global_lockout() {
        let mut server = AgentWebServer::start(WebConfig {
            port: 0,
            bind_lan: false,
        })
        .unwrap();
        let port = server.port();

        let bad_pin = if server.pin() == "000000" {
            r#"{"pin":"999999"}"#
        } else {
            r#"{"pin":"000000"}"#
        };

        for _ in 0..MAX_FAILED_AUTH_ATTEMPTS {
            let resp = http_request(
                port,
                &format!(
                    "POST /api/auth HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    bad_pin.len(),
                    bad_pin
                ),
            );
            assert!(resp.starts_with("HTTP/1.1 401 "), "{resp}");
        }

        // Even a valid PIN is rejected with 429 while locked out.
        let valid_body = format!("{{\"pin\":\"{}\"}}", server.pin());
        let resp = http_request(
            port,
            &format!(
                "POST /api/auth HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                valid_body.len(),
                valid_body
            ),
        );
        assert!(resp.starts_with("HTTP/1.1 429 "), "{resp}");

        server.stop();
    }

    fn temp_workspace(tag: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "fastide-agent-web-{tag}-{}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn parse_json_body(resp: &str) -> Value {
        let (_, body) = resp.split_once("\r\n\r\n").expect("valid HTTP response");
        serde_json::from_str(body).expect("valid JSON body")
    }

    #[test]
    fn workspace_files_browse_read_write_conflict_and_traversal_guard() {
        let root = temp_workspace("files");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/hello world.rs"), "fn main() {}\n").unwrap();
        std::fs::write(root.join("bin.dat"), b"\x00\x01\x02\x03").unwrap();

        let mut server = AgentWebServer::start(WebConfig {
            port: 0,
            bind_lan: false,
        })
        .unwrap();
        let port = server.port();
        let cookie = format!("fastide_web={}", server.token());

        server.update_snapshot(WebSnapshot {
            active_workspace_id: Some(7),
            workspaces: vec![WebWorkspace {
                id: 7,
                name: "demo".to_owned(),
                cwd: root.display().to_string(),
                active_agent_id: None,
            }],
            ..WebSnapshot::default()
        });

        // Unauthenticated requests are rejected.
        let unauth = http_request(
            port,
            "GET /api/workspaces/7/files HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(unauth.starts_with("HTTP/1.1 401 "), "{unauth}");

        // List root directory.
        let list_resp = http_request(
            port,
            &format!(
                "GET /api/workspaces/7/files HTTP/1.1\r\nHost: localhost\r\nCookie: {cookie}\r\nConnection: close\r\n\r\n"
            ),
        );
        assert!(list_resp.starts_with("HTTP/1.1 200 "), "{list_resp}");
        let list_json = parse_json_body(&list_resp);
        let entries = list_json["entries"].as_array().unwrap();
        assert_eq!(entries[0]["name"], "src");
        assert_eq!(entries[0]["is_dir"], true);

        // Read file with percent-encoded space and slash.
        let read_resp = http_request(
            port,
            &format!(
                "GET /api/workspaces/7/file?path=src%2Fhello%20world.rs HTTP/1.1\r\nHost: localhost\r\nCookie: {cookie}\r\nConnection: close\r\n\r\n"
            ),
        );
        assert!(read_resp.starts_with("HTTP/1.1 200 "), "{read_resp}");
        let read_json = parse_json_body(&read_resp);
        assert_eq!(read_json["content"], "fn main() {}\n");
        assert_eq!(read_json["binary"], false);
        let mtime = read_json["mtime_ms"].as_u64().unwrap();

        // Binary file is flagged without raw binary dump.
        let bin_resp = http_request(
            port,
            &format!(
                "GET /api/workspaces/7/file?path=bin.dat HTTP/1.1\r\nHost: localhost\r\nCookie: {cookie}\r\nConnection: close\r\n\r\n"
            ),
        );
        assert!(bin_resp.starts_with("HTTP/1.1 200 "), "{bin_resp}");
        assert_eq!(parse_json_body(&bin_resp)["binary"], true);

        // Path traversal is forbidden on both read and write.
        let trav_resp = http_request(
            port,
            &format!(
                "GET /api/workspaces/7/file?path=..%2Fetc%2Fpasswd HTTP/1.1\r\nHost: localhost\r\nCookie: {cookie}\r\nConnection: close\r\n\r\n"
            ),
        );
        assert!(trav_resp.starts_with("HTTP/1.1 403 "), "{trav_resp}");

        let trav_write = r#"{"path":"../escape.txt","content":"nope"}"#;
        let trav_write_resp = http_request(
            port,
            &format!(
                "POST /api/workspaces/7/file HTTP/1.1\r\nHost: localhost\r\nCookie: {cookie}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                trav_write.len(),
                trav_write
            ),
        );
        assert!(
            trav_write_resp.starts_with("HTTP/1.1 403 "),
            "{trav_write_resp}"
        );

        // Conflict check rejects stale mtime without overwriting.
        let stale_body = json!({
            "path": "src/hello world.rs",
            "content": "fn stale() {}\n",
            "expected_mtime_ms": mtime.saturating_sub(5_000),
        })
        .to_string();
        let conflict_resp = http_request(
            port,
            &format!(
                "POST /api/workspaces/7/file HTTP/1.1\r\nHost: localhost\r\nCookie: {cookie}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                stale_body.len(),
                stale_body
            ),
        );
        assert!(conflict_resp.starts_with("HTTP/1.1 409 "), "{conflict_resp}");
        assert_eq!(
            std::fs::read_to_string(root.join("src/hello world.rs")).unwrap(),
            "fn main() {}\n"
        );

        // Valid save succeeds and emits NotifyFileSaved.
        let save_body = json!({
            "path": "src/hello world.rs",
            "content": "fn updated() {}\n",
            "expected_mtime_ms": mtime,
        })
        .to_string();
        let save_resp = http_request(
            port,
            &format!(
                "POST /api/workspaces/7/file HTTP/1.1\r\nHost: localhost\r\nCookie: {cookie}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                save_body.len(),
                save_body
            ),
        );
        assert!(save_resp.starts_with("HTTP/1.1 200 "), "{save_resp}");
        assert_eq!(
            std::fs::read_to_string(root.join("src/hello world.rs")).unwrap(),
            "fn updated() {}\n"
        );
        let cmds = server.drain_commands();
        assert!(matches!(
            cmds.last(),
            Some(WebCommand::NotifyFileSaved { .. })
        ));

        server.stop();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn editor_content_fetch_and_synchronous_save_with_conflict() {
        let mut server = AgentWebServer::start(WebConfig {
            port: 0,
            bind_lan: false,
        })
        .unwrap();
        let port = server.port();
        let cookie = format!("fastide_web={}", server.token());

        let mut contents = HashMap::new();
        contents.insert(
            99,
            WebEditorContent {
                id: 99,
                title: "lib.rs".to_owned(),
                path: Some("/proj/src/lib.rs".to_owned()),
                dirty: true,
                read_only: false,
                language: "Rust".to_owned(),
                line_count: 1,
                cursor_line: 1,
                cursor_col: 1,
                content_version: 5,
                content: "pub fn old() {}".to_owned(),
                truncated: false,
            },
        );
        server.update_editor_contents(contents);

        let get_resp = http_request(
            port,
            &format!(
                "GET /api/editors/99 HTTP/1.1\r\nHost: localhost\r\nCookie: {cookie}\r\nConnection: close\r\n\r\n"
            ),
        );
        assert!(get_resp.starts_with("HTTP/1.1 200 "), "{get_resp}");
        let doc = parse_json_body(&get_resp);
        assert_eq!(doc["content"], "pub fn old() {}");
        assert_eq!(doc["content_version"], 5);

        // Spawn a client thread sending POST /api/editors/99/save while main thread drains & resolves.
        let cookie_clone = cookie.clone();
        let client_handle = thread::spawn(move || {
            let body = r#"{"content":"pub fn new() {}","base_version":5,"save_to_disk":true}"#;
            http_request(
                port,
                &format!(
                    "POST /api/editors/99/save HTTP/1.1\r\nHost: localhost\r\nCookie: {cookie_clone}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                ),
            )
        });

        let mut handled = false;
        for _ in 0..100 {
            for cmd in server.drain_commands() {
                if let WebCommand::SaveEditor {
                    request_id,
                    editor_id,
                    content,
                    base_version,
                    ..
                } = cmd
                {
                    assert_eq!(editor_id, 99);
                    assert_eq!(content, "pub fn new() {}");
                    assert_eq!(base_version, 5);
                    server.resolve_editor_save(
                        request_id,
                        EditorSaveOutcome::Saved {
                            content_version: 6,
                            dirty: false,
                            line_count: 1,
                        },
                    );
                    handled = true;
                }
            }
            if handled {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(handled, "SaveEditor command was not received");
        let save_resp = client_handle.join().unwrap();
        assert!(save_resp.starts_with("HTTP/1.1 200 "), "{save_resp}");
        assert_eq!(parse_json_body(&save_resp)["content_version"], 6);

        // Verify 409 Conflict resolution.
        let conflict_handle = thread::spawn(move || {
            let body = r#"{"content":"stale","base_version":5}"#;
            http_request(
                port,
                &format!(
                    "POST /api/editors/99/save HTTP/1.1\r\nHost: localhost\r\nCookie: {cookie}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                ),
            )
        });
        let mut handled_conflict = false;
        for _ in 0..100 {
            for cmd in server.drain_commands() {
                if let WebCommand::SaveEditor { request_id, .. } = cmd {
                    server.resolve_editor_save(
                        request_id,
                        EditorSaveOutcome::Conflict { current_version: 6 },
                    );
                    handled_conflict = true;
                }
            }
            if handled_conflict {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(handled_conflict);
        let conflict_resp = conflict_handle.join().unwrap();
        assert!(conflict_resp.starts_with("HTTP/1.1 409 "), "{conflict_resp}");
        assert_eq!(parse_json_body(&conflict_resp)["current_version"], 6);

        server.stop();
    }

    #[test]
    fn workspace_git_status_diff_stage_unstage_and_commit() {
        let root = temp_workspace("git");
        let repo = git::GitRepo::init(&root).expect("git init");
        let run_git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .args(args)
                .current_dir(&root)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} failed");
        };
        run_git(&["config", "user.name", "Test User"]);
        run_git(&["config", "user.email", "test@example.com"]);
        std::fs::write(root.join("note.txt"), "line1\n").unwrap();
        repo.stage_all().unwrap();
        repo.commit("initial", false).unwrap();

        // Modify tracked file and create an untracked file.
        std::fs::write(root.join("note.txt"), "line1\nline2\n").unwrap();
        std::fs::write(root.join("new.txt"), "hello\n").unwrap();

        let mut server = AgentWebServer::start(WebConfig {
            port: 0,
            bind_lan: false,
        })
        .unwrap();
        let port = server.port();
        let cookie = format!("fastide_web={}", server.token());

        server.update_snapshot(WebSnapshot {
            active_workspace_id: Some(3),
            workspaces: vec![WebWorkspace {
                id: 3,
                name: "repo".to_owned(),
                cwd: root.display().to_string(),
                active_agent_id: None,
            }],
            ..WebSnapshot::default()
        });

        // Status returns both unstaged changes.
        let status_resp = http_request(
            port,
            &format!(
                "GET /api/workspaces/3/git/status HTTP/1.1\r\nHost: localhost\r\nCookie: {cookie}\r\nConnection: close\r\n\r\n"
            ),
        );
        assert!(status_resp.starts_with("HTTP/1.1 200 "), "{status_resp}");
        let status_json = parse_json_body(&status_resp);
        let repos = status_json["repos"].as_array().unwrap();
        assert_eq!(repos.len(), 1);
        assert_eq!(repos[0]["unstaged"].as_array().unwrap().len(), 2);

        // Diff for modified file contains +line2.
        let diff_resp = http_request(
            port,
            &format!(
                "GET /api/workspaces/3/git/diff?repo=&path=note.txt&staged=0 HTTP/1.1\r\nHost: localhost\r\nCookie: {cookie}\r\nConnection: close\r\n\r\n"
            ),
        );
        assert!(diff_resp.starts_with("HTTP/1.1 200 "), "{diff_resp}");
        let diff_json = parse_json_body(&diff_resp);
        assert!(
            diff_json["diff"].as_str().unwrap().contains("+line2"),
            "{diff_json}"
        );

        // Stage note.txt, then commit it.
        let stage_body = r#"{"repo":"","action":"stage","path":"note.txt"}"#;
        let stage_resp = http_request(
            port,
            &format!(
                "POST /api/workspaces/3/git/action HTTP/1.1\r\nHost: localhost\r\nCookie: {cookie}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                stage_body.len(),
                stage_body
            ),
        );
        assert!(stage_resp.starts_with("HTTP/1.1 200 "), "{stage_resp}");

        let commit_body = r#"{"repo":"","action":"commit","message":"update note"}"#;
        let commit_resp = http_request(
            port,
            &format!(
                "POST /api/workspaces/3/git/action HTTP/1.1\r\nHost: localhost\r\nCookie: {cookie}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                commit_body.len(),
                commit_body
            ),
        );
        assert!(commit_resp.starts_with("HTTP/1.1 200 "), "{commit_resp}");

        // Only untracked new.txt remains unstaged.
        let after_resp = http_request(
            port,
            &format!(
                "GET /api/workspaces/3/git/status HTTP/1.1\r\nHost: localhost\r\nCookie: {cookie}\r\nConnection: close\r\n\r\n"
            ),
        );
        let after_json = parse_json_body(&after_resp);
        let unstaged = after_json["repos"][0]["unstaged"].as_array().unwrap();
        assert_eq!(unstaged.len(), 1);
        assert_eq!(unstaged[0]["path"], "new.txt");

        server.stop();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn auth_rate_limit_isolates_clients_by_ip() {
        let mut limit = AuthRateLimit::default();
        let ip_a = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10));
        let ip_b = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 11));

        for _ in 0..MAX_FAILED_AUTH_ATTEMPTS {
            limit.record_failure(ip_a);
        }
        assert!(limit.check_locked(ip_a).is_some());
        assert!(limit.check_locked(ip_b).is_none());

        limit.record_success(ip_a);
        assert!(limit.check_locked(ip_a).is_none());
    }

    #[test]
    fn command_queue_is_bounded_and_returns_503_when_full() {
        let mut server = AgentWebServer::start(WebConfig {
            port: 0,
            bind_lan: false,
        })
        .unwrap();
        let port = server.port();
        let cookie = format!("fastide_web={}", server.token());

        // Fill the bounded command queue directly without draining.
        {
            let tx = server.shared.cmd_tx.lock().unwrap();
            for i in 0..MAX_COMMAND_QUEUE {
                tx.try_send(WebCommand::SelectWorkspace {
                    workspace_id: i as u64,
                })
                .unwrap();
            }
        }

        let resp = http_request(
            port,
            &format!(
                "POST /api/workspaces/1/select HTTP/1.1\r\nHost: localhost\r\nCookie: {cookie}\r\nConnection: close\r\n\r\n"
            ),
        );
        assert!(resp.starts_with("HTTP/1.1 503 "), "{resp}");
        server.stop();
    }
}
