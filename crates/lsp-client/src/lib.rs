//! Lightweight JSON-RPC 2.0 LSP client over stdio (zero UI dependencies).
//!
//! Lazy-starts language servers (`rust-analyzer`, `typescript-language-server`,
//! `pyright-langserver`, `gopls`) on demand, handles `Content-Length` framing,
//! tracks diagnostics per document URI, and exposes definition/hover/completion.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;

use serde_json::{json, Value};
use workspace::wsl::{wsl_command, wsl_distro_for_path, WslPath};

/// Converts a local binary path to a Linux path when running inside WSL,
/// otherwise preserves the native path string.
fn local_bin_command_path(candidate: &Path) -> String {
    if let Some(wsl) = WslPath::parse(candidate) {
        wsl.linux_path
    } else {
        candidate.to_string_lossy().into_owned()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosticSeverity {
    Error,
    Warning,
    Info,
    Hint,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub line: usize,
    pub start_col: usize,
    pub end_col: usize,
    pub severity: DiagnosticSeverity,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    pub path: PathBuf,
    pub line: usize,
    pub col: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionItem {
    pub label: String,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit {
    pub start_line: usize,
    pub start_col: usize,
    pub end_line: usize,
    pub end_col: usize,
    pub new_text: String,
}

fn parse_text_edit(val: &Value) -> Option<TextEdit> {
    let range = val.get("range")?;
    let start = range.get("start")?;
    let end = range.get("end")?;
    Some(TextEdit {
        start_line: start.get("line")?.as_u64()? as usize,
        start_col: start.get("character")?.as_u64()? as usize,
        end_line: end.get("line")?.as_u64()? as usize,
        end_col: end.get("character")?.as_u64()? as usize,
        new_text: val.get("newText")?.as_str()?.to_string(),
    })
}

/// Applies LSP `TextEdit`s (0-based line/character coordinates) to `content`.
pub fn apply_text_edits(content: &str, edits: &[TextEdit]) -> String {
    if edits.is_empty() {
        return content.to_string();
    }
    let mut line_starts = vec![0usize];
    for (idx, b) in content.bytes().enumerate() {
        if b == b'\n' {
            line_starts.push(idx + 1);
        }
    }
    let pos_to_byte = |line: usize, col: usize| -> usize {
        let Some(&line_start) = line_starts.get(line) else {
            return content.len();
        };
        let line_end = line_starts.get(line + 1).copied().unwrap_or(content.len());
        let line_str = &content[line_start..line_end];
        let mut chars = 0usize;
        for (rel, ch) in line_str.char_indices() {
            if chars == col {
                return line_start + rel;
            }
            chars += ch.len_utf16();
        }
        line_end
    };

    let mut byte_edits: Vec<(usize, usize, &str)> = edits
        .iter()
        .map(|e| {
            let s = pos_to_byte(e.start_line, e.start_col);
            let en = pos_to_byte(e.end_line, e.end_col).max(s);
            (s, en, e.new_text.as_str())
        })
        .collect();
    byte_edits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));

    let mut out = content.to_string();
    for (s, e, new_text) in byte_edits {
        if s <= e && e <= out.len() && out.is_char_boundary(s) && out.is_char_boundary(e) {
            out.replace_range(s..e, new_text);
        }
    }
    out
}

/// Canonical server pool key so related language IDs (e.g. ts/tsx/js/jsx)
/// share a single LSP process just like VS Code.
pub fn server_key_for_language(lang_id: &str) -> &'static str {
    match lang_id {
        "typescript" | "typescriptreact" | "javascript" | "javascriptreact" => "ts_js",
        "html" => "html",
        "css" | "scss" | "less" => "css",
        "json" | "jsonc" => "json",
        "rust" => "rust",
        "python" => "python",
        "go" => "go",
        _ => "",
    }
}

/// Ordered candidate LSP server commands for `lang_id`.
///
/// Only checks workspace-local `node_modules/.bin` when `trust_workspace` is
/// `true` so opening an untrusted repository never executes arbitrary local scripts.
pub fn server_candidates_for_language(
    lang_id: &str,
    workspace_root: Option<&Path>,
) -> Vec<(String, &'static [&'static str])> {
    server_candidates_for_language_trusted(lang_id, workspace_root, false)
}

/// Ordered candidate LSP server commands for `lang_id`, optionally checking
/// workspace-local `node_modules/.bin` before global `PATH` when trusted.
pub fn server_candidates_for_language_trusted(
    lang_id: &str,
    workspace_root: Option<&Path>,
    trust_workspace: bool,
) -> Vec<(String, &'static [&'static str])> {
    let specs: &[(&str, &[&str], bool)] = match lang_id {
        "typescript" | "typescriptreact" | "javascript" | "javascriptreact" => &[
            ("vtsls", &["--stdio"], true),
            ("typescript-language-server", &["--stdio"], true),
        ],
        "html" => &[
            ("vscode-html-language-server", &["--stdio"], true),
            ("superhtml", &["lsp"], false),
        ],
        "css" | "scss" | "less" => &[("vscode-css-language-server", &["--stdio"], true)],
        "json" | "jsonc" => &[("vscode-json-language-server", &["--stdio"], true)],
        "rust" => &[("rust-analyzer", &[], false)],
        "python" => &[
            ("basedpyright-langserver", &["--stdio"], false),
            ("pyright-langserver", &["--stdio"], false),
            ("pylsp", &[], false),
        ],
        "go" => &[("gopls", &[], false)],
        _ => &[],
    };

    let mut out = Vec::new();
    if trust_workspace {
        if let Some(root) = workspace_root {
            let local_bin = root.join("node_modules").join(".bin");
            for &(bin, args, check_node_modules) in specs {
                if check_node_modules {
                    let candidate = local_bin.join(bin);
                    if candidate.is_file() {
                        out.push((local_bin_command_path(&candidate), args));
                    }
                }
            }
        }
    }
    for &(bin, args, _) in specs {
        out.push((bin.to_string(), args));
    }
    out
}

/// Returns true for JS/TS language IDs supported by ESLint.
pub fn is_eslint_language(lang_id: &str) -> bool {
    matches!(
        lang_id,
        "typescript" | "typescriptreact" | "javascript" | "javascriptreact"
    )
}

/// Ordered candidate ESLint LSP server commands (`vscode-eslint-language-server`).
pub fn eslint_lsp_candidates(
    workspace_root: Option<&Path>,
    trust_workspace: bool,
) -> Vec<(String, &'static [&'static str])> {
    let mut out = Vec::new();
    if trust_workspace {
        if let Some(root) = workspace_root {
            let candidate = root
                .join("node_modules")
                .join(".bin")
                .join("vscode-eslint-language-server");
            if candidate.is_file() {
                out.push((local_bin_command_path(&candidate), &["--stdio"][..]));
            }
        }
    }
    out.push(("vscode-eslint-language-server".to_string(), &["--stdio"]));
    out
}

/// Parses `eslint --format json` stdout into 0-based [`Diagnostic`]s.
pub fn parse_eslint_json(raw: &str) -> Vec<Diagnostic> {
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let Some(files) = val.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for file in files {
        let Some(messages) = file.get("messages").and_then(Value::as_array) else {
            continue;
        };
        for m in messages {
            let Some(msg) = m.get("message").and_then(Value::as_str) else {
                continue;
            };
            let line_1 = m.get("line").and_then(Value::as_u64).unwrap_or(1) as usize;
            let col_1 = m.get("column").and_then(Value::as_u64).unwrap_or(1) as usize;
            let end_col_1 = m
                .get("endColumn")
                .and_then(Value::as_u64)
                .map(|c| c as usize)
                .unwrap_or(col_1 + 1);
            let severity = match m.get("severity").and_then(Value::as_u64) {
                Some(2) => DiagnosticSeverity::Error,
                Some(1) => DiagnosticSeverity::Warning,
                _ => DiagnosticSeverity::Info,
            };
            let rule_suffix = m
                .get("ruleId")
                .and_then(Value::as_str)
                .filter(|r| !r.is_empty())
                .map(|r| format!(" ({r})"))
                .unwrap_or_default();
            out.push(Diagnostic {
                line: line_1.saturating_sub(1),
                start_col: col_1.saturating_sub(1),
                end_col: end_col_1.saturating_sub(1),
                severity,
                message: format!("[eslint] {msg}{rule_suffix}"),
            });
        }
    }
    out
}

/// Runs `eslint --format json --stdin --stdin-filename <file_path>` as a CLI
/// fallback when `vscode-eslint-language-server` is not installed.
///
/// Walks upward from `file_path` to find the project's local `node_modules/.bin/eslint`
/// so a globally installed ESLint of an incompatible major version (e.g. ESLint 10
/// against an ESLint 8/9 parser) is never invoked on a `package.json` project.
pub fn run_eslint_cli(
    file_path: &Path,
    text: &str,
    workspace_root: Option<&Path>,
    _trust_workspace: bool,
) -> Result<Vec<Diagnostic>, String> {
    let mut local_candidate: Option<(PathBuf, PathBuf)> = None;
    let mut has_package_json = false;
    let mut cur = file_path.parent();
    while let Some(dir) = cur {
        if dir.join("package.json").is_file() {
            has_package_json = true;
        }
        let bin_dir = dir.join("node_modules").join(".bin");
        #[cfg(windows)]
        let bin_paths = [bin_dir.join("eslint.cmd"), bin_dir.join("eslint")];
        #[cfg(not(windows))]
        let bin_paths = [bin_dir.join("eslint")];
        if let Some(found) = bin_paths.into_iter().find(|p| p.is_file()) {
            local_candidate = Some((found, dir.to_path_buf()));
            break;
        }
        if workspace_root.is_some_and(|ws| ws == dir) {
            break;
        }
        cur = dir.parent();
    }

    let mut candidates: Vec<(String, Option<PathBuf>)> = Vec::new();
    if let Some((bin, cwd)) = local_candidate {
        candidates.push((bin.to_string_lossy().into_owned(), Some(cwd)));
    } else if !has_package_json {
        // Only fall back to global `eslint` for standalone files outside a Node project.
        candidates.push((
            "eslint".to_string(),
            workspace_root.map(Path::to_path_buf),
        ));
    } else {
        return Err("eslint binary not found".to_string());
    }

    for (bin, cwd) in candidates {
        let effective_root = cwd.as_deref().or(workspace_root).or_else(|| file_path.parent());
        let mut cmd = if let Some(wsl_cwd) = effective_root.and_then(WslPath::parse) {
            let bin_linux = WslPath::parse_str(&bin)
                .map(|w| w.linux_path)
                .unwrap_or_else(|| bin.clone());
            let file_arg = WslPath::parse(file_path)
                .map(|w| w.linux_path)
                .unwrap_or_else(|| file_path.to_string_lossy().into_owned());
            let mut c = wsl_command(
                &wsl_cwd.distro,
                Some(&wsl_cwd.linux_path),
                &bin_linux,
                &["--format", "json", "--stdin", "--stdin-filename", &file_arg],
                true,
            );
            c.stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            c
        } else {
            let mut c = Command::new(&bin);
            c.args(["--format", "json", "--stdin", "--stdin-filename"])
                .arg(file_path)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            if let Some(root) = cwd.as_deref().or(workspace_root) {
                c.current_dir(root);
            }
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                c.creation_flags(CREATE_NO_WINDOW);
            }
            c
        };
        let Ok(mut child) = cmd.spawn() else {
            continue;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        let output = child
            .wait_with_output()
            .map_err(|e| format!("eslint failed: {e}"))?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        // ESLint exits with 1 when lint errors are found, 0 when clean, 2 on fatal config error.
        if output.status.code() == Some(2) && stdout.trim().is_empty() {
            let err = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(if err.is_empty() {
                "eslint configuration error".to_string()
            } else {
                err
            });
        }
        return Ok(parse_eslint_json(&stdout));
    }

    Err("eslint binary not found".to_string())
}

/// Maps a language ID to its default LSP server binary + args.
pub fn default_server_for_language(
    lang_id: &str,
) -> Option<(&'static str, &'static [&'static str])> {
    match lang_id {
        "rust" => Some(("rust-analyzer", &[])),
        "typescript" | "typescriptreact" | "javascript" | "javascriptreact" => {
            Some(("typescript-language-server", &["--stdio"]))
        }
        "html" => Some(("vscode-html-language-server", &["--stdio"])),
        "css" | "scss" | "less" => Some(("vscode-css-language-server", &["--stdio"])),
        "json" | "jsonc" => Some(("vscode-json-language-server", &["--stdio"])),
        "python" => Some(("pyright-langserver", &["--stdio"])),
        "go" => Some(("gopls", &[])),
        _ => None,
    }
}

fn percent_encode_uri_path(path: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(path.len());
    for byte in path.bytes() {
        let keep = byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/' | b':');
        if keep {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0f) as usize] as char);
        }
    }
    out
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode_uri_path(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(any(windows, test))]
fn windows_path_to_uri(raw: &str) -> String {
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        let encoded = percent_encode_uri_path(&unc.replace('\\', "/"));
        return format!("file://{encoded}");
    }
    if let Some(stripped) = raw.strip_prefix(r"\\?\") {
        let normalized = percent_encode_uri_path(&stripped.replace('\\', "/"));
        return if normalized.starts_with('/') {
            format!("file://{normalized}")
        } else {
            format!("file:///{normalized}")
        };
    }
    if let Some(unc) = raw.strip_prefix(r"\\") {
        let encoded = percent_encode_uri_path(&unc.replace('\\', "/"));
        return format!("file://{encoded}");
    }
    let normalized = percent_encode_uri_path(&raw.replace('\\', "/"));
    if normalized.starts_with('/') {
        format!("file://{normalized}")
    } else {
        format!("file:///{normalized}")
    }
}

pub fn path_to_uri(path: &Path) -> String {
    let abs = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if let Some(wsl) = WslPath::parse(&abs) {
        return wsl.to_file_uri();
    }
    #[cfg(windows)]
    {
        windows_path_to_uri(&abs.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        let encoded = percent_encode_uri_path(&abs.to_string_lossy());
        format!("file://{encoded}")
    }
}

pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest
        .strip_prefix("localhost/")
        .map(|s| format!("/{s}"))
        .unwrap_or_else(|| rest.to_string());
    let decoded = percent_decode_uri_path(&rest);
    #[cfg(windows)]
    {
        // `file:///C:/foo/bar` -> `C:\foo\bar`; `file://server/share/x` -> `\\server\share\x`
        if let Some(trimmed) = decoded.strip_prefix('/') {
            Some(PathBuf::from(trimmed.replace('/', "\\")))
        } else {
            Some(PathBuf::from(format!(r"\\{}", decoded.replace('/', "\\"))))
        }
    }
    #[cfg(not(windows))]
    {
        Some(PathBuf::from(decoded))
    }
}

/// Converts a `file://` URI returned by an LSP server into a host path, mapping
/// Linux URIs back to `\\wsl.localhost\<distro>\...` when `wsl_distro` is set.
pub fn uri_to_path_for_distro(uri: &str, wsl_distro: Option<&str>) -> Option<PathBuf> {
    if let Some(distro) = wsl_distro {
        return WslPath::from_file_uri(distro, uri).map(|w| w.to_unc_path());
    }
    uri_to_path(uri)
}

/// Converts a `file://` URI into a host path using `root` to detect WSL context.
pub fn uri_to_path_for_root(uri: &str, root: &Path) -> Option<PathBuf> {
    let distro = wsl_distro_for_path(root);
    uri_to_path_for_distro(uri, distro.as_deref())
}

/// Encodes a JSON-RPC payload with LSP `Content-Length` framing.
pub fn frame_message(payload: &Value) -> Vec<u8> {
    let body = payload.to_string();
    format!("Content-Length: {}\r\n\r\n{}", body.len(), body).into_bytes()
}

const MAX_LSP_MESSAGE_BYTES: usize = 32 * 1024 * 1024;
const MAX_LSP_HEADER_LINES: usize = 64;
const MAX_LSP_HEADER_LINE_BYTES: usize = 8 * 1024;

/// Reads one `Content-Length`-framed JSON-RPC message from `reader`.
pub fn read_framed_message(reader: &mut impl BufRead) -> std::io::Result<Option<Value>> {
    let mut content_length: Option<usize> = None;
    let mut header = String::new();
    let mut header_lines = 0usize;
    loop {
        header.clear();
        let n = reader.read_line(&mut header)?;
        if n == 0 {
            return Ok(None);
        }
        if n > MAX_LSP_HEADER_LINE_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "LSP header line too long",
            ));
        }
        let trimmed = header.trim();
        if trimmed.is_empty() {
            break;
        }
        header_lines += 1;
        if header_lines > MAX_LSP_HEADER_LINES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "too many LSP header lines",
            ));
        }
        if let Some((name, val)) = trimmed.split_once(':') {
            if name.trim().eq_ignore_ascii_case("content-length") {
                content_length = val.trim().parse().ok();
            }
        }
    }
    let Some(len) = content_length else {
        return Ok(None);
    };
    if len > MAX_LSP_MESSAGE_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("LSP message too large: {len} bytes"),
        ));
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    let val = serde_json::from_slice(&buf)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    Ok(Some(val))
}

pub struct LspClient {
    child: Option<Child>,
    stdin: Mutex<ChildStdin>,
    next_id: AtomicU64,
    pending: Arc<Mutex<HashMap<u64, mpsc::Sender<Value>>>>,
    diagnostics: Arc<Mutex<HashMap<String, Vec<Diagnostic>>>>,
    diag_dirty: Arc<AtomicBool>,
    doc_versions: Mutex<HashMap<String, i64>>,
    wsl_distro: Option<String>,
}

impl Drop for LspClient {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            // Offload blocking `wait()` so dropping LSP clients never stalls UI.
            let _ = thread::Builder::new()
                .name("fastide-lsp-reaper".to_string())
                .spawn(move || {
                    let _ = child.wait();
                });
        }
    }
}

impl LspClient {
    /// Spawns and initializes an LSP server for `root_dir`.
    pub fn start(program: &str, args: &[&str], root_dir: &Path) -> Result<Self, String> {
        let wsl_root = WslPath::parse(root_dir);
        let mut cmd = if let Some(ref wsl) = wsl_root {
            let mut c = wsl_command(&wsl.distro, Some(&wsl.linux_path), program, args, true);
            c.stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            c
        } else {
            let mut c = Command::new(program);
            c.args(args)
                .current_dir(root_dir)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                c.creation_flags(CREATE_NO_WINDOW);
            }
            c
        };
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn LSP '{program}': {e}"))?;

        let Some(stdin) = child.stdin.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("LSP stdin unavailable".to_string());
        };
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("LSP stdout unavailable".to_string());
        };

        let pending: Arc<Mutex<HashMap<u64, mpsc::Sender<Value>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let diagnostics: Arc<Mutex<HashMap<String, Vec<Diagnostic>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let diag_dirty = Arc::new(AtomicBool::new(false));

        let pending_bg = Arc::clone(&pending);
        let diags_bg = Arc::clone(&diagnostics);
        let dirty_bg = Arc::clone(&diag_dirty);

        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            while let Ok(Some(msg)) = read_framed_message(&mut reader) {
                if let Some(id) = msg.get("id").and_then(Value::as_u64) {
                    if let Ok(mut map) = pending_bg.lock() {
                        if let Some(tx) = map.remove(&id) {
                            let _ = tx.send(msg);
                        }
                    }
                } else if msg.get("method").and_then(Value::as_str)
                    == Some("textDocument/publishDiagnostics")
                {
                    if let Some((uri, items)) = parse_publish_diagnostics(&msg) {
                        if let Ok(mut map) = diags_bg.lock() {
                            if items.is_empty() {
                                map.remove(&uri);
                            } else {
                                map.insert(uri, items);
                            }
                            dirty_bg.store(true, Ordering::Release);
                        }
                    }
                }
            }
        });

        let client = Self {
            child: Some(child),
            stdin: Mutex::new(stdin),
            next_id: AtomicU64::new(1),
            pending,
            diagnostics,
            diag_dirty,
            doc_versions: Mutex::new(HashMap::new()),
            wsl_distro: wsl_root.map(|w| w.distro),
        };

        // Fire-and-forget initialize + initialized handshake (non-blocking for startup budget)
        let root_uri = path_to_uri(root_dir);
        let root_name = root_dir
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("workspace");
        let _ = client.send_raw(&json!({
            "jsonrpc": "2.0",
            "id": client.next_id.fetch_add(1, Ordering::Relaxed),
            "method": "initialize",
            "params": {
                "processId": std::process::id(),
                "rootUri": root_uri,
                "workspaceFolders": [{ "uri": root_uri, "name": root_name }],
                "capabilities": {
                    "textDocument": {
                        "completion": { "completionItem": { "snippetSupport": false } },
                        "hover": { "contentFormat": ["plaintext"] },
                        "publishDiagnostics": {}
                    }
                }
            }
        }));
        let _ = client.notify("initialized", json!({}));

        Ok(client)
    }

    pub fn did_open(&self, path: &Path, lang_id: &str, text: &str) {
        let uri = path_to_uri(path);
        if let Ok(mut versions) = self.doc_versions.lock() {
            versions.insert(uri.clone(), 1);
        }
        let _ = self.notify(
            "textDocument/didOpen",
            json!({
                "textDocument": {
                    "uri": uri,
                    "languageId": lang_id,
                    "version": 1,
                    "text": text,
                }
            }),
        );
    }

    pub fn did_change(&self, path: &Path, text: &str) {
        let uri = path_to_uri(path);
        let version = if let Ok(mut versions) = self.doc_versions.lock() {
            let v = versions.entry(uri.clone()).or_insert(1);
            *v += 1;
            *v
        } else {
            2
        };
        let _ = self.notify(
            "textDocument/didChange",
            json!({
                "textDocument": { "uri": uri, "version": version },
                "contentChanges": [{ "text": text }]
            }),
        );
    }

    pub fn did_save(&self, path: &Path) {
        let uri = path_to_uri(path);
        let _ = self.notify(
            "textDocument/didSave",
            json!({ "textDocument": { "uri": uri } }),
        );
    }

    pub fn did_close(&self, path: &Path) {
        let uri = path_to_uri(path);
        if let Ok(mut versions) = self.doc_versions.lock() {
            versions.remove(&uri);
        }
        if let Ok(mut diags) = self.diagnostics.lock() {
            if diags.remove(&uri).is_some() {
                self.diag_dirty.store(true, Ordering::Release);
            }
        }
        let _ = self.notify(
            "textDocument/didClose",
            json!({ "textDocument": { "uri": uri } }),
        );
    }

    pub fn definition(&self, path: &Path, line: usize, col: usize) -> Option<Location> {
        let resp = self
            .request(
                "textDocument/definition",
                json!({
                    "textDocument": { "uri": path_to_uri(path) },
                    "position": { "line": line, "character": col }
                }),
                std::time::Duration::from_millis(800),
            )
            .ok()?;
        let result = resp.get("result")?;
        let loc = if result.is_array() {
            result.as_array()?.first()?
        } else {
            result
        };
        let uri = loc
            .get("uri")
            .or_else(|| loc.get("targetUri"))
            .and_then(Value::as_str)?;
        let range = loc
            .get("range")
            .or_else(|| loc.get("targetSelectionRange"))?;
        let start = range.get("start")?;
        Some(Location {
            path: self.resolve_uri(uri)?,
            line: start.get("line")?.as_u64()? as usize,
            col: start.get("character")?.as_u64()? as usize,
        })
    }

    pub fn completion(&self, path: &Path, line: usize, col: usize) -> Vec<CompletionItem> {
        let Ok(resp) = self.request(
            "textDocument/completion",
            json!({
                "textDocument": { "uri": path_to_uri(path) },
                "position": { "line": line, "character": col }
            }),
            std::time::Duration::from_millis(800),
        ) else {
            return Vec::new();
        };
        let Some(result) = resp.get("result") else {
            return Vec::new();
        };
        let items = result
            .get("items")
            .and_then(Value::as_array)
            .or_else(|| result.as_array());
        items
            .map(|arr| {
                arr.iter()
                    .take(40)
                    .filter_map(|item| {
                        Some(CompletionItem {
                            label: item.get("label")?.as_str()?.to_string(),
                            detail: item
                                .get("detail")
                                .and_then(Value::as_str)
                                .map(ToString::to_string),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn hover(&self, path: &Path, line: usize, col: usize) -> Option<String> {
        let resp = self
            .request(
                "textDocument/hover",
                json!({
                    "textDocument": { "uri": path_to_uri(path) },
                    "position": { "line": line, "character": col }
                }),
                std::time::Duration::from_millis(800),
            )
            .ok()?;
        let contents = resp.get("result")?.get("contents")?;
        if let Some(s) = contents.as_str() {
            return Some(s.trim().to_string());
        }
        if let Some(v) = contents.get("value").and_then(Value::as_str) {
            return Some(v.trim().to_string());
        }
        if let Some(arr) = contents.as_array() {
            let joined: Vec<&str> = arr
                .iter()
                .filter_map(|item| {
                    item.as_str()
                        .or_else(|| item.get("value").and_then(Value::as_str))
                })
                .collect();
            if !joined.is_empty() {
                return Some(joined.join("\n").trim().to_string());
            }
        }
        None
    }

    pub fn format_document(
        &self,
        path: &Path,
        tab_size: usize,
        insert_spaces: bool,
    ) -> Vec<TextEdit> {
        let Ok(resp) = self.request(
            "textDocument/formatting",
            json!({
                "textDocument": { "uri": path_to_uri(path) },
                "options": { "tabSize": tab_size, "insertSpaces": insert_spaces }
            }),
            std::time::Duration::from_millis(1200),
        ) else {
            return Vec::new();
        };
        resp.get("result")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(parse_text_edit).collect())
            .unwrap_or_default()
    }

    pub fn references(&self, path: &Path, line: usize, col: usize) -> Vec<Location> {
        let Ok(resp) = self.request(
            "textDocument/references",
            json!({
                "textDocument": { "uri": path_to_uri(path) },
                "position": { "line": line, "character": col },
                "context": { "includeDeclaration": true }
            }),
            std::time::Duration::from_millis(1200),
        ) else {
            return Vec::new();
        };
        resp.get("result")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .take(100)
                    .filter_map(|loc| {
                        let uri = loc.get("uri")?.as_str()?;
                        let start = loc.get("range")?.get("start")?;
                        Some(Location {
                            path: self.resolve_uri(uri)?,
                            line: start.get("line")?.as_u64()? as usize,
                            col: start.get("character")?.as_u64()? as usize,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn rename_symbol(
        &self,
        path: &Path,
        line: usize,
        col: usize,
        new_name: &str,
    ) -> Vec<(PathBuf, Vec<TextEdit>)> {
        let Ok(resp) = self.request(
            "textDocument/rename",
            json!({
                "textDocument": { "uri": path_to_uri(path) },
                "position": { "line": line, "character": col },
                "newName": new_name
            }),
            std::time::Duration::from_millis(1200),
        ) else {
            return Vec::new();
        };
        let Some(changes) = resp
            .get("result")
            .and_then(|r| r.get("changes"))
            .and_then(Value::as_object)
        else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (uri, val) in changes {
            let Some(p) = self.resolve_uri(uri) else {
                continue;
            };
            let edits: Vec<TextEdit> = val
                .as_array()
                .map(|arr| arr.iter().filter_map(parse_text_edit).collect())
                .unwrap_or_default();
            if !edits.is_empty() {
                out.push((p, edits));
            }
        }
        out
    }

    /// Returns all currently published diagnostics across all files known to this server.
    pub fn all_diagnostics(&self) -> Vec<(PathBuf, Diagnostic)> {
        let Ok(map) = self.diagnostics.lock() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (uri, list) in map.iter() {
            if let Some(path) = self.resolve_uri(uri) {
                for d in list {
                    out.push((path.clone(), d.clone()));
                }
            }
        }
        out
    }

    fn resolve_uri(&self, uri: &str) -> Option<PathBuf> {
        uri_to_path_for_distro(uri, self.wsl_distro.as_deref())
    }

    pub fn take_diagnostics_dirty(&self) -> bool {
        self.diag_dirty.swap(false, Ordering::AcqRel)
    }

    pub fn diagnostics_for(&self, path: &Path) -> Vec<Diagnostic> {
        let uri = path_to_uri(path);
        self.diagnostics
            .lock()
            .ok()
            .and_then(|m| m.get(&uri).cloned())
            .unwrap_or_default()
    }

    pub fn total_counts(&self) -> (usize, usize) {
        let Ok(map) = self.diagnostics.lock() else {
            return (0, 0);
        };
        let mut errors = 0;
        let mut warnings = 0;
        for diags in map.values() {
            for d in diags {
                match d.severity {
                    DiagnosticSeverity::Error => errors += 1,
                    DiagnosticSeverity::Warning => warnings += 1,
                    _ => {}
                }
            }
        }
        (errors, warnings)
    }

    fn notify(&self, method: &str, params: Value) -> Result<(), String> {
        self.send_raw(&json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params
        }))
    }

    fn request(
        &self,
        method: &str,
        params: Value,
        timeout: std::time::Duration,
    ) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        if let Ok(mut map) = self.pending.lock() {
            map.insert(id, tx);
        }
        if let Err(err) = self.send_raw(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        })) {
            if let Ok(mut map) = self.pending.lock() {
                map.remove(&id);
            }
            return Err(err);
        }
        let res = rx
            .recv_timeout(timeout)
            .map_err(|_| format!("LSP request '{method}' timed out"));
        if res.is_err() {
            if let Ok(mut map) = self.pending.lock() {
                map.remove(&id);
            }
        }
        res
    }

    fn send_raw(&self, payload: &Value) -> Result<(), String> {
        let bytes = frame_message(payload);
        let mut stdin = self
            .stdin
            .lock()
            .map_err(|_| "LSP stdin mutex poisoned".to_string())?;
        stdin
            .write_all(&bytes)
            .and_then(|()| stdin.flush())
            .map_err(|e| format!("LSP write failed: {e}"))
    }
}

pub fn parse_publish_diagnostics(msg: &Value) -> Option<(String, Vec<Diagnostic>)> {
    let params = msg.get("params")?;
    let uri = params.get("uri")?.as_str()?.to_string();
    let arr = params.get("diagnostics")?.as_array()?;
    let diags = arr
        .iter()
        .filter_map(|d| {
            let range = d.get("range")?;
            let start = range.get("start")?;
            let end = range.get("end")?;
            let severity = match d.get("severity").and_then(Value::as_u64) {
                Some(1) => DiagnosticSeverity::Error,
                Some(2) => DiagnosticSeverity::Warning,
                Some(3) => DiagnosticSeverity::Info,
                _ => DiagnosticSeverity::Hint,
            };
            Some(Diagnostic {
                line: start.get("line")?.as_u64()? as usize,
                start_col: start.get("character")?.as_u64()? as usize,
                end_col: end.get("character")?.as_u64()? as usize,
                severity,
                message: d.get("message")?.as_str()?.to_string(),
            })
        })
        .collect();
    Some((uri, diags))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn frames_and_parses_jsonrpc_diagnostics() {
        let payload = json!({
            "jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": {
                "uri": "file:///tmp/demo.rs",
                "diagnostics": [{
                    "range": {
                        "start": { "line": 3, "character": 4 },
                        "end": { "line": 3, "character": 10 }
                    },
                    "severity": 1,
                    "message": "cannot find value `x`"
                }]
            }
        });
        let framed = frame_message(&payload);
        let mut cursor = Cursor::new(framed);
        let decoded = read_framed_message(&mut cursor).unwrap().unwrap();
        let (uri, diags) = parse_publish_diagnostics(&decoded).unwrap();
        assert_eq!(uri, "file:///tmp/demo.rs");
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].line, 3);
        assert_eq!(diags[0].severity, DiagnosticSeverity::Error);
    }

    #[test]
    fn apply_text_edits_replaces_multiple_ranges_in_reverse_order() {
        let src = "fn main() {\n    let foo = 1;\n    println!(\"{foo}\");\n}\n";
        let edits = vec![
            TextEdit {
                start_line: 1,
                start_col: 8,
                end_line: 1,
                end_col: 11,
                new_text: "bar".to_string(),
            },
            TextEdit {
                start_line: 2,
                start_col: 15,
                end_line: 2,
                end_col: 18,
                new_text: "bar".to_string(),
            },
        ];
        let out = apply_text_edits(src, &edits);
        assert!(out.contains("let bar = 1;"));
        assert!(out.contains("\"{bar}\""));
    }

    #[test]
    fn parse_eslint_json_maps_lines_severities_and_rules() {
        let sample = r#"[{
            "filePath": "/tmp/app.ts",
            "messages": [
                {
                    "ruleId": "no-unused-vars",
                    "severity": 2,
                    "message": "'x' is defined but never used.",
                    "line": 4,
                    "column": 7,
                    "endColumn": 8
                },
                {
                    "ruleId": "prefer-const",
                    "severity": 1,
                    "message": "'y' is never reassigned.",
                    "line": 5,
                    "column": 5
                }
            ]
        }]"#;
        let diags = parse_eslint_json(sample);
        assert_eq!(diags.len(), 2);
        assert_eq!(diags[0].line, 3);
        assert_eq!(diags[0].start_col, 6);
        assert_eq!(diags[0].end_col, 7);
        assert_eq!(diags[0].severity, DiagnosticSeverity::Error);
        assert_eq!(
            diags[0].message,
            "[eslint] 'x' is defined but never used. (no-unused-vars)"
        );
        assert_eq!(diags[1].severity, DiagnosticSeverity::Warning);
    }

    #[test]
    fn untrusted_workspace_skips_local_node_modules_bin() {
        let root = std::env::temp_dir().join(format!("fastide-lsp-trust-{}", std::process::id()));
        let bin_dir = root.join("node_modules").join(".bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let fake_ts = bin_dir.join("typescript-language-server");
        std::fs::write(&fake_ts, "").unwrap();

        let untrusted = server_candidates_for_language_trusted("typescript", Some(&root), false);
        assert!(!untrusted
            .iter()
            .any(|(cmd, _)| cmd.contains("node_modules")));

        let trusted = server_candidates_for_language_trusted("typescript", Some(&root), true);
        assert!(trusted.iter().any(|(cmd, _)| cmd.contains("node_modules")));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn path_to_uri_translates_wsl_unc_paths() {
        let p = Path::new(r"\\wsl.localhost\Ubuntu\home\dev\app\src\main.rs");
        assert_eq!(path_to_uri(p), "file:///home/dev/app/src/main.rs");

        let verbatim = Path::new(r"\\?\UNC\wsl.localhost\Debian\srv\api\index.ts");
        assert_eq!(path_to_uri(verbatim), "file:///srv/api/index.ts");
    }

    #[test]
    fn uri_to_path_for_root_maps_wsl_linux_uri_back_to_unc() {
        let root = Path::new(r"\\wsl.localhost\Ubuntu\home\dev\app");
        let resolved = uri_to_path_for_root("file:///home/dev/app/src/main.rs", root).unwrap();
        assert_eq!(
            resolved,
            PathBuf::from(r"\\wsl.localhost\Ubuntu\home\dev\app\src\main.rs")
        );

        let native_root = Path::new("/tmp/project");
        let native_resolved = uri_to_path_for_root("file:///tmp/project/main.rs", native_root);
        assert!(native_resolved.is_some());
    }

    #[test]
    fn local_bin_command_path_uses_linux_path_for_wsl() {
        let wsl_bin = Path::new(r"\\wsl.localhost\Ubuntu\home\dev\app\node_modules\.bin\vtsls");
        assert_eq!(
            local_bin_command_path(wsl_bin),
            "/home/dev/app/node_modules/.bin/vtsls"
        );
        let native_bin = Path::new("/tmp/app/node_modules/.bin/vtsls");
        assert_eq!(
            local_bin_command_path(native_bin),
            "/tmp/app/node_modules/.bin/vtsls"
        );
    }

    #[test]
    fn path_and_uri_roundtrip_special_characters_and_utf8() {
        let p = Path::new("/tmp/my project/c# & 100%/café?.rs");
        let uri = path_to_uri(p);
        assert_eq!(
            uri,
            "file:///tmp/my%20project/c%23%20%26%20100%25/caf%C3%A9%3F.rs"
        );
        assert_eq!(uri_to_path(&uri).as_deref(), Some(p));
        assert_eq!(
            uri_to_path("file://localhost/tmp/my%20project/file.rs").as_deref(),
            Some(Path::new("/tmp/my project/file.rs"))
        );
        assert_eq!(
            windows_path_to_uri(r"\\?\C:\repo\my file.rs"),
            "file:///C:/repo/my%20file.rs"
        );
        assert_eq!(
            windows_path_to_uri(r"\\?\UNC\server\share\a b.rs"),
            "file://server/share/a%20b.rs"
        );
        assert_eq!(
            windows_path_to_uri(r"\\server\share\a b.rs"),
            "file://server/share/a%20b.rs"
        );
    }

    #[test]
    fn read_framed_message_accepts_case_insensitive_header_and_rejects_header_flood() {
        let raw = b"content-length: 13\r\nContent-Type: application/vscode-jsonrpc\r\n\r\n{\"ok\":true  }";
        let mut cursor = std::io::Cursor::new(&raw[..]);
        let msg = read_framed_message(&mut cursor).unwrap().unwrap();
        assert_eq!(msg["ok"], true);

        let mut flood = Vec::new();
        for _ in 0..70 {
            flood.extend_from_slice(b"X-Spam: 1\r\n");
        }
        flood.extend_from_slice(b"\r\n");
        let mut flood_cursor = std::io::Cursor::new(flood);
        assert!(read_framed_message(&mut flood_cursor).is_err());
    }
}
