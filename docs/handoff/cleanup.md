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

- `C:\Program Files\Python314\python.exe` (implementor, M4 spike S1 IPv6 inbound test on port 47900, 2026-12-01). Two inbound **Allow** rules named "Python" exist (checked); the test listener is stopped and nothing listens on 47900. It is outside the repository, so the commands below do not list it; remove it with `Get-NetFirewallRule -PolicyStore PersistentStore -Direction Inbound | Where-Object { ($_ | Get-NetFirewallApplicationFilter).Program -like '*Python314\python.exe' } | Remove-NetFirewallRule` (elevated).

Test binaries get a new hash each rebuild and may prompt again; re-list with the command below.

List them:

```powershell
Get-NetFirewallRule -PolicyStore PersistentStore -Direction Inbound | Where-Object { ($_ | Get-NetFirewallApplicationFilter).Program -like 'D:\git-repos\hushpeer\*' } | Select-Object Name, DisplayName
```

Remove them all (elevated PowerShell):

```powershell
Get-NetFirewallRule -PolicyStore PersistentStore -Direction Inbound | Where-Object { ($_ | Get-NetFirewallApplicationFilter).Program -like 'D:\git-repos\hushpeer\*' } | Remove-NetFirewallRule
```

## Home router (10.0.0.138): port mappings

The M4 spike and tests create UDP port mappings (UPnP IGD, PCP or NAT-PMP) described `hushpeer-spike-s1` or `hushpeer-*`. Each run removes its own mapping and checks; anything left is listed here until it is gone.

- 2026-12-01, spike S1 `portmap`: one UPnP UDP mapping (port 55743 → 10.0.0.38:55743, lease 3600 s), removed by the same run. Listing afterwards: 0 `hushpeer` entries. Nothing outstanding. (NAT-PMP and PCP: no answer; nothing created.)
- 2026-12-01, after the ISP removed the CGNAT: spike `portmap` re-run: one UPnP UDP mapping (52287 → 10.0.0.38:52287, lease 3600 s), removed by the same run; 0 `hushpeer` entries left. Router external address 109.67.149.103 = the DHT reflexive address (no CGNAT). Nothing outstanding.

## PC: IPv6 on the Ethernet adapter

- Enabled by orch on 2026-12-01, with the owner's approval (M4: the PC as an IPv6 relay). It was disabled before. To revert, in an elevated PowerShell: `Disable-NetAdapterBinding -Name "Ethernet 2" -ComponentID ms_tcpip6`. The owner may prefer to keep it on, since it is the Windows default.

## Phone (Galaxy S25 Ultra)

- Files under `/data/local/tmp/` (hp-cli, its data directories, and the logs). Each agent removes its own after each session. Check with `adb shell ls /data/local/tmp`.
  - Implementor, M3: all removed on 2026-12-01 (`hp-cli-m3`, `lan_test-m3`, `hpm3-data/`, `hpw-*`, `hpsu-*`); checked with `ls`.
- Stay awake: the M3 Wi-Fi test set `svc power stayon true` during the run; restored to 0 (the value before) on 2026-12-01 and checked with `settings get global stay_on_while_plugged_in`.
- Wireless debugging: turned on by the owner. Turn it off when done.
- Wi-Fi and Samsung "auto turn on Wi-Fi": switched off by the implementor during spike S1 on 2026-12-01, then **restored on the owner's instruction** the same day (`wifi_on` 1, `auto_wifi` 1, both checked). No phone network toggles without asking the orchestrator first.
- M4 files under `/data/local/tmp/`: `dht-punch-s1` (spike S1), removed on 2026-12-01 (checked with `ls`).
- **Checked again before the phone left (2026-12-01):** only files that are not ours remain in `/data/local/tmp`; `wifi_on` 1, `auto_wifi` 1, `stay_on_while_plugged_in` 0.
- Notifications posted by `tools/live/say.sh` (tags `hushpeer-*`). They are harmless; dismiss them.

## Other

- `.live/` (the live feed log) is git-ignored and can be deleted.
