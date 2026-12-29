//! WSL (Windows Subsystem for Linux) path translation, distro discovery, and
//! command helpers.
//!
//! Files in a WSL workspace are accessed via Windows UNC paths
//! (`\\wsl.localhost\<distro>\...`), while processes (terminal, git, LSP,
//! formatters) are invoked inside the target distro via `wsl.exe -d <distro>`.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Parsed representation of a Windows WSL UNC path.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct WslPath {
    pub distro: String,
    pub linux_path: String,
}

/// Metadata for an installed WSL distribution from `wsl.exe --list --verbose`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WslDistro {
    pub name: String,
    pub state: String,
    pub version: String,
    pub is_default: bool,
}

impl WslPath {
    /// Parse a WSL UNC path in any standard Windows form:
    /// - `\\wsl.localhost\<distro>\...`
    /// - `\\wsl$\<distro>\...`
    /// - `\\?\UNC\wsl.localhost\<distro>\...`
    /// - `\\?\UNC\wsl$\<distro>\...`
    /// - Forward-slash equivalents (`//wsl.localhost/<distro>/...`)
    pub fn parse(path: &Path) -> Option<Self> {
        Self::parse_str(&path.to_string_lossy())
    }

    /// Parse a WSL UNC path string.
    pub fn parse_str(raw: &str) -> Option<Self> {
        let normalized = raw.trim().replace('/', "\\");
        let lower = normalized.to_ascii_lowercase();

        let rest = if lower.starts_with("\\\\?\\unc\\wsl.localhost\\") {
            &normalized["\\\\?\\unc\\wsl.localhost\\".len()..]
        } else if lower.starts_with("\\\\?\\unc\\wsl$\\") {
            &normalized["\\\\?\\unc\\wsl$\\".len()..]
        } else if lower.starts_with("\\\\wsl.localhost\\") {
            &normalized["\\\\wsl.localhost\\".len()..]
        } else if lower.starts_with("\\\\wsl$\\") {
            &normalized["\\\\wsl$\\".len()..]
        } else {
            return None;
        };

        let mut parts = rest.splitn(2, '\\');
        let distro = parts.next()?.trim();
        if distro.is_empty() {
            return None;
        }

        let tail = parts.next().unwrap_or("");
        let linux_path = normalize_linux_subpath(tail);

        Some(Self {
            distro: distro.to_string(),
            linux_path,
        })
    }

    /// Convert back to canonical Windows UNC string `\\wsl.localhost\<distro>\...`.
    pub fn to_unc_string(&self) -> String {
        let linux = normalize_linux_path(&self.linux_path);
        if linux == "/" {
            format!("\\\\wsl.localhost\\{}", self.distro)
        } else {
            let rel = linux.trim_start_matches('/').replace('/', "\\");
            format!("\\\\wsl.localhost\\{}\\{rel}", self.distro)
        }
    }

    /// Convert back to canonical Windows UNC `PathBuf`.
    pub fn to_unc_path(&self) -> PathBuf {
        PathBuf::from(self.to_unc_string())
    }

    /// Convert to a Linux `file://` URI for LSP servers running inside WSL.
    pub fn to_file_uri(&self) -> String {
        let linux = normalize_linux_path(&self.linux_path);
        format!("file://{linux}")
    }

    /// Parse a Linux `file://` URI emitted by an LSP server running inside `distro`.
    pub fn from_file_uri(distro: &str, uri: &str) -> Option<Self> {
        let rest = uri.strip_prefix("file://")?;
        let rest = rest.strip_prefix("localhost").unwrap_or(rest);
        if !rest.starts_with('/') {
            return None;
        }
        let decoded = percent_decode_uri_path(rest);
        Some(Self {
            distro: distro.to_string(),
            linux_path: normalize_linux_path(&decoded),
        })
    }
}

/// Returns `true` if `path` points inside a WSL distro UNC share.
pub fn is_wsl_path(path: &Path) -> bool {
    WslPath::parse(path).is_some()
}

/// Returns the WSL distro name if `path` is a WSL UNC path.
pub fn wsl_distro_for_path(path: &Path) -> Option<String> {
    WslPath::parse(path).map(|p| p.distro)
}

/// If `path` is any WSL UNC variant (including `\\?\UNC\wsl.localhost\...` or
/// `\\wsl$\...`), returns the normalized `\\wsl.localhost\<distro>\...` path;
/// otherwise returns `path.to_path_buf()`.
pub fn normalize_wsl_unc(path: &Path) -> PathBuf {
    match WslPath::parse(path) {
        Some(wsl) => wsl.to_unc_path(),
        None => path.to_path_buf(),
    }
}

/// Convert a Linux path inside `distro` to a `\\wsl.localhost\<distro>\...` `PathBuf`.
pub fn linux_path_to_unc(distro: &str, linux_path: &str) -> PathBuf {
    WslPath {
        distro: distro.to_string(),
        linux_path: normalize_linux_path(linux_path),
    }
    .to_unc_path()
}

/// Build the argument vector for `wsl.exe` to execute `program` with `args`
/// inside `distro`.
///
/// When `login_shell` is `true`, the program is invoked through
/// `sh -lc 'exec "$@"' _ <program> <args...>` so login profiles (`~/.profile`,
/// `~/.cargo/bin`, `nvm`, etc.) populate `PATH` without shell-quoting hazards.
pub fn wsl_exec_args(
    distro: &str,
    linux_cwd: Option<&str>,
    program: &str,
    args: &[&str],
    login_shell: bool,
) -> Vec<String> {
    let mut out = vec!["-d".to_string(), distro.to_string()];
    if let Some(cwd) = linux_cwd.filter(|c| !c.is_empty()) {
        out.push("--cd".to_string());
        out.push(normalize_linux_path(cwd));
    }
    out.push("--".to_string());
    if login_shell {
        out.push("sh".to_string());
        out.push("-lc".to_string());
        out.push("exec \"$@\"".to_string());
        out.push("_".to_string());
    }
    out.push(program.to_string());
    out.extend(args.iter().map(|a| (*a).to_string()));
    out
}

/// Build the argument vector for `wsl.exe` to start an interactive shell inside
/// `distro` at `linux_cwd`.
pub fn wsl_shell_args(distro: &str, linux_cwd: Option<&str>) -> Vec<String> {
    let mut out = vec!["-d".to_string(), distro.to_string()];
    if let Some(cwd) = linux_cwd.filter(|c| !c.is_empty()) {
        out.push("--cd".to_string());
        out.push(normalize_linux_path(cwd));
    }
    out
}

/// Create a `std::process::Command` targeting `wsl.exe` with `CREATE_NO_WINDOW`
/// set on Windows so GUI sessions never flash a console window.
pub fn wsl_command(
    distro: &str,
    linux_cwd: Option<&str>,
    program: &str,
    args: &[&str],
    login_shell: bool,
) -> Command {
    let mut cmd = Command::new("wsl.exe");
    cmd.args(wsl_exec_args(distro, linux_cwd, program, args, login_shell));
    configure_no_window(&mut cmd);
    cmd
}

/// Decode raw stdout bytes from `wsl.exe`, which emits UTF-16LE on Windows
/// (sometimes with BOM, sometimes without) and UTF-8 in newer configurations.
pub fn decode_wsl_output(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }

    let has_utf16le_bom = bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE;
    let looks_utf16le = has_utf16le_bom
        || (bytes.len() >= 2
            && bytes.len().is_multiple_of(2)
            && bytes.iter().skip(1).step_by(2).any(|&b| b == 0));

    let text = if looks_utf16le {
        let start = if has_utf16le_bom { 2 } else { 0 };
        let units: Vec<u16> = bytes[start..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    };

    text.trim_start_matches('\u{feff}').replace('\0', "")
}

/// Parse the output of `wsl.exe --list --verbose`.
pub fn parse_wsl_list_verbose(output: &str) -> Vec<WslDistro> {
    let mut distros = Vec::new();
    for raw_line in output.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (is_default, rest) = if let Some(after_star) = trimmed.strip_prefix('*') {
            (true, after_star.trim())
        } else {
            (false, trimmed)
        };

        let tokens: Vec<&str> = rest.split_whitespace().collect();
        if tokens.len() < 3 {
            continue;
        }

        // The last column is the numeric WSL version (1 or 2). Using this skips
        // the header row regardless of Windows display language.
        let version = tokens[tokens.len() - 1];
        if !version.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }

        let state = tokens[tokens.len() - 2];
        let name = tokens[..tokens.len() - 2].join(" ");
        if name.is_empty() {
            continue;
        }

        distros.push(WslDistro {
            name,
            state: state.to_string(),
            version: version.to_string(),
            is_default,
        });
    }
    distros
}

/// Query installed WSL distributions using `wsl.exe --list --verbose`.
///
/// Must be called off the UI thread on Windows.
pub fn list_wsl_distros() -> Result<Vec<WslDistro>, String> {
    #[cfg(not(windows))]
    {
        Err("WSL connection is only available when running fastIde on Windows.".to_string())
    }

    #[cfg(windows)]
    {
        let mut cmd = Command::new("wsl.exe");
        cmd.args(["--list", "--verbose"]);
        configure_no_window(&mut cmd);
        let output = cmd
            .output()
            .map_err(|e| format!("Failed to run wsl.exe: {e}"))?;
        let stdout = decode_wsl_output(&output.stdout);
        let stderr = decode_wsl_output(&output.stderr);
        if !output.status.success() {
            let detail = if !stderr.trim().is_empty() {
                stderr.trim().to_string()
            } else if !stdout.trim().is_empty() {
                stdout.trim().to_string()
            } else {
                format!("wsl.exe exited with {}", output.status)
            };
            return Err(detail);
        }
        Ok(parse_wsl_list_verbose(&stdout))
    }
}

/// Resolve the default `$HOME` directory of a WSL distro as a Windows UNC path.
/// Falls back to `\\wsl.localhost\<distro>` if resolution fails.
pub fn wsl_distro_home(distro: &str) -> PathBuf {
    #[cfg(not(windows))]
    {
        linux_path_to_unc(distro, "/")
    }

    #[cfg(windows)]
    {
        let mut cmd = wsl_command(
            distro,
            None,
            "sh",
            &["-lc", "printf %s \"$HOME\""],
            false,
        );
        if let Ok(output) = cmd.output() {
            if output.status.success() {
                let home = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if home.starts_with('/') {
                    return linux_path_to_unc(distro, &home);
                }
            }
        }
        linux_path_to_unc(distro, "/")
    }
}

fn normalize_linux_subpath(tail: &str) -> String {
    let mut segments = Vec::new();
    for seg in tail.split(['\\', '/']) {
        if !seg.is_empty() {
            segments.push(seg);
        }
    }
    if segments.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", segments.join("/"))
    }
}

fn normalize_linux_path(path: &str) -> String {
    normalize_linux_subpath(path)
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

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn configure_no_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_wsl_unc_variants() {
        let cases = [
            (r"\\wsl.localhost\Ubuntu\home\dev\app", "Ubuntu", "/home/dev/app"),
            (r"\\wsl$\Ubuntu-22.04\home\dev\app\", "Ubuntu-22.04", "/home/dev/app"),
            (
                r"\\?\UNC\wsl.localhost\Debian\srv\www\index.html",
                "Debian",
                "/srv/www/index.html",
            ),
            (r"\\?\UNC\wsl$\Arch\etc\hosts", "Arch", "/etc/hosts"),
            (r"\\WSL.LOCALHOST\Ubuntu", "Ubuntu", "/"),
            (r"\\wsl.localhost\Ubuntu\", "Ubuntu", "/"),
            ("//wsl.localhost/Ubuntu/home/dev", "Ubuntu", "/home/dev"),
        ];

        for (raw, expected_distro, expected_linux) in cases {
            let parsed = WslPath::parse_str(raw).unwrap_or_else(|| panic!("failed to parse {raw}"));
            assert_eq!(parsed.distro, expected_distro, "input={raw}");
            assert_eq!(parsed.linux_path, expected_linux, "input={raw}");
        }
    }

    #[test]
    fn rejects_non_wsl_paths() {
        for raw in [
            r"C:\Users\dev\project",
            r"\\?\C:\Users\dev",
            r"\\server\share\file.txt",
            r"\\wsl.localhost\",
            "/home/dev/project",
            "",
        ] {
            assert!(
                WslPath::parse_str(raw).is_none(),
                "expected None for {raw}"
            );
        }
    }

    #[test]
    fn round_trips_unc_and_file_uri() {
        let wsl = WslPath::parse_str(r"\\?\UNC\wsl$\Ubuntu\home\dev\my project\main.rs").unwrap();
        assert_eq!(
            wsl.to_unc_string(),
            r"\\wsl.localhost\Ubuntu\home\dev\my project\main.rs"
        );
        assert_eq!(wsl.to_file_uri(), "file:///home/dev/my project/main.rs");

        let from_uri =
            WslPath::from_file_uri("Ubuntu", "file:///home/dev/my%20project/main.rs").unwrap();
        assert_eq!(from_uri, wsl);

        let root = WslPath {
            distro: "Ubuntu".into(),
            linux_path: "/".into(),
        };
        assert_eq!(root.to_unc_string(), r"\\wsl.localhost\Ubuntu");
        assert_eq!(root.to_file_uri(), "file:///");
    }

    #[test]
    fn decodes_utf16le_and_parses_wsl_list_verbose() {
        let sample = "  NAME                   STATE           VERSION\r\n* Ubuntu-22.04           Running         2\r\n  Arch Linux             Stopped         2\r\n  docker-desktop         Running         2\r\n";
        let mut utf16_bytes = vec![0xFFu8, 0xFEu8];
        for unit in sample.encode_utf16() {
            utf16_bytes.extend_from_slice(&unit.to_le_bytes());
        }

        let decoded = decode_wsl_output(&utf16_bytes);
        let distros = parse_wsl_list_verbose(&decoded);
        assert_eq!(
            distros,
            vec![
                WslDistro {
                    name: "Ubuntu-22.04".into(),
                    state: "Running".into(),
                    version: "2".into(),
                    is_default: true,
                },
                WslDistro {
                    name: "Arch Linux".into(),
                    state: "Stopped".into(),
                    version: "2".into(),
                    is_default: false,
                },
                WslDistro {
                    name: "docker-desktop".into(),
                    state: "Running".into(),
                    version: "2".into(),
                    is_default: false,
                },
            ]
        );
    }

    #[test]
    fn decodes_utf16le_without_bom_and_plain_utf8() {
        let sample = "* Ubuntu Running 2\n";
        let mut no_bom = Vec::new();
        for unit in sample.encode_utf16() {
            no_bom.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(parse_wsl_list_verbose(&decode_wsl_output(&no_bom)).len(), 1);
        assert_eq!(
            parse_wsl_list_verbose(&decode_wsl_output(sample.as_bytes())).len(),
            1
        );
    }

    #[test]
    fn builds_wsl_exec_and_shell_args() {
        let direct = wsl_exec_args(
            "Ubuntu",
            Some("/home/dev/repo"),
            "git",
            &["status", "--porcelain"],
            false,
        );
        assert_eq!(
            direct,
            vec![
                "-d",
                "Ubuntu",
                "--cd",
                "/home/dev/repo",
                "--",
                "git",
                "status",
                "--porcelain"
            ]
        );

        let login = wsl_exec_args(
            "Ubuntu",
            Some("/home/dev/repo"),
            "rust-analyzer",
            &[],
            true,
        );
        assert_eq!(
            login,
            vec![
                "-d",
                "Ubuntu",
                "--cd",
                "/home/dev/repo",
                "--",
                "sh",
                "-lc",
                "exec \"$@\"",
                "_",
                "rust-analyzer"
            ]
        );

        let shell = wsl_shell_args("Ubuntu", Some("/home/dev"));
        assert_eq!(shell, vec!["-d", "Ubuntu", "--cd", "/home/dev"]);
    }
}
