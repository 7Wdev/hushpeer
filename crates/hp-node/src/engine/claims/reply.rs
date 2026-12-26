//! What goes to a new contact before its address key set is here (M1a §5.4, §6.6; M1b §6.7): under
//! the reply tag, which the contact stops listening on once it has the first identity of this
//! account. What was published in between goes to it when its key set comes.

use super::*;
use crate::outbound::{device_tag, epoch_of, unstamped_with};

const DAY: u64 = 86_400_000;

/// What E publishes while its contact is away.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Publishes {
    Nothing,
    /// The manifest of a device linked just now.
    Link,
    /// The manifest and the key set of a revocation.
    Revocation,
}

/// How far the bundles of it are when the contact's key set comes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum When {
    /// With the router, under the reply tag.
    Built,
    /// The same, and the app has started again since.
    BuiltRestart,
    /// Still being made (postage), under the reply tag.
    Building,
    /// The app has started again since, and makes them once more (nobody has seen the ones it made).
    BuildingRestart,
}

impl When {
    fn building(self) -> bool {
        matches!(self, Self::Building | Self::BuildingRestart)
    }

    fn restarts(self) -> bool {
        matches!(self, Self::BuiltRestart | Self::BuildingRestart)
    }
}

/// E, whose account has a second device, and C, which joined it by an invite and has E's first
/// identity (so it hears the reply tag no more). E has C's manifest, not its key set.
struct Joined {
    w: World,
    c: Asks,
    ca: [u8; 32],
    cd: [u8; 16],
    second: [u8; 16],
}

fn aik(w: &mut World) -> hp_identity::keys::AccountKeys {
    let Engine { plat, live, .. } = w.eng.as_mut().unwrap();
    let l = live.as_ref().unwrap();
    l.account.aik(&l.store, &mut *plat.vault, &mut NoAuth).unwrap()
}

/// E's manifest with one more device, stored as a link stores it. Its version.
fn add_device(w: &mut World, seed: u64) -> ([u8; 16], u64) {
    let keys = aik(w);
    let mut rng = TestRng::seeded(seed);
    let l = w.live();
    let own = l.account.account_id;
    let nk = DeviceKeys::generate(&mut rng, &[]);
    let id = nk.device_id;
    let (rec, _) = create_spk(&nk.dsk, id, 1, T0 / 1000, &mut rng).unwrap();
    let entry = Account { account_id: own, aik_pub: keys.aik_pub.clone(), device: nk, display_name: String::new() }.device_entry(2);
    let old = account::load_manifest(&l.store, &own).unwrap().unwrap().0;
    let devices = old.devices.iter().cloned().chain([entry]).collect();
    let m = build_manifest(&keys.aik, devices, old.revoked.clone(), old.version, 2, &mut rng).unwrap();
    account::accept_manifest(&mut l.store, &m, Some(&own), T0).unwrap();
    account::accept_prekey(&mut l.store, &own, &rec, T0).unwrap();
    let v = account::load_manifest(&l.store, &own).unwrap().unwrap().0.version;
    (id, v)
}

fn joined(name: &str) -> Joined {
    joined_to(name, true)
}

/// The same; `two`: E's account has a second device.
fn joined_to(name: &str, two: bool) -> Joined {
    let mut w = world(name, false);
    let (ca, cd) = (w.c.acc.account_id, w.c.acc.device.device_id);
    let second = if two { add_device(&mut w, 90).0 } else { [0; 16] };
    w.run();
    let keys = copy_keys(&w.c.acc.device);
    let mut c = asks(&mut w, ca, keys, 41);
    c.knock(&mut w, InviteKind::SingleUse);
    let m = manifest_of(&w.c);
    let evs = c.says(&mut w, ctype::MANIFEST, m);
    w.deliver(&evs);
    w.run();
    assert_eq!(account::contact_state(&w.live().store, &ca).unwrap(), Some(false), "control: C is a contact");
    Joined { w, c, ca, cd, second }
}

impl Joined {
    /// The bundles of what is being built, under the tags that hold now, as the mint threads make
    /// them. They come back with [`Self::made`].
    fn mint(&mut self) -> Vec<(i64, Bundle, Vec<u64>)> {
        let now = self.w.now;
        let mut rng = TestRng::seeded(77);
        let l = self.w.live();
        type R = (Vec<u8>, Option<Vec<u8>>, Option<Vec<u8>>, Option<Vec<u8>>, u8);
        let mut out = Vec::new();
        for row in l.building.iter().copied().collect::<Vec<_>>() {
            // (a row that is gone meanwhile has a build all the same)
            let found: Option<R> = l.store.conn().query_row("SELECT envelope, to_account, to_device, tag0, kind FROM outbox WHERE out_id = ?1", [row], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).optional().unwrap();
            let Some((env, acc, dev, tag0, kind)) = found else { continue };
            let (acc, dev) = (acc.map(|a| <[u8; 32]>::try_from(a).unwrap()), dev.map(|d| <[u8; 16]>::try_from(d).unwrap()));
            let tag0 = tag0.map(|t| t.try_into().unwrap()).or_else(|| l.address(&acc?, dev, now)).unwrap();
            let key = l.cover_for(&tag0, kind, acc.as_ref(), dev.as_ref(), now).unwrap();
            out.push((row, unstamped_with(&env.try_into().unwrap(), tag0, &key, &[], None, now + 3 * DAY, &mut rng).unwrap(), Vec::new()));
        }
        out
    }

    /// The mint threads' own work, which goes on beside the tests and which nobody waits for here,
    /// counts as done.
    fn made(&mut self, minted: Vec<(i64, Bundle, Vec<u64>)>) {
        self.w.live().late = Arc::default();
        self.w.eng.as_mut().unwrap().input(EngineInput::Built(minted));
        self.w.run();
    }

    /// Everything that waits is built and with the router.
    fn build_all(&mut self) {
        // (what goes again by the receipts is built one bundle at a time)
        for _ in 0..1000 {
            let m = self.mint();
            if m.is_empty() {
                break;
            }
            self.made(m);
        }
        assert_eq!(self.w.count("SELECT count(*) FROM outbox WHERE bundle IS NULL AND ?1 = x''", &[]), 0, "control: all is built");
    }

    /// The tag C gave in its request.
    fn reply_tag(&mut self) -> [u8; 8] {
        account::route(&self.w.live().store, &self.ca).unwrap().unwrap().tag
    }

    /// The tags of the key set C has.
    fn set_tags(&self) -> Vec<[u8; 8]> {
        let set = account::own_aks(&self.w.c.store, &self.w.c.acc).unwrap();
        let key = SecretBytes::from_array(*set.tag_key.expose_secret());
        vec![device_tag(&key, &self.cd, self.w.now), hp_crypto::tag(&key, hp_crypto::TagKind::Account, epoch_of(self.w.now))]
    }

    /// What C reads of E's bundles, listening on these tags: type and payload.
    fn hears(&mut self, tags: &[[u8; 8]]) -> Vec<(u8, Vec<u8>)> {
        let rows: Vec<(Vec<u8>, Vec<u8>)> = {
            let mut st = self.w.live().store.conn().prepare("SELECT envelope, bundle FROM outbox WHERE bundle IS NOT NULL ORDER BY out_id").unwrap();
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|r| r.unwrap()).collect()
        };
        let (mut got, mut rng) = (Vec::new(), TestRng::seeded(300 + self.w.tag));
        for (env, b) in rows {
            if !tags.contains(&Bundle::decode(&b).unwrap().tags()[0]) {
                continue;
            }
            self.w.tag += 1;
            let env: [u8; ENVELOPE_LEN] = env.try_into().unwrap();
            for e in self.c.dev.deliver(self.w.tag, &env, self.w.now, &mut rng) {
                if let SEv::Msg { content, .. } = e {
                    let o = ContentObject::decode(&content).unwrap();
                    got.push((o.ctype, o.payload.clone()));
                }
            }
        }
        got
    }

    /// E's first set reaches C, which then listens on the reply tag no more.
    fn first_set_heard(&mut self) {
        self.build_all();
        let tag = self.reply_tag();
        let got = self.hears(&[tag]);
        for ct in [ctype::MANIFEST, ctype::PREKEY, ctype::ADDRESS_KEY_SET] {
            assert!(got.iter().any(|(c, _)| *c == ct), "control: C has E's {ct:#04x}");
        }
    }

    /// E publishes. What C must have of it in the end.
    fn publish(&mut self, what: Publishes) -> Vec<(u8, Vec<u8>)> {
        let (now, mut rng) = (self.w.now, TestRng::seeded(91));
        match what {
            Publishes::Nothing => return Vec::new(),
            Publishes::Link => {
                let (_, v) = add_device(&mut self.w, 92);
                let l = self.w.live();
                l.store.conn().execute("INSERT INTO manifest_publish_pending (id, version) VALUES (1, ?1)", [v as i64]).unwrap();
                l.publish_manifest(now, &mut rng);
                self.w.run();
            }
            Publishes::Revocation => {
                let keys = aik(&mut self.w);
                let second = self.second;
                let l = self.w.live();
                let (cur, base) = account::revocation_base(&l.store, &l.account, &second).unwrap();
                let m = hp_identity::manifest::revoke_device(&keys.aik, &cur, &second, now / 1000, &mut rng).unwrap();
                l.commit_revocation(&second, &base, &m, now, &mut rng).unwrap();
                self.w.run();
                // the key set, at the next tick
                let l = self.w.live();
                assert!(l.aks_after_revoke && !l.aks_held, "control: the manifest is written");
                l.aks_after_revoke = false;
                l.rotate_keys(now, &mut rng);
                self.w.run();
            }
        }
        let l = self.w.live();
        let mut must = vec![(ctype::MANIFEST, account::load_manifest(&l.store, &l.account.account_id).unwrap().unwrap().1)];
        if what == Publishes::Revocation {
            must.push((ctype::ADDRESS_KEY_SET, account::own_aks(&l.store, &l.account).unwrap().encode().unwrap().to_vec()));
        }
        must
    }

    /// C is there again: its prekey record and its key set come.
    fn key_set_comes(&mut self) {
        let rec = account::own_prekey_record(&self.w.c.store).unwrap();
        let set = account::own_aks(&self.w.c.store, &self.w.c.acc).unwrap().encode().unwrap().to_vec();
        for (ct, p) in [(ctype::PREKEY, rec.to_vec()), (ctype::ADDRESS_KEY_SET, set)] {
            let evs = self.c.says(&mut self.w, ct, p);
            self.w.deliver(&evs);
        }
        self.w.run();
        assert!(account::current_aks(&self.w.live().store, &self.ca).unwrap().is_some(), "control: the set is here");
    }

    /// How many manifests, prekey records and key sets E has written to C.
    fn identity_messages(&mut self) -> i64 {
        let own = self.w.live().account.account_id;
        self.w.count("SELECT count(*) FROM message WHERE sender_account_id = ?1 AND content_type IN (16, 17, 18)", &own)
    }

    fn marks(&mut self) -> (i64, i64) {
        let ca = self.ca;
        (self.w.count("SELECT count(*) FROM identity_due WHERE to_account = ?1", &ca), self.w.count("SELECT count(*) FROM forward_out WHERE to_account = ?1", &ca))
    }
}

/// E links a device, or revokes one, after C has its first identity and before C's key set is here
/// (C went away before it got out). C hears the reply tag no more, so all of it goes again under the
/// tags of C's key set when that comes, once, however far its bundles were, and the receipts
/// (`idsent`) send none of it beside that.
#[test]
fn what_was_published_before_the_key_set_came_goes_under_it() {
    let mut lost = Vec::new();
    for what in [Publishes::Link, Publishes::Revocation] {
        for when in [When::Built, When::BuiltRestart, When::Building, When::BuildingRestart] {
            let ctx = format!("{what:?}, {when:?}");
            let mut j = joined(&format!("reply-{what:?}-{when:?}"));
            j.first_set_heard();
            let must = j.publish(what);
            if when.restarts() {
                j.build_all();
                j.w.restart();
                j.w.run();
            }
            if !when.building() {
                j.build_all();
            }
            let minted = j.mint();
            assert_eq!(minted.is_empty(), !when.building(), "{ctx}: control");
            let wrote = j.identity_messages();
            j.key_set_comes();
            // the net below: it finds everything on its way
            let now = j.w.now + 60_000;
            assert_eq!(crate::idsent::due(&mut j.w.live().store, now).unwrap(), 0, "{ctx}: the receipts send nothing beside it");
            j.made(minted);
            j.build_all();
            assert_eq!((j.identity_messages(), j.marks()), (wrote, (0, 0)), "{ctx}: nothing is written or marked a second time");
            let tags = j.set_tags();
            let got = j.hears(&tags);
            for (ct, p) in &must {
                let n = got.iter().filter(|(c, q)| (c, q) == (ct, p)).count();
                if n != 1 {
                    lost.push(format!("{ctx}: type {ct:#04x} reaches C {n} times"));
                }
            }
            // nothing is left under the tag that C hears no more
            let tag = j.reply_tag();
            let old = bundle_tags(&mut j.w).into_iter().filter(|t| *t == tag).count();
            if old > 0 {
                lost.push(format!("{ctx}: {old} bundles under the reply tag"));
            }
        }
    }
    assert!(lost.is_empty(), "{lost:#?}");
}

/// The first tags of the bundles made, but for the answer to the request, which names the reply tag
/// itself.
fn bundle_tags(w: &mut World) -> Vec<[u8; 8]> {
    let mut st = w.live().store.conn().prepare("SELECT bundle FROM outbox WHERE bundle IS NOT NULL AND tag0 IS NULL").unwrap();
    st.query_map([], |r| r.get::<_, Vec<u8>>(0)).unwrap().map(|b| Bundle::decode(&b.unwrap()).unwrap().tags()[0]).collect()
}

/// The same for what the user writes: a message whose bundle was still being made for the reply tag.
#[test]
fn a_text_being_built_when_the_key_set_comes_goes_under_it() {
    let mut j = joined("reply-text");
    j.first_set_heard();
    let (ca, now, mut rng) = (j.ca, j.w.now, TestRng::seeded(93));
    j.w.live().send_obj(&ca, ctype::TEXT, b"hello Cee".to_vec(), now, &mut rng).unwrap();
    j.w.run();
    let minted = j.mint();
    assert_eq!(minted.len(), 1, "control");
    j.key_set_comes();
    j.made(minted);
    j.build_all();
    let tags = j.set_tags();
    assert!(j.hears(&tags).contains(&(ctype::TEXT, b"hello Cee".to_vec())));
}

/// Nothing was published in between: nothing is written, marked or sent to C beside what it hasn't
/// acked, and the first identity that is still being built goes on as it is, under the reply tag:
/// C listens on that until it has all of it, and making it twice would hold up every first contact.
/// But for the prekey records of an account with two devices: C stops listening once it has one of
/// them, so both go under its set.
#[test]
fn a_key_set_that_comes_after_nothing_new_sends_nothing_more() {
    // the first set with the router, or still being built
    for (built, two) in [(true, true), (false, true), (false, false)] {
        let mut j = joined_to(&format!("reply-nothing-{built}-{two}"), two);
        if built {
            j.first_set_heard();
        }
        j.publish(Publishes::Nothing);
        let minted = j.mint();
        assert_eq!(minted.is_empty(), built, "control");
        let envelopes = |j: &mut Joined| {
            let mut st = j.w.live().store.conn().prepare("SELECT envelope FROM outbox WHERE message_id IN (SELECT message_id FROM message WHERE content_type IN (16, 17, 18)) ORDER BY out_id").unwrap();
            st.query_map([], |r| r.get::<_, Vec<u8>>(0)).unwrap().map(|r| r.unwrap()).collect::<Vec<_>>()
        };
        let (wrote, rows) = (j.identity_messages(), envelopes(&mut j));
        assert_eq!(wrote, 3 + i64::from(two), "control: a manifest, a prekey record for each device, a key set");
        j.key_set_comes();
        assert_eq!((j.identity_messages(), j.marks()), (wrote, (0, 0)), "built {built}");
        assert_eq!(crate::idsent::due(&mut j.w.live().store, T0 + 61_000).unwrap(), 0, "built {built}");
        assert!(envelopes(&mut j).iter().all(|e| rows.contains(e)), "built {built}: no envelope that wasn't there");
        if !built {
            j.made(minted);
            let tag = j.reply_tag();
            let again = j.w.count("SELECT count(*) FROM outbox WHERE message_id IN (SELECT message_id FROM message WHERE content_type = 17) AND ?1 = x''", &[]) as usize;
            let again = if two { again } else { 0 };
            assert_eq!(bundle_tags(&mut j.w).into_iter().filter(|t| *t == tag).count(), rows.len() - again, "two {two}: the first identity, none of it built twice");
            // the one other thing: the binding of the link, which keeps its postage
            let l = j.w.live();
            let binding: Vec<u8> = l.store.conn().query_row("SELECT envelope FROM outbox WHERE bundle IS NULL AND to_account IS NOT NULL AND (message_id IS NULL OR message_id NOT IN (SELECT message_id FROM message WHERE content_type IN (16, 17, 18)))", [], |r| r.get(0)).unwrap();
            assert!(l.must_stamp.contains(&h16(&binding)) && l.building.len() == 1 + again, "two {two}: the binding is built again, with postage");
            let mut got = j.hears(&[tag]);
            for ct in [ctype::MANIFEST, ctype::ADDRESS_KEY_SET] {
                assert!(got.iter().any(|(c, _)| *c == ct), "two {two}: C has E's {ct:#04x}");
            }
            assert_eq!(got.iter().filter(|(c, _)| *c == ctype::PREKEY).count(), usize::from(!two));
            if two {
                j.build_all();
                let tags = j.set_tags();
                got = j.hears(&tags);
                assert_eq!(got.iter().filter(|(c, _)| *c == ctype::PREKEY).count(), 2, "the records of both devices");
            }
        }
    }
}

/// The write that takes the bundles back fails when the key set comes. It is done again soon, not
/// only at the next start.
#[test]
fn bundles_that_could_not_be_taken_back_are_a_little_later() {
    for when in [When::Built, When::Building] {
        let mut j = joined(&format!("reply-fails-{when:?}"));
        j.first_set_heard();
        let must = j.publish(Publishes::Link);
        if when == When::Built {
            j.build_all();
        }
        let minted = j.mint();
        let on = |j: &mut Joined, sql: &str| j.w.live().store.conn().execute_batch(sql).unwrap();
        on(&mut j, "CREATE TEMP TRIGGER no_take BEFORE UPDATE OF bundle ON main.outbox WHEN NEW.bundle IS NULL BEGIN SELECT RAISE(ABORT, 'test'); END;");
        j.key_set_comes();
        let tag = j.reply_tag();
        j.made(minted);
        assert!(bundle_tags(&mut j.w).contains(&tag), "{when:?}: control: it failed");
        on(&mut j, "DROP TRIGGER no_take;");
        j.w.eng.as_mut().unwrap().input(EngineInput::Tick);
        j.w.run();
        j.build_all();
        assert!(!bundle_tags(&mut j.w).contains(&tag), "{when:?}: none is left under the reply tag");
        let tags = j.set_tags();
        let got = j.hears(&tags);
        for m in &must {
            assert_eq!(got.iter().filter(|g| *g == m).count(), 1, "{when:?}");
        }
    }
}

/// C was away for longer than the bundles last (72 hours), and for longer than the one time they go
/// again by themselves. Nothing of them is left to take back when its key set comes: the receipts
/// (`idsent`) send it then, under that set's tags.
#[test]
fn what_ran_out_before_the_key_set_came_goes_by_the_receipts() {
    for what in [Publishes::Link, Publishes::Revocation] {
        let mut j = joined(&format!("reply-ranout-{what:?}"));
        j.first_set_heard();
        let must = j.publish(what);
        let (now, mut rng) = (j.w.now, TestRng::seeded(94));
        for k in 0..3 {
            j.build_all();
            j.w.live().store.conn().execute("DELETE FROM outbox", []).unwrap();
            if k == 2 {
                j.key_set_comes();
            }
            let l = j.w.live();
            let n = crate::idsent::due(&mut l.store, now).unwrap();
            assert_eq!(n > 0, k != 1, "{what:?}: once by itself, then when C shows itself");
            l.forward_step(now, &mut rng);
            j.w.run();
        }
        j.build_all();
        let tags = j.set_tags();
        let got = j.hears(&tags);
        for m in &must {
            assert_eq!(got.iter().filter(|g| *g == m).count(), 1, "{what:?}");
        }
    }
}

/// For a contact that the user blocked meanwhile, its key set does nothing: nothing is written or
/// marked for it, and nothing goes again. (What was with the router before the block runs out there.)
#[test]
fn a_blocked_contact_gets_nothing_of_it() {
    for when in [When::Built, When::Building] {
        let mut j = joined(&format!("reply-block-{when:?}"));
        j.first_set_heard();
        j.publish(Publishes::Link);
        if when == When::Built {
            j.build_all();
        }
        let minted = j.mint();
        let ca = j.ca;
        j.w.eng.as_mut().unwrap().input(EngineInput::Command(1, Command::Block { conv: ConvId(conv_of(&ca)) }));
        j.w.run();
        let rows = |j: &mut Joined| j.w.count("SELECT count(*) FROM outbox WHERE to_account = ?1", &ca);
        let (wrote, before) = (j.identity_messages(), rows(&mut j));
        let rec = account::own_prekey_record(&j.w.c.store).unwrap();
        let set = account::own_aks(&j.w.c.store, &j.w.c.acc).unwrap().encode().unwrap().to_vec();
        for (ct, p) in [(ctype::PREKEY, rec.to_vec()), (ctype::ADDRESS_KEY_SET, set)] {
            let evs = j.c.says(&mut j.w, ct, p);
            j.w.deliver(&evs);
        }
        j.w.run();
        j.made(minted);
        assert!(account::current_aks(&j.w.live().store, &ca).unwrap().is_none(), "{when:?}: control: its set isn't taken");
        assert_eq!((j.identity_messages(), rows(&mut j)), (wrote, before), "{when:?}");
        let tags = j.set_tags();
        assert!(!bundle_tags(&mut j.w).iter().any(|t| tags.contains(t)), "{when:?}: nothing under its set");
        assert!(j.w.live().building.is_empty(), "{when:?}: nothing is built again");
        assert_eq!(j.marks(), (0, 0), "{when:?}");
        let l = j.w.live();
        assert!(l.out.iter().all(|r| r.to_account != Some(ca)) && l.built_rows.is_empty(), "{when:?}");
    }
}

/// C changes its key set again and again and acks nothing: one small message of C's each time. How
/// often does E make its bundles to C, each with postage? And the user's message to somebody else
/// waits behind them.
#[test]
fn a_contact_that_changes_its_set_all_the_time_makes_no_work_without_end() {
    let mut j = joined("reply-sets");
    j.first_set_heard();
    j.key_set_comes();
    j.build_all();
    let (ca, now, mut rng) = (j.ca, j.w.now, TestRng::seeded(94));
    for k in 0..30 {
        j.w.live().send_obj(&ca, ctype::TEXT, format!("text {k}").into_bytes(), now, &mut rng).unwrap();
    }
    j.w.run();
    j.build_all();
    let mut made = Vec::new();
    for k in 1..=10u8 {
        j.w.now += 60_000;
        let mut set = account::own_aks(&j.w.c.store, &j.w.c.acc).unwrap();
        set.aks_version += u64::from(k);
        set.tag_key = hp_wire::SecretKey32::from_bytes([k; 32]);
        let p = set.encode().unwrap().to_vec();
        let evs = j.c.says(&mut j.w, ctype::ADDRESS_KEY_SET, p);
        j.w.deliver(&evs);
        j.w.run();
        let mut n = 0;
        for _ in 0..100 {
            let m = j.mint();
            if m.is_empty() {
                break;
            }
            n += m.len();
            j.made(m);
        }
        made.push(n);
    }
    let all: usize = made.iter().sum();
    eprintln!("REVIEW sets: 30 texts wait; bundles made again after each of 10 new sets, one a minute: {made:?}");
    assert!(all <= 3 * made[0], "{made:?}");
}
