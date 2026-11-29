//! Conversation graph (M1b §8; HLD §6.4): message ids, parents, the display order, gaps.

use std::collections::{BTreeMap, BTreeSet};

use hp_crypto::derive_key;
use hp_crypto::labels::SESSION_MESSAGE_ID;

/// `message_id = DERIVE(SESSION_MESSAGE_ID, sender_account ‖ sender_device ‖ c, 8)`.
pub fn message_id(sender_account: &[u8; 32], sender_device: &[u8; 16], content: &[u8]) -> [u8; 8] {
    let m = [sender_account.as_slice(), sender_device, content].concat();
    *derive_key::<8>(&SESSION_MESSAGE_ID, &m).expose_secret()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub sent_ms: u64,
    pub parents: Vec<[u8; 8]>,
    pub sender_account: [u8; 32],
    pub sender_device: [u8; 16],
    pub content: Vec<u8>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Graph {
    pub nodes: BTreeMap<[u8; 8], Node>,
}

impl Graph {
    /// Adds a message; returns false for a duplicate id.
    pub fn add(&mut self, id: [u8; 8], node: Node) -> bool {
        if self.nodes.contains_key(&id) {
            return false;
        }
        self.nodes.insert(id, node);
        true
    }

    /// Parent ids that are referenced but not held.
    pub fn gaps(&self) -> BTreeSet<[u8; 8]> {
        self.nodes.values().flat_map(|n| n.parents.iter()).filter(|p| !self.nodes.contains_key(*p)).copied().collect()
    }

    /// The display order (§8 rule 3): Kahn's algorithm, ties by `(sent_ms, message_id)`;
    /// missing parents count as placed.
    pub fn order(&self) -> Vec<[u8; 8]> {
        let mut indeg: BTreeMap<[u8; 8], usize> = BTreeMap::new();
        let mut children: BTreeMap<[u8; 8], Vec<[u8; 8]>> = BTreeMap::new();
        for (id, n) in &self.nodes {
            let held: Vec<&[u8; 8]> = n.parents.iter().filter(|p| self.nodes.contains_key(*p)).collect();
            indeg.insert(*id, held.len());
            for p in held {
                children.entry(*p).or_default().push(*id);
            }
        }
        let mut ready: BTreeSet<(u64, [u8; 8])> = indeg.iter().filter(|(_, d)| **d == 0).map(|(id, _)| (self.nodes[id].sent_ms, *id)).collect();
        let mut out = Vec::with_capacity(self.nodes.len());
        while let Some(first) = ready.iter().next().copied() {
            ready.remove(&first);
            let id = first.1;
            out.push(id);
            if let Some(cs) = children.get(&id) {
                for c in cs {
                    if let Some(d) = indeg.get_mut(c) {
                        *d -= 1;
                        if *d == 0 {
                            ready.insert((self.nodes[c].sent_ms, *c));
                        }
                    }
                }
            }
        }
        out
    }

    /// Parents for a new message (§8 rule 2): the heads, up to 4, the latest in display order,
    /// listed in ascending display order.
    pub fn parents_for_new(&self) -> Vec<[u8; 8]> {
        let has_child: BTreeSet<[u8; 8]> = self.nodes.values().flat_map(|n| n.parents.iter().copied()).collect();
        let order = self.order();
        let heads: Vec<[u8; 8]> = order.iter().filter(|id| !has_child.contains(*id)).copied().collect();
        let skip = heads.len().saturating_sub(4);
        heads[skip..].to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(t: u64, parents: &[[u8; 8]]) -> Node {
        Node { sent_ms: t, parents: parents.to_vec(), sender_account: [0; 32], sender_device: [0; 16], content: vec![] }
    }

    #[test]
    fn order_is_topological_with_time_ties_and_heads() {
        let mut g = Graph::default();
        let a = [1u8; 8];
        let b = [2u8; 8];
        let c = [3u8; 8];
        let d = [4u8; 8];
        assert!(g.add(a, node(10, &[])));
        assert!(g.add(c, node(5, &[a]))); // child sent "earlier" than parent: still after it
        assert!(g.add(b, node(20, &[a])));
        assert!(g.add(d, node(1, &[[9u8; 8]]))); // missing parent: placed by time
        assert!(!g.add(a, node(10, &[])));
        assert_eq!(g.order(), vec![d, a, c, b]);
        assert_eq!(g.parents_for_new(), vec![d, c, b]);
        assert_eq!(g.gaps().into_iter().collect::<Vec<_>>(), vec![[9u8; 8]]);
    }
}
