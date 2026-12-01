"""PC hp-cli <-> phone hp-cli over the LAN (mDNS): contact, then n messages each way.
Reports receipt, delivered state, duplicates, graph order and latency p50/p95 per direction.
(M3 acceptance driver; M4 uses it for the refusal-signal before/after p95.)

Usage: pcphone.py <pc hp-cli.exe> <pc data dir> <adb serial> <n> <phone hp-cli path>
Env: TRACE_DIR (default .) receives pc.trace and phone.trace (HP_NODE_TRACE on both sides;
counts and stages only). The phone's data directory is removed before and after the run.
"""
import json, os, subprocess, sys, threading, queue, time

pc_exe, pc_dir, serial, n, ph_bin = sys.argv[1], sys.argv[2], sys.argv[3], int(sys.argv[4]), sys.argv[5]
env = dict(os.environ, MSYS_NO_PATHCONV="1", HP_NODE_TRACE="1")
PH_DIR = "/data/local/tmp/hp-pcphone-data"


class Node:
    def __init__(self, name, argv):
        self.name = name
        err = open(os.environ.get("TRACE_DIR", ".") + f"/{name}.trace", "w", encoding="utf-8")
        self.p = subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=err, text=True, encoding="utf-8", env=env)
        self.q = queue.Queue()
        threading.Thread(target=self._read, daemon=True).start()
        self.p.stdin.write(f"{name} acceptance passphrase\n"); self.p.stdin.flush()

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

    def wait(self, ev, secs, pred=lambda v: True, sink=None):
        end = time.time() + secs
        while time.time() < end:
            try:
                t, v = self.q.get(timeout=max(0.01, end - time.time()))
            except queue.Empty:
                break
            if sink is not None:
                sink.append((t, v))
            if v.get("ev") == ev and pred(v):
                return v
        raise SystemExit(f"{self.name}: timeout waiting for {ev}")


t0 = time.time()
def log(s):
    print(f"{time.time()-t0:7.1f}s  {s}", flush=True)

subprocess.run(["adb", "-s", serial, "shell", f"rm -rf {PH_DIR}"], env=env)
pc = Node("pc", [pc_exe, "run", "--passphrase-stdin", "--dir", pc_dir])
ph = Node("phone", ["adb", "-s", serial, "shell", f"HP_NODE_TRACE=1 {ph_bin} run --passphrase-stdin --dir {PH_DIR}"])
pc.wait("Started", 30); ph.wait("Started", 60)
pc.send({"cmd": "CreateAccount", "display_name": "PC"}); ph.send({"cmd": "CreateAccount", "display_name": "Phone"})
pc.wait("AccountReady", 60); ph.wait("AccountReady", 120)
log("accounts ready")
pc.send({"cmd": "CreateInvite", "reusable": False})
link = pc.wait("InviteCreated", 30)["link"]
tc = time.time()
ph.send({"cmd": "OpenInvite", "link": link})
cph = ph.wait("ContactAdded", 300)["conv"]
cpc = pc.wait("ContactAdded", 300)["conv"]
log(f"contact made in {time.time()-tc:.1f} s")


def burst(src, dst, conv, label):
    """n messages src -> dst; returns per-message latency and the final states at src."""
    sent_at, ids, got, states, dups = {}, {}, {}, {}, []
    src_sink, dst_sink = [], []
    for i in range(n):
        text = f"{label} {i:03d}"
        sent_at[text] = time.time()
        src.send({"cmd": "SendText", "conv": conv, "text": text})
        time.sleep(0.05)
    end = time.time() + 600
    while time.time() < end and (len(got) < n or sum(1 for s in states.values() if s in ("delivered", "read")) < n):
        for node, sink in ((src, src_sink), (dst, dst_sink)):
            try:
                t, v = node.q.get(timeout=0.05)
            except queue.Empty:
                continue
            ev = v.get("ev")
            if node is dst and ev == "MessageReceived" and v["item"]["text"] in sent_at:
                if v["item"]["text"] in got:
                    dups.append(v["item"]["text"])
                got[v["item"]["text"]] = t - sent_at[v["item"]["text"]]
            if node is src and ev == "MessageChanged" and v["item"]["from_me"] and v["item"]["text"] in sent_at:
                ids[v["item"]["id"]] = v["item"]["text"]
            if node is src and ev == "MessageStateChanged" and v["id"] in ids:
                states[v["id"]] = v["state"]
    lat = sorted(got.values())
    texts = [int(t.split()[-1]) for t, _ in sorted(got.items(), key=lambda kv: kv[1])]
    delivered = sum(1 for s in states.values() if s in ("delivered", "read"))
    p = lambda q: lat[min(len(lat) - 1, int(q * len(lat)))] if lat else float("nan")
    log(f"{label}: received {len(got)}/{n}, delivered state {delivered}/{n}, latency p50 {p(0.5):.2f} s p95 {p(0.95):.2f} s max {p(1.0):.2f} s")
    log(f"{label}: duplicate receptions {len(dups)}")
    return len(got), delivered, len(dups)


def order(node, conv, label):
    """The conversation's graph order of the burst's messages, as stored at `node`."""
    node.send({"cmd": "LoadMessages", "conv": conv, "limit": 1000})
    items = node.wait("Messages", 30)["items"]
    seq = [int(i["text"].split()[-1]) for i in items if i["text"].startswith(label + " ")]
    ok = seq == list(range(n))
    log(f"ORDERLINE {label} order at {node.name}: {len(seq)} items, in send order: {ok} {seq if not ok else ''}" + ("" if ok else f" first diff at {next((k for k, x in enumerate(seq) if x != k), None)}"))
    return ok


r1 = burst(pc, ph, cpc, "pc->phone")
r2 = burst(ph, pc, cph, "phone->pc")
o = [order(pc, cpc, "pc->phone"), order(ph, cph, "pc->phone"), order(pc, cpc, "phone->pc"), order(ph, cph, "phone->pc")]
log(f"ORDER all in send order on both sides: {all(o)}")
pc.send({"cmd": "Stats"}); ph.send({"cmd": "Stats"})
log(f"stats pc {pc.wait('Stats', 10)}")
log(f"stats phone {ph.wait('Stats', 10)}")
pc.send({"cmd": "Shutdown"}); ph.send({"cmd": "Shutdown"})
try:
    pc.wait("Stopped", 30); ph.wait("Stopped", 30)
except SystemExit as e:
    log(str(e))
subprocess.run(["adb", "-s", serial, "shell", f"rm -rf {PH_DIR}"], env=env)
log(f"RESULT pc->phone {r1}, phone->pc {r2}")
