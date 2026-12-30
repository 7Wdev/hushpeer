#!/usr/bin/env python3
"""A made-up Mainline DHT, and a count of what a client's announcements cost. Runs in a network
namespace of its own (`run.sh`), where every address is this machine and nothing gets out.

One socket answers for SIZE nodes, each with an address of its own. A node knows up to 8 others for
each length of the prefix that they share with it, as in Kademlia, and names the 8 closest to the
target. DEAD per cent of the nodes never answer. Round trips are lognormal (median RTT ms, p95
four times that).

Between "begin" and "end" from the driver it counts requests, open requests (not answered, and not
given up by the client, whose adaptive timeout is worked out as n0-mainline does) and the addresses
written to within 30 s and 120 s: what a home router has in its table of UDP flows.

Usage: net.py PORT DEAD RTT [SIZE]
"""
import array, bisect, collections, heapq, math, random, select, socket, struct, sys, time

PORT, DEAD, RTT, SIZE = int(sys.argv[1]), float(sys.argv[2]), float(sys.argv[3]) / 1000, int((sys.argv[4:] or [4_000_000])[0])
# node i's address: spread over all of them, since n0-mainline looks at how many /6 it stores in
FIRST, STEP = 0xC6336401, 0x9E3779B1  # 198.51.100.1
BACK = pow(STEP, -1, 2**32)


def addr(i):
    return (FIRST + i * STEP) & 0xFFFFFFFF


def usable(i):
    """Not a local or multicast address: the client goes to none that a stranger names."""
    a = addr(i)
    return 1 <= a >> 24 < 224 and a >> 24 not in (10, 127, 169, 172, 192)


R = random.Random(PORT)
raw = array.array("Q")
raw.frombytes(R.randbytes(8 * SIZE))
IDS = array.array("Q", sorted(raw))
del raw


def ident(i):
    return struct.pack(">QQI", IDS[i], i * 0x9E3779B97F4A7C15 & 2**64 - 1, i)


def known(v, target):
    """The 8 closest to `target` that node `v` knows."""
    out, x = [], IDS[v] ^ target
    share = 64 - x.bit_length()
    for p in range(share, 64):
        # the nodes that share exactly p bits with v; the first of these ranges is the target's side
        shift = 63 - p
        lo = ((IDS[v] >> shift) ^ 1) << shift
        a, b = bisect.bisect_left(IDS, lo), bisect.bisect_left(IDS, lo + (1 << shift))
        r = random.Random(v * 64 + p)
        out += list(filter(usable, range(a, b) if b - a <= 12 else r.sample(range(a, b), 12)))[:8]
        if len(out) >= 8 or b == a and p > share + 30:
            break
    return sorted(out, key=lambda i: IDS[i] ^ target)[:8]


def bdec(b, i=0):
    c = b[i : i + 1]
    if c == b"i":
        e = b.index(b"e", i)
        return int(b[i + 1 : e]), e + 1
    if c in (b"d", b"l"):
        v, i = [], i + 1
        while b[i : i + 1] != b"e":
            x, i = bdec(b, i)
            v.append(x)
        return (dict(zip(v[::2], v[1::2])) if c == b"d" else v), i + 1
    e = b.index(b":", i)
    n = int(b[i:e])
    return b[e + 1 : e + 1 + n], e + 1 + n


def benc(v):
    if isinstance(v, dict):
        return b"d" + b"".join(benc(k) + benc(v[k]) for k in sorted(v)) + b"e"
    return b"%d:%s" % (len(v), v)


s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
s.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 1 << 22)
s.setsockopt(socket.IPPROTO_IP, socket.IP_PKTINFO if hasattr(socket, "IP_PKTINFO") else 8, 1)
s.bind(("0.0.0.0", PORT))
s.setblocking(False)
print("ready", flush=True)

est, dev = 0.5, 0.0
log, bytes_out, bytes_in, counting = [], 0, 0, False  # log: (sent, node, kind, answered or given up)
heap, n = [], 0
while True:
    now = time.monotonic()
    while heap and heap[0][0] <= now:
        _, _, data, to, node, entry = heapq.heappop(heap)
        s.sendmsg([data], [(socket.IPPROTO_IP, 8, struct.pack("=I4s4s", 0, socket.inet_aton(node), b"\0" * 4))], 0, to)
        rtt = now - entry[0]
        if entry[3] > now:
            entry[3] = now
        if rtt <= 2 * (est + 4 * dev):
            x = min(max(rtt, 0.5), 5.0)
            est = 0.875 * est + 0.125 * x
            dev = 0.75 * dev + 0.25 * abs(x - est)
        bytes_in += len(data) + 28
    if not select.select([s], [], [], max(0, heap[0][0] - now) if heap else 1)[0]:
        continue
    try:
        data, anc, _, frm = s.recvmsg(2048, 64)
    except BlockingIOError:
        continue
    now = time.monotonic()
    if data == b"begin":
        log, bytes_in, bytes_out, counting = [], 0, 0, True
        continue
    if data == b"end":
        break
    dst = socket.inet_ntoa(anc[0][2][8:12])
    i = (struct.unpack(">I", socket.inet_aton(dst))[0] - FIRST) * BACK % 2**32
    m, _ = bdec(data)
    if m.get(b"y") != b"q" or i >= SIZE:
        continue
    q, a = m[b"q"], m[b"a"]
    entry = [now, i, q, now + min(est + 4 * dev, 5.0)]
    log.append(entry)
    bytes_out += len(data) + 28
    me = random.Random(i * 7 + 1)
    if i != 0 and me.random() * 100 < DEAD:
        continue
    r = {b"id": ident(i)}
    if q in (b"get_peers", b"find_node"):
        t = struct.unpack(">Q", (a.get(b"info_hash") or a.get(b"target"))[:8])[0]
        r[b"nodes"] = b"".join(ident(j) + struct.pack(">IH", addr(j), PORT) for j in known(i, t))
        if q == b"get_peers":
            r[b"token"] = b"tokn"
    rtt = RTT * math.exp(me.gauss(0, 1) * math.log(4) / 1.645)
    n += 1
    heapq.heappush(heap, (now + rtt, n, benc({b"t": m[b"t"], b"y": b"r", b"r": r}), frm, dst, entry))

kinds = collections.Counter(e[2].decode() for e in log)
took = log[-1][0] - log[0][0]
events = sorted([(e[0], 1) for e in log] + [(e[3], -1) for e in log])
now, most = 0, 0
for _, d in events:
    now += d
    most = max(most, now)


def flows(window):
    """The most addresses written to within `window` seconds."""
    last, live, best = {}, collections.deque(), 0
    for t, i, _, _ in log:
        last[i] = t
        live.append((t, i))
        while live[0][0] < t - window:
            t0, j = live.popleft()
            if last.get(j) == t0:
                del last[j]
        best = max(best, len(last))
    return best


print(f"  requests: {len(log)} {dict(kinds)}, {len(log) / took:.0f} a second; {len({e[1] for e in log})} addresses")
print(f"  open requests: {most} at most; addresses within 30 s: {flows(30)}, within 120 s: {flows(120)}")
print(f"  {(bytes_out + bytes_in) / 1024:.0f} KB with headers, {bytes_out / 1024:.0f} out")
