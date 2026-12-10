//! A contact device's last known endpoints (M4 spec §4.1 tier 1, condition P3; §15.27 lever
//! (d)): where its internet node was reached, with that node's key, so that a restart dials it at
//! once, before any DHT step. P3: kept only in the encrypted main database (`contact_endpoint`,
//! migration 6), at most `PER_DEVICE` per contact device and at most `MAX_AGE_MS` old, and deleted
//! with the contact (the table cascades from `contact`, so a block deletes them too). Never traced
//! or shown: `LastEndpoint`'s `Debug` names no address, key or contact.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use hp_store::sql::params;
use hp_store::{Store, StoreError};

/// P3: at most this many endpoints per contact device (the newest are kept).
pub const PER_DEVICE: usize = 3;
/// §4.1 tier 1: endpoints older than this are not dialed, and are deleted.
pub const MAX_AGE_MS: u64 = 24 * 3600 * 1000;

/// One endpoint of a contact device.
#[derive(Clone, PartialEq, Eq)]
pub struct LastEndpoint {
    pub account: [u8; 32],
    pub device_id: [u8; 16],
    /// The device's internet node key at that address (the dial checks it).
    pub node_key: [u8; 32],
    pub addr: SocketAddr,
}

impl std::fmt::Debug for LastEndpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LastEndpoint")
    }
}

/// The address and port, big-endian: 6 bytes for IPv4, 18 for IPv6.
pub fn encode_addr(a: &SocketAddr) -> Vec<u8> {
    let mut v = match a.ip() {
        IpAddr::V4(ip) => ip.octets().to_vec(),
        IpAddr::V6(ip) => ip.octets().to_vec(),
    };
    v.extend_from_slice(&a.port().to_be_bytes());
    v
}

/// The inverse of [`encode_addr`]; `None` for any other length or port 0.
pub fn decode_addr(b: &[u8]) -> Option<SocketAddr> {
    let (ip, port) = match b.len() {
        6 => (IpAddr::V4(Ipv4Addr::from(<[u8; 4]>::try_from(b.get(..4)?).ok()?)), b.get(4..6)?),
        18 => (IpAddr::V6(Ipv6Addr::from(<[u8; 16]>::try_from(b.get(..16)?).ok()?)), b.get(16..18)?),
        _ => return None,
    };
    let port = u16::from_be_bytes([*port.first()?, *port.get(1)?]);
    (port != 0).then_some(SocketAddr::new(ip, port))
}

/// Records that `e` was reached at `now`. Only for a contact (a row of `contact`); the newest
/// `PER_DEVICE` of that device are kept, and every endpoint older than `MAX_AGE_MS` is deleted.
/// Returns the rows written (0: not a contact).
pub fn record(store: &mut Store, e: &LastEndpoint, now: u64) -> Result<usize, StoreError> {
    let addr = encode_addr(&e.addr);
    store.transaction(|tx, _| {
        let n = tx.execute(
            "INSERT INTO contact_endpoint (account_id, device_id, node_key, addr, seen_ms) \
             SELECT ?1, ?2, ?3, ?4, ?5 WHERE EXISTS (SELECT 1 FROM contact WHERE account_id = ?1) \
             ON CONFLICT (account_id, device_id, addr) DO UPDATE SET node_key = excluded.node_key, seen_ms = excluded.seen_ms",
            params![&e.account[..], &e.device_id[..], &e.node_key[..], addr, now as i64],
        )?;
        tx.execute(
            "DELETE FROM contact_endpoint WHERE account_id = ?1 AND device_id = ?2 AND addr NOT IN \
             (SELECT addr FROM contact_endpoint WHERE account_id = ?1 AND device_id = ?2 ORDER BY seen_ms DESC, addr LIMIT ?3)",
            params![&e.account[..], &e.device_id[..], PER_DEVICE as i64],
        )?;
        tx.execute("DELETE FROM contact_endpoint WHERE seen_ms < ?1", [now.saturating_sub(MAX_AGE_MS) as i64])?;
        Ok(n)
    })
}

/// A row of `contact_endpoint`: account, device, node key, address.
type Row = (Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>);

/// The endpoints to dial at start-up: those not older than `MAX_AGE_MS`, newest first, at most
/// `PER_DEVICE` per device. A damaged row is skipped.
pub fn load(store: &Store, now: u64) -> Vec<LastEndpoint> {
    let Ok(mut st) = store
        .conn()
        .prepare("SELECT account_id, device_id, node_key, addr FROM contact_endpoint WHERE seen_ms >= ?1 ORDER BY account_id, device_id, seen_ms DESC, addr")
    else {
        return Vec::new();
    };
    let rows: Vec<Row> = st
        .query_map([now.saturating_sub(MAX_AGE_MS) as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .map(|it| it.flatten().collect())
        .unwrap_or_default();
    let mut out: Vec<LastEndpoint> = Vec::new();
    for (a, d, k, addr) in rows {
        let (Ok(account), Ok(device_id), Ok(node_key), Some(addr)) = (<[u8; 32]>::try_from(a.as_slice()), <[u8; 16]>::try_from(d.as_slice()), <[u8; 32]>::try_from(k.as_slice()), decode_addr(&addr)) else { continue };
        if out.iter().filter(|e| e.account == account && e.device_id == device_id).count() < PER_DEVICE {
            out.push(LastEndpoint { account, device_id, node_key, addr });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use hp_crypto::test_rng::TestRng;

    fn contact(store: &mut Store, acc: &[u8; 32]) {
        store
            .transaction(|tx, _| Ok(tx.execute("INSERT INTO contact (account_id, display_name, name_skeleton, added_ms) VALUES (?1, 'c', 'c', 0)", [&acc[..]])?))
            .expect("contact");
    }

    fn ep(acc: u8, dev: u8, last: u8, port: u16) -> LastEndpoint {
        LastEndpoint { account: [acc; 32], device_id: [dev; 16], node_key: [last; 32], addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(198, 51, 100, last)), port) }
    }

    #[test]
    fn addresses_round_trip_and_bad_rows_are_rejected() {
        for a in ["198.51.100.7:6881", "[2001:db8::5]:443"] {
            let a: SocketAddr = a.parse().expect("addr");
            assert_eq!(decode_addr(&encode_addr(&a)), Some(a));
        }
        assert_eq!(encode_addr(&"198.51.100.7:1".parse().expect("addr")).len(), 6);
        assert_eq!(decode_addr(&[1, 2, 3, 4, 5]), None);
        assert_eq!(decode_addr(&[198, 51, 100, 7, 0, 0]), None, "port 0");
        assert_eq!(format!("{:?}", ep(1, 1, 1, 1)), "LastEndpoint", "Debug names nothing");
    }

    /// P3: only for contacts; at most 3 per device, the newest; at most 24 h old; deleted with the
    /// contact, including by a block.
    #[test]
    fn endpoints_are_kept_for_contacts_only_three_per_device_a_day_and_go_with_the_contact() {
        let dir = std::env::temp_dir().join(format!("hp-node-endpoints-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = Store::create_plain_for_test(&dir, &mut TestRng::seeded(3)).expect("store");
        let day = MAX_AGE_MS;
        // not a contact: nothing is kept
        record(&mut store, &ep(9, 1, 1, 1000), day).expect("record");
        assert!(load(&store, day).is_empty());
        contact(&mut store, &[1; 32]);
        contact(&mut store, &[2; 32]);
        // five endpoints of one device: the newest three remain
        for i in 1..=5u8 {
            record(&mut store, &ep(1, 1, i, 1000 + u16::from(i)), day + u64::from(i)).expect("record");
        }
        let got = load(&store, day + 5);
        assert_eq!(got.iter().map(|e| e.node_key[0]).collect::<Vec<_>>(), vec![5, 4, 3]);
        // the same address seen again keeps one row, with the newer key
        record(&mut store, &LastEndpoint { node_key: [7; 32], ..ep(1, 1, 3, 1003) }, day + 6).expect("record");
        let got = load(&store, day + 6);
        assert_eq!(got.len(), 3);
        assert_eq!(got[0].node_key, [7; 32]);
        // another device and another contact are separate
        record(&mut store, &ep(1, 2, 8, 2000), day + 6).expect("record");
        record(&mut store, &ep(2, 1, 9, 3000), day + 6).expect("record");
        assert_eq!(load(&store, day + 6).len(), 5);
        // a day later they are not dialed; the next write deletes them
        assert!(load(&store, 2 * day + 7).is_empty());
        record(&mut store, &ep(2, 1, 9, 3000), 2 * day + 7).expect("record");
        let n: i64 = store.conn().query_row("SELECT count(*) FROM contact_endpoint", [], |r| r.get(0)).expect("count");
        assert_eq!(n, 1);
        // deleted with the contact; a block deletes the contact (hp-identity `block`)
        hp_identity::account::block(&mut store, &[2; 32], 0, 2 * day + 8).expect("block");
        let n: i64 = store.conn().query_row("SELECT count(*) FROM contact_endpoint", [], |r| r.get(0)).expect("count");
        assert_eq!(n, 0);
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
