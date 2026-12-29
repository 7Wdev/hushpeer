//! M4 §6.1: the anchors that this device had, over a restart. What waits for it under a tag that
//! others know (an open invite's, a join's reply tag, an old set's) is there, and it goes back for
//! it instead of asking the DHT who holds something: whoever knows the tag could answer.
//!
//! The addresses say which relays this device used, so they are sealed, never traced, in no backup
//! and in no device link, and a leave empties the table.

use std::net::SocketAddr;

use hp_net::node::AnchorsHad;
use hp_store::sql::params;
use hp_store::{Store, StoreError};
use rand_core::CryptoRng;

use crate::endpoints::{decode_addr, encode_addr};

const TABLE: (&str, &str) = ("past_anchor", "addr_sealed");

/// Replaces what is kept by `had`.
pub fn save(store: &mut Store, had: &AnchorsHad, rng: &mut dyn CryptoRng) -> Result<(), StoreError> {
    store.transaction(|tx, sealer| {
        tx.execute("DELETE FROM past_anchor", [])?;
        for (n, (a, last_ms)) in (0u8..).zip(&had.0) {
            let sealed = sealer.seal(rng, TABLE.0, TABLE.1, &[n], &encode_addr(&SocketAddr::V4(*a)))?;
            tx.execute("INSERT INTO past_anchor (n, addr_sealed, last_ms) VALUES (?1, ?2, ?3)", params![n, sealed, *last_ms as i64])?;
        }
        Ok(())
    })
}

/// What is kept. A damaged row is skipped.
pub fn load(store: &Store) -> AnchorsHad {
    let Ok(mut st) = store.conn().prepare("SELECT n, addr_sealed, last_ms FROM past_anchor ORDER BY n") else { return AnchorsHad::default() };
    let rows: Vec<(u8, Vec<u8>, i64)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map(|it| it.flatten().collect()).unwrap_or_default();
    AnchorsHad(
        rows.into_iter()
            .filter_map(|(n, sealed, ms)| {
                let addr = store.sealer().open(TABLE.0, TABLE.1, &[n], &sealed).ok()?;
                let Some(SocketAddr::V4(a)) = decode_addr(addr.expose_secret()) else { return None };
                Some((a, ms.max(0) as u64))
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use hp_crypto::test_rng::TestRng;

    #[test]
    fn past_anchors_are_kept_sealed_and_replaced_as_a_whole() {
        let dir = std::env::temp_dir().join(format!("hp-node-past-anchors-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut rng = TestRng::seeded(5);
        let mut store = Store::create_plain_for_test(&dir, &mut rng).expect("store");
        assert_eq!(load(&store), AnchorsHad::default());
        let a = |n: u8| (std::net::SocketAddrV4::new(std::net::Ipv4Addr::new(198, 51, 100, n), 6_881), 1_000 + u64::from(n));
        let had = AnchorsHad(vec![a(3), a(1), a(2)]);
        save(&mut store, &had, &mut rng).expect("save");
        assert_eq!(load(&store), had);
        let rows: Vec<Vec<u8>> = {
            let mut st = store.conn().prepare("SELECT addr_sealed FROM past_anchor").expect("rows");
            st.query_map([], |r| r.get(0)).expect("rows").flatten().collect()
        };
        assert!(rows.iter().all(|r| !r.windows(4).any(|w| w[..3] == [198, 51, 100])), "no address in the clear");
        save(&mut store, &AnchorsHad(vec![a(9)]), &mut rng).expect("save");
        assert_eq!(load(&store).0, vec![a(9)]);
        // a damaged row is skipped
        store.conn().execute("UPDATE past_anchor SET addr_sealed = x'00'", []).expect("damage");
        assert_eq!(load(&store), AnchorsHad::default());
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
