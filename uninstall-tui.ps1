# fastide-tui uninstaller for Windows
[CmdletBinding()]
param(
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA "Programs\fastide-tui")
)

$ErrorActionPreference = "Stop"

if (Test-Path $InstallDir) {
    Remove-Item -Recurse -Force $InstallDir
}

$UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
if ($UserPath) {
    $Filtered = ($UserPath -split ";") | Where-Object {
        $_ -ne "" -and ($_.TrimEnd("\") -ine $InstallDir.TrimEnd("\"))
    }
    [Environment]::SetEnvironmentVariable("Path", ($Filtered -join ";"), "User")
}

Write-Host "fastide-tui uninstalled." -ForegroundColor Green
