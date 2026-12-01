"""S7 cost model: sizes only, from HLD / M0 / M1a / M1b layouts. Run: python -I costs.py"""
from math import ceil

XW_PK, XW_CT = 1216, 1120
HQC = {128: (2241, 4433), 192: (4514, 8978), 256: (7237, 14421)}
SLH = {"SHA2-128s": (32, 7856), "SHA2-128f": (32, 17088)}
FRAG = 393          # fragment data per 408 B envelope / 480 B bundle (M1b §6.4)
CHUNK = 370         # content-chunk data per envelope (M1b §6.6)
S_BODY, M_BODY = 491, 1003   # link frame bodies (HLD §8.3)
BUNDLE, RELAY_CHARGE = 480, 64
PIECE = 32

def b(n, per=FRAG): return ceil(n / per)

for lvl in (128, 192):
    hp, hc = HQC[lvl]
    print(f"\n===== HQC-{lvl}: pk {hp}, ct {hc}")
    print(f"combined KEM (X-Wing+HQC): pk {XW_PK+hp} B ({(XW_PK+hp)/1024:.2f} M), ct {XW_CT+hc} B ({(XW_CT+hc)/1024:.2f} M)")
    # HLink: msg1 = e(32) + xwing_pk(1216) = 1248 (HLD §7.1)
    m1 = 1248; m1h = m1 + hp
    print(f"HLink msg1: {m1} -> {m1h} B; S frames {b(m1,S_BODY)} -> {b(m1h,S_BODY)}; M frames {b(m1,M_BODY)} -> {b(m1h,M_BODY)}")
    m2 = 32 + XW_CT; m2h = m2 + hc    # e + xwing_ct, before s/es/tags (lower bound)
    print(f"HLink msg2 (e + KEM ct only, lower bound): {m2} -> {m2h} B; S frames {b(m2,S_BODY)} -> {b(m2h,S_BODY)}")
    # Session setup, contact mode 2751 B: ct_s + ct_d
    for name, base, extra in [
        ("contact setup, HQC on both legs (SPK, DIK)", 2751, 2*hc),
        ("contact setup, HQC on the SPK leg only", 2751, hc),
        ("contact request (invite), both legs + DIK_A pub in I", 4877, 2*hc + hp),
        ("contact request (invite), prekey leg only + DIK_A pub", 4877, hc + hp),
        ("contact request (invite), prekey leg only, DIK stays X-Wing (option B)", 4877, hc),
    ]:
        n = base + extra
        print(f"{name}: {base} -> {n} B; bundles {b(base)} -> {b(n)}")
        if "request" in name:
            print(f"   reserved-tag quota 128 KiB: {131072 // (b(base)*(BUNDLE+RELAY_CHARGE))} -> {131072 // (b(n)*(BUNDLE+RELAY_CHARGE))} requests (bytes only: {131072//(b(base)*BUNDLE)} -> {131072//(b(n)*BUNDLE)})")
    # Invite bundle plaintext 4870 B: AIK pub, DIK pub, invite prekey -> +2 hqc pk (+32 SLH AIK pub)
    ib = 4870; ibh = ib + 2*hp + 32
    print(f"invite bundle plaintext: {ib} -> {ibh} B; sealed +42; DHT items (900 B) {ceil((ib+42)/900)} -> {ceil((ibh+42)/900)}")
    ibb = ib + hp + 32
    print(f"invite bundle, option B (invite prekey only + SLH AIK pub): {ib} -> {ibb} B; DHT items {ceil((ib+42)/900)} -> {ceil((ibb+42)/900)}")
    for d in (1, 8):
        base = 8625 if d == 1 else 31705
        nb = base + 32 + 7856
        print(f"manifest {d} dev, option B (DIK unchanged, SLH-DSA-SHA2-128s on AIK): {base} -> {nb} B (chunks {b(base,CHUNK)} -> {b(nb,CHUNK)})")
    # Braid
    base_p = 2 + 36 + 30 + 4
    hqc_p = ceil(hp/PIECE) + ceil(hc/PIECE)
    print(f"Braid per epoch: {base_p} pieces ({base_p*PIECE} B); +HQC in every epoch: +{hqc_p} pieces -> {base_p+hqc_p} ({(base_p+hqc_p)/base_p:.1f}x messages to heal)")
    for every in (5, 10, 30):
        print(f"   periodic HQC rekey every {every} epochs: +{hqc_p/every:.1f} pieces/epoch ({(base_p+hqc_p/every)/base_p:.2f}x)")
    # keys in long-lived objects
    pr = 4619
    print(f"prekey record {pr} -> {pr+hp} B (+HQC SPK); with SLH-DSA-SHA2-128s on DSK too: {pr+hp+7856} B; chunks {b(pr,CHUNK)} -> {b(pr+hp,CHUNK)} / {b(pr+hp+7856,CHUNK)}")
    for d in (1, 8):
        base = 8625 if d == 1 else 31705
        dik = base + d*hp
        for s, (spk, ssig) in SLH.items():
            aik_only = dik + spk + ssig
            both = aik_only + d*spk
            print(f"manifest {d} dev: {base} -> +HQC DIK {dik} -> +SLH-DSA-{s} on AIK {aik_only} B (chunks {b(base,CHUNK)} -> {b(aik_only,CHUNK)})")

print("\n===== signatures")
for s, (spk, ssig) in SLH.items():
    hyb = 3373; tri = hyb + ssig
    print(f"Ed25519+ML-DSA-65 {hyb} -> +SLH-DSA-{s} {tri} B ({tri/1024:.2f} M); group op signature chunks +{b(tri,CHUNK)-b(hyb,CHUNK)}")

print("\n===== radio (BLE S frames, 6-12 kbit/s as in HLD §12)")
def secs(nbytes, kbps): return nbytes*8/(kbps*1000)
for name, frames in [("contact request today (13 bundles)", 13), ("contact request +HQC-128 both legs (41)", 41),
                     ("contact request +HQC-128 prekey leg, DIK unchanged (24)", 24),
                     ("HLink msg1+msg2 today (3+3 S)", 6), ("HLink msg1+msg2 +HQC-128 (8+12 S)", 20)]:
    n = frames*512
    print(f"{name}: {n} B on air -> {secs(n,12):.1f}-{secs(n,6):.1f} s")
