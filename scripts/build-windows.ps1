Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

. "$PSScriptRoot\env.ps1"
Set-Location (Split-Path $PSScriptRoot -Parent)

cargo build --release -p pulse-desktop
$exe = Get-Item "target\release\pulse-desktop.exe"
"{0:N2} MB ({1:N0} bytes) -> {2}" -f ($exe.Length / 1MB), $exe.Length, $exe.FullName
