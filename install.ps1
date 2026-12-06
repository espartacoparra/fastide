# fastIde installer for Windows (PowerShell 5.1+ / PowerShell 7+)
# Usage:
#   .\install.ps1                    # Build release binary and install to %LOCALAPPDATA%\Programs\fastIde
#   .\install.ps1 -DebugBuild        # Build debug binary (faster compile)
#   .\install.ps1 -SkipBuild         # Install already-built binary without recompiling
#   .\install.ps1 -DesktopShortcut   # Also create a Desktop shortcut

[CmdletBinding()]
param(
    [switch]$DebugBuild,
    [switch]$SkipBuild,
    [switch]$DesktopShortcut,
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA "Programs\fastIde")
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
$Profile = if ($DebugBuild) { "debug" } else { "release" }

Push-Location $RepoRoot
try {
    if (-not $SkipBuild) {
        if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
            Write-Error "Rust/Cargo is not installed. Install it from https://rustup.rs and re-run this script."
            exit 1
        }
        Write-Host "==> Building fastIde ($Profile)..." -ForegroundColor Cyan
        if ($DebugBuild) {
            & cargo build -p fastide
        } else {
            & cargo build --release -p fastide
        }
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build failed with exit code $LASTEXITCODE"
        }
    }
} finally {
    Pop-Location
}

$SrcBin = Join-Path $RepoRoot "target\$Profile\fastide.exe"
if (-not (Test-Path $SrcBin)) {
    Write-Error "Compiled binary not found at $SrcBin"
    exit 1
}

Write-Host "==> Installing binary to $InstallDir..." -ForegroundColor Cyan
New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
$DestBin = Join-Path $InstallDir "fastide.exe"
Copy-Item -Force $SrcBin $DestBin

$SrcIcon = Join-Path $RepoRoot "crates\app\assets\fastide.ico"
$DestIcon = Join-Path $InstallDir "fastide.ico"
if (Test-Path $SrcIcon) {
    Copy-Item -Force $SrcIcon $DestIcon
}

# Add InstallDir to User PATH if not already present
$UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
$PathEntries = if ($UserPath) { $UserPath -split ";" | Where-Object { $_ -ne "" } } else { @() }
if (-not ($PathEntries | Where-Object { $_.TrimEnd("\") -ieq $InstallDir.TrimEnd("\") })) {
    Write-Host "==> Adding $InstallDir to user PATH..." -ForegroundColor Cyan
    $NewPath = ($PathEntries + $InstallDir) -join ";"
    [Environment]::SetEnvironmentVariable("Path", $NewPath, "User")
    $env:Path = "$InstallDir;$env:Path"
}

# Create Start Menu shortcut
$Shell = New-Object -ComObject WScript.Shell
$StartMenuDir = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs"
$StartMenuShortcut = Join-Path $StartMenuDir "fastIde.lnk"
Write-Host "==> Creating Start Menu shortcut..." -ForegroundColor Cyan
$Link = $Shell.CreateShortcut($StartMenuShortcut)
$Link.TargetPath = $DestBin
$Link.Description = "fastIde - Fast native code editor"
if (Test-Path $DestIcon) {
    $Link.IconLocation = "$DestIcon,0"
}
$Link.Save()

if ($DesktopShortcut) {
    $DesktopDir = [Environment]::GetFolderPath("Desktop")
    $DesktopLink = $Shell.CreateShortcut((Join-Path $DesktopDir "fastIde.lnk"))
    $DesktopLink.TargetPath = $DestBin
    $DesktopLink.Description = "fastIde - Fast native code editor"
    if (Test-Path $DestIcon) {
        $DesktopLink.IconLocation = "$DestIcon,0"
    }
    $DesktopLink.Save()
}

Write-Host ""
Write-Host "fastIde installed successfully!" -ForegroundColor Green
Write-Host "  Binary:     $DestBin"
Write-Host "  Start Menu: $StartMenuShortcut"
Write-Host "Open a new terminal and run 'fastide' (or launch it from the Start Menu)."
