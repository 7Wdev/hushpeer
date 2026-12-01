# Cleanup list — undo when testing is done

Every agent adds what it changed on the owner's machines here, and removes the entry once it is reverted.

## PC: Windows Firewall (inbound allow rules, created by the owner accepting prompts)

The owner accepted these Windows prompts. Each one created a TCP and a UDP rule. Recorded 2026-12-01:

- `spikes\quic-lan\target\release\quic-lan.exe`
- `target\release\hp-cli.exe`
- `target\release\examples\lan_test.exe` (implementor, M3 checkpoint 1; found in the firewall list on 2026-12-01, it was missing here)
- `target\release\hushpeer-desktop.exe`
- `target\release\build\hp-api\4537e7c02a7a58a5\out\headless-4537e7c02a7a58a5.exe`
- `target\release\build\hp-api\6f5065286da16263\out\headless-6f5065286da16263.exe`

Test binaries get a new hash each rebuild and may prompt again; re-list with the command below.

List them:

```powershell
Get-NetFirewallRule -PolicyStore PersistentStore -Direction Inbound | Where-Object { ($_ | Get-NetFirewallApplicationFilter).Program -like 'D:\git-repos\hushpeer\*' } | Select-Object Name, DisplayName
```

Remove them all (elevated PowerShell):

```powershell
Get-NetFirewallRule -PolicyStore PersistentStore -Direction Inbound | Where-Object { ($_ | Get-NetFirewallApplicationFilter).Program -like 'D:\git-repos\hushpeer\*' } | Remove-NetFirewallRule
```

## Phone (Galaxy S25 Ultra)

- Files under `/data/local/tmp/` (hp-cli, its data directories, and the logs). Each agent removes its own after each session. Check with `adb shell ls /data/local/tmp`.
  - Implementor, M3: `hp-cli-m3`, `lan_test-m3`, `hpm3-data/`, `hpw-*`. To be removed at the end of the phone runs.
- Stay awake (implementor, M3 Wi-Fi test): `svc power stayon true` during the run, so a doze does not stretch the outage. The test sets it back with `svc power stayon false`; if a run was interrupted, run that once (`adb shell svc power stayon false`).
- Wireless debugging: turned on by the owner. Turn it off when done.
- Notifications posted by `tools/live/say.sh` (tags `hushpeer-*`). They are harmless; dismiss them.

## Other

- `.live/` (the live feed log) is git-ignored and can be deleted.
