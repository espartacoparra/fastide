# fastide-tui installer for Windows (PowerShell 5.1+ / PowerShell 7+)
# Usage:
#   .\install-tui.ps1              # Build release binary and install to %LOCALAPPDATA%\Programs\fastide-tui
#   .\install-tui.ps1 -DebugBuild  # Build debug binary (faster compile)
#   .\install-tui.ps1 -SkipBuild   # Install already-built binary without recompiling

[CmdletBinding()]
param(
    [switch]$DebugBuild,
    [switch]$SkipBuild,
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA "Programs\fastide-tui")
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
        Write-Host "==> Building fastide-tui ($Profile)..." -ForegroundColor Cyan
        if ($DebugBuild) {
            & cargo build -p fastide-tui
        } else {
            & cargo build --release -p fastide-tui
        }
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build failed with exit code $LASTEXITCODE"
        }
    }
} finally {
    Pop-Location
}

$SrcBin = Join-Path $RepoRoot "target\$Profile\fastide-tui.exe"
if (-not (Test-Path $SrcBin)) {
    Write-Error "Compiled binary not found at $SrcBin"
    exit 1
}

Write-Host "==> Installing binary to $InstallDir..." -ForegroundColor Cyan
New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
$DestBin = Join-Path $InstallDir "fastide-tui.exe"
Copy-Item -Force $SrcBin $DestBin

# Add InstallDir to User PATH if not already present
$UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
$PathEntries = if ($UserPath) { $UserPath -split ";" | Where-Object { $_ -ne "" } } else { @() }
if (-not ($PathEntries | Where-Object { $_.TrimEnd("\") -ieq $InstallDir.TrimEnd("\") })) {
    Write-Host "==> Adding $InstallDir to user PATH..." -ForegroundColor Cyan
    $NewPath = ($PathEntries + $InstallDir) -join ";"
    [Environment]::SetEnvironmentVariable("Path", $NewPath, "User")
    $env:Path = "$InstallDir;$env:Path"
}

Write-Host ""
Write-Host "fastide-tui installed successfully!" -ForegroundColor Green
Write-Host "  Binary: $DestBin"
Write-Host "Open a new terminal and run 'fastide-tui'."
