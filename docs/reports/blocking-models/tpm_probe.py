"""Can a program without admin rights prove a Windows PC's security chip (blocking-draft.md, 3.3)?

Yes, by a session whose salt is sealed to the chip's own key: only that chip can open it, and its
signed answer names the account's key. Two round trips with the official. The usual way
(TPM2_ActivateCredential) is blocked for a program without admin rights (0x80280400).
Temporary objects only; prints no key, name or number. The certificate is looked for, not checked.
"""
import ctypes as c, hashlib, hmac, os, struct, time
P = struct.pack; tbs = c.WinDLL("tbs.dll")
class Par(c.Structure): _fields_ = [("v", c.c_uint32), ("f", c.c_uint32)]
ctx = c.c_void_p(); r = tbs.Tbsi_Context_Create(c.byref(Par(2, 4)), c.byref(ctx)); print(f"admin: {bool(c.windll.shell32.IsUserAnAdmin())}; open: 0x{r & 0xffffffff:08X}")
def b2(x): return P(">H", len(x)) + x
def send(what, cc, handles, body, auths=None):
    a = b"" if auths is None else b"".join(P(">IHBH", h, 0, 0, 0) for h in auths)
    m = b"".join(P(">I", h) for h in handles) + (b"" if auths is None else P(">I", len(a)) + a) + body
    m = P(">HII", 0x8001 if auths is None else 0x8002, 10 + len(m), cc) + m
    out = c.create_string_buffer(4096); n = c.c_uint32(4096); t = time.time()
    r = tbs.Tbsip_Submit_Command(ctx, 0, 200, m, len(m), out, c.byref(n)) & 0xffffffff
    rc = struct.unpack(">I", out.raw[6:10])[0] if r == 0 else None
    print(f"{what:34} system 0x{r:08X}  chip {'-' if rc is None else f'0x{rc:X}'}  {1e3 * (time.time() - t):.0f} ms")
    return out.raw[10:n.value] if r == 0 and rc == 0 else None
def take(b, i): n = struct.unpack(">H", b[i:i + 2])[0]; return b[i + 2:i + 2 + n], i + 2 + n
END, NULL, PW = 0x4000000B, 0x40000007, 0x40000009; open_ = []
def primary(what, hier, pub):
    o = send(what, 0x131, [hier], b2(b2(b"") + b2(b"")) + b2(pub) + b2(b"") + P(">I", 0), [PW])
    if o is None: return None, None
    h = struct.unpack(">I", o[:4])[0]; open_.append(h); return h, take(o, 8)[0]
try:
    pol = bytes.fromhex("837197674484B3F81A90CC8D46A5D724FD52D76E06520B64F2A1DA1B331469AA")
    ek, ek_pub = primary("the chip's own key", END, P(">HHI", 1, 11, 0x000300B2) + b2(pol) + P(">HHHHHI", 6, 128, 0x43, 0x10, 2048, 0) + b2(bytes(256)))
    ak, akpub = primary("a key for one account", NULL, P(">HHI", 0x23, 11, 0x00050072) + b2(b"") + P(">HHHHH", 0x10, 0x18, 11, 3, 0x10) + b2(b"") + b2(b""))
    if ek and ak:
        # the official: draws a salt, seals it to the chip's own key (RSA-OAEP), and never tells it
        n = int.from_bytes(take(ek_pub, len(ek_pub) - 258)[0], "big"); H = lambda x: hashlib.sha256(x).digest(); hm = lambda k, x: hmac.new(k, x, "sha256").digest()
        def mgf(s, l): return b"".join(H(s + P(">I", i)) for i in range(l // 32 + 1))[:l]
        def seal(m, label=b"SECRET\0", k=256):
            db = H(label) + bytes(k - len(m) - 66) + b"\1" + m; sd = os.urandom(32); xor = lambda a, b: bytes(x ^ y for x, y in zip(a, b))
            mdb = xor(db, mgf(sd, len(db))); return pow(int.from_bytes(b"\0" + xor(sd, mgf(mdb, 32)) + mdb, "big"), 65537, n).to_bytes(k, "big")
        salt, nc = os.urandom(32), os.urandom(16)
        # the PC: only passes it on
        o = send("open a session with the salt", 0x176, [ek, NULL], b2(nc) + b2(seal(salt)) + P(">BHH", 0, 0x10, 11))
        if o:
            s = struct.unpack(">I", o[:4])[0]; open_.append(s); nt = take(o, 4)[0]
            # the official: the session's key, and a command signed with it that names the account's key
            key = hm(salt, P(">I", 1) + b"ATH\0" + nt + nc + P(">I", 256)); nc2 = os.urandom(16); name = P(">H", 11) + H(akpub)
            cmd = hm(key, H(P(">I", 0x173) + name) + nc2 + nt + b"\x81")
            a = P(">I", s) + b2(nc2) + b"\x81" + b2(cmd); m = P(">I", ak) + P(">I", len(a)) + a; m = P(">HII", 0x8002, 10 + len(m), 0x173) + m
            out = c.create_string_buffer(4096); ln = c.c_uint32(4096); r = tbs.Tbsip_Submit_Command(ctx, 0, 200, m, len(m), out, c.byref(ln)) & 0xffffffff
            rc = struct.unpack(">I", out.raw[6:10])[0]; print(f"{'the signed command':34} system 0x{r:08X}  chip 0x{rc:X}")
            if rc == 0:
                z = struct.unpack(">I", out.raw[10:14])[0]; par = out.raw[14:14 + z]; nt2, i = take(out.raw, 14 + z); at = out.raw[i:i + 1]; mac, _ = take(out.raw, i + 1)
                print("the chip's answer is right, and names the account's key:", mac == hm(key, H(P(">II", 0, 0x173) + par) + nt2 + nc2 + at) and take(par, 0)[0] == akpub)
        for what, ix in (("RSA", 0x01C00002), ("ECC", 0x01C0000A)):
            o = send(f"the maker's certificate, {what}", 0x169, [ix], b""); print("   in the chip:", o is not None and struct.unpack(">H", take(o, 0)[0][-2:])[0], "bytes")
finally:
    for h in open_: send("clean up", 0x165, [h], b"")
    tbs.Tbsip_Context_Close(ctx)
