# Gym test (M4): the phone on another network, unattended

The phone runs a Hushpeer node by itself while the owner is away (gym Wi-Fi or 4G). It talks to the PC at home over the internet path only: DHT presence, the race, then the PC's public IPv4 and UPnP-mapped port. This is the first run that crosses the internet (the home runs hairpin at the router). Results stay on the phone until it is back on USB.

1. **At home, phone on USB, same Wi-Fi** (about 2 min):
   `python -I tools/phone/gym/setup.py <PC hp-cli.exe> <work>/pc <serial> <Android hp-cli> [count=90] [interval_s=60]`
   - This pairs the two nodes over the LAN, installs the phone side in `/data/local/tmp/hp-gym`, and starts it under `setsid nohup`.
   - The phone sends `count` synthetic messages ("gym N"), one every `interval` s, starting after 60 s. It then waits 5 min and stops by itself.
2. **Right after, on the PC:** `python -I tools/phone/gym/pc-echo.py <PC hp-cli.exe> <work>`, left running. It answers each "gym N" with "echo N".
3. **The owner unplugs the phone and goes.** The phone must keep running, so no force-stop and no reboot.
4. **Back home, phone on USB:** `python -I tools/phone/gym/collect.py <serial> <work>`.
   - It pulls the logs, stops the phone side if it is still running, deletes `/data/local/tmp/hp-gym` and prints the summary.

**Privacy:**
- The logs hold timestamps, event names, the synthetic texts and the node trace (stages and counts only).
- No addresses or keys are logged.
- The test account's passphrase sits in plain text in `/data/local/tmp/hp-gym/pass` and is deleted with the directory.

**Machine changes** (record in `docs/handoff/cleanup.md`):
- the phone directory (removed by `collect.py`);
- UPnP mappings: the PC's and the phone's at home, and the gym network's if its router answers UPnP. Each is removed at a graceful stop, otherwise it expires after 2 h.

**Doze:**
- On the Galaxy S25 Ultra, `com.android.shell` (uid 2000, the adb shell process) is on the **system** Doze whitelist by default (`system,com.android.shell,2000`). So the phone side is Doze-exempt in every leg.
- `--doze-whitelist` (`dumpsys deviceidle whitelist +com.android.shell`) is a no-op there. `collect.py` still removes any *user* entry and checks it.
- A "with vs without" comparison is not possible this way on this phone.

**Stopping early:**
- `collect.py` creates `/data/local/tmp/hp-gym/stop`. The phone's sender then sends `Shutdown`, so `hp-cli` stops gracefully and removes its port mapping.
- `collect.py` finds the phone processes with `ps`, and deletes the directory only when none is left.

**Known limits:**
- The phone timestamps have 1 s resolution.
