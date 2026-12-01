"""M4 gym test, step 2 (PC, at home): run the PC node on the internet path and answer every
"gym N" message from the phone with "echo N". Logs link changes, receptions and echoes with
timestamps to <work>/pc-events.log, and the node trace to <work>/pc-trace.log.

Usage: pc-echo.py <pc hp-cli.exe> <work dir containing gym.json> [max_minutes]
Stops (gracefully: its port mapping is removed) when the phone's last message has been echoed
and 10 minutes have passed, after max_minutes, or on Ctrl+C.
"""
import json, os, subprocess, sys, threading, time

pc_exe, work = sys.argv[1], sys.argv[2]
deadline = time.time() + float(sys.argv[3]) * 60 if len(sys.argv) > 3 else float("inf")
g = json.load(open(os.path.join(work, "gym.json")))
env = dict(os.environ, HP_NODE_TRACE="1")
err = open(os.path.join(work, "pc-trace.log"), "a", encoding="utf-8")
log = open(os.path.join(work, "pc-events.log"), "a", encoding="utf-8")
p = subprocess.Popen([pc_exe, "run", "--passphrase-stdin", "--dir", g["dir"], "--internet", "--no-discovery"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=err, text=True, encoding="utf-8", env=env)
p.stdin.write(g["pass"] + "\n"); p.stdin.flush()
lock = threading.Lock()


def send(o):
    with lock:
        p.stdin.write(json.dumps(o) + "\n"); p.stdin.flush()


last = None
seen = set()
try:
    for line in p.stdout:
        if not line.startswith("{"):
            continue
        try:
            v = json.loads(line)
        except ValueError:
            continue
        t = time.time()
        ev = v.get("ev")
        if ev in ("LinkStateChanged", "Started", "Stopped"):
            log.write(f"{t:.3f} {json.dumps(v)}\n"); log.flush()
        if ev == "MessageReceived" and v["item"]["text"].startswith("gym "):
            n = v["item"]["text"].split()[1]
            log.write(f"{t:.3f} RECV {n}\n"); log.flush()
            if n not in seen:
                seen.add(n)
                send({"cmd": "SendText", "conv": g["conv"], "text": f"echo {n}"})
                log.write(f"{time.time():.3f} ECHO {n}\n"); log.flush()
            if int(n) == g["count"] - 1:
                last = t
        if (last and time.time() > last + 600) or time.time() > deadline:
            break
except KeyboardInterrupt:
    pass
send({"cmd": "Shutdown"})
try:
    p.wait(timeout=30)
except subprocess.TimeoutExpired:
    p.kill()
print(f"received {len(seen)} of {g['count']} phone messages; log in {work}")
