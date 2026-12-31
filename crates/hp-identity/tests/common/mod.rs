//! Shared fixtures: temporary installations, a stub setup opener standing in for M1b, and a
//! requester-side request builder.
#![allow(dead_code)]

use std::fs;
use std::path::PathBuf;

use hp_crypto::test_rng::TestRng;
use hp_crypto::{hash, SecretBytes, XwhSecretKey};
use hp_identity::account::{self, InviteOptions};
use hp_identity::invite::{build_request, InviteSecrets};
use hp_identity::keys::{AccountKeys, DeviceKeys};
use hp_identity::lanes::{self, make_tokens};
use hp_identity::manifest::build_manifest;
use hp_identity::prekey::create_spk;
use hp_identity::syncrepair::RepairMemory;
use hp_identity::syncstore::OwnDevices;
use hp_identity::transfer::export_state;
use hp_identity::{Account, OpenedSetup, SetupKeys, SetupOpener};
use hp_platform::{InMemoryVault, NoAuth};
use hp_store::Store;
use hp_wire::{Invite, InviteKind, RequestBody};

pub const T0: u64 = 1_764_000_000_000; // 2025-11-24, ms

pub fn tmpdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hp-identity-it-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    d
}

pub struct Node {
    pub dir: PathBuf,
    pub vault: InMemoryVault,
    pub store: Store,
    pub account: Account,
    pub rng: TestRng,
}

impl Node {
    pub fn new(name: &str, seed: u64) -> Node {
        let mut rng = TestRng::seeded(seed);
        let dir = tmpdir(name);
        let mut vault = InMemoryVault::new(&mut rng);
        let (store, account) = Account::create(&dir, &mut vault, &mut NoAuth, &mut rng, T0, name).unwrap();
        Node { dir, vault, store, account, rng }
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Stub setup format (M1a tests only; M1b replaces it):
/// `prekey_id (4) ‖ device_id (16) ‖ dik_pub (1216) ‖ BLAKE3(psk)[0..8] ‖ body (936)`.
pub fn stub_setup(prekey_id: u32, device_id: [u8; 16], dik_pub: &[u8; 1216], psk: &SecretBytes<32>, body: &[u8]) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&prekey_id.to_be_bytes());
    v.extend_from_slice(&device_id);
    v.extend_from_slice(dik_pub);
    v.extend_from_slice(&hash(psk.expose_secret())[..8]);
    v.extend_from_slice(body);
    v
}

/// Opens the stub format if the named prekey is held and the psk matches.
pub struct StubOpener {
    pub opened: u32,
}

impl SetupOpener for StubOpener {
    fn open(&mut self, setup: &[u8], keys: &SetupKeys<'_>) -> Option<OpenedSetup> {
        if setup.len() != 4 + 16 + 1216 + 8 + hp_wire::consts::REQUEST_BODY_LEN {
            return None;
        }
        let pid = u32::from_be_bytes(setup[..4].try_into().ok()?);
        let held: Option<&XwhSecretKey> = keys.prekeys.iter().find(|(id, _)| *id == pid).map(|(_, k)| k);
        held?;
        if setup[1236..1244] != hash(keys.psk.expose_secret())[..8] {
            return None;
        }
        self.opened += 1;
        let device_id: [u8; 16] = setup[4..20].try_into().ok()?;
        let mut dik = Box::new([0u8; 1216]);
        dik.copy_from_slice(&setup[20..1236]);
        let mut state = b"stub-session-state:".to_vec();
        state.extend_from_slice(&device_id);
        let mut ack = b"stub-ack:".to_vec();
        ack.extend_from_slice(&device_id);
        let h = hash(setup);
        let mut setup_id = [0u8; 16];
        setup_id.copy_from_slice(&h[..16]);
        let mut session_id = [0u8; 16];
        session_id.copy_from_slice(&h[16..]);
        // any secret of the setup
        let reintro_secret = hp_wire::SecretKey32::from_bytes(hash(&h));
        Some(OpenedSetup { device_id, dik_pub: dik, body: setup[1244..].to_vec(), session_state: state, ack, session_id, setup_id, reintro_secret })
    }
}

/// What a requester puts into a request.
pub struct Req<'a> {
    pub requester_id: [u8; 32],
    pub device_id: [u8; 16],
    pub dik_pub: [u8; 1216],
    pub name: &'a str,
    pub reply_key: [u8; 32],
    pub intro_keys: Vec<SecretBytes<32>>,
    pub access_word: Option<&'a str>,
    pub work: u8,
}

impl<'a> Req<'a> {
    /// A requester acting as `node`'s account and device.
    pub fn from_node(node: &Node, name: &'a str) -> Self {
        Req {
            requester_id: node.account.account_id,
            device_id: node.account.device.device_id,
            dik_pub: *node.account.device.dik.public_key().as_bytes(),
            name,
            reply_key: hash(&node.account.account_id),
            intro_keys: account::eligible_intro_keys(&node.store).unwrap(),
            access_word: None,
            work: 5,
        }
    }
}

/// Builds a request for `link` from the inviter's current bundle.
pub fn make_request(link: &Invite, bundle_sealed: &[u8], r: &Req<'_>, rng: &mut TestRng) -> Vec<u8> {
    let ob = account::open_link_bundle(link, bundle_sealed, T0).unwrap();
    let seed = SecretBytes::from_array(*link.seed.expose_secret());
    let sec = InviteSecrets::derive(&seed);
    let reusable = link.kind == InviteKind::Reusable;
    let refs: Vec<&SecretBytes<32>> = r.intro_keys.iter().collect();
    let body = RequestBody {
        requester_id: r.requester_id,
        name: r.name.as_bytes().to_vec(),
        reply_key: r.reply_key,
        access_mac: r.access_word.map(|w| lanes::access_mac(&lanes::access_key(&seed, w).unwrap(), &r.requester_id)),
        tokens: if reusable { make_tokens(&refs, &r.requester_id, &link.account_id, rng) } else { vec![] },
        word: link.word.map(|w| w.word),
    };
    let setup = stub_setup(ob.bundle.prekey_id, r.device_id, &r.dik_pub, &sec.psk, &body.encode(link.kind).unwrap());
    let w = if reusable { r.work.max(ob.bundle.min_work) } else { 0 };
    build_request(link.kind, sec.invite_tag, w, setup).unwrap().0
}

pub fn invite(node: &mut Node, kind: InviteKind, access_word: Option<&str>) -> (i64, Invite, Vec<u8>) {
    let (id, link) = account::create_invite(&mut node.store, &node.account, kind, InviteOptions { access_word, ..Default::default() }, T0, &mut node.rng).unwrap();
    let b = account::invite_bundle_sealed(&node.store, id).unwrap();
    (id, link, b)
}

// --------------------------------------------------------------- several devices of one account

pub fn n_keys(seed: u64) -> DeviceKeys {
    DeviceKeys::generate(&mut TestRng::seeded(seed), &[])
}

/// One own device of an account with several: its store, account and repair memory.
pub struct Dev3 {
    pub store: Store,
    pub account: Account,
    pub mem: RepairMemory,
    pub _dir: Option<std::path::PathBuf>,
}

impl Drop for Dev3 {
    fn drop(&mut self) {
        if let Some(d) = &self._dir {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}

impl Dev3 {
    pub fn own(&self) -> OwnDevices {
        OwnDevices::load(&self.store, &self.account).unwrap()
    }

    pub fn id(&self) -> [u8; 16] {
        self.account.device.device_id
    }
}

/// E links a new device (seed `seed`): the manifest grows by it, E commits with
/// `accept_linked_manifest` and stores its prekey record, and every device of `others` accepts
/// the new manifest and the record.
pub fn link_new(e: &mut Dev3, keys: &AccountKeys, root: &SecretBytes<32>, rng: &mut TestRng, name: &str, seed: u64, others: &mut [&mut Dev3]) -> Dev3 {
    let own = e.account.account_id;
    let nk = n_keys(seed);
    let n_id = nk.device_id;
    let (spk_record, spk_seed) = create_spk(&nk.dsk, n_id, 1, T0 / 1000, rng).unwrap();
    let (cur, _) = account::load_manifest(&e.store, &own).unwrap().unwrap();
    let mut devs = cur.devices.clone();
    devs.push(Account { account_id: own, aik_pub: keys.aik_pub.clone(), device: nk, display_name: String::new() }.device_entry(cur.version + 1));
    let manifest = build_manifest(&keys.aik, devs, vec![], cur.version, 1, rng).unwrap();
    let items = export_state(&e.store, &e.account, root, &manifest, &spk_record).unwrap();
    let sent = export_state(&e.store, &e.account, root, &manifest, &spk_record).unwrap();
    let dir = tmpdir(name);
    let mut vault = InMemoryVault::new(rng);
    let (store, account) = Account::create_from_link(&dir, &mut vault, &mut NoAuth, rng, T0, n_keys(seed), &spk_record, &spk_seed, items).unwrap();
    account::accept_linked_manifest(&mut e.store, &manifest, &n_id, &sent, T0).unwrap();
    account::accept_prekey(&mut e.store, &own, &spk_record, T0).unwrap();
    for o in others.iter_mut() {
        account::accept_manifest(&mut o.store, &manifest, Some(&own), T0).unwrap();
        account::accept_prekey(&mut o.store, &own, &spk_record, T0).unwrap();
    }
    Dev3 { store, account, mem: RepairMemory::default(), _dir: Some(dir) }
}

/// Contact D made complete in `store`: its manifest, its prekey record and its address key set,
/// as the identity messages of a join bring them.
pub fn full_contact(store: &mut Store, d: &Node, now: u64, seed: u64) {
    let (_, m) = account::load_manifest(&d.store, &d.account.account_id).unwrap().unwrap();
    account::accept_manifest(store, &m, Some(&d.account.account_id), now).unwrap();
    let rec = account::own_prekey_record(&d.store).unwrap();
    account::accept_prekey(store, &d.account.account_id, &rec, now).unwrap();
    let set = account::own_aks(&d.store, &d.account).unwrap();
    account::add_contact(store, &d.account.account_id, "Dee", &set, now, &mut TestRng::seeded(seed)).unwrap();
}
