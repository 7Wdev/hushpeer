"""M4 gym test, step 3 (phone back on USB): pull the phone's logs, stop the phone side if it still
runs, delete /data/local/tmp/hp-gym, and summarise both sides.

Usage: collect.py <adb serial> <work dir>

Summary: link up/down periods seen by the phone and by the PC; per message, phone send ->
PC reception, and PC echo -> phone reception; how many were delivered; how many reflexive-
address changes (network changes) the phone saw; whether its port mappings were removed.
"""
import json, os, re, subprocess, sys

serial, work = sys.argv[1], sys.argv[2]
env = dict(os.environ, MSYS_NO_PATHCONV="1")
D = "/data/local/tmp/hp-gym"


def adb(*a):
    return subprocess.run(["adb", "-s", serial, *a], env=env, capture_output=True, text=True)


pid = adb("shell", f"cat {D}/pid 2>/dev/null").stdout.strip()
if pid:
    print(f"phone side still running (pid {pid}); stopping it")
    adb("shell", f"pkill -f '{D}/hp-cli' ; kill {pid}")
for f in ("events.log", "trace.log"):
    adb("pull", f"{D}/{f}", os.path.join(work, f"phone-{f}"))
adb("shell", f"rm -rf {D}")
# the Doze whitelist entry (setup.py --doze-whitelist) is removed in any case, and checked
adb("shell", "dumpsys deviceidle whitelist -com.android.shell")
wl = adb("shell", "dumpsys deviceidle whitelist").stdout
print(f"Doze whitelist: com.android.shell {'STILL LISTED' if 'com.android.shell' in wl else 'not listed (clean)'}")
left = adb("shell", f"ls {D} 2>&1").stdout.strip()
print(f"phone cleaned: {D} {'removed' if 'No such file' in left else 'STILL PRESENT: ' + left}")

g = json.load(open(os.path.join(work, "gym.json")))
print(f"leg ran with the Doze whitelist: {g.get('doze_whitelist', False)}")
sent, got_echo, links_ph = {}, {}, []
for line in open(os.path.join(work, "phone-events.log"), encoding="utf-8", errors="replace"):
    ts, _, js = line.partition(" ")
    try:
        v = json.loads(js)
    except ValueError:
        continue
    t = int(ts)
    if v.get("ev") == "MessageChanged" and v["item"].get("from_me") and v["item"]["text"].startswith("gym "):
        sent.setdefault(v["item"]["text"].split()[1], t)
    if v.get("ev") == "MessageReceived" and v["item"]["text"].startswith("echo "):
        got_echo.setdefault(v["item"]["text"].split()[1], t)
    if v.get("ev") == "LinkStateChanged":
        links_ph.append((t, v.get("lan_links", 0)))
recv_pc = {}
for line in open(os.path.join(work, "pc-events.log"), encoding="utf-8"):
    m = re.match(r"([\d.]+) RECV (\d+)", line)
    if m:
        recv_pc.setdefault(m.group(2), float(m.group(1)))
up = [recv_pc[n] - sent[n] for n in sent if n in recv_pc]
rt = [got_echo[n] - sent[n] for n in sent if n in got_echo]
pct = lambda v, q: sorted(v)[min(len(v) - 1, int(q * len(v)))] if v else float("nan")
print(f"phone sent {len(sent)} of {g['count']}; PC received {len(recv_pc)}; echoes back at the phone {len(got_echo)}")
print(f"phone -> PC delay: p50 {pct(up, 0.5):.0f} s, p95 {pct(up, 0.95):.0f} s, max {max(up) if up else float('nan'):.0f} s (1 s clock resolution on the phone)")
print(f"round trip (send -> echo received): p50 {pct(rt, 0.5):.0f} s, p95 {pct(rt, 0.95):.0f} s")
print(f"phone link-count changes: {len(links_ph)}; first link at +{links_ph[0][0] - min(sent.values(), default=links_ph[0][0]) if links_ph else 'never'} s from the first send")
tr = open(os.path.join(work, "phone-trace.log"), encoding="utf-8", errors="replace").read()
for k in ("NetworkChanged", "Reflexive", "Mapped { ok: true", "Mapped { ok: false", "unmapped ok", "unmapped FAILED", "Looked { found: true", "Looked { found: false", "Dialed { tier: MappedUnverified, ok: true", "Accepted", "TimedOut"):
    print(f"phone trace: {k}: {tr.count(k)}")
