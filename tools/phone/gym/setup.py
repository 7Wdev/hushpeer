"""M4 gym test, step 1 (at home, phone on USB): pair a PC node and a phone node over the LAN,
then install and start the self-running phone side (run-phone.sh, under setsid nohup).

Usage: setup.py <pc hp-cli.exe> <pc data dir> <adb serial> <phone hp-cli (local file)> [count] [interval_s] [--doze-whitelist]

--doze-whitelist: exempt the shell package (uid 2000, the adb shell process) from Doze with
`dumpsys deviceidle whitelist +com.android.shell`; collect.py removes it again. On the S25 the
shell is already on the SYSTEM whitelist (`system,com.android.shell,2000`), so this is a no-op
there and the shell process is Doze-exempt in every leg.

Writes <pc data dir>/../gym.json (the PC's conversation id, for pc-echo.py). The phone keeps
running after it is unplugged; start pc-echo.py right after this.
The phone directory is /data/local/tmp/hp-gym (removed by collect.py). Test account only: its
passphrase is stored there in plain text for the script, and deleted with the directory.
"""
import json, os, queue, secrets, subprocess, sys, threading, time

doze = "--doze-whitelist" in sys.argv
argv = [a for a in sys.argv if a != "--doze-whitelist"]
pc_exe, pc_dir, serial, ph_local = argv[1], argv[2], argv[3], argv[4]
count = int(argv[5]) if len(argv) > 5 else 90
interval = int(argv[6]) if len(argv) > 6 else 60
env = dict(os.environ, MSYS_NO_PATHCONV="1")
D = "/data/local/tmp/hp-gym"
here = os.path.dirname(os.path.abspath(__file__))
pc_pass = "gym pc " + secrets.token_hex(8)
ph_pass = "gym phone " + secrets.token_hex(8)


def adb(*a, check=True):
    return subprocess.run(["adb", "-s", serial, *a], env=env, check=check, capture_output=True, text=True)


class Node:
    def __init__(self, name, argv, passphrase):
        self.name = name
        self.p = subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, encoding="utf-8", env=env)
        self.q = queue.Queue()
        threading.Thread(target=self._read, daemon=True).start()
        self.p.stdin.write(passphrase + "\n"); self.p.stdin.flush()

    def _read(self):
        for line in self.p.stdout:
            if line.startswith("{"):
                try:
                    self.q.put(json.loads(line))
                except ValueError:
                    pass

    def send(self, o):
        self.p.stdin.write(json.dumps(o) + "\n"); self.p.stdin.flush()

    def wait(self, ev, secs):
        end = time.time() + secs
        while time.time() < end:
            try:
                v = self.q.get(timeout=max(0.01, end - time.time()))
            except queue.Empty:
                break
            if v.get("ev") == ev:
                return v
        raise SystemExit(f"{self.name}: timeout waiting for {ev}")

    def stop(self):
        self.send({"cmd": "Shutdown"})
        try:
            self.wait("Stopped", 30)
        except SystemExit:
            pass
        self.p.wait(timeout=10)


adb("shell", f"rm -rf {D} && mkdir -p {D}")
adb("push", ph_local, f"{D}/hp-cli")
adb("push", os.path.join(here, "run-phone.sh"), f"{D}/run-phone.sh")
adb("shell", f"chmod 755 {D}/hp-cli {D}/run-phone.sh")
# only the parent: the node creates its own data directory (an existing one is refused)
os.makedirs(os.path.dirname(os.path.abspath(pc_dir)), exist_ok=True)
pc = Node("pc", [pc_exe, "run", "--passphrase-stdin", "--dir", pc_dir], pc_pass)
ph = Node("phone", ["adb", "-s", serial, "shell", f"{D}/hp-cli run --passphrase-stdin --dir {D}/data"], ph_pass)
pc.wait("Started", 30); ph.wait("Started", 60)
pc.send({"cmd": "CreateAccount", "display_name": "Gym PC"}); ph.send({"cmd": "CreateAccount", "display_name": "Gym phone"})
pc.wait("AccountReady", 60); ph.wait("AccountReady", 120)
pc.send({"cmd": "CreateInvite", "reusable": False})
link = pc.wait("InviteCreated", 30)["link"]
ph.send({"cmd": "OpenInvite", "link": link})
conv_ph = ph.wait("ContactAdded", 300)["conv"]
conv_pc = pc.wait("ContactAdded", 300)["conv"]
print("paired over the LAN", flush=True)
time.sleep(3)
pc.stop(); ph.stop()
cfg = f"CONV={conv_ph}\nCOUNT={count}\nINTERVAL={interval}\n"
tmp = os.path.join(os.path.dirname(os.path.abspath(pc_dir)), "gym-phone-config")
with open(tmp, "w", newline="\n") as f:
    f.write(cfg)
adb("push", tmp, f"{D}/config")
os.remove(tmp)
tmp = os.path.join(os.path.dirname(os.path.abspath(pc_dir)), "gym-phone-pass")
with open(tmp, "w", newline="\n") as f:
    f.write(ph_pass + "\n")
adb("push", tmp, f"{D}/pass")
os.remove(tmp)
with open(os.path.join(os.path.dirname(os.path.abspath(pc_dir)), "gym.json"), "w") as f:
    json.dump({"conv": conv_pc, "pass": pc_pass, "dir": pc_dir, "started": int(time.time()), "count": count, "interval": interval, "doze_whitelist": doze}, f)
if doze:
    r = adb("shell", "dumpsys deviceidle whitelist +com.android.shell", check=False)
    print("Doze whitelist: " + (r.stdout.strip() or r.stderr.strip()), flush=True)
else:
    print("Doze whitelist: not set (the leg measures Doze's effect)", flush=True)
# `adb shell ... &` does not return while the remote script runs (seen: it waited the whole
# run), so the local adb process is ended after a few seconds; setsid keeps the script alive
p = subprocess.Popen(["adb", "-s", serial, "shell", f"cd {D} && setsid nohup sh {D}/run-phone.sh > /dev/null 2>&1 < /dev/null &"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
time.sleep(5)
p.kill()
time.sleep(2)
pid = adb("shell", f"cat {D}/pid", check=False).stdout.strip()
alive = pid and adb("shell", f"kill -0 {pid} && echo alive", check=False).stdout.strip() == "alive"
print(f"phone side {'running, pid ' + pid if alive else 'NOT RUNNING'}", flush=True)
if not alive:
    sys.exit(1)
print(f"now run pc-echo.py; the phone sends {count} messages, one every {interval} s, starting in 60 s", flush=True)
