//! Links after a revocation (M5a §3.2 step 4, §4.2; orch's rulings 7812318125 and 7812439098,
//! the Stand-in's 7812342121): the revoker closes its open links with an `InviteRevoked` each; a
//! device that applies the own manifest closes the links the removed device made and its own,
//! each with an `InviteRevoked`, and reports them; an invite op whose maker is revoked is stored
//! revoked, without its seeds.

mod common;

use common::*;
use hp_crypto::test_rng::TestRng;
use hp_identity::account::{self, IdentityEvent, InviteOptions, ReplacedLink};
use hp_identity::keys::{AccountKeys, DeviceKeys};
use hp_identity::manifest::build_manifest;
use hp_identity::prekey::create_spk;
use hp_identity::syncrepair::{RepairMemory, SyncHashKey};
use hp_identity::syncstore::{self, Effect, OwnDevices};
use hp_identity::transfer::export_state;
use hp_identity::Account;
use hp_platform::{InMemoryVault, NoAuth};
use hp_store::sql::OptionalExtension;
use hp_store::Store;
use hp_wire::sync::{sync_kind, SyncOp};
use hp_wire::InviteKind;

type Dev = [u8; 16];

fn rng() -> TestRng {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0x11_5eed);
    TestRng::seeded(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
}

fn n_keys(seed: u64) -> DeviceKeys {
    DeviceKeys::generate(&mut TestRng::seeded(seed), &[])
}

/// An own device linked from E, with its vault kept so that its store can be opened again.
struct Linked {
    store: Store,
    account: Account,
    dir: std::path::PathBuf,
    vault: InMemoryVault,
}

impl Linked {
    fn dev(&self) -> Dev {
        self.account.device.device_id
    }

    fn own(&self) -> OwnDevices {
        OwnDevices::load(&self.store, &self.account).unwrap()
    }

    /// A stop: the store is opened again from disk.
    fn reopen(&mut self) {
        self.store = Store::open(&self.dir, &mut self.vault, &mut NoAuth).unwrap();
        self.account = Account::load(&self.store).unwrap();
    }
}

impl Drop for Linked {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// E, D and S: one account, three devices of its manifest (D and S linked from E).
struct Trio {
    e: Node,
    d: Linked,
    s: Linked,
    keys: AccountKeys,
    hk: SyncHashKey,
}

fn trio(name: &str, seed: u64) -> Trio {
    let mut e = Node::new(name, seed);
    let keys = e.account.aik(&e.store, &mut e.vault, &mut NoAuth).unwrap();
    let entry = |k: DeviceKeys, n: u64| Account { account_id: e.account.account_id, aik_pub: keys.aik_pub.clone(), device: k, display_name: String::new() }.device_entry(n);
    let devs = vec![e.account.device_entry(1), entry(n_keys(seed + 2), 2), entry(n_keys(seed + 4), 3)];
    let (cur, _) = account::load_manifest(&e.store, &e.account.account_id).unwrap().unwrap();
    let manifest = build_manifest(&keys.aik, devs, vec![], cur.version, 1, &mut e.rng).unwrap();
    let root = e.account.root_seed(&e.store, &mut e.vault, &mut NoAuth).unwrap();
    // the prekey records of both new devices, as E holds them (the transfer carries every own one)
    let recs: Vec<(Vec<u8>, _)> = [seed + 2, seed + 4]
        .iter()
        .map(|ks| {
            let k = n_keys(*ks);
            create_spk(&k.dsk, k.device_id, 1, T0 / 1000, &mut e.rng).unwrap()
        })
        .collect();
    for (ks, (rec, _)) in [seed + 2, seed + 4].iter().zip(&recs) {
        e.store
            .conn()
            .execute(
                "INSERT INTO prekey (account_id, device_id, spk_id, created_s, record) VALUES (?1, ?2, 1, ?3, ?4)",
                hp_store::sql::params![&e.account.account_id[..], &n_keys(*ks).device_id[..], (T0 / 1000) as i64, rec],
            )
            .unwrap();
    }
    let mut recs = recs.into_iter();
    let mut link = |ks: u64, tag: &str| {
        let k = n_keys(ks);
        let (rec, spk_seed) = recs.next().unwrap();
        let items = export_state(&e.store, &e.account, &root, &manifest, &rec).unwrap();
        let mut r = TestRng::seeded(ks + 1);
        let dir = tmpdir(&format!("{name}-{tag}"));
        let mut vault = InMemoryVault::new(&mut r);
        let (store, account) = Account::create_from_link(&dir, &mut vault, &mut NoAuth, &mut r, T0, k, &rec, &spk_seed, items).unwrap();
        Linked { store, account, dir, vault }
    };
    let d = link(seed + 2, "d");
    let s = link(seed + 4, "s");
    let own = e.account.account_id;
    account::accept_manifest(&mut e.store, &manifest, Some(&own), T0).unwrap();
    let hk = SyncHashKey::derive(&root);
    Trio { e, d, s, keys, hk }
}

fn own_e(t: &Trio) -> OwnDevices {
    OwnDevices::load(&t.e.store, &t.e.account).unwrap()
}

/// The ops waiting in `from` for `to`, rebuilt (a row whose op is gone gives none).
fn waiting_ops(from: &Store, to: &Dev) -> Vec<SyncOp> {
    syncstore::waiting(from, to).unwrap().into_iter().filter_map(|x| x.op).collect()
}

/// The kinds and keys waiting in `from` for `to`.
fn waiting_keys(from: &Store, to: &Dev) -> Vec<(u8, Vec<u8>)> {
    syncstore::waiting(from, to).unwrap().into_iter().map(|x| (x.kind, x.key)).collect()
}

/// `ops` received in `to` over the session with own device `from`.
fn receive(to: &mut Store, own: &OwnDevices, hk: &SyncHashKey, from: Dev, ops: &[SyncOp], now: u64) -> Vec<Effect> {
    let mut eff = Vec::new();
    for op in ops {
        let a = syncstore::receive(to, hk, own, &mut RepairMemory::default(), from, &op.encode().unwrap(), None, now, &mut rng()).unwrap();
        eff.extend(a.effects);
    }
    eff
}

fn tag_of(store: &Store, invite_id: i64) -> [u8; 8] {
    let t: Vec<u8> = store.conn().query_row("SELECT invite_tag FROM invite WHERE invite_id = ?1", [invite_id], |r| r.get(0)).unwrap();
    t.try_into().unwrap()
}

fn id_of(store: &Store, tag: &[u8; 8]) -> i64 {
    store.conn().query_row("SELECT invite_id FROM invite WHERE invite_tag = ?1", [&tag[..]], |r| r.get(0)).unwrap()
}

/// `(state, seed held, access key held, prekeys held)` of the link `tag`, if stored.
fn link_view(store: &Store, tag: &[u8; 8]) -> Option<(i64, bool, bool, i64)> {
    let row: Option<(i64, i64, Vec<u8>, bool)> = store
        .conn()
        .query_row("SELECT invite_id, state, seed_sealed, access_key_sealed IS NOT NULL FROM invite WHERE invite_tag = ?1", [&tag[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .optional()
        .unwrap();
    let (id, state, seed, access) = row?;
    let pks: i64 = store.conn().query_row("SELECT count(*) FROM invite_prekey WHERE invite_id = ?1", [id], |r| r.get(0)).unwrap();
    Some((state, !seed.is_empty(), access, pks))
}

fn open_tags(store: &Store) -> Vec<[u8; 8]> {
    account::open_invites(store).unwrap().iter().map(|i| i.1).collect()
}

fn revoked_key(tag: &[u8; 8]) -> (u8, Vec<u8>) {
    (sync_kind::INVITE_REVOKED, tag.to_vec())
}

/// The manifest that revokes S, made on E.
fn revoke_s(t: &mut Trio, now: u64) -> (Vec<u8>, account::Revocation) {
    let s = t.s.dev();
    let r = account::revoke_device(&mut t.e.store, &t.e.account, &t.keys, &s, now, &mut rng()).unwrap();
    (r.manifest.clone(), r)
}

fn closed(ev: Option<IdentityEvent>) -> (Vec<i64>, Vec<i64>) {
    match ev {
        Some(IdentityEvent::LinksClosed { revoked_invites, replaced_links, .. }) => (revoked_invites, replaced_links.iter().map(|l: &ReplacedLink| l.invite_id).collect()),
        other => panic!("no links closed: {other:?}"),
    }
}

/// Ruling D: `revoke_device` makes an `InviteRevoked` for each link it closes, single-use and
/// reusable, in the revocation's transaction: they wait for the own devices left, not for the
/// revoked one, and its maker stops answering a single-use one on the other devices.
#[test]
fn revoke_device_makes_an_invite_revoked_for_both_kinds() {
    let mut t = trio("rl-d", 2100);
    let (single, _) = account::create_invite(&mut t.e.store, &t.e.account, InviteKind::SingleUse, InviteOptions::default(), T0 + 10, &mut rng()).unwrap();
    let opts = InviteOptions { label: Some("club"), access_word: Some("otter"), expiry_min: 0 };
    let (reusable, _) = account::create_invite(&mut t.e.store, &t.e.account, InviteKind::Reusable, opts, T0 + 10, &mut rng()).unwrap();
    let (ts, tr) = (tag_of(&t.e.store, single), tag_of(&t.e.store, reusable));
    // both reach D
    let (dd, ed) = (t.d.dev(), t.e.account.device.device_id);
    let on_d = t.d.own();
    receive(&mut t.d.store, &on_d, &t.hk, ed, &waiting_ops(&t.e.store, &dd), T0 + 20);
    t.e.store.conn().execute("DELETE FROM sync_pending", []).unwrap();
    assert_eq!(link_view(&t.d.store, &tr).map(|v| v.0), Some(1));
    let (_, r) = revoke_s(&mut t, T0 + 30);
    assert_eq!(r.revoked_invites, vec![single]);
    assert_eq!(r.replaced_links.iter().map(|l| l.invite_id).collect::<Vec<_>>(), vec![reusable]);
    let w = waiting_keys(&t.e.store, &dd);
    assert!(w.contains(&revoked_key(&ts)) && w.contains(&revoked_key(&tr)), "an InviteRevoked for each kind waits for D: {w:?}");
    assert!(waiting_keys(&t.e.store, &t.s.dev()).is_empty(), "nothing waits for the revoked device");
    // D takes them (after the manifest, as the revoker sends both)
    let own = t.e.account.account_id;
    account::accept_manifest(&mut t.d.store, &r.manifest, Some(&own), T0 + 40).unwrap();
    let on_d = t.d.own();
    let eff = receive(&mut t.d.store, &on_d, &t.hk, ed, &waiting_ops(&t.e.store, &dd), T0 + 50);
    assert!(eff.contains(&Effect::InviteRevoked(tr)), "{eff:?}");
    for tag in [ts, tr] {
        assert_eq!(link_view(&t.d.store, &tag).map(|v| (v.0, v.1, v.3)), Some((4, false, 0)), "closed on D too");
    }
    let oe = own_e(&t);
    assert_eq!(syncstore::digest(&t.e.store, &t.hk, &oe.account).unwrap(), syncstore::digest(&t.d.store, &t.hk, &oe.account).unwrap());
}

/// What the main scenario leaves: E revoked S; D, offline, made two links whose ops reached S
/// but not E; S's own link had reached D; E's replacement link reached D before the manifest;
/// then D applied the manifest (with a stop before and after).
struct Scenario {
    t: Trio,
    /// D's links (reusable, single-use), with what a requester holds for them.
    ld: (i64, [u8; 8], hp_wire::Invite, Vec<u8>),
    ld1: (i64, [u8; 8], hp_wire::Invite, Vec<u8>),
    /// S's link, as D stores it.
    ls: [u8; 8],
    /// E's replacement link.
    le: [u8; 8],
    /// D's ops for E made before the manifest (InviteCreated, InvitePrekey, ...).
    d_before: Vec<SyncOp>,
    /// What applying the manifest reported on D.
    ev: Option<IdentityEvent>,
}

fn scenario(name: &str, seed: u64) -> Scenario {
    let mut t = trio(name, seed);
    let (ed, dd, sd) = (t.e.account.device.device_id, t.d.dev(), t.s.dev());
    // S makes a link; it reaches D (not E)
    let (s_iid, _) = account::create_invite(&mut t.s.store, &t.s.account, InviteKind::Reusable, InviteOptions::default(), T0 + 10, &mut rng()).unwrap();
    let ls = tag_of(&t.s.store, s_iid);
    let on_d = t.d.own();
    let eff = receive(&mut t.d.store, &on_d, &t.hk, sd, &waiting_ops(&t.s.store, &dd), T0 + 20);
    assert!(eff.contains(&Effect::InviteChanged(ls)));
    t.s.store.conn().execute("DELETE FROM sync_pending", []).unwrap();
    // E revokes S, then makes a replacement link, which reaches D before the manifest
    let (manifest, _) = revoke_s(&mut t, T0 + 30);
    let (e_iid, _) = account::create_invite(&mut t.e.store, &t.e.account, InviteKind::Reusable, InviteOptions::default(), T0 + 40, &mut rng()).unwrap();
    let le = tag_of(&t.e.store, e_iid);
    let on_d = t.d.own();
    receive(&mut t.d.store, &on_d, &t.hk, ed, &waiting_ops(&t.e.store, &dd), T0 + 50);
    t.e.store.conn().execute("DELETE FROM sync_pending", []).unwrap();
    assert_eq!(link_view(&t.d.store, &le).map(|v| v.0), Some(1));
    // D, offline from E, makes two links; their ops reach S, not E
    let mk = |t: &mut Trio, kind| {
        let (iid, link) = account::create_invite(&mut t.d.store, &t.d.account, kind, InviteOptions::default(), T0 + 60, &mut rng()).unwrap();
        let bundle = account::invite_bundle_sealed(&t.d.store, iid).unwrap();
        (iid, tag_of(&t.d.store, iid), link, bundle)
    };
    let ld = mk(&mut t, InviteKind::Reusable);
    let ld1 = mk(&mut t, InviteKind::SingleUse);
    let on_s = t.s.own();
    receive(&mut t.s.store, &on_s, &t.hk, dd, &waiting_ops(&t.d.store, &sd), T0 + 70);
    assert_eq!(link_view(&t.s.store, &ld.1).map(|v| (v.0, v.1)), Some((1, true)), "S holds D's link and its seed");
    let d_before = waiting_ops(&t.d.store, &ed);
    let kinds: Vec<u8> = d_before.iter().map(|o| o.body.kind()).collect();
    assert_eq!(kinds, vec![sync_kind::INVITE_CREATED, sync_kind::INVITE_CREATED, sync_kind::INVITE_PREKEY], "both links, the reusable one's prekey");
    // a stop, then D applies the manifest
    t.d.reopen();
    let own = t.e.account.account_id;
    let (_, ev) = account::accept_manifest(&mut t.d.store, &manifest, Some(&own), T0 + 80).unwrap();
    t.d.reopen();
    Scenario { t, ld, ld1, ls, le, d_before, ev }
}

/// Rulings A and C: D, applying the manifest that removes S, closes S's link and its own two,
/// each with an `InviteRevoked` for E (nothing for S), reports them as the revoker reports its
/// links, and keeps E's replacement link open. All of it survives stops before and after.
#[test]
fn a_device_applying_the_revocation_closes_the_removed_devices_links_and_its_own() {
    let sc = scenario("rl-a", 2200);
    let t = &sc.t;
    let (ed, sd) = (t.e.account.device.device_id, t.s.dev());
    let (single, mut reusable) = closed(sc.ev);
    reusable.sort();
    let mut want = vec![id_of(&t.d.store, &sc.ls), sc.ld.0];
    want.sort();
    assert_eq!(single, vec![sc.ld1.0], "D's single-use link");
    assert_eq!(reusable, want, "S's link and D's reusable one, to be replaced by the user");
    for tag in [sc.ls, sc.ld.1, sc.ld1.1] {
        assert_eq!(link_view(&t.d.store, &tag), Some((4, false, false, 0)), "closed, its seeds gone");
        assert!(!open_tags(&t.d.store).contains(&tag));
    }
    let le = link_view(&t.d.store, &sc.le).unwrap();
    assert_eq!((le.0, le.1), (1, true), "the revoker's replacement link stays open");
    assert!(le.3 > 0, "with its prekey");
    assert!(open_tags(&t.d.store).contains(&sc.le));
    let w = waiting_keys(&t.d.store, &ed);
    for tag in [sc.ls, sc.ld.1, sc.ld1.1] {
        assert!(w.contains(&revoked_key(&tag)), "an InviteRevoked waits for E: {w:?}");
    }
    assert!(!w.contains(&revoked_key(&sc.le)));
    assert!(waiting_keys(&t.d.store, &sd).is_empty(), "nothing waits for S");
}

/// One own manifest that removes S and lists a new device whose prekey record waited for it: both
/// are reported, the closed links and the record let in.
#[test]
fn an_own_manifest_that_closes_links_and_lets_a_waiting_record_in_reports_both() {
    let mut t = trio("rl-late", 2250);
    let own = t.e.account.account_id;
    let (iid, _) = account::create_invite(&mut t.d.store, &t.d.account, InviteKind::SingleUse, InviteOptions::default(), T0 + 10, &mut rng()).unwrap();
    let k = n_keys(2259);
    let n = k.device_id;
    let (rec, _) = create_spk(&k.dsk, n, 1, T0 / 1000, &mut rng()).unwrap();
    let r = account::receive_prekey(&mut t.d.store, &own, &rec, T0 + 20, &mut rng()).unwrap();
    assert_eq!(r, hp_identity::prekey::PrekeyOutcome::Waiting);
    let (cur, _) = account::load_manifest(&t.e.store, &own).unwrap().unwrap();
    let mut devs: Vec<_> = cur.devices.iter().filter(|d| d.device_id != t.s.dev()).cloned().collect();
    devs.push(Account { account_id: own, aik_pub: t.keys.aik_pub.clone(), device: k, display_name: String::new() }.device_entry(4));
    let m = build_manifest(&t.keys.aik, devs, vec![t.s.dev()], cur.version, 1, &mut rng()).unwrap();
    match account::accept_manifest(&mut t.d.store, &m, Some(&own), T0 + 30).unwrap().1 {
        Some(IdentityEvent::LinksClosed { revoked_invites, late_prekeys, .. }) => assert_eq!((revoked_invites, late_prekeys), (vec![iid], vec![n])),
        other => panic!("{other:?}"),
    }
}

/// Orch's point: a request to a link closed this way is refused on D, for both kinds.
#[test]
fn a_request_to_a_link_closed_by_the_revocation_is_refused() {
    let mut sc = scenario("rl-q", 2300);
    let r = Node::new("rl-q-r", 2390);
    for (k, l) in [(1u64, &sc.ld), (2, &sc.ld1)] {
        let q = make_request(&l.2, &l.3, &Req::from_node(&r, "R"), &mut TestRng::seeded(2391 + k));
        let (out, _) = account::process_request(&mut sc.t.d.store, &sc.t.d.account, &q, &mut StubOpener { opened: 0 }, T0 + 100, &mut rng()).unwrap();
        assert!(matches!(out, account::RequestOutcome::Dropped(_)), "{out:?}");
    }
    let n: i64 = sc.t.d.store.conn().query_row("SELECT count(*) FROM request", [], |q| q.get(0)).unwrap();
    assert_eq!(n, 0);
    assert_eq!(account::contact_state(&sc.t.d.store, &r.account.account_id).unwrap(), None);
}

/// D's link at E, in both orders of its `InviteCreated` (with its prekey) and the
/// `InviteRevoked` that applying the manifest made: E ends with no open link and no seed for it,
/// and E and D compare equal.
#[test]
fn ds_link_at_the_revoker_ends_closed_without_its_seed_in_both_orders() {
    for (i, created_first) in [(0u64, true), (1, false)] {
        let mut sc = scenario(&format!("rl-o{i}"), 2400 + 50 * i);
        let t = &mut sc.t;
        let (ed, dd) = (t.e.account.device.device_id, t.d.dev());
        let oe = own_e(t);
        let after = waiting_ops(&t.d.store, &ed);
        assert!(after.iter().all(|o| o.body.kind() == sync_kind::INVITE_REVOKED), "only removals left to send");
        let (first, second) = if created_first { (&sc.d_before, &after) } else { (&after, &sc.d_before) };
        receive(&mut t.e.store, &oe, &t.hk, dd, first, T0 + 100);
        receive(&mut t.e.store, &oe, &t.hk, dd, second, T0 + 110);
        for tag in [sc.ld.1, sc.ld1.1] {
            // created first: stored, then closed; revoked first: the removal guards the tag, so
            // the link is never stored
            let want = created_first.then_some((4, false, false, 0));
            assert_eq!(link_view(&t.e.store, &tag), want, "closed or never stored, no seed (created first: {created_first})");
            assert!(!open_tags(&t.e.store).contains(&tag));
        }
        // E learns S's link only as revoked; the digests agree
        let mut ls_ops = vec![syncstore::rebuild(&t.d.store, sync_kind::INVITE_REVOKED, &sc.ls).unwrap().unwrap()];
        ls_ops.retain(|o| o.body.kind() == sync_kind::INVITE_REVOKED);
        receive(&mut t.e.store, &oe, &t.hk, dd, &ls_ops, T0 + 120);
        t.d.store.conn().execute("DELETE FROM sync_pending", []).unwrap();
        assert_eq!(syncstore::digest(&t.e.store, &t.hk, &oe.account).unwrap(), syncstore::digest(&t.d.store, &t.hk, &oe.account).unwrap(), "created first: {created_first}");
    }
}

/// Ruling B: an `InviteCreated` (or `InviteChanged`) whose maker the manifest lists as revoked
/// is stored revoked, without its seed or access key, and its `InvitePrekey` stores no seed: at
/// E (a re-sent op of S's link over D's session) and at D when the op comes after the manifest
/// (the other order, the op first, is the scenario's: closed by ruling A). A stop in between.
#[test]
fn an_invite_op_whose_maker_is_revoked_is_stored_revoked_without_its_seeds() {
    let mut t = trio("rl-b", 2500);
    let (ed, dd, sd) = (t.e.account.device.device_id, t.d.dev(), t.s.dev());
    // S makes a link with an access word; its ops are kept, unsent
    let opts = InviteOptions { label: Some("s"), access_word: Some("otter"), expiry_min: 0 };
    let (s_iid, _) = account::create_invite(&mut t.s.store, &t.s.account, InviteKind::Reusable, opts, T0 + 10, &mut rng()).unwrap();
    let ls = tag_of(&t.s.store, s_iid);
    let s_ops = waiting_ops(&t.s.store, &ed);
    assert_eq!(s_ops.iter().map(|o| o.body.kind()).collect::<Vec<_>>(), vec![sync_kind::INVITE_CREATED, sync_kind::INVITE_PREKEY]);
    let (manifest, _) = revoke_s(&mut t, T0 + 20);
    // at E: re-sent by D, with S's ids
    let oe = own_e(&t);
    let eff = receive(&mut t.e.store, &oe, &t.hk, dd, &s_ops, T0 + 30);
    assert!(!eff.contains(&Effect::InviteChanged(ls)), "{eff:?}");
    assert_eq!(link_view(&t.e.store, &ls), Some((4, false, false, 0)), "stored revoked, no seeds");
    assert!(!open_tags(&t.e.store).contains(&ls));
    assert!(syncstore::rebuild(&t.e.store, sync_kind::INVITE_CREATED, &ls).unwrap().is_none(), "no seed to send on");
    let row: Option<i64> = t.e.store.conn().query_row("SELECT counter FROM sync_lww WHERE kind = ?1 AND key = ?2", hp_store::sql::params![sync_kind::INVITE_CREATED, &ls[..]], |r| r.get(0)).optional().unwrap();
    assert!(row.is_some(), "the op is stored");
    // at D: the manifest first, a stop, then the op (re-sent by E)
    let own = t.e.account.account_id;
    account::accept_manifest(&mut t.d.store, &manifest, Some(&own), T0 + 40).unwrap();
    t.d.reopen();
    let on_d = t.d.own();
    assert!(on_d.revoked.contains(&sd));
    receive(&mut t.d.store, &on_d, &t.hk, ed, &s_ops, T0 + 50);
    assert_eq!(link_view(&t.d.store, &ls), Some((4, false, false, 0)));
    assert!(!open_tags(&t.d.store).contains(&ls));
    assert!(waiting_keys(&t.d.store, &ed).is_empty(), "a link never open here makes no op");
    // a later InviteChanged of S's link changes nothing: still revoked, no seed
    let copy = SyncOp::decode(&s_ops[0].encode().unwrap()).unwrap();
    let hp_wire::sync::SyncBody::InviteCreated(row) = copy.body else { panic!("an InviteCreated") };
    let changed = SyncOp { id: hp_wire::sync::OpId { counter: s_ops[1].id.counter + 5, device_id: sd }, body: hp_wire::sync::SyncBody::InviteChanged(row) };
    receive(&mut t.d.store, &on_d, &t.hk, ed, &[changed], T0 + 60);
    assert_eq!(link_view(&t.d.store, &ls), Some((4, false, false, 0)));
    assert!(!open_tags(&t.d.store).contains(&ls));
}

/// Ruling B in the other order at the revoker: S's link (with an access word and a prekey)
/// reached E before E revoked S. The revocation closes it with no seed, access key or prekey
/// seed and its `InviteRevoked` waits for D, not S; S's ops sent again after it (over D's
/// session, after a stop) open nothing and store no seed.
#[test]
fn a_revoked_makers_link_held_before_the_revocation_is_closed_and_stays_closed() {
    let mut t = trio("rl-p", 2600);
    let (ed, dd, sd) = (t.e.account.device.device_id, t.d.dev(), t.s.dev());
    let opts = InviteOptions { label: Some("s"), access_word: Some("otter"), expiry_min: 0 };
    let (s_iid, _) = account::create_invite(&mut t.s.store, &t.s.account, InviteKind::Reusable, opts, T0 + 10, &mut rng()).unwrap();
    let ls = tag_of(&t.s.store, s_iid);
    let s_ops = waiting_ops(&t.s.store, &ed);
    assert_eq!(s_ops.iter().map(|o| o.body.kind()).collect::<Vec<_>>(), vec![sync_kind::INVITE_CREATED, sync_kind::INVITE_PREKEY]);
    // the op first: E holds S's link open, with its seeds
    let oe = own_e(&t);
    let eff = receive(&mut t.e.store, &oe, &t.hk, sd, &s_ops, T0 + 20);
    assert!(eff.contains(&Effect::InviteChanged(ls)), "{eff:?}");
    let v = link_view(&t.e.store, &ls).unwrap();
    assert_eq!((v.0, v.1, v.2), (1, true, true), "open at E with its seed and access key");
    assert!(v.3 > 0, "and its prekey seed");
    t.e.store.conn().execute("DELETE FROM sync_pending", []).unwrap();
    // then the manifest: E revokes S
    let (_, r) = revoke_s(&mut t, T0 + 30);
    assert_eq!(r.replaced_links.iter().map(|l| l.invite_id).collect::<Vec<_>>(), vec![id_of(&t.e.store, &ls)], "reported to be replaced");
    assert_eq!(link_view(&t.e.store, &ls), Some((4, false, false, 0)), "closed, its seeds gone");
    assert!(!open_tags(&t.e.store).contains(&ls));
    assert!(waiting_keys(&t.e.store, &dd).contains(&revoked_key(&ls)), "its InviteRevoked waits for D");
    assert!(waiting_keys(&t.e.store, &sd).is_empty(), "nothing waits for S");
    // a stop, then S's ops again, re-sent by D: nothing opens, no seed is stored
    t.e.store = Store::open(&t.e.dir, &mut t.e.vault, &mut NoAuth).unwrap();
    t.e.account = Account::load(&t.e.store).unwrap();
    let oe = own_e(&t);
    assert!(oe.revoked.contains(&sd));
    let eff = receive(&mut t.e.store, &oe, &t.hk, dd, &s_ops, T0 + 40);
    assert!(!eff.contains(&Effect::InviteChanged(ls)), "{eff:?}");
    assert_eq!(link_view(&t.e.store, &ls), Some((4, false, false, 0)));
    assert!(!open_tags(&t.e.store).contains(&ls));
}
