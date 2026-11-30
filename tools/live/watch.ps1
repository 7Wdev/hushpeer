# Opens a window that shows live progress from all sessions.
# Start it with: powershell -ExecutionPolicy Bypass -File tools\live\watch.ps1
$log = Join-Path $PSScriptRoot "..\..\.live\status.log"
New-Item -ItemType Directory -Force (Split-Path $log) | Out-Null
if (-not (Test-Path $log)) { New-Item -ItemType File $log | Out-Null }
$Host.UI.RawUI.WindowTitle = "Hushpeer - live progress"
Get-Content -Path $log -Tail 40 -Wait
