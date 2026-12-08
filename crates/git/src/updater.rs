//! Self-update checks against the local fastIde Git repository and external
//! rebuild/relaunch helpers for Linux, WSL, and Windows.
//!
//! Shared by both the GPUI desktop app (`fastide`) and the terminal app
//! (`fastide-tui`). All Git checks run off the UI thread, suppress interactive
//! prompts (`GIT_TERMINAL_PROMPT=0`), suppress console windows on Windows
//! (`CREATE_NO_WINDOW`), and fall back from SSH remotes to public HTTPS URLs
//! when SSH authentication is unavailable.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Compile-time metadata embedded by each binary crate's `build.rs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildInfo {
    pub repo_dir: PathBuf,
    pub built_commit: String,
    pub branch: String,
    pub is_debug: bool,
    pub package_name: String,
    pub bin_name: String,
}

/// Details about an available update in the fastIde repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateInfo {
    pub repo_dir: PathBuf,
    pub branch: String,
    pub fetch_source: String,
    pub remote_branch: String,
    pub current_commit: String,
    pub remote_commit: String,
    pub commits_behind: usize,
    pub summary: Option<String>,
    pub is_debug: bool,
    pub package_name: String,
    pub bin_name: String,
}

impl UpdateInfo {
    /// Short label for the UI update button.
    pub fn button_label(&self) -> String {
        if self.commits_behind > 0 {
            format!("Update ({})", self.commits_behind)
        } else {
            "Update".to_string()
        }
    }

    /// Human-readable status notice describing the available update.
    pub fn notice_message(&self) -> String {
        let short_remote = short_sha(&self.remote_commit);
        let count = if self.commits_behind == 1 {
            "1 new commit".to_string()
        } else if self.commits_behind > 1 {
            format!("{} new commits", self.commits_behind)
        } else {
            "new changes".to_string()
        };
        match &self.summary {
            Some(subject) if !subject.is_empty() => format!(
                "Update available ({count} on {}, {short_remote}): {subject}",
                self.branch
            ),
            _ => format!(
                "Update available ({count} on {}, {short_remote})",
                self.branch
            ),
        }
    }
}

/// Result of a repository update check.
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

/// How the currently running binary was installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallTarget {
    /// Running directly out of `<repo_dir>/target/{release,debug}/<bin>(.exe)`.
    CargoTarget { exe_path: PathBuf },
    /// Running from an installed binary (e.g. `%LOCALAPPDATA%\Programs\fastIde\fastide.exe`,
    /// `~/.local/bin/fastide`, `~/.local/bin/fastide-tui`, or WSL's `fastide-bin` behind `fastide`).
    InstalledBinary {
        binary_path: PathBuf,
        relaunch_path: PathBuf,
    },
}

fn short_sha(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

/// Creates a `git` command that never prompts interactively (neither Git nor
/// OpenSSH via `/dev/tty` or `ssh-askpass`) and never opens a console window on
/// Windows.
fn git_command(repo_dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(repo_dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("SSH_ASKPASS_REQUIRE", "never")
        .stdin(Stdio::null());
    if std::env::var_os("GIT_SSH_COMMAND").is_none() {
        cmd.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn git_output(repo_dir: &Path, args: &[&str]) -> Result<String, String> {
    let output = git_command(repo_dir)
        .args(args)
        .output()
        .map_err(|e| format!("Failed to run git: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let raw = if !stderr.trim().is_empty() {
            stderr.as_ref()
        } else {
            stdout.as_ref()
        };
        let msg = raw
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        return Err(if msg.is_empty() {
            format!("git {} failed", args.first().copied().unwrap_or_default())
        } else {
            msg
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Converts a Git SSH remote URL (such as `git@github.com:owner/repo.git` or
/// `ssh://git@github.com/owner/repo.git`) into an anonymous HTTPS URL so public
/// repositories can be fetched without an active SSH agent.
pub fn ssh_to_https_url(remote_url: &str) -> Option<String> {
    let trimmed = remote_url.trim();
    if let Some(rest) = trimmed.strip_prefix("git@") {
        let (host, path) = rest.split_once(':')?;
        if host.is_empty() || path.is_empty() {
            return None;
        }
        return Some(format!("https://{host}/{path}"));
    }
    if let Some(rest) = trimmed.strip_prefix("ssh://") {
        let after_user = rest.split_once('@').map(|(_, r)| r).unwrap_or(rest);
        let (host, path) = after_user.split_once('/')?;
        if host.is_empty() || path.is_empty() {
            return None;
        }
        return Some(format!("https://{host}/{path}"));
    }
    None
}

/// Checks whether the upstream Git repository has newer commits than the
/// currently running binary. Runs synchronously — call from a background task.
pub fn check_for_updates(info: &BuildInfo) -> Result<UpdateCheckOutcome, String> {
    if !info.repo_dir.exists() {
        return Err(format!(
            "fastIde repository not found at {}",
            info.repo_dir.display()
        ));
    }

    let is_repo = git_output(&info.repo_dir, &["rev-parse", "--is-inside-work-tree"])
        .map(|s| s == "true")
        .unwrap_or(false);
    if !is_repo {
        return Err(format!(
            "{} is not a Git repository",
            info.repo_dir.display()
        ));
    }

    let branch = git_output(
        &info.repo_dir,
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
    )
    .map_err(|_| {
        "Local fastIde repository is in detached HEAD state — checkout a branch to update"
            .to_string()
    })?;

    let (remote, remote_branch) = git_output(
        &info.repo_dir,
        &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
    )
    .ok()
    .and_then(|upstream| {
        let (r, b) = upstream.split_once('/')?;
        Some((r.to_string(), b.to_string()))
    })
    .unwrap_or_else(|| ("origin".to_string(), branch.clone()));

    let fetch_source = match git_output(
        &info.repo_dir,
        &["fetch", "--quiet", &remote, &remote_branch],
    ) {
        Ok(_) => remote.clone(),
        Err(first_err) => {
            let https_fallback = git_output(&info.repo_dir, &["remote", "get-url", &remote])
                .ok()
                .and_then(|url| ssh_to_https_url(&url));
            match https_fallback {
                Some(https_url) => {
                    git_output(
                        &info.repo_dir,
                        &["fetch", "--quiet", &https_url, &remote_branch],
                    )?;
                    https_url
                }
                None => return Err(first_err),
            }
        }
    };

    let remote_commit = git_output(&info.repo_dir, &["rev-parse", "FETCH_HEAD"])?;
    let current_commit = if !info.built_commit.is_empty() {
        info.built_commit.clone()
    } else {
        git_output(&info.repo_dir, &["rev-parse", "HEAD"])?
    };

    if remote_commit == current_commit {
        return Ok(UpdateCheckOutcome::UpToDate);
    }

    let range = format!("{current_commit}..{remote_commit}");
    let commits_behind = git_output(&info.repo_dir, &["rev-list", "--count", &range])
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0);

    if commits_behind == 0 {
        return Ok(UpdateCheckOutcome::UpToDate);
    }

    let can_ff = git_command(&info.repo_dir)
        .args(["merge-base", "--is-ancestor", "HEAD", &remote_commit])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !can_ff {
        return Err(
            "Local fastIde branch has diverged from upstream — reconcile manually to update"
                .to_string(),
        );
    }

    let dirty = git_output(
        &info.repo_dir,
        &["status", "--porcelain", "--untracked-files=no"],
    )?;
    if !dirty.is_empty() {
        return Err(
            "Local fastIde repository has uncommitted changes — commit or stash them to update"
                .to_string(),
        );
    }

    let summary = git_output(
        &info.repo_dir,
        &["log", "-1", "--format=%s", &remote_commit],
    )
    .ok()
    .filter(|s| !s.is_empty());

    Ok(UpdateCheckOutcome::Available(UpdateInfo {
        repo_dir: info.repo_dir.clone(),
        branch,
        fetch_source,
        remote_branch,
        current_commit,
        remote_commit,
        commits_behind,
        summary,
        is_debug: info.is_debug,
        package_name: info.package_name.clone(),
        bin_name: info.bin_name.clone(),
    }))
}

/// Determines whether `current_exe` is running directly from Cargo's `target/`
/// directory or from an installed location (accounting for `install-wsl.sh`'s
/// `fastide` -> `fastide-bin` wrapper).
pub fn detect_install_target(repo_dir: &Path, current_exe: &Path) -> InstallTarget {
    let target_dir = repo_dir.join("target");
    let norm_target = target_dir.canonicalize().unwrap_or(target_dir);
    let norm_exe = current_exe
        .canonicalize()
        .unwrap_or_else(|_| current_exe.to_path_buf());

    if norm_exe.starts_with(&norm_target) {
        return InstallTarget::CargoTarget {
            exe_path: strip_windows_verbatim(norm_exe),
        };
    }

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

    InstallTarget::InstalledBinary {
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

/// Generates a Windows PowerShell script that waits for `pid` to exit, runs
/// `git pull --ff-only`, builds the package, replaces the installed binary if
/// applicable, and relaunches the app.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn generate_windows_updater_script(
    info: &UpdateInfo,
    target: &InstallTarget,
    pid: u32,
) -> String {
    let profile = if info.is_debug { "debug" } else { "release" };
    let build_cmd = if info.is_debug {
        format!("cargo build -p {}", info.package_name)
    } else {
        format!("cargo build --release -p {}", info.package_name)
    };
    let built_bin = info
        .repo_dir
        .join("target")
        .join(profile)
        .join(format!("{}.exe", info.bin_name));

    let (copy_step, relaunch_path) = match target {
        InstallTarget::CargoTarget { exe_path } => (String::new(), exe_path.as_path()),
        InstallTarget::InstalledBinary {
            binary_path,
            relaunch_path,
        } => {
            let dest_dir = binary_path
                .parent()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default();
            let step = format!(
                "Write-Host '==> Installing updated binary...' -ForegroundColor Cyan\r\n\
                 New-Item -ItemType Directory -Force -Path {dest_dir} | Out-Null\r\n\
                 Copy-Item -Force -LiteralPath {src} -Destination {dst}\r\n",
                dest_dir = ps_quote(&dest_dir),
                src = ps_quote(&built_bin.to_string_lossy()),
                dst = ps_quote(&binary_path.to_string_lossy()),
            );
            (step, relaunch_path.as_path())
        }
    };

    format!(
        "$ErrorActionPreference = 'Stop'\r\n\
         Write-Host '==> Updating {pkg}...' -ForegroundColor Cyan\r\n\
         $targetPid = {pid}\r\n\
         $waited = 0\r\n\
         while ((Get-Process -Id $targetPid -ErrorAction SilentlyContinue) -and ($waited -lt 240)) {{\r\n\
             Start-Sleep -Milliseconds 250\r\n\
             $waited++\r\n\
         }}\r\n\
         try {{\r\n\
             if (Get-Process -Id $targetPid -ErrorAction SilentlyContinue) {{\r\n\
                 throw \"{pkg} (PID $targetPid) is still running after waiting; aborting update.\"\r\n\
             }}\r\n\
             Set-Location -LiteralPath {repo}\r\n\
             Write-Host '==> Pulling latest changes...' -ForegroundColor Cyan\r\n\
             & git pull --ff-only {fetch_src} {remote_branch}\r\n\
             if ($LASTEXITCODE -ne 0) {{ throw \"git pull failed with exit code $LASTEXITCODE\" }}\r\n\
             Write-Host '==> Building {pkg} ({profile})...' -ForegroundColor Cyan\r\n\
             & {build_cmd}\r\n\
             if ($LASTEXITCODE -ne 0) {{ throw \"cargo build failed with exit code $LASTEXITCODE\" }}\r\n\
             {copy_step}\
             Write-Host '==> Relaunching {pkg}...' -ForegroundColor Green\r\n\
             Start-Process -FilePath {relaunch}\r\n\
             Remove-Item -Force -ErrorAction SilentlyContinue $MyInvocation.MyCommand.Path\r\n\
         }} catch {{\r\n\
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
        repo = ps_quote(&info.repo_dir.to_string_lossy()),
        fetch_src = ps_quote(&info.fetch_source),
        remote_branch = ps_quote(&info.remote_branch),
        relaunch = ps_quote(&relaunch_path.to_string_lossy()),
    )
}

/// Generates a POSIX/Bash script for Linux & WSL that waits for `pid` to exit,
/// pulls the latest changes, rebuilds the package, installs the new binary if
/// applicable, and relaunches the app.
#[cfg_attr(windows, allow(dead_code))]
pub fn generate_unix_updater_script(info: &UpdateInfo, target: &InstallTarget, pid: u32) -> String {
    let profile = if info.is_debug { "debug" } else { "release" };
    let build_cmd = if info.is_debug {
        format!("cargo build -p {}", info.package_name)
    } else {
        format!("cargo build --release -p {}", info.package_name)
    };
    let built_bin = info
        .repo_dir
        .join("target")
        .join(profile)
        .join(&info.bin_name);

    let (install_step, relaunch_path) = match target {
        InstallTarget::CargoTarget { exe_path } => (String::new(), exe_path.as_path()),
        InstallTarget::InstalledBinary {
            binary_path,
            relaunch_path,
        } => {
            let dest_dir = binary_path
                .parent()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default();
            let step = format!(
                "echo '==> Installing updated binary...'\n\
                 mkdir -p {dest_dir}\n\
                 rm -f {dst}\n\
                 install -m 755 {src} {dst}\n",
                dest_dir = sh_quote(&dest_dir),
                src = sh_quote(&built_bin.to_string_lossy()),
                dst = sh_quote(&binary_path.to_string_lossy()),
            );
            (step, relaunch_path.as_path())
        }
    };

    format!(
        "#!/usr/bin/env bash\n\
         set -euo pipefail\n\
         on_err() {{\n\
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
         echo '==> Updating {pkg}...'\n\
         waited=0\n\
         while kill -0 {pid} 2>/dev/null && [ \"$waited\" -lt 300 ]; do\n\
           sleep 0.2\n\
           waited=$((waited + 1))\n\
         done\n\
         if kill -0 {pid} 2>/dev/null; then\n\
           echo '{pkg} is still running after waiting; aborting update.' >&2\n\
           exit 1\n\
         fi\n\
         cd {repo}\n\
         echo '==> Pulling latest changes...'\n\
         git pull --ff-only {fetch_src} {remote_branch}\n\
         echo '==> Building {pkg} ({profile})...'\n\
         {build_cmd}\n\
         {install_step}\
         echo '==> Relaunching {pkg}...'\n\
         nohup {relaunch} >/dev/null 2>&1 &\n\
         rm -f \"$0\"\n",
        pkg = info.package_name,
        repo = sh_quote(&info.repo_dir.to_string_lossy()),
        fetch_src = sh_quote(&info.fetch_source),
        remote_branch = sh_quote(&info.remote_branch),
        relaunch = sh_quote(&relaunch_path.to_string_lossy()),
    )
}

/// Writes and spawns the detached platform-specific updater script.
/// Call this right before closing the last window / quitting.
pub fn launch_external_updater(info: &UpdateInfo) -> Result<(), String> {
    let current_exe = std::env::current_exe()
        .map_err(|e| format!("Could not determine current executable path: {e}"))?;
    let pid = std::process::id();
    let target = detect_install_target(&info.repo_dir, &current_exe);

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
/// On Unix, pulls, rebuilds, installs, and replaces the current terminal
/// process directly (no popup terminal needed). On Windows, launches the
/// detached PowerShell updater so `fastide-tui.exe` can unlock before rebuild.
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
        let target = detect_install_target(&info.repo_dir, &current_exe);
        let profile = if info.is_debug { "debug" } else { "release" };

        println!("==> Updating {}...", info.package_name);
        println!("==> Pulling latest changes...");
        let pull = Command::new("git")
            .current_dir(&info.repo_dir)
            .args(["pull", "--ff-only", &info.fetch_source, &info.remote_branch])
            .status()
            .map_err(|e| format!("Failed to run git pull: {e}"))?;
        if !pull.success() {
            return Err("git pull --ff-only failed".to_string());
        }

        println!("==> Building {} ({profile})...", info.package_name);
        let mut build = Command::new("cargo");
        build.current_dir(&info.repo_dir).arg("build");
        if !info.is_debug {
            build.arg("--release");
        }
        build.args(["-p", &info.package_name]);
        let build_status = build
            .status()
            .map_err(|e| format!("Failed to run cargo build: {e}"))?;
        if !build_status.success() {
            return Err("cargo build failed".to_string());
        }

        let relaunch_path = match target {
            InstallTarget::CargoTarget { exe_path } => exe_path,
            InstallTarget::InstalledBinary {
                binary_path,
                relaunch_path,
            } => {
                let built_bin = info
                    .repo_dir
                    .join("target")
                    .join(profile)
                    .join(&info.bin_name);
                println!("==> Installing updated binary...");
                if let Some(parent) = binary_path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let staged_bin = binary_path.with_extension(format!("new-{}", std::process::id()));
                let install = Command::new("install")
                    .args(["-m", "755"])
                    .arg(&built_bin)
                    .arg(&staged_bin)
                    .status()
                    .map_err(|e| format!("Failed to stage updated binary: {e}"))?;
                if !install.success() {
                    let _ = std::fs::remove_file(&staged_bin);
                    return Err("install command failed".to_string());
                }
                std::fs::rename(&staged_bin, &binary_path).map_err(|e| {
                    let _ = std::fs::remove_file(&staged_bin);
                    format!("Failed to replace installed binary: {e}")
                })?;
                relaunch_path
            }
        };

        println!("==> Relaunching {}...", info.package_name);
        let err = Command::new(&relaunch_path).args(cli_args).exec();
        Err(format!(
            "Failed to relaunch {}: {err}",
            relaunch_path.display()
        ))
    }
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

    fn unique_temp_dir(prefix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("{prefix}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn run_git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .expect("git must be installed to run updater tests");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn init_remote_and_clone(root: &Path) -> (PathBuf, PathBuf, String) {
        let bare = root.join("remote.git");
        let work = root.join("local");
        std::fs::create_dir_all(&bare).unwrap();
        run_git(&bare, &["init", "--bare", "-b", "main"]);

        run_git(
            root,
            &["clone", bare.to_str().unwrap(), work.to_str().unwrap()],
        );
        run_git(&work, &["config", "user.email", "test@example.com"]);
        run_git(&work, &["config", "user.name", "Test User"]);
        std::fs::write(work.join("README.md"), "v1\n").unwrap();
        run_git(&work, &["add", "README.md"]);
        run_git(&work, &["commit", "-m", "Initial commit"]);
        run_git(&work, &["push", "-u", "origin", "main"]);
        let sha = run_git(&work, &["rev-parse", "HEAD"]);
        (bare, work, sha)
    }

    fn sample_build_info(repo_dir: PathBuf, sha: String) -> BuildInfo {
        BuildInfo {
            repo_dir,
            built_commit: sha,
            branch: "main".to_string(),
            is_debug: false,
            package_name: "fastide".to_string(),
            bin_name: "fastide".to_string(),
        }
    }

    #[test]
    fn check_for_updates_reports_up_to_date_when_remote_matches() {
        let root = unique_temp_dir("fastide-upd-same");
        let (_bare, work, sha) = init_remote_and_clone(&root);

        let info = sample_build_info(work, sha);
        assert_eq!(
            check_for_updates(&info).unwrap(),
            UpdateCheckOutcome::UpToDate
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn check_for_updates_detects_new_remote_commits() {
        let root = unique_temp_dir("fastide-upd-behind");
        let (bare, work, sha1) = init_remote_and_clone(&root);

        let other = root.join("other");
        run_git(
            &root,
            &["clone", bare.to_str().unwrap(), other.to_str().unwrap()],
        );
        run_git(&other, &["config", "user.email", "test@example.com"]);
        run_git(&other, &["config", "user.name", "Test User"]);
        std::fs::write(other.join("README.md"), "v2\n").unwrap();
        run_git(&other, &["add", "README.md"]);
        run_git(&other, &["commit", "-m", "Add self-update feature"]);
        run_git(&other, &["push", "origin", "main"]);
        let sha2 = run_git(&other, &["rev-parse", "HEAD"]);

        let info = sample_build_info(work, sha1.clone());
        match check_for_updates(&info).unwrap() {
            UpdateCheckOutcome::Available(upd) => {
                assert_eq!(upd.current_commit, sha1);
                assert_eq!(upd.remote_commit, sha2);
                assert_eq!(upd.commits_behind, 1);
                assert_eq!(upd.summary.as_deref(), Some("Add self-update feature"));
                assert_eq!(upd.button_label(), "Update (1)");
            }
            UpdateCheckOutcome::UpToDate => panic!("expected update to be available"),
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn check_for_updates_ignores_unpushed_local_commits() {
        let root = unique_temp_dir("fastide-upd-ahead");
        let (_bare, work, _sha1) = init_remote_and_clone(&root);

        std::fs::write(work.join("README.md"), "local wip\n").unwrap();
        run_git(&work, &["add", "README.md"]);
        run_git(&work, &["commit", "-m", "Local unpushed commit"]);
        let local_sha = run_git(&work, &["rev-parse", "HEAD"]);

        let info = sample_build_info(work, local_sha);
        assert_eq!(
            check_for_updates(&info).unwrap(),
            UpdateCheckOutcome::UpToDate
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn check_for_updates_errors_when_repo_missing() {
        let info = sample_build_info(
            PathBuf::from("/nonexistent/fastide/repo/path"),
            String::new(),
        );
        assert!(check_for_updates(&info).is_err());
    }

    #[test]
    fn check_for_updates_rejects_detached_head_diverged_and_dirty_repo() {
        let root = unique_temp_dir("fastide-upd-guards");
        let (bare, work, sha1) = init_remote_and_clone(&root);

        let other = root.join("other");
        run_git(
            &root,
            &["clone", bare.to_str().unwrap(), other.to_str().unwrap()],
        );
        run_git(&other, &["config", "user.email", "test@example.com"]);
        run_git(&other, &["config", "user.name", "Test User"]);
        std::fs::write(other.join("README.md"), "v2\n").unwrap();
        run_git(&other, &["add", "README.md"]);
        run_git(&other, &["commit", "-m", "Upstream change"]);
        run_git(&other, &["push", "origin", "main"]);

        let info = sample_build_info(work.clone(), sha1.clone());

        std::fs::write(work.join("README.md"), "local dirty\n").unwrap();
        assert!(check_for_updates(&info)
            .unwrap_err()
            .contains("uncommitted"));
        run_git(&work, &["checkout", "--", "README.md"]);

        run_git(&work, &["checkout", "--detach", &sha1]);
        assert!(check_for_updates(&info)
            .unwrap_err()
            .contains("detached HEAD"));
        run_git(&work, &["checkout", "main"]);

        std::fs::write(work.join("LOCAL.txt"), "diverge\n").unwrap();
        run_git(&work, &["add", "LOCAL.txt"]);
        run_git(&work, &["commit", "-m", "Local diverged commit"]);
        assert!(check_for_updates(&info).unwrap_err().contains("diverged"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn detect_install_target_identifies_cargo_target_and_wsl_wrapper() {
        let root = unique_temp_dir("fastide-target-detect");
        let repo = root.join("repo");
        let target_release = repo.join("target").join("release");
        std::fs::create_dir_all(&target_release).unwrap();
        let target_exe = target_release.join("fastide");
        std::fs::write(&target_exe, "").unwrap();

        assert!(matches!(
            detect_install_target(&repo, &target_exe),
            InstallTarget::CargoTarget { .. }
        ));

        let bin_dir = root.join("bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let real_bin = bin_dir.join("fastide-bin");
        let wrapper = bin_dir.join("fastide");
        std::fs::write(&real_bin, "").unwrap();
        std::fs::write(&wrapper, "#!/bin/sh\n").unwrap();

        assert_eq!(
            detect_install_target(&repo, &real_bin),
            InstallTarget::InstalledBinary {
                binary_path: real_bin,
                relaunch_path: wrapper,
            }
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn windows_and_unix_scripts_support_tui_and_gui_packages() {
        let info = UpdateInfo {
            repo_dir: PathBuf::from(r"C:\Users\O'Connor\fastide"),
            branch: "main".to_string(),
            fetch_source: "https://github.com/espartacoparra/fastide.git".to_string(),
            remote_branch: "main".to_string(),
            current_commit: "1111111".to_string(),
            remote_commit: "2222222".to_string(),
            commits_behind: 2,
            summary: Some("Fix bug".to_string()),
            is_debug: false,
            package_name: "fastide-tui".to_string(),
            bin_name: "fastide-tui".to_string(),
        };
        let target = InstallTarget::InstalledBinary {
            binary_path: PathBuf::from(
                r"C:\Users\O'Connor\AppData\Local\Programs\fastIde\fastide-tui.exe",
            ),
            relaunch_path: PathBuf::from(
                r"C:\Users\O'Connor\AppData\Local\Programs\fastIde\fastide-tui.exe",
            ),
        };
        let win = generate_windows_updater_script(&info, &target, 4242);
        assert!(win.contains("$targetPid = 4242"));
        assert!(win.contains("C:\\Users\\O''Connor\\fastide"));
        assert!(win
            .contains("git pull --ff-only 'https://github.com/espartacoparra/fastide.git' 'main'"));
        assert!(win.contains("cargo build --release -p fastide-tui"));
        assert!(win.contains("is still running after waiting; aborting update."));
        assert!(win.contains("Relaunching previous fastide-tui"));

        let unix_info = UpdateInfo {
            repo_dir: PathBuf::from("/home/dev/fastide"),
            fetch_source: "origin".to_string(),
            is_debug: true,
            package_name: "fastide".to_string(),
            bin_name: "fastide".to_string(),
            ..info
        };
        let unix_target = InstallTarget::InstalledBinary {
            binary_path: PathBuf::from("/home/dev/.local/bin/fastide-bin"),
            relaunch_path: PathBuf::from("/home/dev/.local/bin/fastide"),
        };
        let unix = generate_unix_updater_script(&unix_info, &unix_target, 9001);
        assert!(unix.contains("kill -0 9001"));
        assert!(unix.contains("git pull --ff-only 'origin' 'main'"));
        assert!(unix.contains("cargo build -p fastide"));
        assert!(unix.contains("install -m 755"));
        assert!(unix.contains("nohup '/home/dev/.local/bin/fastide'"));
        assert!(unix.contains("is still running after waiting; aborting update."));
        assert!(unix.contains("Relaunching previous fastide"));
    }

    #[test]
    fn ssh_to_https_url_converts_scp_and_ssh_scheme_urls() {
        assert_eq!(
            ssh_to_https_url("git@github.com:espartacoparra/fastide.git").as_deref(),
            Some("https://github.com/espartacoparra/fastide.git")
        );
        assert_eq!(
            ssh_to_https_url("ssh://git@github.com/espartacoparra/fastide.git").as_deref(),
            Some("https://github.com/espartacoparra/fastide.git")
        );
        assert_eq!(
            ssh_to_https_url("https://github.com/espartacoparra/fastide.git"),
            None
        );
    }
}
