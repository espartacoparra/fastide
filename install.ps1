# fastIde installer for Windows (PowerShell 5.1+ / PowerShell 7+)
# Installs precompiled binaries from GitHub Releases by default (no Rust/Cargo needed).
#
# Usage:
#   .\install.ps1                    # Download latest precompiled release and install to %LOCALAPPDATA%\Programs\fastIde
#   .\install.ps1 -Version v0.1.0    # Download a specific release tag
#   .\install.ps1 -DesktopShortcut   # Also create a Desktop shortcut
#   .\install.ps1 -FromSource        # Build release binary locally with Cargo and install
#   .\install.ps1 -DebugBuild        # Build debug binary locally (implies -FromSource)
#   .\install.ps1 -SkipBuild         # Install already-built local target binary (implies -FromSource)

[CmdletBinding()]
param(
    [string]$Version = "latest",
    [string]$Repo = $(if ($env:FASTIDE_REPO) { $env:FASTIDE_REPO } else { "espartacoparra/fastide" }),
    [switch]$FromSource,
    [switch]$DebugBuild,
    [switch]$SkipBuild,
    [switch]$DesktopShortcut,
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA "Programs\fastIde")
)

$ErrorActionPreference = "Stop"
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

if ($DebugBuild -or $SkipBuild) {
    $FromSource = $true
}

$TempDir = $null
$SrcBin = $null
$SrcIcon = $null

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
                    Write-Error "Rust/Cargo is not installed. Run .\install.ps1 without -FromSource to install the precompiled release, or install Rust from https://rustup.rs."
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
        $SrcIcon = Join-Path $RepoRoot "crates\app\assets\fastide.ico"
    } else {
        $Arch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture
        if ($Arch -and ($Arch.ToString() -ne "X64")) {
            throw "No precompiled Windows binary available for architecture '$Arch'. Clone the repository and run .\install.ps1 -FromSource instead."
        }

        $Archive = "fastide-windows-x86_64.zip"
        $BaseUrl = if ($Version -eq "latest") {
            "https://github.com/$Repo/releases/latest/download"
        } else {
            "https://github.com/$Repo/releases/download/$Version"
        }

        $TempDir = Join-Path ([System.IO.Path]::GetTempPath()) ("fastide-install-" + [System.Guid]::NewGuid().ToString("N"))
        New-Item -ItemType Directory -Force -Path $TempDir | Out-Null

        $ArchivePath = Join-Path $TempDir $Archive
        $SumsPath = Join-Path $TempDir "SHA256SUMS.txt"
        $ExtractDir = Join-Path $TempDir "extract"

        Write-Host "==> Downloading fastIde ($Version, windows-x86_64) from $Repo..." -ForegroundColor Cyan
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

        $SrcBin = Join-Path $ExtractDir "fastide.exe"
        if (-not (Test-Path $SrcBin)) {
            $Found = Get-ChildItem -Path $ExtractDir -Filter "fastide.exe" -Recurse | Select-Object -First 1
            if ($Found) { $SrcBin = $Found.FullName }
        }
        $SrcIcon = Join-Path $ExtractDir "fastide.ico"
        if (-not (Test-Path $SrcIcon)) {
            $FoundIcon = Get-ChildItem -Path $ExtractDir -Filter "fastide.ico" -Recurse | Select-Object -First 1
            if ($FoundIcon) { $SrcIcon = $FoundIcon.FullName }
        }
    }

    if (-not $SrcBin -or -not (Test-Path $SrcBin)) {
        Write-Error "Binary not found at $SrcBin"
        exit 1
    }

    Write-Host "==> Installing binary to $InstallDir..." -ForegroundColor Cyan
    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    $DestBin = Join-Path $InstallDir "fastide.exe"
    Copy-Item -Force $SrcBin $DestBin

    $DestIcon = Join-Path $InstallDir "fastide.ico"
    if ($SrcIcon -and (Test-Path $SrcIcon)) {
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
} finally {
    if ($TempDir -and (Test-Path $TempDir)) {
        Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $TempDir
    }
}
