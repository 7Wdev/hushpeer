
    // ---- Stand-in's probes, rules A and B (appended inside `forward_tests`)

    /// f1: an active chat, 60 messages a day for 29 of the 30 days after the ack. Every id must have been
    /// offered to N before the window ends.
    #[test]
    fn si_f1_a_busy_chat_offers_every_id_before_the_window_ends() {
        let mut o = linked("si-f1", 91);
        let nd = o.n.device.device_id;
        let _ = start(&mut o, true);
        o.store_e.conn().execute("UPDATE forward_watch SET acked_ms = ?1", [T0 as i64]).unwrap();
        let (mut put, mut offered) = (0u32, 0usize);
        for h in 0..24 * 31u64 {
            let t = T0 + h * 3_600_000;
            if h < 24 * 29 {
                for _ in 0..2 + h % 2 {
                    put += 1;
                    let mut id = [0u8; 8];
                    id[..4].copy_from_slice(&put.to_be_bytes());
                    o.store_e.conn().execute("INSERT INTO forward_offer (new_device, account_id, message_id, received_ms) VALUES (?1, ?2, ?3, ?4)", params![&nd[..], &B[..], &id[..], t as i64]).unwrap();
                }
            }
            forward::expire(&mut o.store_e, t).unwrap();
            let due = forward::due_offers(o.store_e.conn(), t, &|d| *d == nd).unwrap();
            offered += due.iter().map(|d| d.2.len()).sum::<usize>();
            o.store_e.transaction(|tx, _| forward::offered(tx, &due, t)).unwrap();
        }
        assert_eq!(offered as u32, put, "ids offered, of those kept");
        o.cleanup();
    }

    /// f2: E gets a message after the day's offer, is switched off for 31 days, and starts again:
    /// the id must be offered before it expires.
    #[test]
    fn si_f2_ids_kept_before_a_long_stop_are_still_offered() {
        let mut o = linked("si-f2", 92);
        let (own, nd) = (o.e.account_id, o.n.device.device_id);
        let (mut b, _) = start(&mut o, true);
        let t = T0 + 60_000;
        let sent = b.send_content(&own, &text(&b, &own, "only E gets this", t), t, &mut o.rng).unwrap();
        let id = msgs(&sent, &own)[0];
        let got = o.deliver_e(&sent, t);
        e_hears(&mut o, &got, t);
        let n: i64 = o.store_e.conn().query_row("SELECT count(*) FROM forward_offer", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1, "kept for the next offer");
        // E is off for 31 days; then what `Live::forward_offers` does at its first tick
        let t = t + 31 * DAY;
        forward::expire(&mut o.store_e, t).unwrap();
        assert_eq!(forward::due_offers(o.store_e.conn(), t, &|d| *d == nd).unwrap(), vec![(nd, B, vec![id])], "offered once before it goes");
        o.cleanup();
    }

    /// f3: the clock runs a year fast for one tick, then is right again. B has not acknowledged
    /// the manifest: its messages must still be forwarded to N.
    #[test]
    fn si_f3_one_fast_tick_does_not_end_the_forwarding() {
        let mut o = linked("si-f3", 93);
        let own = o.e.account_id;
        let (mut b, _) = start(&mut o, false);
        forward::expire(&mut o.store_e, T0 + 365 * DAY).unwrap();
        let t = T0 + 3_600_000;
        let sent = b.send_content(&own, &text(&b, &own, "are you there", t), t, &mut o.rng).unwrap();
        let got = o.deliver_e(&sent, t);
        e_hears(&mut o, &got, t);
        assert_eq!(forward_rows(&o.store_e), 1, "B knows only E, so E must forward it");
        o.cleanup();
    }

    /// f4: the link is made under a clock a year slow; then the clock is right.
    #[test]
    fn si_f4_a_link_made_under_a_slow_clock_still_forwards() {
        let mut o = linked("si-f4", 94);
        let own = o.e.account_id;
        let (mut b, _) = start(&mut o, false);
        o.store_e.conn().execute("UPDATE forward_watch SET since_ms = ?1", [(T0 - 365 * DAY) as i64]).unwrap();
        forward::expire(&mut o.store_e, T0 + 60_000).unwrap();
        let t = T0 + 3_600_000;
        let sent = b.send_content(&own, &text(&b, &own, "are you there", t), t, &mut o.rng).unwrap();
        let got = o.deliver_e(&sent, t);
        e_hears(&mut o, &got, t);
        assert_eq!(forward_rows(&o.store_e), 1, "B knows only E, so E must forward it");
        o.cleanup();
    }

    /// f5: E blocks B while messages wait to be sent again to B's new phone: none may be left to
    /// go once B is a contact again.
    #[test]
    fn si_f5_a_block_drops_what_waits_for_the_blocked_contact() {
        let mut o = linked("si-f5", 95);
        let (own, ed) = (o.e.account_id, o.e.device.device_id);
        let evs = o.dev_e.send_content(&B, &text(&o.dev_e, &B, "one", T0), T0, &mut o.rng).unwrap();
        sstore::commit_rows(&mut o.store_e, &mut o.dev_e, &out_rows(&B, &own, &evs, T0).0, T0, &mut o.rng, |_| Ok(())).unwrap();
        o.store_e.conn().execute("DELETE FROM outbox", []).unwrap();
        assert_eq!(forward::queue_resends(&mut o.store_e, &own, &ed, &B, &conv_of(&B), &[BN], T0 + 1).unwrap(), 1);
        account::block(&mut o.store_e, &B, 1, T0 + 2).unwrap();
        assert_eq!(forward_rows(&o.store_e), 0, "waits for a blocked contact");
        o.cleanup();
    }

    /// f6: E sends a message, edits it, and B's only phone never fetched either. B moves to a new
    /// phone: it must get the message (in some form), not only an edit of one it never had.
    #[test]
    fn si_f6_an_edited_message_still_reaches_the_new_phone() {
        let mut o = linked("si-f6", 96);
        let (own, ed) = (o.e.account_id, o.e.device.device_id);
        let mut bn = Device::new(B, BN, XWingSecretKey::from_seed(SecretBytes::from_array([6; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([7; 32])));
        bn.known = vec![known_of(&o.dev_e)];
        let mut tag = 0;
        let evs = o.dev_e.send_content(&B, &text(&o.dev_e, &B, "helo", T0), T0, &mut o.rng).unwrap();
        let id = msgs(&evs, &B)[0];
        sstore::commit_rows(&mut o.store_e, &mut o.dev_e, &out_rows(&B, &own, &evs, T0).0, T0, &mut o.rng, |_| Ok(())).unwrap();
        let mut p = id.to_vec();
        p.extend_from_slice(b"hello");
        let ev2 = o.dev_e.send_content(&B, &obj(&o.dev_e, &B, ctype::EDIT, p, T0 + 1000), T0 + 1000, &mut o.rng).unwrap();
        let eid = msgs(&ev2, &B)[0];
        let content = o.dev_e.graphs[&B].nodes[&eid].content.clone();
        let a = view::Arrival { conv: conv_of(&B), id: eid, sender: own, own_account: own, content: &content, graph_pos: 1, now_ms: T0 + 1000, read_receipts: true };
        sstore::commit_rows(&mut o.store_e, &mut o.dev_e, &out_rows(&B, &own, &ev2, T0 + 1000).0, T0 + 1000, &mut o.rng, |tx| view::arrive(tx, &a).map(|_| ())).unwrap();
        // B's newer manifest: the old phone goes, the new one comes
        let t = T0 + DAY;
        o.store_e.conn().execute("DELETE FROM outbox WHERE to_account = ?1", params![&B[..]]).unwrap();
        o.dev_e.known.push(known_of(&bn));
        let setup = o.dev_e.setup(&known_of(&bn), None, t, &mut o.rng).unwrap();
        let mut at = to_dev(&mut bn, &mut tag, &setup, t, &mut o.rng);
        o.dev_e.forget_device(&B, &BD);
        forward::queue_resends(&mut o.store_e, &own, &ed, &B, &conv_of(&B), &[BN], t).unwrap();
        let re = drain_e(&mut o, t);
        at.extend(to_dev(&mut bn, &mut tag, &re, t, &mut o.rng));
        let got = msgs(&at, &own);
        assert!(got.contains(&eid), "control: the edit goes");
        assert!(got.contains(&id), "the new phone has an edit of a message it never gets");
        o.cleanup();
    }
}
