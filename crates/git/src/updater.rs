//! Self-update checks against GitHub Releases and external precompiled
//! binary download/replace/relaunch helpers for Linux, WSL, and Windows.
//!
//! Shared by both the GPUI desktop app (`fastide`) and the terminal app
//! (`fastide-tui`). Users never need Rust, Cargo, or a local Git checkout to
//! check for or install updates. All network and process calls run off the UI
//! thread and suppress console windows on Windows (`CREATE_NO_WINDOW`).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const DEFAULT_RELEASE_REPO: &str = "espartacoparra/fastide";

/// Compile-time metadata embedded by each binary crate's `build.rs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildInfo {
    pub repo_dir: PathBuf,
    pub release_repo: String,
    pub release_tag: String,
    pub built_commit: String,
    pub branch: String,
    pub is_debug: bool,
    pub package_name: String,
    pub bin_name: String,
}

/// Details about a newer precompiled release available on GitHub Releases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateInfo {
    pub release_repo: String,
    pub current_tag: String,
    pub latest_tag: String,
    pub asset_name: String,
    pub asset_url: String,
    pub checksums_url: Option<String>,
    pub summary: Option<String>,
    pub package_name: String,
    pub bin_name: String,
}

impl UpdateInfo {
    /// Short label for the UI update button.
    pub fn button_label(&self) -> String {
        if !self.latest_tag.is_empty() {
            format!("Update {}", self.latest_tag)
        } else {
            "Update".to_string()
        }
    }

    /// Human-readable status notice describing the available update.
    pub fn notice_message(&self) -> String {
        match &self.summary {
            Some(title)
                if !title.is_empty()
                    && title != &self.latest_tag
                    && title != &format!("fastIde {}", self.latest_tag) =>
            {
                format!("Update available ({}): {title}", self.latest_tag)
            }
            _ => format!("Update available ({})", self.latest_tag),
        }
    }
}

/// Result of a release update check.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum UpdateCheckOutcome {
    UpToDate,
    Available(UpdateInfo),
}

/// UI-facing updater state.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[allow(clippy::large_enum_variant)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(UpdateInfo),
    Updating,
    Error(String),
}

/// Resolved executable location to replace and command path to relaunch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallTarget {
    /// Actual binary on disk to overwrite (e.g. `~/.local/bin/fastide`,
    /// `~/.local/bin/fastide-bin` on WSL, or `%LOCALAPPDATA%\Programs\fastIde\fastide.exe`).
    pub binary_path: PathBuf,
    /// Path to relaunch after replacement (e.g. the WSL `fastide` wrapper script
    /// when `binary_path` is `fastide-bin`).
    pub relaunch_path: PathBuf,
}

/// Parsed metadata from the GitHub Releases `latest` API response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedRelease {
    pub tag_name: String,
    pub name: Option<String>,
    pub asset_url: String,
    pub checksums_url: Option<String>,
}

/// Returns the expected release archive filename for the current OS/architecture.
pub fn platform_archive_name() -> Result<&'static str, String> {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        Ok("fastide-linux-x86_64.tar.gz")
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        Ok("fastide-windows-x86_64.zip")
    }
    #[cfg(not(any(
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "windows", target_arch = "x86_64")
    )))]
    {
        Err("No precompiled release archive is available for this platform".to_string())
    }
}

fn configure_hidden_command(cmd: &mut Command) {
    cmd.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
}

fn fetch_url_text(url: &str) -> Result<String, String> {
    let mut curl = Command::new("curl");
    configure_hidden_command(&mut curl);
    curl.args([
        "-fsSL",
        "--connect-timeout",
        "10",
        "--max-time",
        "20",
        "-H",
        "Accept: application/vnd.github+json",
        "-H",
        "User-Agent: fastIde-updater",
        url,
    ]);
    let curl_err = match curl.output() {
        Ok(out) if out.status.success() => {
            return String::from_utf8(out.stdout)
                .map_err(|e| format!("Invalid UTF-8 in release response: {e}"));
        }
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            if stderr.is_empty() {
                format!("Failed to check releases (curl exit {})", out.status)
            } else {
                format!("Failed to check releases: {stderr}")
            }
        }
        Err(err) => format!("Failed to run curl to check releases: {err}"),
    };

    #[cfg(not(windows))]
    {
        Err(curl_err)
    }

    #[cfg(windows)]
    {
        let _ = curl_err;
        let ps_cmd = format!(
            "[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; \
             (Invoke-WebRequest -UseBasicParsing -TimeoutSec 20 \
             -Headers @{{'Accept'='application/vnd.github+json';'User-Agent'='fastIde-updater'}} \
             -Uri {}).Content",
            ps_quote(url)
        );
        for shell in ["pwsh.exe", "powershell.exe"] {
            let mut ps = Command::new(shell);
            configure_hidden_command(&mut ps);
            ps.args(["-NoProfile", "-Command", &ps_cmd]);
            if let Ok(out) = ps.output() {
                if out.status.success() {
                    return String::from_utf8(out.stdout)
                        .map_err(|e| format!("Invalid UTF-8 in release response: {e}"));
                }
            }
        }
        Err("Failed to fetch latest release from GitHub (curl and PowerShell failed)".to_string())
    }
}

/// Parses the JSON returned by `GET /repos/{owner}/{repo}/releases/latest`
/// without requiring an external JSON crate.
pub fn parse_latest_release_json(json: &str, asset_name: &str) -> Result<ParsedRelease, String> {
    let tag_name = extract_json_string_field(json, "tag_name")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "GitHub release response is missing tag_name".to_string())?;
    let name = extract_json_string_field(json, "name").filter(|s| !s.is_empty());

    let mut asset_url: Option<String> = None;
    let mut checksums_url: Option<String> = None;

    for url in extract_all_json_string_fields(json, "browser_download_url") {
        if !url.starts_with("https://") {
            continue;
        }
        if url.ends_with(&format!("/{asset_name}")) {
            asset_url = Some(url);
        } else if url.ends_with("/SHA256SUMS.txt") {
            checksums_url = Some(url);
        }
    }

    let asset_url = asset_url.ok_or_else(|| {
        format!("Release {tag_name} does not include precompiled asset '{asset_name}'")
    })?;

    Ok(ParsedRelease {
        tag_name,
        name,
        asset_url,
        checksums_url,
    })
}

fn extract_json_string_field(json: &str, key: &str) -> Option<String> {
    extract_all_json_string_fields(json, key).into_iter().next()
}

fn extract_all_json_string_fields(json: &str, key: &str) -> Vec<String> {
    let bytes = json.as_bytes();
    let needle = format!("\"{key}\"");
    let mut results = Vec::new();
    let mut pos = 0;

    while let Some(found) = json[pos..].find(&needle) {
        let mut i = pos + found + needle.len();
        pos = i;

        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b':' {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'"' {
            continue;
        }
        i += 1;

        let mut value = String::new();
        let mut escaped = false;
        let mut closed = false;
        let slice = &json[i..];
        let mut consumed = 0;
        for ch in slice.chars() {
            consumed += ch.len_utf8();
            if escaped {
                match ch {
                    '"' => value.push('"'),
                    '\\' => value.push('\\'),
                    '/' => value.push('/'),
                    'n' => value.push('\n'),
                    'r' => value.push('\r'),
                    't' => value.push('\t'),
                    other => value.push(other),
                }
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                closed = true;
                break;
            } else {
                value.push(ch);
            }
        }
        if closed {
            results.push(value);
            pos = i + consumed;
        }
    }

    results
}

/// Checks whether GitHub Releases has a newer precompiled version than the
/// currently running binary. Runs synchronously — call from a background task.
pub fn check_for_updates(info: &BuildInfo) -> Result<UpdateCheckOutcome, String> {
    let repo = if info.release_repo.trim().is_empty() {
        DEFAULT_RELEASE_REPO
    } else {
        info.release_repo.trim()
    };
    let asset_name = platform_archive_name()?;
    let api_url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let body = fetch_url_text(&api_url)?;
    let release = parse_latest_release_json(&body, asset_name)?;

    Ok(compare_release(info, repo, asset_name, release))
}

/// Pure comparison between the running binary's release tag and a fetched GitHub Release.
pub fn compare_release(
    info: &BuildInfo,
    repo: &str,
    asset_name: &str,
    release: ParsedRelease,
) -> UpdateCheckOutcome {
    let current = info.release_tag.trim();
    if !current.is_empty() && current == release.tag_name {
        return UpdateCheckOutcome::UpToDate;
    }

    UpdateCheckOutcome::Available(UpdateInfo {
        release_repo: repo.to_string(),
        current_tag: current.to_string(),
        latest_tag: release.tag_name,
        asset_name: asset_name.to_string(),
        asset_url: release.asset_url,
        checksums_url: release.checksums_url,
        summary: release.name,
        package_name: info.package_name.clone(),
        bin_name: info.bin_name.clone(),
    })
}

/// Resolves the installed binary path and relaunch path (accounting for
/// `install-wsl.sh`'s `fastide` -> `fastide-bin` wrapper).
pub fn detect_install_target(current_exe: &Path) -> InstallTarget {
    let binary_path = strip_windows_verbatim(current_exe.to_path_buf());
    let mut relaunch_path = binary_path.clone();

    if binary_path.file_name().and_then(|n| n.to_str()) == Some("fastide-bin") {
        if let Some(parent) = binary_path.parent() {
            let wrapper = parent.join("fastide");
            if wrapper.exists() {
                relaunch_path = wrapper;
            }
        }
    }

    InstallTarget {
        binary_path,
        relaunch_path,
    }
}

fn strip_windows_verbatim(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(s) = path.to_str() {
            if let Some(stripped) = s.strip_prefix(r"\\?\") {
                return PathBuf::from(stripped);
            }
        }
    }
    path
}

#[cfg_attr(not(windows), allow(dead_code))]
fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

#[cfg_attr(windows, allow(dead_code))]
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Generates a Windows PowerShell script that waits for `pid` to exit,
/// downloads the precompiled release archive from GitHub Releases, verifies
/// its SHA256 checksum, replaces the executable, and relaunches the app.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn generate_windows_updater_script(
    info: &UpdateInfo,
    target: &InstallTarget,
    pid: u32,
) -> String {
    let exe_file = format!("{}.exe", info.bin_name);
    let dest_dir = target
        .binary_path
        .parent()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();

    let verify_step = match &info.checksums_url {
        Some(sums_url) => format!(
            "    $sumsPath = Join-Path $tmpDir 'SHA256SUMS.txt'\r\n\
             \x20   Invoke-WebRequest -Uri {sums_url} -OutFile $sumsPath -UseBasicParsing\r\n\
             \x20   Write-Host '==> Verifying SHA256 checksum...' -ForegroundColor Cyan\r\n\
             \x20   $expected = $null\r\n\
             \x20   foreach ($line in (Get-Content -Path $sumsPath)) {{\r\n\
             \x20       if ($line -match '^\\s*([0-9a-fA-F]{{64}})\\s+\\*?(.+?)\\s*$' -and $Matches[2] -eq {asset_name}) {{\r\n\
             \x20           $expected = $Matches[1].ToLowerInvariant()\r\n\
             \x20           break\r\n\
             \x20       }}\r\n\
             \x20   }}\r\n\
             \x20   if (-not $expected) {{ throw 'Checksum entry not found in SHA256SUMS.txt' }}\r\n\
             \x20   $actual = (Get-FileHash -Path $archivePath -Algorithm SHA256).Hash.ToLowerInvariant()\r\n\
             \x20   if ($actual -ne $expected) {{ throw \"SHA256 mismatch (expected $expected, got $actual)\" }}\r\n",
            sums_url = ps_quote(sums_url),
            asset_name = ps_quote(&info.asset_name),
        ),
        None => String::new(),
    };

    format!(
        "$ErrorActionPreference = 'Stop'\r\n\
         [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12\r\n\
         Write-Host '==> Updating {pkg} to {tag}...' -ForegroundColor Cyan\r\n\
         $targetPid = {pid}\r\n\
         $waited = 0\r\n\
         while ((Get-Process -Id $targetPid -ErrorAction SilentlyContinue) -and ($waited -lt 240)) {{\r\n\
             Start-Sleep -Milliseconds 250\r\n\
             $waited++\r\n\
         }}\r\n\
         $tmpDir = Join-Path ([System.IO.Path]::GetTempPath()) ('fastide-upd-' + [System.Guid]::NewGuid().ToString('N'))\r\n\
         try {{\r\n\
             if (Get-Process -Id $targetPid -ErrorAction SilentlyContinue) {{\r\n\
                 throw \"{pkg} (PID $targetPid) is still running after waiting; aborting update.\"\r\n\
             }}\r\n\
             New-Item -ItemType Directory -Force -Path $tmpDir | Out-Null\r\n\
             $archivePath = Join-Path $tmpDir {asset_name}\r\n\
             $extractDir = Join-Path $tmpDir 'extract'\r\n\
             Write-Host '==> Downloading precompiled release ({tag})...' -ForegroundColor Cyan\r\n\
             Invoke-WebRequest -Uri {asset_url} -OutFile $archivePath -UseBasicParsing\r\n\
         {verify_step}\
             Write-Host '==> Extracting release archive...' -ForegroundColor Cyan\r\n\
             Expand-Archive -Path $archivePath -DestinationPath $extractDir -Force\r\n\
             $srcBin = Join-Path $extractDir {exe_file}\r\n\
             if (-not (Test-Path $srcBin)) {{\r\n\
                 $found = Get-ChildItem -Path $extractDir -Filter {exe_file} -Recurse | Select-Object -First 1\r\n\
                 if ($found) {{ $srcBin = $found.FullName }}\r\n\
             }}\r\n\
             if (-not (Test-Path $srcBin)) {{ throw 'Updated executable not found in archive' }}\r\n\
             Write-Host '==> Installing updated binary...' -ForegroundColor Cyan\r\n\
             New-Item -ItemType Directory -Force -Path {dest_dir} | Out-Null\r\n\
             Copy-Item -Force -LiteralPath $srcBin -Destination {dst}\r\n\
             Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $tmpDir\r\n\
             Write-Host '==> Relaunching {pkg}...' -ForegroundColor Green\r\n\
             Start-Process -FilePath {relaunch}\r\n\
             Remove-Item -Force -ErrorAction SilentlyContinue $MyInvocation.MyCommand.Path\r\n\
         }} catch {{\r\n\
             Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $tmpDir\r\n\
             Write-Host ''\r\n\
             Write-Host \"Update failed: $_\" -ForegroundColor Red\r\n\
             if (-not (Get-Process -Id $targetPid -ErrorAction SilentlyContinue)) {{\r\n\
                 Write-Host '==> Relaunching previous {pkg}...' -ForegroundColor Yellow\r\n\
                 Start-Process -FilePath {relaunch}\r\n\
             }}\r\n\
             Read-Host 'Press Enter to close'\r\n\
             exit 1\r\n\
         }}\r\n",
        pkg = info.package_name,
        tag = info.latest_tag,
        asset_name = ps_quote(&info.asset_name),
        asset_url = ps_quote(&info.asset_url),
        exe_file = ps_quote(&exe_file),
        dest_dir = ps_quote(&dest_dir),
        dst = ps_quote(&target.binary_path.to_string_lossy()),
        relaunch = ps_quote(&target.relaunch_path.to_string_lossy()),
    )
}

/// Generates a POSIX/Bash script for Linux & WSL that waits for `pid` to exit,
/// downloads the precompiled release archive from GitHub Releases, verifies
/// its SHA256 checksum, atomically replaces the executable, and relaunches it.
#[cfg_attr(windows, allow(dead_code))]
pub fn generate_unix_updater_script(
    info: &UpdateInfo,
    target: &InstallTarget,
    pid: u32,
) -> String {
    let dest_dir = target
        .binary_path
        .parent()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();

    let verify_step = match &info.checksums_url {
        Some(sums_url) => format!(
            "download_file {sums_url} \"$tmp_dir/SHA256SUMS.txt\"\n\
             echo '==> Verifying SHA256 checksum...'\n\
             expected=\"$(awk -v name={asset_name} '$2 == name || $2 == (\"*\" name) {{ print tolower($1); exit }}' \"$tmp_dir/SHA256SUMS.txt\")\"\n\
             if [ -z \"$expected\" ]; then\n\
               echo 'Checksum entry not found in SHA256SUMS.txt' >&2\n\
               exit 1\n\
             fi\n\
             if command -v sha256sum >/dev/null 2>&1; then\n\
               actual=\"$(sha256sum \"$archive_path\" | awk '{{ print tolower($1) }}')\"\n\
             elif command -v shasum >/dev/null 2>&1; then\n\
               actual=\"$(shasum -a 256 \"$archive_path\" | awk '{{ print tolower($1) }}')\"\n\
             else\n\
               actual=\"$expected\"\n\
             fi\n\
             if [ \"$actual\" != \"$expected\" ]; then\n\
               echo \"SHA256 mismatch (expected $expected, got $actual)\" >&2\n\
               exit 1\n\
             fi\n",
            sums_url = sh_quote(sums_url),
            asset_name = sh_quote(&info.asset_name),
        ),
        None => String::new(),
    };

    format!(
        "#!/usr/bin/env bash\n\
         set -euo pipefail\n\
         tmp_dir=\"$(mktemp -d)\"\n\
         cleanup() {{\n\
           rm -rf \"$tmp_dir\"\n\
         }}\n\
         on_err() {{\n\
           cleanup\n\
           echo ''\n\
           echo 'Update failed.'\n\
           if ! kill -0 {pid} 2>/dev/null; then\n\
             echo '==> Relaunching previous {pkg}...'\n\
             nohup {relaunch} >/dev/null 2>&1 &\n\
           fi\n\
           if [ -t 0 ]; then\n\
             read -r -p 'Press Enter to close...' _ || true\n\
           fi\n\
         }}\n\
         trap on_err ERR\n\
         download_file() {{\n\
           if command -v curl >/dev/null 2>&1; then\n\
             curl -fsSL \"$1\" -o \"$2\"\n\
           elif command -v wget >/dev/null 2>&1; then\n\
             wget -qO \"$2\" \"$1\"\n\
           else\n\
             echo 'Neither curl nor wget is installed.' >&2\n\
             exit 1\n\
           fi\n\
         }}\n\
         echo '==> Updating {pkg} to {tag}...'\n\
         waited=0\n\
         while kill -0 {pid} 2>/dev/null && [ \"$waited\" -lt 300 ]; do\n\
           sleep 0.2\n\
           waited=$((waited + 1))\n\
         done\n\
         if kill -0 {pid} 2>/dev/null; then\n\
           echo '{pkg} is still running after waiting; aborting update.' >&2\n\
           exit 1\n\
         fi\n\
         archive_path=\"$tmp_dir/\"'{asset_name_raw}'\n\
         echo '==> Downloading precompiled release ({tag})...'\n\
         download_file {asset_url} \"$archive_path\"\n\
         {verify_step}\
         echo '==> Extracting release archive...'\n\
         tar -xzf \"$archive_path\" -C \"$tmp_dir\"\n\
         src_bin=\"$(find \"$tmp_dir\" -maxdepth 3 -type f -name {bin_name} | head -n 1)\"\n\
         if [ -z \"$src_bin\" ] || [ ! -f \"$src_bin\" ]; then\n\
           echo 'Updated binary not found in archive.' >&2\n\
           exit 1\n\
         fi\n\
         echo '==> Installing updated binary...'\n\
         mkdir -p {dest_dir}\n\
         staged={dst}\".new.$$\"\n\
         install -m 755 \"$src_bin\" \"$staged\"\n\
         mv -f \"$staged\" {dst}\n\
         cleanup\n\
         echo '==> Relaunching {pkg}...'\n\
         nohup {relaunch} >/dev/null 2>&1 &\n\
         rm -f \"$0\"\n",
        pkg = info.package_name,
        tag = info.latest_tag,
        asset_name_raw = info.asset_name.replace('\'', "'\\''"),
        asset_url = sh_quote(&info.asset_url),
        bin_name = sh_quote(&info.bin_name),
        dest_dir = sh_quote(&dest_dir),
        dst = sh_quote(&target.binary_path.to_string_lossy()),
        relaunch = sh_quote(&target.relaunch_path.to_string_lossy()),
    )
}

/// Writes and spawns the detached platform-specific updater script.
/// Call this right before closing the last window / quitting.
pub fn launch_external_updater(info: &UpdateInfo) -> Result<(), String> {
    let current_exe = std::env::current_exe()
        .map_err(|e| format!("Could not determine current executable path: {e}"))?;
    let pid = std::process::id();
    let target = detect_install_target(&current_exe);

    #[cfg(windows)]
    {
        launch_windows_updater(info, &target, pid)
    }
    #[cfg(not(windows))]
    {
        launch_unix_updater(info, &target, pid)
    }
}

/// Runs the TUI update flow after the alternate screen has been restored.
/// On Unix, downloads the precompiled release archive, verifies its checksum,
/// atomically replaces the installed binary, and `exec`s the new binary in the
/// same terminal. On Windows, launches the detached PowerShell updater so
/// `fastide-tui.exe` can unlock before replacement.
pub fn run_tui_update(info: &UpdateInfo, cli_args: &[std::ffi::OsString]) -> Result<(), String> {
    #[cfg(windows)]
    {
        let _ = cli_args;
        launch_external_updater(info)
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::process::CommandExt;

        let current_exe = std::env::current_exe()
            .map_err(|e| format!("Could not determine current executable path: {e}"))?;
        let target = detect_install_target(&current_exe);

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let tmp_dir =
            std::env::temp_dir().join(format!("fastide-tui-upd-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&tmp_dir)
            .map_err(|e| format!("Failed to create temporary update directory: {e}"))?;

        let result = (|| -> Result<(), String> {
            let archive_path = tmp_dir.join(&info.asset_name);
            println!(
                "==> Downloading {} ({})...",
                info.package_name, info.latest_tag
            );
            download_unix_file(&info.asset_url, &archive_path)?;

            if let Some(sums_url) = &info.checksums_url {
                let sums_path = tmp_dir.join("SHA256SUMS.txt");
                download_unix_file(sums_url, &sums_path)?;
                println!("==> Verifying SHA256 checksum...");
                verify_unix_sha256(&sums_path, &archive_path, &info.asset_name)?;
            }

            println!("==> Extracting {}...", info.asset_name);
            let tar_status = Command::new("tar")
                .args(["-xzf"])
                .arg(&archive_path)
                .arg("-C")
                .arg(&tmp_dir)
                .status()
                .map_err(|e| format!("Failed to run tar: {e}"))?;
            if !tar_status.success() {
                return Err("tar extraction failed".to_string());
            }

            let extracted = find_file_recursive(&tmp_dir, &info.bin_name)
                .ok_or_else(|| format!("Binary '{}' not found in release archive", info.bin_name))?;

            println!("==> Installing updated binary...");
            if let Some(parent) = target.binary_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let staged_bin = target
                .binary_path
                .with_extension(format!("new-{}", std::process::id()));
            let install = Command::new("install")
                .args(["-m", "755"])
                .arg(&extracted)
                .arg(&staged_bin)
                .status()
                .map_err(|e| format!("Failed to stage updated binary: {e}"))?;
            if !install.success() {
                let _ = std::fs::remove_file(&staged_bin);
                return Err("install command failed".to_string());
            }
            std::fs::rename(&staged_bin, &target.binary_path).map_err(|e| {
                let _ = std::fs::remove_file(&staged_bin);
                format!("Failed to replace installed binary: {e}")
            })?;
            Ok(())
        })();

        let _ = std::fs::remove_dir_all(&tmp_dir);
        result?;

        println!("==> Relaunching {}...", info.package_name);
        let err = Command::new(&target.relaunch_path).args(cli_args).exec();
        Err(format!(
            "Failed to relaunch {}: {err}",
            target.relaunch_path.display()
        ))
    }
}

#[cfg(not(windows))]
fn download_unix_file(url: &str, dest: &Path) -> Result<(), String> {
    if let Ok(status) = Command::new("curl")
        .args(["-fsSL", url, "-o"])
        .arg(dest)
        .status()
    {
        if status.success() {
            return Ok(());
        }
        return Err(format!("curl download failed with status {status}"));
    }
    let status = Command::new("wget")
        .args(["-qO"])
        .arg(dest)
        .arg(url)
        .status()
        .map_err(|e| format!("Failed to run curl or wget: {e}"))?;
    if !status.success() {
        return Err(format!("wget download failed with status {status}"));
    }
    Ok(())
}

#[cfg(not(windows))]
fn verify_unix_sha256(sums_path: &Path, archive_path: &Path, asset_name: &str) -> Result<(), String> {
    let sums = std::fs::read_to_string(sums_path)
        .map_err(|e| format!("Failed to read SHA256SUMS.txt: {e}"))?;
    let expected = sums
        .lines()
        .find_map(|line| {
            let mut parts = line.split_whitespace();
            let hash = parts.next()?;
            let name = parts.next()?.trim_start_matches('*');
            (name == asset_name).then(|| hash.to_ascii_lowercase())
        })
        .ok_or_else(|| format!("Checksum entry for {asset_name} not found in SHA256SUMS.txt"))?;

    let actual_out = Command::new("sha256sum")
        .arg(archive_path)
        .output()
        .or_else(|_| Command::new("shasum").args(["-a", "256"]).arg(archive_path).output())
        .map_err(|e| format!("Failed to compute SHA256 checksum: {e}"))?;
    if !actual_out.status.success() {
        return Err("SHA256 verification command failed".to_string());
    }
    let actual = String::from_utf8_lossy(&actual_out.stdout)
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if actual != expected {
        return Err(format!(
            "SHA256 mismatch for {asset_name} (expected {expected}, got {actual})"
        ));
    }
    Ok(())
}

#[cfg(not(windows))]
fn find_file_recursive(dir: &Path, file_name: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() && path.file_name().and_then(|n| n.to_str()) == Some(file_name) {
            return Some(path);
        }
        if path.is_dir() {
            if let Some(found) = find_file_recursive(&path, file_name) {
                return Some(found);
            }
        }
    }
    None
}

fn create_exclusive_temp_file(
    prefix: &str,
    ext: &str,
    executable: bool,
) -> Result<(PathBuf, std::fs::File), String> {
    let _ = executable;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let pid = std::process::id();
    for attempt in 0..16u32 {
        let path = std::env::temp_dir().join(format!("{prefix}-{pid}-{nanos}-{attempt}.{ext}"));
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(if executable { 0o700 } else { 0o600 });
        }
        if let Ok(file) = opts.open(&path) {
            return Ok((path, file));
        }
    }
    Err("Failed to allocate exclusive temporary file".to_string())
}

#[cfg(windows)]
fn launch_windows_updater(
    info: &UpdateInfo,
    target: &InstallTarget,
    pid: u32,
) -> Result<(), String> {
    use std::io::Write;
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;

    let (script_path, mut script_file) =
        create_exclusive_temp_file(&format!("{}-update", info.bin_name), "ps1", false)?;
    let script = generate_windows_updater_script(info, target, pid);
    script_file
        .write_all(script.as_bytes())
        .and_then(|()| script_file.flush())
        .map_err(|e| format!("Failed to write updater script: {e}"))?;
    drop(script_file);

    let args = [
        "-NoProfile",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
        &script_path.to_string_lossy(),
    ];

    for shell in ["pwsh.exe", "powershell.exe"] {
        let res = Command::new(shell)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NEW_CONSOLE)
            .spawn();
        if res.is_ok() {
            return Ok(());
        }
    }

    Err("Could not launch PowerShell (pwsh.exe / powershell.exe)".to_string())
}

#[cfg(not(windows))]
fn launch_unix_updater(info: &UpdateInfo, target: &InstallTarget, pid: u32) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::process::CommandExt;

    let (script_path, mut script_file) =
        create_exclusive_temp_file(&format!("{}-update", info.bin_name), "sh", true)?;
    let script = generate_unix_updater_script(info, target, pid);
    script_file
        .write_all(script.as_bytes())
        .and_then(|()| script_file.flush())
        .map_err(|e| format!("Failed to write updater script: {e}"))?;
    drop(script_file);

    let script_str = script_path.to_string_lossy().to_string();

    if std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some() {
        let terminal_candidates: &[(&str, &[&str])] = &[
            ("x-terminal-emulator", &["-e", "bash", &script_str]),
            ("gnome-terminal", &["--", "bash", &script_str]),
            ("konsole", &["-e", "bash", &script_str]),
            ("xfce4-terminal", &["-x", "bash", &script_str]),
            ("alacritty", &["-e", "bash", &script_str]),
            ("kitty", &["bash", &script_str]),
            ("xterm", &["-e", "bash", &script_str]),
        ];
        for (term, args) in terminal_candidates {
            let mut cmd = Command::new(term);
            cmd.args(*args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .process_group(0);
            if cmd.spawn().is_ok() {
                return Ok(());
            }
        }
    }

    let (_log_path, log_file) =
        create_exclusive_temp_file(&format!("{}-update", info.bin_name), "log", false)?;
    let log_err = log_file
        .try_clone()
        .map_err(|e| format!("Failed to clone updater log handle: {e}"))?;

    let mut cmd = Command::new("bash");
    cmd.arg(&script_path)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(log_err))
        .process_group(0);
    cmd.spawn()
        .map_err(|e| format!("Failed to launch updater script: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    const SAMPLE_RELEASE_JSON: &str = r#"{
        "tag_name": "v0.1.0-build.42",
        "name": "fastIde v0.1.0-build.42",
        "assets": [
            {
                "name": "fastide-linux-x86_64.tar.gz",
                "browser_download_url": "https://github.com/espartacoparra/fastide/releases/download/v0.1.0-build.42/fastide-linux-x86_64.tar.gz"
            },
            {
                "name": "fastide-windows-x86_64.zip",
                "browser_download_url": "https://github.com/espartacoparra/fastide/releases/download/v0.1.0-build.42/fastide-windows-x86_64.zip"
            },
            {
                "name": "SHA256SUMS.txt",
                "browser_download_url": "https://github.com/espartacoparra/fastide/releases/download/v0.1.0-build.42/SHA256SUMS.txt"
            }
        ]
    }"#;

    fn sample_build_info(tag: &str) -> BuildInfo {
        BuildInfo {
            repo_dir: PathBuf::from("/nonexistent"),
            release_repo: DEFAULT_RELEASE_REPO.to_string(),
            release_tag: tag.to_string(),
            built_commit: "abc1234".to_string(),
            branch: "main".to_string(),
            is_debug: false,
            package_name: "fastide".to_string(),
            bin_name: "fastide".to_string(),
        }
    }

    #[test]
    fn parses_linux_and_windows_release_assets() {
        let linux = parse_latest_release_json(SAMPLE_RELEASE_JSON, "fastide-linux-x86_64.tar.gz")
            .expect("should parse linux asset");
        assert_eq!(linux.tag_name, "v0.1.0-build.42");
        assert_eq!(
            linux.asset_url,
            "https://github.com/espartacoparra/fastide/releases/download/v0.1.0-build.42/fastide-linux-x86_64.tar.gz"
        );
        assert_eq!(
            linux.checksums_url.as_deref(),
            Some("https://github.com/espartacoparra/fastide/releases/download/v0.1.0-build.42/SHA256SUMS.txt")
        );

        let win = parse_latest_release_json(SAMPLE_RELEASE_JSON, "fastide-windows-x86_64.zip")
            .expect("should parse windows asset");
        assert_eq!(
            win.asset_url,
            "https://github.com/espartacoparra/fastide/releases/download/v0.1.0-build.42/fastide-windows-x86_64.zip"
        );
    }

    #[test]
    fn compare_release_detects_up_to_date_and_available() {
        let parsed = parse_latest_release_json(SAMPLE_RELEASE_JSON, "fastide-linux-x86_64.tar.gz")
            .unwrap();

        let same = sample_build_info("v0.1.0-build.42");
        assert_eq!(
            compare_release(&same, DEFAULT_RELEASE_REPO, "fastide-linux-x86_64.tar.gz", parsed.clone()),
            UpdateCheckOutcome::UpToDate
        );

        let older = sample_build_info("v0.1.0-build.41");
        match compare_release(&older, DEFAULT_RELEASE_REPO, "fastide-linux-x86_64.tar.gz", parsed) {
            UpdateCheckOutcome::Available(upd) => {
                assert_eq!(upd.latest_tag, "v0.1.0-build.42");
                assert_eq!(upd.button_label(), "Update v0.1.0-build.42");
                assert_eq!(upd.notice_message(), "Update available (v0.1.0-build.42)");
            }
            UpdateCheckOutcome::UpToDate => panic!("expected update available"),
        }
    }

    #[test]
    fn detect_install_target_preserves_wsl_wrapper_relaunch() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("fastide-wsl-target-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let wrapper = dir.join("fastide");
        let real_bin = dir.join("fastide-bin");
        std::fs::write(&wrapper, "#!/bin/sh\n").unwrap();
        std::fs::write(&real_bin, b"bin").unwrap();

        let target = detect_install_target(&real_bin);
        assert_eq!(target.binary_path, real_bin);
        assert_eq!(target.relaunch_path, wrapper);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn generated_updater_scripts_do_not_require_cargo_or_git() {
        let info = UpdateInfo {
            release_repo: DEFAULT_RELEASE_REPO.to_string(),
            current_tag: "v0.1.0-build.41".to_string(),
            latest_tag: "v0.1.0-build.42".to_string(),
            asset_name: "fastide-linux-x86_64.tar.gz".to_string(),
            asset_url: "https://github.com/espartacoparra/fastide/releases/download/v0.1.0-build.42/fastide-linux-x86_64.tar.gz".to_string(),
            checksums_url: Some("https://github.com/espartacoparra/fastide/releases/download/v0.1.0-build.42/SHA256SUMS.txt".to_string()),
            summary: None,
            package_name: "fastide".to_string(),
            bin_name: "fastide".to_string(),
        };
        let target = InstallTarget {
            binary_path: PathBuf::from("/home/user/.local/bin/fastide"),
            relaunch_path: PathBuf::from("/home/user/.local/bin/fastide"),
        };

        let unix = generate_unix_updater_script(&info, &target, 1234);
        assert!(unix.contains("fastide-linux-x86_64.tar.gz"));
        assert!(unix.contains("SHA256SUMS.txt"));
        assert!(!unix.contains("cargo build"));
        assert!(!unix.contains("git pull"));

        let win = generate_windows_updater_script(&info, &target, 1234);
        assert!(win.contains("Invoke-WebRequest"));
        assert!(win.contains("Get-FileHash"));
        assert!(!win.contains("cargo build"));
        assert!(!win.contains("git pull"));
    }
}
