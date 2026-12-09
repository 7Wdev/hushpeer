//! Golden vectors of M1a spec §13 for `hp-identity`: derivations from `root_seed` (the first three
//! 24-word BIP-39 test mnemonics), the seven invite derivations, a token and an access MAC, the
//! puzzle, safety codes, "Unknown" labels. Regenerate with `HP_IDENTITY_REGEN_VECTORS=1`.

use std::fmt::Write as _;
use std::path::PathBuf;

use hp_crypto::{hash, seed_from_mnemonic, SecretBytes};
use hp_identity::invite::{puzzle_challenge, puzzle_mint, puzzle_verify, InviteSecrets};
use hp_identity::keys::{backup_key, recovery_dht_public, recovery_tag, AccountKeys};
use hp_identity::lanes::{access_key, access_mac, token};
use hp_identity::names::unknown_label;
use hp_identity::safety::{fingerprint, fingerprint_digits, fingerprint_words, safety_digits, safety_words};

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

const MNEMONICS: [&str; 3] = [
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art",
    "legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth title",
    "letter advice cage absurd amount doctor acoustic avoid letter advice cage absurd amount doctor acoustic avoid letter advice cage absurd amount doctor acoustic bless",
];

fn render() -> String {
    let mut s = String::from("# hp-identity golden vectors (docs/spec/M1a-store-and-identity.md §13). key = value, blank line between records.\n\n");
    for m in MNEMONICS {
        let root = seed_from_mnemonic(m).unwrap();
        let k = AccountKeys::derive(&root);
        let _ = writeln!(s, "# root_seed derivations (§4)");
        let _ = writeln!(s, "mnemonic = {m}");
        let _ = writeln!(s, "root_seed = {}", hex(root.expose_secret()));
        let _ = writeln!(s, "aik_pub_ed25519 = {}", hex(&k.aik_pub.as_bytes()[..32]));
        let _ = writeln!(s, "aik_pub_blake3 = {}", hex(&hash(k.aik_pub.as_bytes())));
        let _ = writeln!(s, "account_id = {}", hex(&k.account_id));
        let _ = writeln!(s, "backup_key = {}", hex(backup_key(&root).expose_secret()));
        let _ = writeln!(s, "recovery_tag = {}", hex(&recovery_tag(&root)));
        let _ = writeln!(s, "recovery_dht_public = {}", hex(recovery_dht_public(&root).as_bytes()));
        let fp = fingerprint(&k.account_id);
        let _ = writeln!(s, "fingerprint = {}", hex(&fp));
        let _ = writeln!(s, "fingerprint_words = {}", fingerprint_words(&fp).join(" "));
        let _ = writeln!(s, "fingerprint_digits = {}", fingerprint_digits(&fp));
        let _ = writeln!(s, "unknown_label = {}", unknown_label(&k.account_id));
        s.push('\n');
    }
    let ids: Vec<[u8; 32]> = MNEMONICS.iter().map(|m| AccountKeys::derive(&seed_from_mnemonic(m).unwrap()).account_id).collect();
    for (a, b) in [(0, 1), (1, 2), (2, 0)] {
        let _ = writeln!(s, "# safety code of a pair (§10), lower account_id first");
        let _ = writeln!(s, "id_a = {}", hex(&ids[a]));
        let _ = writeln!(s, "id_b = {}", hex(&ids[b]));
        let w = safety_words(&ids[a], &ids[b]);
        assert_eq!(w, safety_words(&ids[b], &ids[a]));
        let _ = writeln!(s, "words = {}", w.join(" "));
        let _ = writeln!(s, "digits = {}", safety_digits(&ids[a], &ids[b]));
        s.push('\n');
    }
    for seed_byte in [0x00u8, 0x5a] {
        let seed = SecretBytes::from_array([seed_byte; 32]);
        let x = InviteSecrets::derive(&seed);
        let _ = writeln!(s, "# invite derivations (§6.1)");
        let _ = writeln!(s, "invite_seed = {}", hex(seed.expose_secret()));
        let _ = writeln!(s, "invite_psk = {}", hex(x.psk.expose_secret()));
        let _ = writeln!(s, "invite_tag = {}", hex(&x.invite_tag));
        let _ = writeln!(s, "reply_tag = {}", hex(&x.reply_tag));
        let _ = writeln!(s, "invite_knock = {}", hex(&x.knock));
        let _ = writeln!(s, "invite_dht_public = {}", hex(x.dht_public.as_bytes()));
        let _ = writeln!(s, "invite_onion_public = {}", hex(x.onion_public.as_bytes()));
        let _ = writeln!(s, "bundle_key = {}", hex(x.bundle_key.expose_secret()));
        let _ = writeln!(s, "invite_punch_key = {}", hex(x.punch_key.expose_secret()));
        let ak = access_key(&seed, "sesame").unwrap();
        let _ = writeln!(s, "access_word = sesame");
        let _ = writeln!(s, "access_key = {}", hex(ak.expose_secret()));
        let _ = writeln!(s, "access_mac_for_requester_11 = {}", hex(&access_mac(&ak, &[0x11; 32])));
        s.push('\n');
    }
    let ik = SecretBytes::from_array([0x33; 32]);
    let _ = writeln!(s, "# mutual-contact token (§7.2)");
    let _ = writeln!(s, "intro_key = {}", hex(ik.expose_secret()));
    let _ = writeln!(s, "requester_id = {}", hex(&[0x11; 32]));
    let _ = writeln!(s, "inviter_id = {}", hex(&[0x22; 32]));
    let _ = writeln!(s, "token = {}", hex(&token(&ik, &[0x11; 32], &[0x22; 32])));
    s.push('\n');
    let core = b"hp-identity puzzle vector core";
    let c = puzzle_challenge(core);
    let (n, evals) = puzzle_mint(core, 3).unwrap();
    assert!(puzzle_verify(core, 3, n).unwrap());
    let _ = writeln!(s, "# work puzzle (§6.4), Argon2id 64 MiB t=1 p=1");
    let _ = writeln!(s, "core_ascii = {}", String::from_utf8_lossy(core));
    let _ = writeln!(s, "challenge = {}", hex(c.expose_secret()));
    let _ = writeln!(s, "level = 3");
    let _ = writeln!(s, "first_valid_nonce = {n}");
    let _ = writeln!(s, "evaluations = {evals}");
    s
}

#[test]
fn golden_identity_vectors() {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("vectors").join("identity.kat");
    let got = render();
    if std::env::var_os("HP_IDENTITY_REGEN_VECTORS").is_some() {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, &got).unwrap();
    }
    let stored = std::fs::read_to_string(&p).expect("missing tests/vectors/identity.kat; run with HP_IDENTITY_REGEN_VECTORS=1").replace("\r\n", "\n");
    assert_eq!(stored, got, "hp-identity golden vectors differ");
}
