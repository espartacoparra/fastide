//! Minimal HTTP/1.1 + SSE router with PIN/token cookie authentication.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};
use workspace::AgentHarness;

use crate::workspace_api::{self, ApiError, MAX_FILE_WRITE_BYTES};
use crate::{EditorSaveOutcome, SharedState, WebCommand};

const INDEX_HTML: &str = include_str!("assets/index.html");
const COOKIE_NAME: &str = "fastide_web";
const MAX_BODY_BYTES: usize = 64 * 1024;
const MAX_SAVE_BODY_BYTES: usize = MAX_FILE_WRITE_BYTES + 64 * 1024;
const MAX_HEADER_LINES: usize = 64;
const MAX_HEADER_LINE_BYTES: usize = 8 * 1024;
const SSE_HEARTBEAT: Duration = Duration::from_secs(15);
const EDITOR_SAVE_TIMEOUT: Duration = Duration::from_secs(3);

enum ReadError {
    Malformed,
    PayloadTooLarge,
}

struct HttpRequest {
    method: String,
    path: String,
    query: HashMap<String, String>,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

struct ClientGuard {
    shared: Arc<SharedState>,
}

impl ClientGuard {
    fn new(shared: Arc<SharedState>) -> Self {
        shared.clients.fetch_add(1, Ordering::Relaxed);
        Self { shared }
    }
}

impl Drop for ClientGuard {
    fn drop(&mut self) {
        self.shared.clients.fetch_sub(1, Ordering::Relaxed);
    }
}

pub(crate) fn write_service_unavailable(mut stream: TcpStream) {
    let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
    write_json(
        &mut stream,
        503,
        "Service Unavailable",
        &json!({ "error": "Too many connections" }).to_string(),
        None,
    );
}

pub(crate) fn handle_connection(mut stream: TcpStream, shared: Arc<SharedState>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));

    let req = match read_request(&mut stream) {
        Ok(req) => req,
        Err(ReadError::PayloadTooLarge) => {
            write_json(
                &mut stream,
                413,
                "Payload Too Large",
                &json!({ "error": "Payload too large" }).to_string(),
                None,
            );
            return;
        }
        Err(ReadError::Malformed) => return,
    };

    // Route: GET / (index or token login redirect)
    if req.method == "GET" && req.path == "/" {
        if let Some(tok) = req.query.get("token") {
            if constant_time_eq(tok.as_bytes(), shared.token.as_bytes()) {
                let cookie = format!(
                    "{COOKIE_NAME}={}; HttpOnly; SameSite=Strict; Path=/",
                    shared.token
                );
                write_redirect(&mut stream, "/", Some(&cookie));
                return;
            }
        }
        write_response(
            &mut stream,
            200,
            "OK",
            "text/html; charset=utf-8",
            INDEX_HTML.as_bytes(),
            None,
        );
        return;
    }

    // Route: POST /api/auth
    if req.method == "POST" && req.path == "/api/auth" {
        let peer_ip = stream
            .peer_addr()
            .map(|a| a.ip())
            .unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST));
        if let Ok(mut limit) = shared.auth_limit.lock() {
            if let Some(retry_after) = limit.check_locked(peer_ip) {
                drop(limit);
                write_json(
                    &mut stream,
                    429,
                    "Too Many Requests",
                    &json!({ "error": "Too many failed attempts", "retry_after": retry_after })
                        .to_string(),
                    None,
                );
                return;
            }
        }

        let parsed: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
        let pin_ok = parsed
            .get("pin")
            .and_then(Value::as_str)
            .is_some_and(|p| constant_time_eq(p.trim().as_bytes(), shared.pin.as_bytes()));
        let token_ok = parsed
            .get("token")
            .and_then(Value::as_str)
            .is_some_and(|t| constant_time_eq(t.trim().as_bytes(), shared.token.as_bytes()));

        if pin_ok || token_ok {
            if let Ok(mut limit) = shared.auth_limit.lock() {
                limit.record_success(peer_ip);
            }
            let cookie = format!(
                "{COOKIE_NAME}={}; HttpOnly; SameSite=Strict; Path=/",
                shared.token
            );
            write_json(
                &mut stream,
                200,
                "OK",
                &json!({ "ok": true }).to_string(),
                Some(&cookie),
            );
        } else {
            if let Ok(mut limit) = shared.auth_limit.lock() {
                limit.record_failure(peer_ip);
            }
            // Brief throttle to slow brute-force PIN attempts on the LAN.
            thread::sleep(Duration::from_millis(150));
            write_json(
                &mut stream,
                401,
                "Unauthorized",
                &json!({ "error": "Invalid PIN" }).to_string(),
                None,
            );
        }
        return;
    }

    // Route: POST /api/logout
    if req.method == "POST" && req.path == "/api/logout" {
        let clear = format!("{COOKIE_NAME}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0");
        write_json(
            &mut stream,
            200,
            "OK",
            &json!({ "ok": true }).to_string(),
            Some(&clear),
        );
        return;
    }

    // All remaining /api/* routes require valid auth.
    if req.path.starts_with("/api/") {
        if !is_authenticated(&req, &shared.token) {
            write_json(
                &mut stream,
                401,
                "Unauthorized",
                &json!({ "error": "Unauthorized" }).to_string(),
                None,
            );
            return;
        }

        match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/api/state") => {
                let body = shared
                    .snapshot_json
                    .read()
                    .map(|g| Arc::clone(&g.1))
                    .unwrap_or_else(|_| Arc::new("{}".to_owned()));
                write_json(&mut stream, 200, "OK", &body, None);
            }
            ("GET", "/api/events") => {
                handle_sse(stream, shared);
            }
            ("POST", "/api/agents/launch") => {
                handle_launch(&mut stream, &req.body, &shared);
            }
            ("POST", path) if path.starts_with("/api/agents/") => {
                handle_agent_route(&mut stream, path, &req.body, &shared);
            }
            ("GET" | "POST", path) if path.starts_with("/api/editors/") => {
                handle_editor_route(&mut stream, &req.method, path, &req.body, &shared);
            }
            ("GET" | "POST", path) if path.starts_with("/api/workspaces/") => {
                handle_workspace_route(&mut stream, &req, &shared);
            }
            _ => {
                write_json(
                    &mut stream,
                    404,
                    "Not Found",
                    &json!({ "error": "Not found" }).to_string(),
                    None,
                );
            }
        }
        return;
    }

    write_json(
        &mut stream,
        404,
        "Not Found",
        &json!({ "error": "Not found" }).to_string(),
        None,
    );
}

fn handle_sse(mut stream: TcpStream, shared: Arc<SharedState>) {
    let _guard = ClientGuard::new(Arc::clone(&shared));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let header = concat!(
        "HTTP/1.1 200 OK\r\n",
        "Content-Type: text/event-stream\r\n",
        "Cache-Control: no-cache\r\n",
        "Connection: keep-alive\r\n",
        "X-Content-Type-Options: nosniff\r\n",
        "X-Frame-Options: DENY\r\n",
        "Referrer-Policy: no-referrer\r\n",
        "\r\n"
    );
    if stream.write_all(header.as_bytes()).is_err() || stream.flush().is_err() {
        return;
    }

    let (mut last_sent_rev, initial_payload) = {
        let Ok(guard) = shared.snapshot_json.read() else {
            return;
        };
        (guard.0, Arc::clone(&guard.1))
    };
    if write_sse_event(&mut stream, "state", &initial_payload).is_err() {
        return;
    }

    let (lock, cvar) = &shared.revision_notify;
    loop {
        if shared.shutdown.load(Ordering::Acquire) {
            break;
        }
        let Ok(mut rev_guard) = lock.lock() else {
            break;
        };
        let timed_out = if *rev_guard == last_sent_rev {
            match cvar.wait_timeout(rev_guard, SSE_HEARTBEAT) {
                Ok((g, res)) => {
                    rev_guard = g;
                    res.timed_out()
                }
                Err(_) => break,
            }
        } else {
            false
        };
        let current_rev = *rev_guard;
        drop(rev_guard);

        if shared.shutdown.load(Ordering::Acquire) {
            break;
        }

        if current_rev != last_sent_rev {
            let (rev, payload) = {
                let Ok(guard) = shared.snapshot_json.read() else {
                    break;
                };
                (guard.0, Arc::clone(&guard.1))
            };
            if write_sse_event(&mut stream, "state", &payload).is_err() {
                break;
            }
            last_sent_rev = rev;
        } else if timed_out && (stream.write_all(b": ping\n\n").is_err() || stream.flush().is_err())
        {
            break;
        }
    }
}

fn write_sse_event(stream: &mut TcpStream, event: &str, data: &str) -> std::io::Result<()> {
    write!(stream, "event: {event}\ndata: {data}\n\n")?;
    stream.flush()
}

fn handle_agent_route(stream: &mut TcpStream, path: &str, body: &[u8], shared: &SharedState) {
    let rest = &path["/api/agents/".len()..];
    let Some((id_str, tail)) = rest.split_once('/') else {
        write_json(
            stream,
            404,
            "Not Found",
            &json!({ "error": "Not found" }).to_string(),
            None,
        );
        return;
    };
    let Ok(agent_id) = id_str.parse::<u64>() else {
        write_json(
            stream,
            400,
            "Bad Request",
            &json!({ "error": "Invalid agent id" }).to_string(),
            None,
        );
        return;
    };

    let parsed: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    match tail {
        "input" => {
            let Some(bytes) = decode_input_bytes(&parsed) else {
                write_json(
                    stream,
                    400,
                    "Bad Request",
                    &json!({ "error": "Missing text, key, or raw input" }).to_string(),
                    None,
                );
                return;
            };
            write_cmd_result(stream, send_cmd(shared, WebCommand::SendInput { agent_id, bytes }));
        }
        "action" => {
            let action = parsed.get("action").and_then(Value::as_str).unwrap_or("");
            let cmd = match action {
                "focus" => Some(WebCommand::FocusAgent { agent_id }),
                "restart" => Some(WebCommand::RestartAgent { agent_id }),
                "close" => Some(WebCommand::CloseAgent { agent_id }),
                "scroll" => {
                    let delta = parsed.get("delta").and_then(Value::as_i64).unwrap_or(0) as isize;
                    Some(WebCommand::ScrollAgent { agent_id, delta })
                }
                _ => None,
            };
            if let Some(cmd) = cmd {
                write_cmd_result(stream, send_cmd(shared, cmd));
            } else {
                write_json(
                    stream,
                    400,
                    "Bad Request",
                    &json!({ "error": "Unknown action" }).to_string(),
                    None,
                );
            }
        }
        _ => {
            write_json(
                stream,
                404,
                "Not Found",
                &json!({ "error": "Not found" }).to_string(),
                None,
            );
        }
    }
}

fn write_api_error(stream: &mut TcpStream, err: ApiError) {
    write_json(stream, err.status, err.reason, &err.body.to_string(), None);
}

fn workspace_root_for(shared: &SharedState, workspace_id: u64) -> Option<PathBuf> {
    shared
        .workspaces
        .read()
        .ok()
        .and_then(|map| map.get(&workspace_id).cloned())
}

fn handle_editor_route(
    stream: &mut TcpStream,
    method: &str,
    path: &str,
    body: &[u8],
    shared: &SharedState,
) {
    let rest = &path["/api/editors/".len()..];
    let (id_str, tail) = match rest.split_once('/') {
        Some((id, t)) => (id, Some(t)),
        None => (rest, None),
    };
    let Ok(editor_id) = id_str.parse::<u64>() else {
        write_json(
            stream,
            400,
            "Bad Request",
            &json!({ "error": "Invalid editor id" }).to_string(),
            None,
        );
        return;
    };

    match (method, tail) {
        ("GET", None) => {
            let content = shared
                .editor_contents
                .read()
                .ok()
                .and_then(|map| map.get(&editor_id).cloned());
            match content {
                Some(doc) => {
                    write_json(stream, 200, "OK", &doc.to_json_value().to_string(), None);
                }
                None => {
                    write_json(
                        stream,
                        404,
                        "Not Found",
                        &json!({ "error": "Editor tab not found" }).to_string(),
                        None,
                    );
                }
            }
        }
        ("POST", Some("focus")) => {
            write_cmd_result(stream, send_cmd(shared, WebCommand::FocusEditor { editor_id }));
        }
        ("POST", Some("save")) => {
            let parsed: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
            let Some(content) = parsed.get("content").and_then(Value::as_str) else {
                write_json(
                    stream,
                    400,
                    "Bad Request",
                    &json!({ "error": "Missing content" }).to_string(),
                    None,
                );
                return;
            };
            if content.len() > MAX_FILE_WRITE_BYTES {
                write_json(
                    stream,
                    413,
                    "Payload Too Large",
                    &json!({ "error": "Content exceeds 1 MiB save limit" }).to_string(),
                    None,
                );
                return;
            }
            let base_version = parsed
                .get("base_version")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let force = parsed
                .get("force")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let save_to_disk = parsed
                .get("save_to_disk")
                .and_then(Value::as_bool)
                .unwrap_or(true);

            let request_id = shared.next_request_id.fetch_add(1, Ordering::Relaxed);
            let (tx, rx) = mpsc::sync_channel(1);
            if let Ok(mut pending) = shared.pending_editor_saves.lock() {
                pending.insert(request_id, tx);
            }
            if let Err(err) = send_cmd(
                shared,
                WebCommand::SaveEditor {
                    request_id,
                    editor_id,
                    content: content.to_owned(),
                    base_version,
                    force,
                    save_to_disk,
                },
            ) {
                if let Ok(mut pending) = shared.pending_editor_saves.lock() {
                    pending.remove(&request_id);
                }
                write_json(
                    stream,
                    503,
                    "Service Unavailable",
                    &json!({ "error": err }).to_string(),
                    None,
                );
                return;
            }

            match rx.recv_timeout(EDITOR_SAVE_TIMEOUT) {
                Ok(EditorSaveOutcome::Saved {
                    content_version,
                    dirty,
                    line_count,
                }) => {
                    write_json(
                        stream,
                        200,
                        "OK",
                        &json!({
                            "ok": true,
                            "content_version": content_version,
                            "dirty": dirty,
                            "line_count": line_count,
                        })
                        .to_string(),
                        None,
                    );
                }
                Ok(EditorSaveOutcome::Conflict { current_version }) => {
                    write_json(
                        stream,
                        409,
                        "Conflict",
                        &json!({
                            "error": "Editor buffer changed in fastIde since it was loaded",
                            "conflict": true,
                            "current_version": current_version,
                        })
                        .to_string(),
                        None,
                    );
                }
                Ok(EditorSaveOutcome::NotFound) => {
                    write_json(
                        stream,
                        404,
                        "Not Found",
                        &json!({ "error": "Editor tab no longer open" }).to_string(),
                        None,
                    );
                }
                Ok(EditorSaveOutcome::ReadOnly) => {
                    write_json(
                        stream,
                        403,
                        "Forbidden",
                        &json!({ "error": "Editor tab is read-only" }).to_string(),
                        None,
                    );
                }
                Ok(EditorSaveOutcome::Error(msg)) => {
                    write_json(
                        stream,
                        500,
                        "Internal Server Error",
                        &json!({ "error": msg }).to_string(),
                        None,
                    );
                }
                Err(_) => {
                    if let Ok(mut pending) = shared.pending_editor_saves.lock() {
                        pending.remove(&request_id);
                    }
                    write_json(
                        stream,
                        504,
                        "Gateway Timeout",
                        &json!({ "error": "Timed out waiting for fastIde to apply edit" })
                            .to_string(),
                        None,
                    );
                }
            }
        }
        _ => {
            write_json(
                stream,
                404,
                "Not Found",
                &json!({ "error": "Not found" }).to_string(),
                None,
            );
        }
    }
}

fn handle_workspace_route(stream: &mut TcpStream, req: &HttpRequest, shared: &SharedState) {
    let rest = &req.path["/api/workspaces/".len()..];
    let Some((id_str, tail)) = rest.split_once('/') else {
        write_json(
            stream,
            404,
            "Not Found",
            &json!({ "error": "Not found" }).to_string(),
            None,
        );
        return;
    };
    let Ok(workspace_id) = id_str.parse::<u64>() else {
        write_json(
            stream,
            400,
            "Bad Request",
            &json!({ "error": "Invalid workspace id" }).to_string(),
            None,
        );
        return;
    };

    if req.method == "POST" && tail == "select" {
        write_cmd_result(stream, send_cmd(shared, WebCommand::SelectWorkspace { workspace_id }));
        return;
    }

    let Some(root) = workspace_root_for(shared, workspace_id) else {
        write_json(
            stream,
            404,
            "Not Found",
            &json!({ "error": "Workspace not found" }).to_string(),
            None,
        );
        return;
    };

    match (req.method.as_str(), tail) {
        ("GET", "files") => {
            let rel = req.query.get("path").map(String::as_str).unwrap_or("");
            match workspace_api::list_directory(&root, rel) {
                Ok(val) => write_json(stream, 200, "OK", &val.to_string(), None),
                Err(err) => write_api_error(stream, err),
            }
        }
        ("GET", "file") => {
            let rel = req.query.get("path").map(String::as_str).unwrap_or("");
            match workspace_api::read_workspace_file(&root, rel) {
                Ok(val) => write_json(stream, 200, "OK", &val.to_string(), None),
                Err(err) => write_api_error(stream, err),
            }
        }
        ("POST", "file") => {
            let parsed: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
            let rel = parsed.get("path").and_then(Value::as_str).unwrap_or("");
            let Some(content) = parsed.get("content").and_then(Value::as_str) else {
                write_json(
                    stream,
                    400,
                    "Bad Request",
                    &json!({ "error": "Missing content" }).to_string(),
                    None,
                );
                return;
            };
            let expected_mtime_ms = parsed.get("expected_mtime_ms").and_then(Value::as_u64);
            let force = parsed
                .get("force")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            match workspace_api::write_workspace_file(&root, rel, content, expected_mtime_ms, force)
            {
                Ok((saved_path, val)) => {
                    let _ = send_cmd(
                        shared,
                        WebCommand::NotifyFileSaved {
                            path: saved_path.display().to_string(),
                        },
                    );
                    write_json(stream, 200, "OK", &val.to_string(), None);
                }
                Err(err) => write_api_error(stream, err),
            }
        }
        ("GET", "git/status") => match workspace_api::git_status(&root) {
            Ok(val) => write_json(stream, 200, "OK", &val.to_string(), None),
            Err(err) => write_api_error(stream, err),
        },
        ("GET", "git/diff") => {
            let repo = req.query.get("repo").map(String::as_str).unwrap_or("");
            let rel = req.query.get("path").map(String::as_str).unwrap_or("");
            let staged = matches!(
                req.query.get("staged").map(String::as_str),
                Some("1" | "true" | "yes")
            );
            match workspace_api::git_diff(&root, repo, rel, staged) {
                Ok(val) => write_json(stream, 200, "OK", &val.to_string(), None),
                Err(err) => write_api_error(stream, err),
            }
        }
        ("POST", "git/action") => {
            let parsed: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
            let repo = parsed.get("repo").and_then(Value::as_str).unwrap_or("");
            let action = parsed.get("action").and_then(Value::as_str).unwrap_or("");
            let path = parsed.get("path").and_then(Value::as_str);
            let message = parsed.get("message").and_then(Value::as_str);
            match workspace_api::git_action(&root, repo, action, path, message) {
                Ok((repo_root, val)) => {
                    let _ = send_cmd(
                        shared,
                        WebCommand::NotifyGitChanged {
                            repo_root: repo_root.display().to_string(),
                        },
                    );
                    write_json(stream, 200, "OK", &val.to_string(), None);
                }
                Err(err) => write_api_error(stream, err),
            }
        }
        _ => {
            write_json(
                stream,
                404,
                "Not Found",
                &json!({ "error": "Not found" }).to_string(),
                None,
            );
        }
    }
}

fn handle_launch(stream: &mut TcpStream, body: &[u8], shared: &SharedState) {
    let parsed: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let Some(workspace_id) = parsed.get("workspace_id").and_then(Value::as_u64) else {
        write_json(
            stream,
            400,
            "Bad Request",
            &json!({ "error": "Missing workspace_id" }).to_string(),
            None,
        );
        return;
    };
    let Some(harness) = parsed
        .get("harness")
        .and_then(Value::as_str)
        .and_then(AgentHarness::from_key)
    else {
        write_json(
            stream,
            400,
            "Bad Request",
            &json!({ "error": "Invalid harness" }).to_string(),
            None,
        );
        return;
    };
    let name = parsed
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    write_cmd_result(
        stream,
        send_cmd(
            shared,
            WebCommand::LaunchAgent {
                workspace_id,
                harness,
                name,
            },
        ),
    );
}

fn write_cmd_result(stream: &mut TcpStream, res: Result<(), &'static str>) {
    match res {
        Ok(()) => write_json(stream, 200, "OK", &json!({ "ok": true }).to_string(), None),
        Err(err) => write_json(
            stream,
            503,
            "Service Unavailable",
            &json!({ "error": err }).to_string(),
            None,
        ),
    }
}

fn send_cmd(shared: &SharedState, cmd: WebCommand) -> Result<(), &'static str> {
    let tx = shared
        .cmd_tx
        .lock()
        .map_err(|_| "Command queue unavailable")?;
    tx.try_send(cmd).map_err(|err| match err {
        mpsc::TrySendError::Full(_) => "Command queue full",
        mpsc::TrySendError::Disconnected(_) => "Server shutting down",
    })
}

fn decode_input_bytes(val: &Value) -> Option<Vec<u8>> {
    if let Some(key) = val.get("key").and_then(Value::as_str) {
        return encode_named_key(key);
    }
    if let Some(raw) = val.get("raw").and_then(Value::as_str) {
        return Some(raw.as_bytes().to_vec());
    }
    if let Some(text) = val.get("text").and_then(Value::as_str) {
        let mut bytes = text.as_bytes().to_vec();
        if val.get("enter").and_then(Value::as_bool).unwrap_or(false) {
            bytes.push(b'\r');
        }
        return Some(bytes);
    }
    None
}

fn encode_named_key(key: &str) -> Option<Vec<u8>> {
    match key {
        "enter" => Some(b"\r".to_vec()),
        "esc" => Some(b"\x1b".to_vec()),
        "tab" => Some(b"\t".to_vec()),
        "shift_tab" => Some(b"\x1b[Z".to_vec()),
        "backspace" => Some(vec![0x7f]),
        "ctrl_c" => Some(vec![0x03]),
        "ctrl_d" => Some(vec![0x04]),
        "ctrl_z" => Some(vec![0x1a]),
        "up" => Some(b"\x1b[A".to_vec()),
        "down" => Some(b"\x1b[B".to_vec()),
        "right" => Some(b"\x1b[C".to_vec()),
        "left" => Some(b"\x1b[D".to_vec()),
        _ => None,
    }
}

fn is_authenticated(req: &HttpRequest, expected_token: &str) -> bool {
    if let Some(auth) = req.headers.get("authorization") {
        if let Some(bearer) = auth.strip_prefix("Bearer ") {
            if constant_time_eq(bearer.trim().as_bytes(), expected_token.as_bytes()) {
                return true;
            }
        }
    }
    if let Some(cookies) = req.headers.get("cookie") {
        for part in cookies.split(';') {
            let trimmed = part.trim();
            if let Some((k, v)) = trimmed.split_once('=') {
                if k.trim() == COOKIE_NAME
                    && constant_time_eq(v.trim().as_bytes(), expected_token.as_bytes())
                {
                    return true;
                }
            }
        }
    }
    false
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn read_bounded_line<R: BufRead>(reader: &mut R, buf: &mut String) -> Result<usize, ReadError> {
    buf.clear();
    let mut limited = reader.take((MAX_HEADER_LINE_BYTES + 1) as u64);
    let n = limited
        .read_line(buf)
        .map_err(|_| ReadError::Malformed)?;
    if n > MAX_HEADER_LINE_BYTES {
        return Err(ReadError::PayloadTooLarge);
    }
    Ok(n)
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex = |b: u8| -> Option<u8> {
                    match b {
                        b'0'..=b'9' => Some(b - b'0'),
                        b'a'..=b'f' => Some(b - b'a' + 10),
                        b'A'..=b'F' => Some(b - b'A' + 10),
                        _ => None,
                    }
                };
                if let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn max_body_bytes_for(method: &str, path: &str) -> usize {
    if method == "POST"
        && ((path.starts_with("/api/workspaces/") && path.ends_with("/file"))
            || (path.starts_with("/api/editors/") && path.ends_with("/save")))
    {
        MAX_SAVE_BODY_BYTES
    } else {
        MAX_BODY_BYTES
    }
}

fn read_request(stream: &mut TcpStream) -> Result<HttpRequest, ReadError> {
    let mut reader = BufReader::new(stream);
    let mut req_line = String::new();
    let n = read_bounded_line(&mut reader, &mut req_line)?;
    if n == 0 {
        return Err(ReadError::Malformed);
    }
    let mut parts = req_line.split_whitespace();
    let method = parts.next().ok_or(ReadError::Malformed)?.to_owned();
    let target = parts.next().ok_or(ReadError::Malformed)?;

    let (path_raw, query_raw) = target
        .split_once('?')
        .map_or((target, ""), |(p, q)| (p, q));
    let mut query = HashMap::new();
    for pair in query_raw.split('&').filter(|s| !s.is_empty()) {
        if let Some((k, v)) = pair.split_once('=') {
            query.insert(percent_decode(k), percent_decode(v));
        }
    }

    let mut headers = HashMap::new();
    let mut line = String::new();
    for _ in 0..MAX_HEADER_LINES {
        let bytes = read_bounded_line(&mut reader, &mut line)?;
        if bytes == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
        }
    }

    let content_len = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0);
    if content_len > max_body_bytes_for(&method, path_raw) {
        return Err(ReadError::PayloadTooLarge);
    }

    let mut body = vec![0u8; content_len];
    if content_len > 0 {
        reader
            .read_exact(&mut body)
            .map_err(|_| ReadError::Malformed)?;
    }

    Ok(HttpRequest {
        method,
        path: path_raw.to_owned(),
        query,
        headers,
        body,
    })
}

fn write_json(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    body: &str,
    set_cookie: Option<&str>,
) {
    write_response(
        stream,
        status,
        reason,
        "application/json; charset=utf-8",
        body.as_bytes(),
        set_cookie,
    );
}

fn write_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    content_type: &str,
    body: &[u8],
    set_cookie: Option<&str>,
) {
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Cache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\n\
         X-Frame-Options: DENY\r\n\
         Referrer-Policy: no-referrer\r\n\
         Connection: close\r\n",
        body.len()
    );
    if let Some(cookie) = set_cookie {
        head.push_str(&format!("Set-Cookie: {cookie}\r\n"));
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn write_redirect(stream: &mut TcpStream, location: &str, set_cookie: Option<&str>) {
    let mut head = format!(
        "HTTP/1.1 302 Found\r\n\
         Location: {location}\r\n\
         Content-Length: 0\r\n\
         X-Content-Type-Options: nosniff\r\n\
         X-Frame-Options: DENY\r\n\
         Referrer-Policy: no-referrer\r\n\
         Connection: close\r\n"
    );
    if let Some(cookie) = set_cookie {
        head.push_str(&format!("Set-Cookie: {cookie}\r\n"));
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_time_eq_matches_only_identical_slices() {
        assert!(constant_time_eq(b"123456", b"123456"));
        assert!(!constant_time_eq(b"123456", b"123457"));
        assert!(!constant_time_eq(b"123456", b"12345"));
    }

    #[test]
    fn encodes_named_keys_and_text_inputs() {
        assert_eq!(
            decode_input_bytes(&json!({"key": "ctrl_c"})),
            Some(vec![0x03])
        );
        assert_eq!(
            decode_input_bytes(&json!({"key": "up"})),
            Some(b"\x1b[A".to_vec())
        );
        assert_eq!(
            decode_input_bytes(&json!({"text": "yes", "enter": true})),
            Some(b"yes\r".to_vec())
        );
        assert_eq!(
            decode_input_bytes(&json!({"text": "raw"})),
            Some(b"raw".to_vec())
        );
        assert_eq!(decode_input_bytes(&json!({"key": "unknown"})), None);
    }

    #[test]
    fn index_html_detects_shell_sessions_with_the_snapshot_harness_key() {
        let key = workspace::AgentHarness::Shell.as_key();
        assert_eq!(key, "terminal", "snapshot harness_key for Shell changed");
        let needle = format!("harness_key === \"{key}\"");
        assert!(
            INDEX_HTML.contains(&needle),
            "index.html must classify shell sessions with harness_key === \"{key}\""
        );
    }
}
