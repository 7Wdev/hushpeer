//! Backup version 2 posting (M5a §6.1, §6.2): piece tags, fitting, the posting rule, and the
//! whole path from a backup to pieces and back.

use hp_crypto::test_rng::TestRng;
use hp_crypto::SecretBytes;
use hp_identity::backup::{fit_v2, post_action, v1_adds_blocks, week_of, LastPost, PostAction, RecoveryKeys, V2Offer, V2Restore};
use hp_wire::backup::{AccountBackupV2, BackupContact, BackupPiece};
use hp_wire::consts::{BACKUP_V2_MAX, BACKUP_V2_STEP};
use hp_wire::devrecord::UserText;

const HOUR: u64 = 3_600_000;
const DAY: u64 = 24 * HOUR;

fn keys(seed: u8) -> RecoveryKeys {
    RecoveryKeys::derive(&SecretBytes::from_array([seed; 32]))
}

fn backup(contacts: usize, rng: &mut TestRng) -> AccountBackupV2 {
    let aks = hp_identity::aks::generate(1, 1, 1, true, 3, rng);
    let contacts = (0..contacts)
        .map(|i| BackupContact {
            account_id: {
                let mut a = [0u8; 32];
                a[..4].copy_from_slice(&(i as u32).to_be_bytes());
                a
            },
            name: UserText(b"Contact name".to_vec()),
            nickname: UserText(vec![]),
            verified: i % 2 == 0,
            aks: hp_identity::aks::generate(1, 1, 1, true, 3, rng).set,
            device_ids: vec![[1; 16], [2; 16]],
            reintro_secret: Some(hp_wire::SecretKey32::from_bytes([9; 32])),
            unanswered: false,
        })
        .collect();
    AccountBackupV2 {
        seq: 7,
        seq_device: [3; 16],
        made_week: 3000,
        own_aks: aks,
        contacts,
        blocks: vec![],
        mailboxes: vec![],
        invites: vec![],
        invite_prekeys: vec![],
        settings: vec![],
        manifest_floor: 12,
        left_out: 0,
        ops: vec![],
    }
}

#[test]
fn piece_tags_are_per_week_per_piece_and_per_account() {
    let k = keys(7);
    let t = k.piece_tags(3000, 5).unwrap();
    assert_eq!(t.len(), 5);
    let all: std::collections::HashSet<_> = t.iter().chain(k.piece_tags(3001, 5).unwrap().iter()).copied().collect();
    assert_eq!(all.len(), 10, "every piece of every week has its own tag");
    assert_ne!(k.piece_tag(3000, 0), keys(8).piece_tag(3000, 0));
    assert_ne!(k.piece_tag(3000, 0), k.tag(3000), "never the version 1 recovery tag");
    assert!(k.piece_tags(3000, 0).is_err());
    assert!(k.piece_tags(3000, 256).is_err());
}

#[test]
fn a_full_post_splits_and_joins_back() {
    let mut rng = TestRng::seeded(11);
    let k = keys(7);
    let me = [0x11; 32];
    let b = backup(300, &mut rng);
    let plain = b.encode().unwrap();
    assert_eq!(plain.len() % BACKUP_V2_STEP, 0, "padded to the step");
    let sealed = k.seal_v2(&me, &plain, &mut rng);
    let mut pieces = BackupPiece::split(&sealed).unwrap();
    assert!(pieces.len() > 1);
    let tags = k.piece_tags(3000, pieces.len()).unwrap();
    assert_eq!(tags.len(), pieces.len());
    pieces.reverse();
    let joined = BackupPiece::join(&pieces).unwrap();
    let opened = k.open_v2(&me, &joined).unwrap();
    let mut r = V2Restore::default();
    assert_eq!(r.offer(3000, &opened), V2Offer::Kept);
    assert_eq!(r.best().unwrap().contacts.len(), 300);

    // A forged piece makes the whole week fail.
    pieces[0].data[0] ^= 1;
    assert!(k.open_v2(&me, &BackupPiece::join(&pieces).unwrap()).is_none());
}

#[test]
fn too_many_contacts_drop_the_least_active_and_say_how_many() {
    let mut rng = TestRng::seeded(12);
    let mut b = backup(1_500, &mut rng);
    assert!(b.padded_len() > BACKUP_V2_MAX);
    let first = b.contacts[0].account_id;
    let dropped = fit_v2(&mut b).unwrap();
    assert!(dropped > 0);
    assert_eq!(b.left_out as usize, dropped);
    assert_eq!(b.contacts.len() + dropped, 1_500);
    assert_eq!(b.contacts[0].account_id, first, "the newest-active contacts stay");
    assert!(b.padded_len() <= BACKUP_V2_MAX);
    assert!(b.encode().is_ok());

    let mut small = backup(10, &mut rng);
    assert_eq!(fit_v2(&mut small).unwrap(), 0);
    assert_eq!(small.left_out, 0);
}

#[test]
fn the_posting_rule() {
    let t0 = 1_770_000_000_000;
    let w0 = week_of(t0);
    let last = Some(LastPost { full_ms: t0, week: w0 });
    assert_eq!(post_action(None, false, t0), PostAction::Full, "never posted");
    assert_eq!(post_action(last, true, t0 + 10 * 60_000), PostAction::Wait { until_ms: t0 + HOUR }, "one full post per hour");
    assert_eq!(post_action(last, true, t0 + HOUR), PostAction::Full);
    assert_eq!(post_action(last, false, t0 + HOUR), PostAction::Nothing, "unchanged, same week");
    // Unchanged into the next weeks: retags; after 28 days a full post again.
    let next = t0 + 8 * DAY;
    assert_eq!(post_action(last, false, next), PostAction::Retag { from_week: w0, to_week: week_of(next) });
    let after_retag = Some(LastPost { full_ms: t0, week: week_of(next) });
    assert_eq!(post_action(after_retag, false, next + HOUR), PostAction::Nothing);
    assert_eq!(post_action(after_retag, false, t0 + 28 * DAY), PostAction::Full);
}

#[test]
fn a_v1_copy_adds_blocks_only_when_newer() {
    assert!(v1_adds_blocks(3005, Some(3000)));
    assert!(!v1_adds_blocks(3000, Some(3000)));
    assert!(!v1_adds_blocks(2999, Some(3000)));
    assert!(v1_adds_blocks(2999, None), "with no version 2 blob the version 1 copy is the restore");
}
