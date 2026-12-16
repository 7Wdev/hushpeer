"""M5a §4.4 'Comparing two lists': entry_greater and compare (hp-identity::syncrepair), pure."""

from sync_wire import K_AKS, SYNC_RESEND_MAX


def maker(kind, e):
    return e[24:40] if kind == K_AKS else e[16:32]


def entry_greater(kind, a, b, manifest):
    """Is entry a greater than entry b (same key hash)? manifest: the current own device ids."""
    if kind != K_AKS:
        return a[8:32] > b[8:32]            # counter (8, BE) then device_id: numeric = byte order
    ma, mb = a[24:40], b[24:40]
    if ma not in manifest:
        return False
    if mb not in manifest:
        return True
    if a[8:24] != b[8:24]:                  # (manifest_version, aks_version), both BE u64
        return a[8:24] > b[8:24]
    return ma != mb                         # equal pairs: greater only from a different maker


def compare(kind, own, peer, manifest):
    """own, peer: one kind's sorted entries. Returns (resend, more, peer_newer):
    resend = own entries to re-send, sorted ascending, cut to SYNC_RESEND_MAX; more = some were
    cut; peer_newer = 'the peer holds newer'."""
    groups = {}
    for e in own:
        groups.setdefault(e[:8], ([], []))[0].append(e)
    for e in peer:
        groups.setdefault(e[:8], ([], []))[1].append(e)
    resend, newer = [], False
    for kh in sorted(groups):
        mine, theirs = groups[kh]
        if len(mine) <= 1 and len(theirs) <= 1:
            if mine and theirs:
                if entry_greater(kind, mine[0], theirs[0], manifest):
                    resend.append(mine[0])
                elif entry_greater(kind, theirs[0], mine[0], manifest):
                    newer = True
            elif mine:
                resend.append(mine[0])
            else:
                newer = True
        else:                               # two keys share the hash
            ts, ms = set(theirs), set(mine)
            resend.extend(e for e in mine if e not in ts)
            if any(e not in ms for e in theirs):
                newer = True
    resend.sort()
    return resend[:SYNC_RESEND_MAX], len(resend) > SYNC_RESEND_MAX, newer
