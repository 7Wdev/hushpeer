"""ML-KEM Braid (Braid rev. 1 §2.5) as amended by M1b §5.5: no authenticator (R5), hek = H(ek)
with ek = ek_vector || ek_seed (R1), receiving_epoch = msg.epoch - 1 (R2).

A state is a dict with 'tag' and 'epoch' plus the fields of M1b §5.5. A message is
(epoch, type, start, pieces).
"""

import mlkem
import prims
import rs
from prims import u64

NONE, HDR, EK, EKCT1ACK, CT1ACK, CT1, CT2 = range(7)
DATA_TYPES = {HDR, EK, EKCT1ACK, CT1, CT2}

BRAID_PROTOCOL_INFO = b"hushpeer/v1/session/braid_MLKEM768_SHA-256"

HEADER_LEN = 64
EK_LEN = 1152
CT1_LEN = 960
CT2_LEN = 128


class BraidError(Exception):
    pass


# --- HQC rekey every 30 epochs (M4c spec §2 item 6, normative S7 §9.4) ---------------------------

import hqc

HQC_REKEY_EPOCHS = 30
HQC_PK_LEN = 2241
HQC_CT_LEN = 4433


def is_rekey(e):
    return e % HQC_REKEY_EPOCHS == 0


def header_len(e):
    return HEADER_LEN + (HQC_PK_LEN if is_rekey(e) else 0)      # 64 or 2305


def ct1_len(e):
    return CT1_LEN + (HQC_CT_LEN if is_rekey(e) else 0)         # 960 or 5393


def kdf_ok_hqc(ss_m, ss_h, pk_h, ct_h, e):
    return prims.hkdf(bytes(32), ss_m + ss_h + prims.sha3_256(pk_h + ct_h),
                      BRAID_PROTOCOL_INFO + b":SCKA Key HQC" + u64(e), 32)


def kdf_ok(ss, e):
    return prims.hkdf(bytes(32), ss, BRAID_PROTOCOL_INFO + b":SCKA Key" + u64(e), 32)


def init_alice():
    return {"tag": "KeysUnsampled", "epoch": 1}


def init_bob():
    return {"tag": "NoHeaderReceived", "epoch": 1, "header_dec": rs.Decoder(header_len(1))}


SEND_TYPE = {
    "KeysUnsampled": HDR,
    "KeysSampled": HDR,
    "HeaderSent": EK,
    "Ct1Received": EKCT1ACK,
    "EkSentCt1Received": NONE,
    "NoHeaderReceived": NONE,
    "HeaderReceived": CT1,
    "Ct1Sampled": CT1,
    "EkReceivedCt1Sampled": CT1,
    "Ct1Acknowledged": NONE,
    "Ct2Sampled": CT2,
}


def next_type(state):
    return SEND_TYPE[state["tag"]]


def send(state, n, rng):
    """Returns (new_state, msg, sending_epoch, output_key or None). Draws per M1b §2.4."""
    s = dict(state)
    tag = s["tag"]
    e = s["epoch"]
    out = None
    if tag == "KeysUnsampled":
        seed = rng.draw(64)
        ek, dk = mlkem.keygen_internal(seed[:32], seed[32:])
        ek_vector, ek_seed = ek[:EK_LEN], ek[EK_LEN:]
        hek = prims.sha3_256(ek_vector + ek_seed)
        header = ek_seed + hek
        hqc_seed = None
        if is_rekey(e):                                  # (1): then 32 B seed_kem
            hqc_seed = rng.draw(32)
            pk_hqc, _ = hqc.keygen(1, hqc_seed)
            header += pk_hqc
        enc = rs.Encoder(header)
        start, pieces = enc.next_pieces(n)
        s = {"tag": "KeysSampled", "epoch": e, "dk": dk, "ek_vector": ek_vector, "hek": hek, "header_enc": enc,
             "hqc_seed": hqc_seed}
        msg = (e, HDR, start, pieces)
    elif tag == "KeysSampled":
        start, pieces = s["header_enc"].next_pieces(n)
        msg = (e, HDR, start, pieces)
    elif tag == "HeaderSent":
        start, pieces = s["ek_enc"].next_pieces(n)
        msg = (e, EK, start, pieces)
    elif tag == "Ct1Received":
        start, pieces = s["ek_enc"].next_pieces(n)
        msg = (e, EKCT1ACK, start, pieces)
    elif tag in ("EkSentCt1Received", "NoHeaderReceived", "Ct1Acknowledged"):
        msg = (e, NONE, 0, [])
    elif tag == "HeaderReceived":
        m = rng.draw(32)
        encaps_state, ct1, ss = mlkem.encaps1(s["ek_seed"], s["hek"], m)
        if is_rekey(e):                                  # (7): then 16 B m_hqc, 16 B salt
            m_hqc = rng.draw(16)
            salt = rng.draw(16)
            ss_h, ct_hqc = hqc.encaps(1, s["pk_hqc"], m_hqc, salt)
            ss = kdf_ok_hqc(ss, ss_h, s["pk_hqc"], ct_hqc, e)
            enc = rs.Encoder(ct1 + ct_hqc)
        else:
            ss = kdf_ok(ss, e)
            enc = rs.Encoder(ct1)
        start, pieces = enc.next_pieces(n)
        out = (e, ss)
        s = {"tag": "Ct1Sampled", "epoch": e, "ek_seed": s["ek_seed"], "hek": s["hek"],
             "encaps_state": encaps_state, "ct1": ct1, "ct1_enc": enc, "ek_dec": s["ek_dec"]}
        msg = (e, CT1, start, pieces)
    elif tag in ("Ct1Sampled", "EkReceivedCt1Sampled"):
        start, pieces = s["ct1_enc"].next_pieces(n)
        msg = (e, CT1, start, pieces)
    elif tag == "Ct2Sampled":
        start, pieces = s["ct2_enc"].next_pieces(n)
        msg = (e, CT2, start, pieces)
    else:
        raise AssertionError(tag)
    return s, msg, e - 1, out


def _add(dec, start, pieces):
    for i, p in enumerate(pieces):
        dec.add((start + i) & 0xFFFF, p)


def _check_ek(ek_seed, ek_vector, hek):
    if prims.sha3_256(ek_vector + ek_seed) != hek:
        raise BraidError("ek hash")
    if not mlkem.ek_modulus_check(ek_vector + ek_seed):
        raise BraidError("ek modulus")


def receive(state, msg):
    """Returns (new_state, output_key or None); raises BraidError. The caller works on a copy:
    decoders inside the state are mutated, so pass a deep copy."""
    s = state
    tag = s["tag"]
    e = s["epoch"]
    me, mt, start, pieces = msg
    out = None
    if tag == "KeysSampled" and me == e and mt == CT1:
        dec = rs.Decoder(ct1_len(e))                     # (2)
        _add(dec, start, pieces)
        s = {"tag": "HeaderSent", "epoch": e, "dk": s["dk"], "ct1_dec": dec, "ek_enc": rs.Encoder(s["ek_vector"]),
             "hqc_seed": s["hqc_seed"]}
        if dec.complete():
            s = _transition3(s)
    elif tag == "HeaderSent" and me == e and mt == CT1:
        _add(s["ct1_dec"], start, pieces)
        if s["ct1_dec"].complete():
            s = _transition3(s)
    elif tag == "Ct1Received" and me == e and mt == CT2:
        dec = rs.Decoder(CT2_LEN)
        _add(dec, start, pieces)
        s = {"tag": "EkSentCt1Received", "epoch": e, "dk": s["dk"], "ct1": s["ct1"], "ct2_dec": dec,
             "ct_hqc": s["ct_hqc"], "hqc_seed": s["hqc_seed"]}
        if dec.complete():
            s, out = _transition5(s)
    elif tag == "EkSentCt1Received" and me == e and mt == CT2:
        _add(s["ct2_dec"], start, pieces)
        if s["ct2_dec"].complete():
            s, out = _transition5(s)
    elif tag == "NoHeaderReceived" and me == e and mt == HDR:
        _add(s["header_dec"], start, pieces)
        if s["header_dec"].complete():
            h = s["header_dec"].message()
            pk_hqc = None
            if is_rekey(e):                              # (6)
                pk_hqc = h[64:64 + HQC_PK_LEN]
                if not prims.hqc_pk_check(pk_hqc):
                    raise BraidError("hqc public key")
            s = {"tag": "HeaderReceived", "epoch": e, "ek_seed": h[:32], "hek": h[32:64], "ek_dec": rs.Decoder(EK_LEN),
                 "pk_hqc": pk_hqc}
    elif tag == "Ct1Sampled" and me == e and mt == EK:
        _add(s["ek_dec"], start, pieces)
        if s["ek_dec"].complete():
            ek_vector = s["ek_dec"].message()
            _check_ek(s["ek_seed"], ek_vector, s["hek"])
            s = {"tag": "EkReceivedCt1Sampled", "epoch": e, "encaps_state": s["encaps_state"], "ct1": s["ct1"],
                 "ek_seed": s["ek_seed"], "ek_vector": ek_vector, "ct1_enc": s["ct1_enc"]}
    elif tag == "Ct1Sampled" and me == e and mt == EKCT1ACK:
        _add(s["ek_dec"], start, pieces)
        if s["ek_dec"].complete():
            ek_vector = s["ek_dec"].message()
            _check_ek(s["ek_seed"], ek_vector, s["hek"])
            ct2 = mlkem.encaps2(s["encaps_state"], ek_vector)
            s = {"tag": "Ct2Sampled", "epoch": e, "ct2_enc": rs.Encoder(ct2)}
        else:
            s = {"tag": "Ct1Acknowledged", "epoch": e, "ek_seed": s["ek_seed"], "hek": s["hek"],
                 "encaps_state": s["encaps_state"], "ct1": s["ct1"], "ek_dec": s["ek_dec"]}
    elif tag == "EkReceivedCt1Sampled" and me == e and mt == EKCT1ACK:
        ct2 = mlkem.encaps2(s["encaps_state"], s["ek_vector"])
        s = {"tag": "Ct2Sampled", "epoch": e, "ct2_enc": rs.Encoder(ct2)}
    elif tag == "Ct1Acknowledged" and me == e and mt == EKCT1ACK:
        _add(s["ek_dec"], start, pieces)
        if s["ek_dec"].complete():
            ek_vector = s["ek_dec"].message()
            _check_ek(s["ek_seed"], ek_vector, s["hek"])
            ct2 = mlkem.encaps2(s["encaps_state"], ek_vector)
            s = {"tag": "Ct2Sampled", "epoch": e, "ct2_enc": rs.Encoder(ct2)}
    elif tag == "Ct2Sampled" and me == e + 1:
        s = {"tag": "KeysUnsampled", "epoch": e + 1}
    return s, out


def _transition3(s):
    """(3): ct1 complete; in a rekey epoch the decoded message is ct1 || ct_hqc."""
    m = s["ct1_dec"].message()
    return {"tag": "Ct1Received", "epoch": s["epoch"], "dk": s["dk"], "ct1": m[:CT1_LEN],
            "ct_hqc": m[CT1_LEN:] if is_rekey(s["epoch"]) else None, "ek_enc": s["ek_enc"], "hqc_seed": s["hqc_seed"]}


def _transition5(s):
    e = s["epoch"]
    ss_m = mlkem.decaps(s["dk"], s["ct1"], s["ct2_dec"].message())
    if is_rekey(e):                                      # (5)
        ss_h = hqc.decaps(1, s["hqc_seed"], s["ct_hqc"])
        pk_hqc, _ = hqc.keygen(1, s["hqc_seed"])
        ss = kdf_ok_hqc(ss_m, ss_h, pk_hqc, s["ct_hqc"], e)
    else:
        ss = kdf_ok(ss_m, e)
    return {"tag": "NoHeaderReceived", "epoch": e + 1, "header_dec": rs.Decoder(header_len(e + 1))}, (e, ss)
