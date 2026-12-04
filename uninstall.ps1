# fastIde uninstaller for Windows
[CmdletBinding()]
param(
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA "Programs\fastIde")
)

$ErrorActionPreference = "Stop"

if (Test-Path $InstallDir) {
    Remove-Item -Recurse -Force $InstallDir
}

$StartMenuShortcut = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\fastIde.lnk"
if (Test-Path $StartMenuShortcut) {
    Remove-Item -Force $StartMenuShortcut
}

$DesktopShortcut = Join-Path ([Environment]::GetFolderPath("Desktop")) "fastIde.lnk"
if (Test-Path $DesktopShortcut) {
    Remove-Item -Force $DesktopShortcut
}

$UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
if ($UserPath) {
    $Filtered = ($UserPath -split ";") | Where-Object {
        $_ -ne "" -and ($_.TrimEnd("\") -ine $InstallDir.TrimEnd("\"))
    }
    [Environment]::SetEnvironmentVariable("Path", ($Filtered -join ";"), "User")
}

Write-Host "fastIde uninstalled." -ForegroundColor Green
