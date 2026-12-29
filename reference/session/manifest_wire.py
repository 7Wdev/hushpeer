"""The device manifest's structure (M0 §6.5), encoder and decoder, as `hp-wire` checks it: structure
only (M1a §5.2 step 1); the account id and the signature are `hp-identity`'s (M1a §5.2 steps 2 to 5).

An all-zero `device_id` is refused by both, in `devices` and in `revoked` (orch, 2026-12-29, on the
reference's Q-MZ-1 and Q-MZ-2: every revoked id was a device once, and the store uses the zero id for
"a contact without a manifest yet"; the rule goes to M0 §6.5 and M1a §5.2 step 1).

    python manifest_wire.py        runs the tests below
"""

import struct

SUITE_ID = 0x01
FMT = 0x01
AIK_PUB_LEN = 1984
DSK_PUB_LEN = 1984
DIK_PUB_LEN = 1216
DEVICE_LEN = 16 + DSK_PUB_LEN + DIK_PUB_LEN + 8      # 3 224
SIG_LEN = 3373
MANIFEST_MAX_DEVICES = 8
MANIFEST_MAX_REVOKED = 32
ZERO_ID = bytes(16)


class ManifestError(ValueError):
    pass


def _check(account_id, aik_pub, version, devices, revoked, sig):
    if len(account_id) != 32 or len(aik_pub) != AIK_PUB_LEN or len(sig) != SIG_LEN:
        raise ManifestError("Length")
    if not 1 <= version < 2 ** 64:
        raise ManifestError("Version")
    if not 1 <= len(devices) <= MANIFEST_MAX_DEVICES:
        raise ManifestError("TooManyDevices" if devices else "NoDevices")
    if len(revoked) > MANIFEST_MAX_REVOKED:
        raise ManifestError("TooManyRevoked")
    ids = []
    for dev_id, dsk, dik, added_at in devices:
        if len(dev_id) != 16 or len(dsk) != DSK_PUB_LEN or len(dik) != DIK_PUB_LEN or not 0 <= added_at < 2 ** 64:
            raise ManifestError("Length")
        if dev_id == ZERO_ID:
            raise ManifestError("ZeroDeviceId")
        ids.append(dev_id)
    if any(a >= b for a, b in zip(ids, ids[1:])):
        raise ManifestError("DeviceOrder")
    if any(len(r) != 16 for r in revoked):
        raise ManifestError("Length")
    if ZERO_ID in revoked:
        raise ManifestError("ZeroDeviceId")
    if any(a >= b for a, b in zip(revoked, revoked[1:])):
        raise ManifestError("RevokedOrder")
    if set(ids) & set(revoked):
        raise ManifestError("RevokedListed")


def encode(account_id, aik_pub, version, devices, revoked, sig):
    """devices: (device_id, dsk_pub, dik_pub, added_at) each; revoked: device ids. Refuses what decode refuses."""
    _check(account_id, aik_pub, version, devices, revoked, sig)
    out = bytes([SUITE_ID, FMT]) + account_id + aik_pub + struct.pack(">Q", version) + bytes([len(devices)])
    for dev_id, dsk, dik, added_at in devices:
        out += dev_id + dsk + dik + struct.pack(">Q", added_at)
    out += bytes([len(revoked)]) + b"".join(revoked) + sig
    return out


def decode(b):
    """Returns (account_id, aik_pub, version, devices, revoked, sig); trailing bytes are refused."""
    def take(n):
        nonlocal off
        if off + n > len(b):
            raise ManifestError("Short")
        x = b[off:off + n]
        off += n
        return x

    off = 0
    if take(1)[0] != SUITE_ID or take(1)[0] != FMT:
        raise ManifestError("UnknownVersion")
    account_id, aik_pub = take(32), take(AIK_PUB_LEN)
    version = struct.unpack(">Q", take(8))[0]
    d = take(1)[0]
    if not 1 <= d <= MANIFEST_MAX_DEVICES:
        raise ManifestError("TooManyDevices" if d else "NoDevices")
    devices = []
    for _ in range(d):
        e = take(DEVICE_LEN)
        devices.append((e[:16], e[16:16 + DSK_PUB_LEN], e[16 + DSK_PUB_LEN:16 + DSK_PUB_LEN + DIK_PUB_LEN],
                        struct.unpack(">Q", e[-8:])[0]))
    r = take(1)[0]
    if r > MANIFEST_MAX_REVOKED:
        raise ManifestError("TooManyRevoked")
    revoked = [take(16) for _ in range(r)]
    sig = take(SIG_LEN)
    if off != len(b):
        raise ManifestError("TrailingBytes")
    _check(account_id, aik_pub, version, devices, revoked, sig)
    return account_id, aik_pub, version, devices, revoked, sig


# ---- tests ------------------------------------------------------------------------------------

def _pattern(name, L):
    import prims
    return prims.derive("hushpeer/v1/test/drbg", b"manifest-wire|" + name.encode(), L)


def _fields(first_id):
    devs = [(first_id, _pattern("dsk1", DSK_PUB_LEN), _pattern("dik1", DIK_PUB_LEN), 1766923200),
            (bytes([0x12] * 16), _pattern("dsk2", DSK_PUB_LEN), _pattern("dik2", DIK_PUB_LEN), 1766923300)]
    return (_pattern("account", 32), _pattern("aik", AIK_PUB_LEN), 1766923400, devs, [bytes([0x13] * 16)],
            _pattern("sig", SIG_LEN))


def _refused(f, *a):
    try:
        f(*a)
    except ManifestError as e:
        return str(e)
    return None


def t_valid():
    f = _fields(bytes([0x11] * 16))
    b = encode(*f)
    assert len(b) == 2027 + 2 * DEVICE_LEN + 1 + 16 + SIG_LEN
    assert decode(b) == f and encode(*decode(b)) == b


def t_zero_device_id():
    f = _fields(ZERO_ID)
    assert _refused(encode, *f) == "ZeroDeviceId"
    good = encode(*_fields(bytes([0x11] * 16)))
    bad = good[:2027] + ZERO_ID + good[2027 + 16:]            # the first device's id made zero
    assert _refused(decode, bad) == "ZeroDeviceId"
    assert decode(good)                                       # the valid one beside it still decodes


def t_zero_second_device_id():
    good = encode(*_fields(bytes([0x11] * 16)))
    at = 2027 + DEVICE_LEN
    bad = good[:at] + ZERO_ID + good[at + 16:]                # out of order as well; the zero id is named first
    assert _refused(decode, bad) == "ZeroDeviceId"


def t_zero_revoked_id():
    acc, aik, ver, devs, _, sig = _fields(bytes([0x11] * 16))
    assert _refused(encode, acc, aik, ver, devs, [ZERO_ID], sig) == "ZeroDeviceId"
    assert _refused(encode, acc, aik, ver, devs, [ZERO_ID, bytes([0x13] * 16)], sig) == "ZeroDeviceId"
    good = encode(*_fields(bytes([0x11] * 16)))
    at = 2027 + 2 * DEVICE_LEN + 1                            # the one revoked id
    bad = good[:at] + ZERO_ID + good[at + 16:]
    assert _refused(decode, bad) == "ZeroDeviceId"
    assert decode(good)                                       # the valid one beside it still decodes


def main():
    tests = [t_valid, t_zero_device_id, t_zero_second_device_id, t_zero_revoked_id]
    for t in tests:
        t()
    print(f"{len(tests)} tests, 0 failures")


if __name__ == "__main__":
    main()
