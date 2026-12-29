//! Tag delivery's directory (M4 spec §6.1): which device to hand a bundle on tag T to, found
//! through the DHT. An anchor announces `IH_tag(T)` while its client (which registered T) is
//! linked, and `IH_held(T)` while it holds bundles on T for a disconnected client.

use hp_crypto::hash;
use hp_crypto::labels::{NET_HELD, NET_TAG};

fn ih(label: &str, t: &[u8; 8]) -> [u8; 20] {
    let mut m = label.as_bytes().to_vec();
    m.extend_from_slice(t);
    let h = hash(&m);
    let mut out = [0u8; 20];
    out.copy_from_slice(&h[..20]);
    out
}

/// `IH_tag(T)`.
pub fn tag_infohash(t: &[u8; 8]) -> [u8; 20] {
    ih(NET_TAG.as_str(), t)
}

/// `IH_held(T)`.
pub fn held_infohash(t: &[u8; 8]) -> [u8; 20] {
    ih(NET_HELD.as_str(), t)
}

/// Tags passed between the engine and the internet node. Tags are identifiers: `Debug` prints
/// only their number, so traces never show them (no-logging rule).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Tags(pub Vec<[u8; 8]>);

impl std::fmt::Debug for Tags {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Tags({})", self.0.len())
    }
}

/// One such tag; `Debug` does not show it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Tag(pub [u8; 8]);

impl std::fmt::Debug for Tag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Tag(..)")
    }
}

/// Anchor: the tags it serves, each with its client (an opaque key, the same for all the tags of
/// one client: the first 8 bytes of the client's node key), for the router's per-client holds
/// (M4 §6.1). `Debug` prints only their number.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Served(pub Vec<([u8; 8], u64)>);

impl std::fmt::Debug for Served {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Served({})", self.0.len())
    }
}

/// A sealed invite bundle passed between the engine and the internet node; `Debug` prints only
/// its length.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Sealed(pub Vec<u8>);

impl std::fmt::Debug for Sealed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Sealed({} B)", self.0.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn infohashes_differ_by_tag_and_kind_and_debug_hides_tags() {
        let (a, b) = ([1u8; 8], [2u8; 8]);
        assert_ne!(tag_infohash(&a), tag_infohash(&b));
        assert_ne!(tag_infohash(&a), held_infohash(&a));
        assert_eq!(format!("{:?}", Tags(vec![a, b])), "Tags(2)");
        assert_eq!(format!("{:?}", Sealed(vec![7; 5])), "Sealed(5 B)");
        assert_eq!(format!("{:?}", Served(vec![(a, 1), (b, 2)])), "Served(2)");
    }
}
