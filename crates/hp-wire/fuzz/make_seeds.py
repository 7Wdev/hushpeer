#!/usr/bin/env python3
"""Seeds each hp-wire fuzz target's corpus from the checked-in golden vectors, so libFuzzer
starts from valid inputs of the right size (a 1008-byte M frame or a 16.5 KB manifest is
not reached from an empty corpus in 10 minutes). Run from this directory:

    python3 -I make_seeds.py
"""

import glob
import os

HERE = os.path.dirname(os.path.abspath(__file__))
VEC = os.path.join(HERE, "..", "tests", "vectors")

SEEDS = {
    "frame_s": ["frame_s_*.hex"],
    "frame_m": ["frame_m_*.hex"],
    "bundle": ["bundle_*.hex"],
    "symbol_payload": ["symbol_payload.hex"],
    "invite_payload": ["invite_*.hex"],
    "invite_link": ["invite_single.txt", "invite_reusable.txt", "invite_introduced.txt"],
    "invite_qr": ["invite_*.txt"],
    "manifest": ["manifest_*.hex"],
    "prekey_record": ["prekey_record.hex"],
    "presence_plain": ["presence_plain_*.hex"],
    "presence_sealed": ["presence_sealed.hex"],
    "invite_bundle": ["invite_bundle_single.hex", "invite_bundle_reusable.hex"],
    "invite_bundle_sealed": ["invite_bundle_sealed.hex", "invite_bundle_sealed_personal.hex"],
    "contact_request": ["contact_request_*.hex"],
    "address_key_set": ["address_key_set_*.hex"],
    "vault_blob": ["vault_blob.hex"],
    "vault_file": ["vault_file.hex"],
    "setup_message": ["setup_*.hex"],
    "envelope": ["envelope_*.hex"],
    "ratchet_header": ["ratchet_header.hex"],
    "device_message": ["dm_*.hex"],
    "content_object": ["content_*.hex"],
    "position_set": ["route_position_set_*.hex"],
    "route_frame_body": ["route_part_first.hex"],
    "link_code": ["devlink_link_code.hex", "devlink_link_code.txt"],
    "devlink_sealed_inner": ["devlink_in_*.hex"],
    "sync_op": ["sync_*.hex"],
    "backup_v2": ["backup_v2.hex"],
    "backup_piece": ["backup_piece.hex"],
    "own_address_key_set": ["own_address_key_set.hex"],
    "account_beacon": ["account_beacon_*.hex", "object_ref.hex"],
    "manifest_object": ["manifest_object_*.hex"],
    "pair_frame": ["pair_frame_*.hex"],
    "pair_key": ["pair_key_*.hex"],
    "group_dm": ["group_dm_*.hex"],
    "group_plain": ["group_plain_*.hex"],
    "group_long": ["group_long.hex"],
    "group_envelope": ["group_envelope.hex", "group_history_envelope.hex"],
    "group_object": ["group_object.hex"],
    "group_door": ["group_door_plain_*.hex", "group_door_notice.hex"],
    "group_op": ["group_op_*.hex"],
    "group_log": ["group_log.hex", "group_proofs.hex"],
    "group_backup": ["group_backup.hex"],
    "group_welcome": ["group_state.hex", "group_people.hex"],
    "group_link_part": ["group_link_part.hex"],
}

# group_control, group_link_msg, group_sync, group_state: the target reads the content type, the type or
# the kind first (M5b layouts §3, §5.4, §6).
GROUP_SEEDS = {
    "group_control": [("group_op_notice.hex", 0x28), ("group_sender_key.hex", 0x29), ("group_hello.hex", 0x2A), ("group_hello_chain.hex", 0x2A), ("group_ask_*.hex", 0x2B), ("group_heads*.hex", 0x2C), ("group_secret.hex", 0x2D), ("group_welcome.hex", 0x2E), ("group_mailbox_*.hex", 0x2F)],
    "group_link_msg": [("group_link_took.hex", 1), ("group_link_served.hex", 2), ("group_link_ask.hex", 3), ("group_link_object.hex", 4)],
    "group_sync": [("group_sync_joined.hex", 40), ("group_sync_gone.hex", 41), ("group_sync_op_key.hex", 42), ("group_sync_secret.hex", 43), ("group_sync_offer_back.hex", 44), ("group_sync_read.hex", 45), ("group_sync_setting.hex", 46)],
    "group_state": [("group_rec_group*.hex", 32), ("group_rec_op.hex", 33), ("group_rec_reign.hex", 34), ("group_rec_chain.hex", 35), ("group_rec_cutoff.hex", 36), ("group_rec_mailbox.hex", 37), ("group_rec_said.hex", 38)],
}

# mailbox_msg: the target reads the ctype first (M5a §7.4).
MAILBOX_MSG_SEEDS = [("mbox_ask.hex", 0x16), ("mbox_answer_accept.hex", 0x17), ("mbox_answer_full.hex", 0x17), ("mbox_release.hex", 0x18), ("mbox_backup.hex", 0x19), ("mbox_backup_retag.hex", 0x1A), ("mbox_backup_held.hex", 0x1C), ("mbox_backup_held_none.hex", 0x1C)]

# sync_digest, sync_list: the body alone, after the 30-byte `SyncOp` header (M5a §4.4, §7.4).
SYNC_HEADER_LEN = 30
SYNC_BODY_SEEDS = {"sync_digest": ["sync_digest.hex"], "sync_list": ["sync_list*.hex"]}

# reintro_notice: the target reads one byte first (even sealed, odd plaintext; M5a §6.3, §7.4).
REINTRO_NOTICE_SEEDS = [("reintro_notice.hex", 0), ("reintro_notice_plain_min.hex", 1), ("reintro_notice_plain_max.hex", 1)]

# reintro_msg: the target reads the msg_type first (M5a §6.3, §7.4).
REINTRO_MSG_SEEDS = [("reintro_hello.hex", 0x01), ("reintro_proof.hex", 0x02), ("reintro_offer.hex", 0x03), ("reintro_answer_none.hex", 0x04), ("reintro_answer_setup.hex", 0x04)]

# route_msg: the target reads the msg_type first.
ROUTE_MSG_SEEDS = [("route_hello.hex", 1), ("route_ack_offer.hex", 2), ("route_ack_request.hex", 3), ("route_ack_reply.hex", 4), ("route_interest.hex", 5), ("route_summary.hex", 6), ("route_sketch_reply.hex", 8), ("route_reach.hex", 9), ("route_ack_push.hex", 10), ("route_gateway_ids.hex", 11)]

# net_msg: the target reads the msg_type first (M4 §5; InvitePunch 0x12, §15.28; AskClient 0x13, ClientReply 0x14, FetchPiece 0x15, M5a §6.3; TakeThere 0x16, FetchThere 0x17, There 0x18, §6.1).
NET_MSG_SEEDS = [("net_relay_hello.hex", 0x01), ("net_register.hex", 0x02), ("net_register_held.hex", 0x02), ("net_registered.hex", 0x03), ("net_unregister.hex", 0x04), ("net_cache_bundle.hex", 0x05), ("net_fetch_bundle.hex", 0x06), ("net_bundle_reply_found.hex", 0x07), ("net_bundle_reply_none.hex", 0x07), ("net_drop_bundle.hex", 0x08), ("net_punch_request.hex", 0x09), ("net_punch_forward.hex", 0x0A), ("net_relay_open.hex", 0x0B), ("net_relay_incoming.hex", 0x0C), ("net_relay_accept.hex", 0x0D), ("net_relay_close.hex", 0x0E), ("net_probe_request.hex", 0x0F), ("net_probe_ask.hex", 0x10), ("net_probe_done.hex", 0x11), ("net_invite_punch.hex", 0x12), ("net_ask_client.hex", 0x13), ("net_client_reply_found.hex", 0x14), ("net_client_reply_none.hex", 0x14), ("net_fetch_piece.hex", 0x15), ("net_take_there.hex", 0x16), ("net_take_there_answer.hex", 0x16), ("net_fetch_there.hex", 0x17), ("net_there.hex", 0x18)]

# devlink_msg: the target reads the msg_type first (M5a §7.2); the part vector is a part as is.
DEVLINK_MSG_SEEDS = [("devlink_hello.hex", 0x01), ("devlink_offer.hex", 0x02), ("devlink_accept.hex", 0x03), ("devlink_confirm.hex", 0x04), ("devlink_abort.hex", 0x05), ("devlink_sealed.hex", 0x06), ("devlink_resume_hello.hex", 0x07), ("devlink_resume_offer.hex", 0x08), ("devlink_part0.hex", None)]

# ratchet_body: the target reads the piece count first.
BODY_N_SEEDS = [("ratchet_body.hex", 3)]

# request_body: the target reads a kind byte first (even = single-use, odd = reusable).
BODY_SEEDS = [("request_body_single.hex", 0), ("request_body_reusable.hex", 1), ("request_body_introduced.hex", 1)]

# block_object: the target reads one byte first, which of the five it is (M5c layouts §2, §3, §5).
BLOCK_SEEDS = [("mark_list.hex", 0), ("marks_one.hex", 1), ("marks_two.hex", 1), ("block_notice.hex", 2), ("unblock_plain.hex", 3), ("unblock_plain_link.hex", 3), ("unblock_sealed.hex", 4)]


def main():
    for target, patterns in SEEDS.items():
        out = os.path.join(HERE, "corpus", target)
        os.makedirs(out, exist_ok=True)
        n = 0
        for pat in patterns:
            for path in sorted(glob.glob(os.path.join(VEC, pat))):
                with open(path, encoding="utf-8") as f:
                    text = f.read()
                if path.endswith(".hex"):
                    data = bytes.fromhex("".join(text.split()))
                else:
                    data = text.strip().encode()
                with open(os.path.join(out, "seed-" + os.path.basename(path)), "wb") as f:
                    f.write(data)
                n += 1
        print(f"{target}: {n} seeds")
        if n == 0:
            raise SystemExit(f"no seeds for {target}")
    for target, seeds in GROUP_SEEDS.items():
        out = os.path.join(HERE, "corpus", target)
        os.makedirs(out, exist_ok=True)
        for pat, k in seeds:
            paths = sorted(glob.glob(os.path.join(VEC, pat)))
            if not paths:
                raise SystemExit(f"no seeds for {target}: {pat}")
            for path in paths:
                with open(path, encoding="utf-8") as f:
                    data = bytes([k]) + bytes.fromhex("".join(f.read().split()))
                with open(os.path.join(out, "seed-" + os.path.basename(path)), "wb") as f:
                    f.write(data)
        print(f"{target}: {len(os.listdir(out))} seeds")
    out = os.path.join(HERE, "corpus", "request_body")
    os.makedirs(out, exist_ok=True)
    for name, k in BODY_SEEDS:
        with open(os.path.join(VEC, name), encoding="utf-8") as f:
            data = bytes([k]) + bytes.fromhex("".join(f.read().split()))
        with open(os.path.join(out, "seed-" + name), "wb") as f:
            f.write(data)
    print(f"request_body: {len(BODY_SEEDS)} seeds")
    out = os.path.join(HERE, "corpus", "ratchet_body")
    os.makedirs(out, exist_ok=True)
    for name, k in BODY_N_SEEDS:
        with open(os.path.join(VEC, name), encoding="utf-8") as f:
            data = bytes([k]) + bytes.fromhex("".join(f.read().split()))
        with open(os.path.join(out, "seed-" + name), "wb") as f:
            f.write(data)
    print(f"ratchet_body: {len(BODY_N_SEEDS)} seeds")
    out = os.path.join(HERE, "corpus", "route_msg")
    os.makedirs(out, exist_ok=True)
    for name, k in ROUTE_MSG_SEEDS:
        with open(os.path.join(VEC, name), encoding="utf-8") as f:
            data = bytes([k]) + bytes.fromhex("".join(f.read().split()))
        with open(os.path.join(out, "seed-" + name), "wb") as f:
            f.write(data)
    print(f"route_msg: {len(ROUTE_MSG_SEEDS)} seeds")
    out = os.path.join(HERE, "corpus", "net_msg")
    os.makedirs(out, exist_ok=True)
    for name, k in NET_MSG_SEEDS:
        with open(os.path.join(VEC, name), encoding="utf-8") as f:
            data = bytes([k]) + bytes.fromhex("".join(f.read().split()))
        with open(os.path.join(out, "seed-" + name), "wb") as f:
            f.write(data)
    print(f"net_msg: {len(NET_MSG_SEEDS)} seeds")
    out = os.path.join(HERE, "corpus", "devlink_msg")
    os.makedirs(out, exist_ok=True)
    for name, k in DEVLINK_MSG_SEEDS:
        with open(os.path.join(VEC, name), encoding="utf-8") as f:
            data = bytes.fromhex("".join(f.read().split()))
        if k is not None:
            data = bytes([k]) + data
        with open(os.path.join(out, "seed-" + name), "wb") as f:
            f.write(data)
    print(f"devlink_msg: {len(DEVLINK_MSG_SEEDS)} seeds")
    for target, seeds in (("mailbox_msg", MAILBOX_MSG_SEEDS), ("reintro_notice", REINTRO_NOTICE_SEEDS), ("reintro_msg", REINTRO_MSG_SEEDS), ("block_object", BLOCK_SEEDS)):
        out = os.path.join(HERE, "corpus", target)
        os.makedirs(out, exist_ok=True)
        for name, k in seeds:
            with open(os.path.join(VEC, name), encoding="utf-8") as f:
                data = bytes([k]) + bytes.fromhex("".join(f.read().split()))
            with open(os.path.join(out, "seed-" + name), "wb") as f:
                f.write(data)
        print(f"{target}: {len(seeds)} seeds")
    for target, patterns in SYNC_BODY_SEEDS.items():
        out = os.path.join(HERE, "corpus", target)
        os.makedirs(out, exist_ok=True)
        n = 0
        for pat in patterns:
            for path in sorted(glob.glob(os.path.join(VEC, pat))):
                with open(path, encoding="utf-8") as f:
                    data = bytes.fromhex("".join(f.read().split()))
                with open(os.path.join(out, "seed-" + os.path.basename(path)), "wb") as f:
                    f.write(data[SYNC_HEADER_LEN:])
                n += 1
        print(f"{target}: {n} seeds")
        if n == 0:
            raise SystemExit(f"no seeds for {target}")
    # devlink_record: `list (0 state, 1 history) ‖ kind ‖ body` from the framed record vectors
    # (`kind ‖ ver ‖ len (4) ‖ body`).
    out = os.path.join(HERE, "corpus", "devlink_record")
    os.makedirs(out, exist_ok=True)
    names = sorted(glob.glob(os.path.join(VEC, "devrec_*.hex")))
    for path in names:
        with open(path, encoding="utf-8") as f:
            data = bytes.fromhex("".join(f.read().split()))
        name = os.path.basename(path)
        lst = 1 if name.startswith("devrec_h_") else 0
        with open(os.path.join(out, "seed-" + name), "wb") as f:
            f.write(bytes([lst, data[0]]) + data[6:])
    print(f"devlink_record: {len(names)} seeds")


if __name__ == "__main__":
    main()
