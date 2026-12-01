"""M4 gym test, step 3 (phone back on USB): pull the phone's logs, stop the phone side if it still
runs, delete /data/local/tmp/hp-gym, and summarise both sides.

Usage: collect.py <adb serial> <work dir>

Summary: link up/down periods seen by the phone and by the PC; per message, phone send ->
PC reception, and PC echo -> phone reception; how many were delivered; how many reflexive-
address changes (network changes) the phone saw; whether its port mappings were removed.
"""
import json, os, re, subprocess, sys, time

serial, work = sys.argv[1], sys.argv[2]
env = dict(os.environ, MSYS_NO_PATHCONV="1")
D = "/data/local/tmp/hp-gym"


def adb(*a):
    return subprocess.run(["adb", "-s", serial, *a], env=env, capture_output=True, text=True)


def running():
    """PIDs of the phone side (the script, its sender subshell, hp-cli), found with ps: the pid
    file proved unreliable (a dry run deleted the directory under a running node)."""
    out = adb("shell", "ps -A -o PID,ARGS").stdout
    return [l.split()[0] for l in out.splitlines() if (f"{D}/run-phone.sh" in l or f"{D}/hp-cli" in l or "hp-gym/data" in l) and "ps -A" not in l]


def scripts():
    out = adb("shell", "ps -A -o PID,ARGS").stdout
    return [l.split()[0] for l in out.splitlines() if f"{D}/run-phone.sh" in l]


if running():
    # graceful: the stop file makes the sender send Shutdown (run-phone.sh); hp-cli stops and
    # removes its port mapping while its output is still read. Forced only after 40 s.
    print(f"phone side still running ({len(running())} processes); stopping it")
    adb("shell", f"touch {D}/stop")
    for _ in range(40):
        if not running():
            break
        time.sleep(1)
    else:
        print("hp-cli did not stop in 30 s; killed (its port mapping expires within 2 h)")
        adb("shell", "kill -9 " + " ".join(running()))
        time.sleep(1)
if running():
    sys.exit("phone side still running; directory NOT deleted")
for f in ("events.log", "trace.log"):
    adb("pull", f"{D}/{f}", os.path.join(work, f"phone-{f}"))
adb("shell", f"rm -rf {D}")
# the Doze whitelist entry (setup.py --doze-whitelist) is removed in any case, and checked
adb("shell", "dumpsys deviceidle whitelist -com.android.shell")
wl = adb("shell", "dumpsys deviceidle whitelist").stdout
# only a user entry is ours: on the S25 the shell is on the system whitelist by default
# ("system,com.android.shell,2000" and "system-excidle,..."), which stays
print(f"Doze whitelist: user entry for com.android.shell {'STILL PRESENT' if 'user,com.android.shell' in wl else 'absent (clean)'}")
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
print(f"phone -> PC delay: p50 {pct(up, 0.5):.0f} s, p95 {pct(up, 0.95):.0f} s, max {max(up) if up else float('nan'):.0f} s (phone clock vs PC clock: includes their skew; 1 s resolution)")
print(f"round trip (send -> echo received, phone clock only): p50 {pct(rt, 0.5):.0f} s, p95 {pct(rt, 0.95):.0f} s")
print(f"phone link-count changes: {len(links_ph)}; first link at +{links_ph[0][0] - min(sent.values(), default=links_ph[0][0]) if links_ph else 'never'} s from the first send")
tr = open(os.path.join(work, "phone-trace.log"), encoding="utf-8", errors="replace").read()
for k in ("NetworkChanged", "Reflexive", "Mapped { ok: true", "Mapped { ok: false", "unmapped ok", "unmapped FAILED", "Looked { found: true", "Looked { found: false", "Dialed { tier: MappedUnverified, ok: true", "Accepted", "TimedOut"):
    print(f"phone trace: {k}: {tr.count(k)}")
