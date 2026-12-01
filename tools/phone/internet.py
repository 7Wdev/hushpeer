"""M4 C2: two hp-cli nodes reach each other over the internet path only ("no LAN shortcut").

Phase 1: the two nodes become contacts over a direct link (loopback for two PC nodes; mDNS for
PC <-> phone). Phase 2: both restart with --internet --no-discovery and no --peer, so the only
way to meet is DHT presence -> the race -> public IPv4 and the UPnP-mapped port. Behind one home
router this HAIRPINS at the router; it does not cross the internet. Then n messages each way.

Usage:
  internet.py <pc hp-cli.exe> <work dir> pc <n>                       two nodes on this PC
  internet.py <pc hp-cli.exe> <work dir> <adb serial> <n> <phone bin>   PC <-> phone

Env: EXTRA (phase-2 flags added to both nodes, e.g. "--no-portmap" to leave only the knock);
TRACE_DIR (default: the work dir) receives a.trace and b.trace (HP_NODE_TRACE: stages and
counts only). Port mappings are removed by each node at shutdown ("net: Unmapped" in the traces).
"""
import json, os, queue, subprocess, sys, threading, time

pc_exe, work, mode, n = sys.argv[1], sys.argv[2], sys.argv[3], int(sys.argv[4])
ph_bin = sys.argv[5] if mode != "pc" else None
env = dict(os.environ, MSYS_NO_PATHCONV="1", HP_NODE_TRACE="1")
trace_dir = os.environ.get("TRACE_DIR", work)
PH_DIR = "/data/local/tmp/hp-internet-data"
os.makedirs(work, exist_ok=True)
t0 = time.time()


def log(s):
    print(f"{time.time()-t0:7.1f}s  {s}", flush=True)


class Node:
    def __init__(self, name, argv, tag):
        self.name = name
        err = open(f"{trace_dir}/{name}-{tag}.trace", "w", encoding="utf-8")
        self.p = subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=err, text=True, encoding="utf-8", env=env)
        self.q = queue.Queue()
        threading.Thread(target=self._read, daemon=True).start()
        self.p.stdin.write(f"{name} internet test passphrase\n"); self.p.stdin.flush()

    def _read(self):
        for line in self.p.stdout:
            line = line.strip()
            if line.startswith("{"):
                try:
                    self.q.put((time.time(), json.loads(line)))
                except ValueError:
                    pass

    def send(self, o):
        self.p.stdin.write(json.dumps(o) + "\n"); self.p.stdin.flush()

    def wait(self, ev, secs, pred=lambda v: True):
        end = time.time() + secs
        while time.time() < end:
            try:
                t, v = self.q.get(timeout=max(0.01, end - time.time()))
            except queue.Empty:
                break
            if v.get("ev") == ev and pred(v):
                return v
        raise SystemExit(f"{self.name}: timeout waiting for {ev}")

    def stop(self):
        self.send({"cmd": "Shutdown"})
        try:
            self.wait("Stopped", 30)
        except SystemExit as e:
            log(str(e))
        try:
            self.p.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.p.kill()


def argv(name, extra):
    if mode == "pc" or name == "a":
        return [pc_exe, "run", "--passphrase-stdin", "--dir", f"{work}/{name}"] + extra
    return ["adb", "-s", mode, "shell", f"HP_NODE_TRACE=1 {ph_bin} run --passphrase-stdin --dir {PH_DIR} " + " ".join(extra)]


if mode != "pc":
    subprocess.run(["adb", "-s", mode, "shell", f"rm -rf {PH_DIR}"], env=env)

# phase 1: contact over a direct link, or (INVITE_NET=1) over the internet only: a single-use
# invite found through its invite_knock on the DHT (M4 §6.2)
inet_invite = os.environ.get("INVITE_NET") == "1"
if inet_invite:
    a = Node("a", argv("a", ["--no-discovery", "--internet"]), "p1")
    b = Node("b", argv("b", ["--no-discovery", "--internet"]), "p1")
elif mode == "pc":
    a = Node("a", argv("a", ["--no-discovery", "--port", "47511"]), "p1")
    b = Node("b", argv("b", ["--no-discovery", "--port", "47512", "--peer", "127.0.0.1:47511"]), "p1")
else:
    a = Node("a", argv("a", []), "p1")
    b = Node("b", argv("b", []), "p1")
a.wait("Started", 30); b.wait("Started", 60)
a.send({"cmd": "CreateAccount", "display_name": "A"}); b.send({"cmd": "CreateAccount", "display_name": "B"})
a.wait("AccountReady", 60); b.wait("AccountReady", 120)
a.send({"cmd": "CreateInvite", "reusable": False})
link = a.wait("InviteCreated", 30)["link"]
b.send({"cmd": "OpenInvite", "link": link})
tj = time.time()
cb = b.wait("ContactAdded", 300)["conv"]
ca = a.wait("ContactAdded", 300)["conv"]
log(f"phase 1: contact made {'over the internet (invite knock)' if inet_invite else 'over a direct link'}, {time.time()-tj:.1f} s after OpenInvite")
time.sleep(10)  # let the address key sets and manifests arrive (the joiner gets the manifest last)
a.stop(); b.stop()
log("phase 1: both stopped")

# phase 2: internet only
tr = time.time()
extra = os.environ.get("EXTRA", "").split()
a = Node("a", argv("a", ["--no-discovery", "--internet"] + extra), "p2")
b = Node("b", argv("b", ["--no-discovery", "--internet"] + extra), "p2")
a.wait("Started", 30); b.wait("Started", 60)
log("phase 2: both started with --internet --no-discovery")
up = lambda v: v.get("lan_links", 0) >= 1
try:
    a.wait("LinkStateChanged", 240, up)
    log(f"phase 2: A has a link {time.time()-tr:.1f} s after the restart")
    b.wait("LinkStateChanged", 60, up)
    log(f"phase 2: B has a link {time.time()-tr:.1f} s after the restart")
except SystemExit as e:
    log(f"phase 2: NO LINK: {e}")
    a.stop(); b.stop()
    if mode != "pc":
        subprocess.run(["adb", "-s", mode, "shell", f"rm -rf {PH_DIR}"], env=env)
    sys.exit(1)


def burst(src, dst, conv, label):
    sent_at, got, dups = {}, {}, 0
    for i in range(n):
        text = f"{label} {i:03d}"
        sent_at[text] = time.time()
        src.send({"cmd": "SendText", "conv": conv, "text": text})
        time.sleep(0.05)
    end = time.time() + 300
    while time.time() < end and len(got) < n:
        try:
            t, v = dst.q.get(timeout=0.2)
        except queue.Empty:
            continue
        if v.get("ev") == "MessageReceived" and v["item"]["text"] in sent_at:
            if v["item"]["text"] in got:
                dups += 1
            got[v["item"]["text"]] = t - sent_at[v["item"]["text"]]
    lat = sorted(got.values())
    p = lambda q: lat[min(len(lat) - 1, int(q * len(lat)))] if lat else float("nan")
    log(f"{label}: received {len(got)}/{n}, duplicates {dups}, latency p50 {p(0.5):.2f} s p95 {p(0.95):.2f} s max {p(1.0):.2f} s")
    return len(got), dups


r1 = burst(a, b, ca, "a->b")
r2 = burst(b, a, cb, "b->a")
a.stop(); b.stop()
if mode != "pc":
    subprocess.run(["adb", "-s", mode, "shell", f"rm -rf {PH_DIR}"], env=env)
log(f"RESULT a->b {r1}, b->a {r2}")
