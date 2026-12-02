# Hushpeer M4 real-internet test, friend's side (docs/testing/friend-internet-test.md, Phase 2).
# Run from the repository root in PowerShell:   .\tools\friend\run-friend.ps1 -LinkFile <file>
# <file> holds the single-use invite link the owner posted. Everything else is automatic:
# build, test (about 10 minutes), result.json, and deletion of the test data.
param(
    [Parameter(Mandatory = $true)][string]$LinkFile,
    [string]$Out = "result.json",
    [int]$N = 100
)
# "Continue", not "Stop": in Windows PowerShell 5.1, a native program's stderr (cargo's
# progress and warnings, hp-cli's status lines) becomes a terminating error under "Stop" when
# the output is captured. Failures are checked with $LASTEXITCODE instead.
$ErrorActionPreference = "Continue"

# Prerequisites: Rust (cargo); CMake and NASM (aws-lc-rs); Perl (the vendored OpenSSL of
# SQLCipher). See tools/friend/README.md.
foreach ($tool in @("cargo", "cmake", "nasm", "perl")) {
    if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) {
        Write-Host "Missing: $tool. See tools/friend/README.md (winget install Kitware.CMake NASM.NASM StrawberryPerl.StrawberryPerl)."
        exit 1
    }
}
if (-not (Test-Path $LinkFile)) {
    Write-Host "No link file: $LinkFile"
    exit 1
}

# Short target directory: some crates fail on Windows with long build paths.
$env:CARGO_TARGET_DIR = "C:\hpt"
Write-Host "Building hp-cli (release; the first build takes several minutes)..."
cargo build --release -p hp-cli
if ($LASTEXITCODE -ne 0) { Write-Host "Build failed."; exit 1 }
$exe = "C:\hpt\release\hp-cli.exe"

$data = Join-Path $env:TEMP ("hushpeer-friend-test-" + [guid]::NewGuid().ToString("N").Substring(0, 8))
Write-Host "Running the test. Windows may ask to allow hp-cli through the firewall: allow it."
& $exe friend-test --role friend --dir $data --link-file $LinkFile --out $Out --n $N
if ($LASTEXITCODE -ne 0) { Write-Host "hp-cli exited with code $LASTEXITCODE." }
if (-not (Test-Path $Out)) { Write-Host "No result file was written."; exit 1 }
Write-Host ""
Write-Host "Result ($Out):"
Get-Content $Out
Write-Host ""
Write-Host "The test data folder has been deleted. To remove the firewall rule afterwards (admin PowerShell):"
Write-Host "  Get-NetFirewallRule -PolicyStore PersistentStore -Direction Inbound | Where-Object { (`$_ | Get-NetFirewallApplicationFilter).Program -like 'C:\hpt\*' } | Remove-NetFirewallRule"
