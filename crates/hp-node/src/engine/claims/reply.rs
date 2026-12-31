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
        self.w.live().stamps = Arc::default();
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

const MINUTE: u64 = 60_000;

/// C's address key set number `k` after its first: with its own tags, naming manifest `manifest`.
fn set_of(j: &Joined, k: u8, manifest: u64) -> hp_wire::AddressKeySet {
    let mut set = account::own_aks(&j.w.c.store, &j.w.c.acc).unwrap();
    set.aks_version += u64::from(k);
    set.manifest_version = manifest;
    set.tag_key = hp_wire::SecretKey32::from_bytes([k; 32]);
    set
}

/// C's manifest as the last one with `devices` and `revoked` (none of them has a session here).
fn next_manifest(j: &mut Joined, last: &hp_wire::Manifest, devices: Vec<hp_wire::DeviceEntry>, revoked: Vec<[u8; 16]>) -> (hp_wire::Manifest, Vec<u8>) {
    let c = &mut j.w.c;
    let keys = c.acc.aik(&c.store, &mut c.vault, &mut NoAuth).unwrap();
    let b = build_manifest(&keys.aik, devices, revoked, last.version, last.version + 1, &mut j.w.rng).unwrap();
    (hp_wire::Manifest::decode(&b).unwrap(), b)
}

impl Joined {
    /// C is a contact with its first set, and E has nothing that isn't built.
    fn settled(name: &str) -> Joined {
        let mut j = joined(name);
        j.first_set_heard();
        j.key_set_comes();
        j.build_all();
        j
    }

    fn clock(&mut self, now: u64) {
        self.w.now = now;
        self.w.eng.as_mut().unwrap().plat.clock = Arc::new(At(now));
    }

    fn tick(&mut self) {
        self.w.eng.as_mut().unwrap().input(EngineInput::Tick);
        self.w.run();
    }

    fn text(&mut self, t: &str) {
        let (ca, now, mut rng) = (self.ca, self.w.now, TestRng::seeded(400 + self.w.tag));
        self.w.tag += 1;
        self.w.live().send_obj(&ca, ctype::TEXT, t.as_bytes().to_vec(), now, &mut rng).unwrap();
        self.w.run();
    }

    fn c_says(&mut self, ct: u8, p: Vec<u8>) {
        let evs = self.c.says(&mut self.w, ct, p);
        self.w.deliver(&evs);
        self.w.run();
    }

    /// The version of the manifest C's first set names.
    fn manifest(&self) -> u64 {
        account::own_aks(&self.w.c.store, &self.w.c.acc).unwrap().manifest_version
    }

    fn set(&mut self, k: u8, manifest: u64) {
        let p = set_of(self, k, manifest).encode().unwrap().to_vec();
        self.c_says(ctype::ADDRESS_KEY_SET, p);
    }

    /// Under which of C's sets the bundles of its rows are, each once.
    fn under(&mut self) -> BTreeSet<u8> {
        let (now, ca) = (self.w.now, self.ca);
        let rows: Vec<(Option<Vec<u8>>, Vec<u8>)> = {
            let mut st = self.w.live().store.conn().prepare("SELECT to_device, bundle FROM outbox WHERE to_account = ?1 AND tag0 IS NULL AND bundle IS NOT NULL").unwrap();
            st.query_map([&ca[..]], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|r| r.unwrap()).collect()
        };
        let of = |dev: &Option<Vec<u8>>, k: u8| {
            let key = SecretBytes::from_array([k; 32]);
            match dev {
                Some(d) => device_tag(&key, &d.as_slice().try_into().unwrap(), now),
                None => hp_crypto::tag(&key, hp_crypto::TagKind::Account, epoch_of(now)),
            }
        };
        rows.iter().map(|(d, b)| (1..=20).find(|k| of(d, *k) == Bundle::decode(b).unwrap().tags()[0]).unwrap_or(0)).collect()
    }

    /// C's rows with their bundles.
    fn rows(&mut self) -> BTreeMap<i64, Option<Vec<u8>>> {
        let ca = self.ca;
        let mut st = self.w.live().store.conn().prepare("SELECT out_id, bundle_id FROM outbox WHERE to_account = ?1 AND tag0 IS NULL").unwrap();
        st.query_map([&ca[..]], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|r| r.unwrap()).collect()
    }

    /// Builds all that waits: how many of the rows that had a bundle in `before` have another one.
    fn again(&mut self, before: &BTreeMap<i64, Option<Vec<u8>>>) -> usize {
        self.build_all();
        let now = self.rows();
        before.iter().filter(|(k, b)| b.is_some() && now.get(k).is_some_and(|n| n != *b)).count()
    }
}

/// M1b §6.7: the first new set is acted on at once, the next ones once the hour is over, all of
/// them once and under the newest. What is written meanwhile goes under the newest at once, also
/// what is still being built at the end of the hour: that isn't built twice. Rows to another device
/// of C's and to its account go with the rest.
#[test]
fn a_contacts_new_sets_are_acted_on_once_an_hour() {
    let mut j = Joined::settled("sets-hour");
    let m = j.manifest();
    for k in 0..3 {
        j.text(&format!("text {k}"));
    }
    let on = |j: &mut Joined, sql: &str| j.w.live().store.conn().execute(sql, []).unwrap();
    for dev in ["x'dddddddddddddddddddddddddddddddd'", "NULL"] {
        let sql = format!("INSERT INTO outbox (envelope, to_account, to_device, created_ms, kind, expiry_ms) SELECT zeroblob(length(envelope)), to_account, {dev}, created_ms, kind, expiry_ms FROM outbox ORDER BY out_id DESC LIMIT 1");
        assert_eq!(on(&mut j, &sql), 1, "{dev}");
    }
    j.w.run();
    j.build_all();
    let mut was = j.rows();
    let all = was.len();
    let t = j.w.now + MINUTE;
    j.clock(t);
    j.set(1, m);
    assert_eq!((j.again(&was), j.under()), (all, BTreeSet::from([1])), "the first one at once");
    was = j.rows();
    let n1 = was.len();
    for k in 2..=4u8 {
        j.clock(t + u64::from(k) * MINUTE);
        j.set(k, m);
        assert_eq!(j.again(&was), 0, "set {k} waits");
    }
    j.text("meanwhile");
    assert_eq!((j.again(&was), j.under()), (0, BTreeSet::from([1, 4])), "what is new goes under the newest");
    j.clock(t + 60 * MINUTE - 1);
    j.tick();
    assert_eq!(j.again(&was), 0, "not before the hour is over");
    // one more is being built when it is
    was = j.rows();
    j.text("just now");
    let minted = j.mint();
    assert!(!minted.is_empty(), "control");
    j.clock(t + 60 * MINUTE);
    j.tick();
    j.made(minted.clone());
    for (row, b, _) in &minted {
        assert_eq!(j.rows()[row].as_deref(), Some(&b.bundle_id()[..]), "it is under the newest set already, and isn't built twice");
    }
    assert_eq!((j.again(&was), j.under()), (n1, BTreeSet::from([4])), "the rest, once, but not what was written meanwhile");
    // and it is over with that
    was = j.rows();
    for h in [1, 60, 61, 130] {
        j.clock(t + (60 + h) * MINUTE);
        j.tick();
        assert_eq!(j.again(&was), 0, "{h} minutes on");
    }
    let key = SecretBytes::from_array([4; 32]);
    let tags = [device_tag(&key, &j.cd, j.w.now)];
    let texts: Vec<Vec<u8>> = j.hears(&tags).into_iter().filter(|(c, _)| *c == ctype::TEXT).map(|(_, p)| p).collect();
    assert_eq!(texts, ["text 0", "text 1", "text 2", "meanwhile", "just now"].map(|t| t.as_bytes().to_vec()), "each once, in order");
    // the hour is over: the next one at once
    was = j.rows();
    j.set(5, m);
    assert_eq!((j.again(&was), j.under()), (was.len(), BTreeSet::from([5])));
}

/// The app starts again within the hour: what waited goes under the newest set then, once.
#[test]
fn a_restart_within_the_hour_makes_one_more_round() {
    let mut j = Joined::settled("sets-restart");
    let m = j.manifest();
    j.text("hello");
    j.build_all();
    let t = j.w.now + MINUTE;
    for k in 1..=2u8 {
        j.clock(t + u64::from(k) * MINUTE);
        j.set(k, m);
        j.build_all();
    }
    assert_eq!(j.under(), BTreeSet::from([1]), "control: the second one waits");
    for n in 0..3 {
        j.w.restart();
        j.w.run();
        j.build_all();
        assert_eq!(j.under(), BTreeSet::from([2]), "start {n}");
    }
    j.set(3, m);
    j.build_all();
    let was = j.rows();
    j.set(4, m);
    assert_eq!((j.again(&was), j.under()), (0, BTreeSet::from([3])), "the first at once, then the hour again");
}

/// C revokes a device within the hour. That device knows the tags of the set before, so what waits
/// for C goes under the revocation's set at once: each revocation once, whatever else C sends.
#[test]
fn the_set_of_a_revocation_does_not_wait_for_the_hour() {
    let mut j = Joined::settled("sets-revoke");
    let m0 = account::load_manifest(&j.w.c.store, &j.w.c.acc.account_id).unwrap().unwrap().0;
    let gone: Vec<hp_wire::DeviceEntry> = (0..2u64)
        .map(|k| {
            let keys = DeviceKeys::generate(&mut TestRng::seeded(700 + k), &[]);
            Account { account_id: j.ca, aik_pub: j.w.c.acc.aik_pub.clone(), device: keys, display_name: String::new() }.device_entry(2)
        })
        .collect();
    let with = |j: &mut Joined, last: &hp_wire::Manifest, on: &[usize], off: &[usize]| {
        let devices = m0.devices.iter().cloned().chain(on.iter().map(|i| gone[*i].clone())).collect();
        next_manifest(j, last, devices, off.iter().map(|i| gone[*i].device_id).collect())
    };
    // C has two more devices
    let (m1, b) = with(&mut j, &m0, &[0, 1], &[]);
    j.c_says(ctype::MANIFEST, b);
    j.text("hello");
    j.build_all();
    let t = j.w.now;
    let mut k = 0;
    let mut step = |j: &mut Joined, manifest: u64, goes: bool, why: &str| {
        k += 1;
        let (was, before) = (j.rows(), j.under());
        j.clock(t + u64::from(k) * MINUTE);
        j.set(k, manifest);
        assert_eq!(j.again(&was), if goes { was.len() } else { 0 }, "{why}");
        assert_eq!(j.under(), if goes { BTreeSet::from([k]) } else { before }, "{why}");
    };
    step(&mut j, m1.version, true, "the first one");
    step(&mut j, m1.version, false, "within the hour");
    // it revokes one, and a set from before that comes after the manifest
    let (m2, b) = with(&mut j, &m1, &[1], &[0]);
    j.c_says(ctype::MANIFEST, b);
    step(&mut j, m1.version, false, "a set from before the revocation");
    step(&mut j, m2.version, true, "the revocation's");
    step(&mut j, m2.version, false, "another one under the same manifest");
    let (m3, b) = with(&mut j, &m2, &[1], &[0]);
    j.c_says(ctype::MANIFEST, b);
    step(&mut j, m3.version, false, "a newer manifest that revokes nobody");
    // the list gets shorter and longer again: that isn't a new revocation
    let (m4, b) = with(&mut j, &m3, &[1], &[]);
    j.c_says(ctype::MANIFEST, b);
    step(&mut j, m4.version, false, "a shorter list");
    let (m5, b) = with(&mut j, &m4, &[1], &[0]);
    j.c_says(ctype::MANIFEST, b);
    step(&mut j, m5.version, false, "the same device once more");
    let (m6, b) = with(&mut j, &m5, &[], &[0, 1]);
    j.c_says(ctype::MANIFEST, b);
    step(&mut j, m6.version, true, "the second revocation");
    step(&mut j, m6.version, false, "within the hour");
}

/// The same when the app was killed between the revocation's manifest and its set, and a set that C
/// made before the revocation comes first: that one starts the hour, and the revocation's goes at once.
#[test]
fn the_set_of_a_revocation_does_not_wait_after_a_restart_before_it() {
    let mut j = Joined::settled("sets-revoke-restart");
    let m0 = account::load_manifest(&j.w.c.store, &j.w.c.acc.account_id).unwrap().unwrap().0;
    let keys = DeviceKeys::generate(&mut TestRng::seeded(710), &[]);
    let gone = Account { account_id: j.ca, aik_pub: j.w.c.acc.aik_pub.clone(), device: keys, display_name: String::new() }.device_entry(2);
    let (m1, b) = next_manifest(&mut j, &m0, m0.devices.iter().cloned().chain([gone.clone()]).collect(), vec![]);
    j.c_says(ctype::MANIFEST, b);
    j.set(1, m1.version);
    j.text("hello");
    j.build_all();
    let (m2, b) = next_manifest(&mut j, &m1, m0.devices.clone(), vec![gone.device_id]);
    j.c_says(ctype::MANIFEST, b);
    j.w.restart();
    j.w.run();
    j.build_all();
    assert_eq!(j.under(), BTreeSet::from([1]), "control: the set before is in force");
    let was = j.rows();
    j.set(2, m1.version);
    assert_eq!((j.again(&was), j.under()), (was.len(), BTreeSet::from([2])), "control: this one starts the hour");
    let was = j.rows();
    j.set(3, m2.version);
    assert_eq!((j.again(&was), j.under()), (was.len(), BTreeSet::from([3])), "the revocation's");
    let was = j.rows();
    j.set(4, m2.version);
    assert_eq!((j.again(&was), j.under()), (0, BTreeSet::from([3])), "the next one waits");
}

/// The user blocks C while a set of its waits for the hour: nothing is built again for it, not at
/// the block, not when the hour is over, not after a start, nor when C is no longer blocked (it
/// isn't a contact then).
#[test]
fn nothing_goes_again_for_a_contact_blocked_within_the_hour() {
    for restart in [false, true] {
        let mut j = Joined::settled(&format!("sets-block-{restart}"));
        let m = j.manifest();
        j.text("hello");
        j.build_all();
        let t = j.w.now + MINUTE;
        for k in 1..=2u8 {
            j.clock(t + u64::from(k) * MINUTE);
            j.set(k, m);
            j.build_all();
        }
        // (after a start the rows for a blocked contact have no address, and wait)
        let build = |j: &mut Joined| {
            for _ in 0..3 {
                let m = j.mint();
                j.made(m);
            }
        };
        let conv = ConvId(conv_of(&j.ca));
        j.w.eng.as_mut().unwrap().input(EngineInput::Command(1, Command::Block { conv }));
        j.w.run();
        if restart {
            j.w.restart();
            j.w.run();
        }
        j.clock(t + 70 * MINUTE);
        j.tick();
        build(&mut j);
        assert!(!j.under().contains(&2), "restart {restart}: nothing under the set that waited");
        j.w.eng.as_mut().unwrap().input(EngineInput::Command(2, Command::Unblock { conv }));
        j.w.run();
        j.clock(t + 71 * MINUTE);
        j.tick();
        build(&mut j);
        assert!(!j.under().contains(&2), "restart {restart}: nor then");
    }
}

/// C's new key set has all that waits for C built again, and C can send sets without end. What the user writes
/// to somebody else meanwhile doesn't stand behind it.
#[test]
fn what_a_new_set_has_built_again_does_not_hold_up_a_message_to_another() {
    use crate::stamps::{Entry, Rank};
    let mut j = Joined::settled("sets-rank");
    let m = j.manifest();
    let d = peer("sets-rank-d", 5);
    let (da, now, mut rng) = (d.acc.account_id, j.w.now, TestRng::seeded(96));
    {
        let l = j.w.live();
        account::accept_manifest(&mut l.store, &manifest_of(&d), Some(&da), now).unwrap();
        account::add_contact(&mut l.store, &da, "Dee", &account::own_aks(&d.store, &d.acc).unwrap(), now, &mut rng).unwrap();
    }
    j.w.eng.as_mut().unwrap().refresh_contacts();
    j.w.run();
    j.build_all();
    for k in 0..2 {
        j.text(&format!("text {k}"));
    }
    j.build_all();
    // the test is the worker: it is at a stamp
    let stamps: Arc<crate::stamps::Stamps<Stamp>> = Arc::default();
    j.w.live().stamps = stamps.clone();
    let mut worker = stamps.push([Entry { rank: Rank::Late, who: None, needed: false, job: Stamp::Late(-1, [0; 16]) }], std::time::Instant::now()).unwrap();
    assert!(worker.take(|_| None::<()>).is_some());
    let waits = |j: &mut Joined| {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while stamps.waiting() != j.w.live().building.len() {
            assert!(std::time::Instant::now() < end, "{} of {}", stamps.waiting(), j.w.live().building.len());
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        stamps.waiting()
    };
    let evs = {
        let p = set_of(&j, 1, m).encode().unwrap().to_vec();
        j.c.says(&mut j.w, ctype::ADDRESS_KEY_SET, p)
    };
    j.w.deliver(&evs);
    j.w.run();
    let again = waits(&mut j);
    assert!(again >= 4, "control: C's texts and the manifest wait again: {again}");
    // now the user writes to D
    let l = j.w.live();
    let mut row = OutRow::bare([7; ENVELOPE_LEN]);
    (row.to_account, row.to_device, row.conv_id, row.message_id) = (Some(da), Some(d.acc.device.device_id), Some(conv_of(&da)), Some([9; 8]));
    l.out.push(row);
    l.dirty = true;
    let c = l.store.conn();
    c.execute("INSERT OR IGNORE INTO conversation (conv_id, kind, peer_account_id) VALUES (?1, 1, ?2)", params![&conv_of(&da)[..], &da[..]]).unwrap();
    let sql = "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state) VALUES (?1, ?2, ?3, zeroblob(16), ?4, ?4, ?5, x'00', 1)";
    c.execute(sql, params![&conv_of(&da)[..], &[9u8; 8][..], &l.account.account_id[..], now as i64, ctype::TEXT]).unwrap();
    j.w.run();
    assert_eq!(waits(&mut j), again + 1);
    let Some((Stamp::Bundle { row, .. }, _)) = worker.take(|_| None::<()>) else { panic!("a bundle") };
    let to: Vec<u8> = j.w.live().store.conn().query_row("SELECT to_account FROM outbox WHERE out_id = ?1", [row], |r| r.get(0)).unwrap();
    assert_eq!(to, da, "D's is next");
    drop(worker);
    let _ = std::fs::remove_dir_all(&d.dir);
}

/// What is built again for C comes after what waits for somebody else, though its rows are older.
/// Among C's own, what the user wrote doesn't wait behind control objects, and each group keeps its
/// order (M1b §6.7).
#[test]
fn what_goes_again_for_a_contact_comes_after_what_waits_for_others() {
    let mut j = Joined::settled("sets-behind");
    let m = j.manifest();
    let d = peer("sets-behind-d", 5);
    let (da, now, mut rng) = (d.acc.account_id, j.w.now, TestRng::seeded(95));
    {
        let l = j.w.live();
        account::accept_manifest(&mut l.store, &manifest_of(&d), Some(&da), now).unwrap();
        account::add_contact(&mut l.store, &da, "Dee", &account::own_aks(&d.store, &d.acc).unwrap(), now, &mut rng).unwrap();
    }
    j.w.eng.as_mut().unwrap().refresh_contacts();
    j.w.run();
    j.build_all();
    for k in 0..2 {
        j.text(&format!("text {k}"));
    }
    j.build_all();
    // in the step in which C's set comes, the user writes to D and to C
    let (tx, mut rx) = mpsc::unbounded_channel();
    j.w.eng.as_mut().unwrap().me = tx;
    j.w.live().stamps = Arc::default();
    let evs = {
        let p = set_of(&j, 1, m).encode().unwrap().to_vec();
        j.c.says(&mut j.w, ctype::ADDRESS_KEY_SET, p)
    };
    j.w.deliver(&evs);
    let ca = j.ca;
    let l = j.w.live();
    l.send_obj(&ca, ctype::TEXT, b"text 2".to_vec(), now, &mut rng).unwrap();
    // (a row as a text to D's device has it; there is no session with D here)
    let mut row = l.out.iter().rfind(|r| r.to_account == Some(ca)).cloned().unwrap();
    (row.to_account, row.to_device, row.conv_id, row.message_id, row.envelope) = (Some(da), Some(d.acc.device.device_id), Some(conv_of(&da)), Some([9; 8]), [7; ENVELOPE_LEN]);
    l.out.push(row);
    let c = l.store.conn();
    c.execute("INSERT OR IGNORE INTO conversation (conv_id, kind, peer_account_id) VALUES (?1, 1, ?2)", params![&conv_of(&da)[..], &da[..]]).unwrap();
    let sql = "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state) VALUES (?1, ?2, ?3, zeroblob(16), ?4, ?4, ?5, x'00', 1)";
    c.execute(sql, params![&conv_of(&da)[..], &[9u8; 8][..], &l.account.account_id[..], now as i64, ctype::TEXT]).unwrap();
    j.w.run();
    let wait = j.w.live().building.len();
    let to = |j: &mut Joined, row: i64| j.w.live().store.conn().query_row("SELECT to_account FROM outbox WHERE out_id = ?1", [row], |r| r.get::<_, Vec<u8>>(0)).unwrap();
    let mut order = Vec::new();
    while order.len() < wait {
        let Some(EngineInput::Built(v)) = rx.blocking_recv() else { continue };
        order.extend(v.into_iter().map(|(row, ..)| row));
    }
    let whose: Vec<bool> = order.iter().map(|r| to(&mut j, *r) == ca).collect();
    assert!(whose.len() >= 4 && !whose[0] && whose[1..].iter().all(|c| *c), "D's first: {whose:?}");
    assert_eq!(order[0], *order.iter().max().unwrap(), "D's row is the youngest: {order:?}");
    // C's: first the manifest that its device lacks, then the three texts, then the rest
    let sql = "SELECT m.content_type FROM outbox o JOIN message m ON m.conv_id = o.conv_id AND m.message_id = o.message_id WHERE o.out_id = ?1";
    let types: Vec<Option<u8>> = order[1..].iter().map(|r| j.w.live().store.conn().query_row(sql, [r], |r| r.get(0)).ok()).collect();
    let text = |t: &Option<u8>| *t == Some(ctype::TEXT);
    let (from, n) = (types.iter().position(text).unwrap(), types.iter().filter(|t| text(t)).count());
    assert_eq!(n, 3, "{types:?}");
    assert!(types[..from].iter().all(|t| *t == Some(ctype::MANIFEST)), "only a manifest that C lacks goes before a text: {types:?}");
    assert!(types[from..from + n].iter().all(text), "the texts together: {types:?}");
    let c = &order[1..];
    assert!([&c[..from], &c[from..from + n], &c[from + n..]].iter().all(|g| g.is_sorted()), "each group in order: {order:?}");
    let _ = std::fs::remove_dir_all(&d.dir);
}
