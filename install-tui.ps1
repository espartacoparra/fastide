# fastide-tui installer for Windows (PowerShell 5.1+ / PowerShell 7+)
# Installs precompiled binaries from GitHub Releases by default (no Rust/Cargo needed).
#
# Usage:
#   .\install-tui.ps1                  # Download latest precompiled release and install to %LOCALAPPDATA%\Programs\fastide-tui
#   .\install-tui.ps1 -Version v0.1.0  # Download a specific release tag
#   .\install-tui.ps1 -FromSource      # Build release binary locally with Cargo and install
#   .\install-tui.ps1 -DebugBuild      # Build debug binary locally (implies -FromSource)
#   .\install-tui.ps1 -SkipBuild       # Install already-built local target binary (implies -FromSource)

[CmdletBinding()]
param(
    [string]$Version = "latest",
    [string]$Repo = $(if ($env:FASTIDE_REPO) { $env:FASTIDE_REPO } else { "espartacoparra/fastide" }),
    [switch]$FromSource,
    [switch]$DebugBuild,
    [switch]$SkipBuild,
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA "Programs\fastide-tui")
)

$ErrorActionPreference = "Stop"
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

if ($DebugBuild -or $SkipBuild) {
    $FromSource = $true
}

$TempDir = $null
$SrcBin = $null

try {
    if ($FromSource) {
        $ScriptPath = $MyInvocation.MyCommand.Path
        if (-not $ScriptPath) {
            throw "-FromSource must be run from a cloned fastIde repository."
        }
        $RepoRoot = Split-Path -Parent $ScriptPath
        $Profile = if ($DebugBuild) { "debug" } else { "release" }

        Push-Location $RepoRoot
        try {
            if (-not $SkipBuild) {
                if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
                    Write-Error "Rust/Cargo is not installed. Run .\install-tui.ps1 without -FromSource to install the precompiled release, or install Rust from https://rustup.rs."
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
    } else {
        $Arch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture
        if ($Arch -and ($Arch.ToString() -ne "X64")) {
            throw "No precompiled Windows binary available for architecture '$Arch'. Clone the repository and run .\install-tui.ps1 -FromSource instead."
        }

        $Archive = "fastide-windows-x86_64.zip"
        $BaseUrl = if ($Version -eq "latest") {
            "https://github.com/$Repo/releases/latest/download"
        } else {
            "https://github.com/$Repo/releases/download/$Version"
        }

        $TempDir = Join-Path ([System.IO.Path]::GetTempPath()) ("fastide-tui-install-" + [System.Guid]::NewGuid().ToString("N"))
        New-Item -ItemType Directory -Force -Path $TempDir | Out-Null

        $ArchivePath = Join-Path $TempDir $Archive
        $SumsPath = Join-Path $TempDir "SHA256SUMS.txt"
        $ExtractDir = Join-Path $TempDir "extract"

        Write-Host "==> Downloading fastide-tui ($Version, windows-x86_64) from $Repo..." -ForegroundColor Cyan
        Invoke-WebRequest -Uri "$BaseUrl/$Archive" -OutFile $ArchivePath -UseBasicParsing
        Invoke-WebRequest -Uri "$BaseUrl/SHA256SUMS.txt" -OutFile $SumsPath -UseBasicParsing

        Write-Host "==> Verifying SHA256 checksum..." -ForegroundColor Cyan
        $ExpectedHash = $null
        foreach ($Line in (Get-Content -Path $SumsPath)) {
            if ($Line -match '^\s*([0-9a-fA-F]{64})\s+\*?(.+?)\s*$') {
                if ($Matches[2] -eq $Archive) {
                    $ExpectedHash = $Matches[1].ToLowerInvariant()
                    break
                }
            }
        }
        if (-not $ExpectedHash) {
            throw "Checksum entry for $Archive not found in SHA256SUMS.txt"
        }
        $ActualHash = (Get-FileHash -Path $ArchivePath -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($ActualHash -ne $ExpectedHash) {
            throw "SHA256 mismatch for $Archive (expected $ExpectedHash, got $ActualHash)"
        }

        Write-Host "==> Extracting $Archive..." -ForegroundColor Cyan
        Expand-Archive -Path $ArchivePath -DestinationPath $ExtractDir -Force

        $SrcBin = Join-Path $ExtractDir "fastide-tui.exe"
        if (-not (Test-Path $SrcBin)) {
            $Found = Get-ChildItem -Path $ExtractDir -Filter "fastide-tui.exe" -Recurse | Select-Object -First 1
            if ($Found) { $SrcBin = $Found.FullName }
        }
    }

    if (-not $SrcBin -or -not (Test-Path $SrcBin)) {
        Write-Error "Binary not found at $SrcBin"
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
} finally {
    if ($TempDir -and (Test-Path $TempDir)) {
        Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $TempDir
    }
}
