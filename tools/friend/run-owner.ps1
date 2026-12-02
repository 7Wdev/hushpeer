# Hushpeer M4 real-internet test, owner's side (docs/testing/friend-internet-test.md, Phase 2).
# Run on the owner's PC from the repository root:   .\tools\friend\run-owner.ps1
# It creates a test account and a single-use invite, writes the link to owner-link.txt (post it
# to the friend), and answers the friend's test until the friend's re-link messages are done
# (or MaxMinutes). Result: owner-result.json. Its UPnP mapping is removed at the end.
param(
    [string]$Exe = "target\release\hp-cli.exe",
    [string]$LinkFile = "owner-link.txt",
    [string]$Out = "owner-result.json",
    [int]$N = 100,
    [int]$MaxMinutes = 120
)
# "Continue", not "Stop": see run-friend.ps1 (PowerShell 5.1 and native stderr).
$ErrorActionPreference = "Continue"
if (-not (Test-Path $Exe)) {
    Write-Host "Build first: cargo build --release -p hp-cli"
    exit 1
}
$data = Join-Path $env:TEMP ("hushpeer-owner-test-" + [guid]::NewGuid().ToString("N").Substring(0, 8))
Write-Host "Owner side running; the invite link will be in $LinkFile within about 10 s."
& $Exe friend-test --role owner --dir $data --link-file $LinkFile --out $Out --n $N --max-minutes $MaxMinutes
if ($LASTEXITCODE -ne 0) { Write-Host "hp-cli exited with code $LASTEXITCODE." }
if (Test-Path $Out) { Get-Content $Out } else { Write-Host "No result file was written." }
Remove-Item -Recurse -Force $data -ErrorAction SilentlyContinue
Write-Host "Owner test data deleted."
