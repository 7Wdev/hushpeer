//! Every place in the product that goes to an address, or asks the network for one (orch, issue #1,
//! 8201803626, point 2). This test fails when a place is added, moved or taken away, so that nobody
//! adds one without saying who can choose the address and what they learn.
//!
//! It reads the source: a call counts by its file and the function that it stands in. What it can't see
//! is a call by another name, so whoever wraps one of `CALLS` adds the wrapper there.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const CRATES: [&str; 4] = ["hp-net", "hp-link", "hp-node", "hp-platform"];

/// What goes to an address, or looks one up.
const CALLS: [&str; 33] = [
    ".connect(",
    ".connect_with(",
    "connect_timeout(",
    ".send_datagram(",
    ".send_to(",
    "search_gateway(",
    ".browse(",
    ".to_socket_addrs(",
    ".resolve(",
    ".announce(",
    ".get_peers(",
    ".get_peers_each(",
    ".put_mutable(",
    ".get_mutable_first(",
    ".get_mutable_salted(",
    ".dial(",
    ".add_peer(",
    ".circuit_end(",
    // the wrappers: whoever calls one of these chooses the address
    ".look_up(",
    ".dial_holders(",
    "lookup_each(",
    "lookup_few(",
    ".send_to_anchor(",
    ".punch(",
    ".punch_now(",
    ".knock_connect(",
    ".knock_dial(",
    ".dial_relays(",
    ".dial_now(",
    ".dial_last_known(",
    "presence::lookup(",
    "presence::publish(",
    "invitedht::fetch(",
];

struct Place {
    /// `crate/file`, the function, and how many of `CALLS` stand in it.
    at: (&'static str, &'static str, usize),
    /// Who can choose the address.
    who: &'static str,
    /// What the other end learns.
    learns: &'static str,
}

const fn p(file: &'static str, f: &'static str, n: usize, who: &'static str, learns: &'static str) -> Place {
    Place { at: (file, f, n), who, learns }
}

const PLACES: &[Place] = &[
    p("hp-link/manager.rs", "admit", 1, "the other end of a link that is up: where it dialed from", "nothing new: it is linked"),
    p("hp-link/manager.rs", "consider", 1, "anybody on the same network, by mDNS; the address may lie outside it", "this device's address and its LAN node key; `Gate` bounds the dials for each address"),
    p("hp-link/manager.rs", "dial", 2, "its callers here: `admit`, `consider`, `rotate`, `run`", "as there"),
    p("hp-link/manager.rs", "discover", 1, "nobody: mDNS on the chosen interfaces (`Mdns::start`)", "everybody on the network: that a device is here"),
    p("hp-link/manager.rs", "rotate", 2, "the other ends of the LAN links that are up", "that the new LAN identity is the old one's"),
    p("hp-link/manager.rs", "run", 1, "`add_peer`: see hp-node", "as there"),
    p("hp-link/mdns.rs", "start", 1, "nobody: multicast on the chosen interfaces", "everybody on the network: that a device is here"),
    p("hp-link/quic.rs", "connect", 1, "its callers: every QUIC dial goes through it", "this device's address and node key, once the handshake is done"),
    p("hp-net/dht.rs", "get_peers_each", 1, "nobody (the default way, over `get_peers`)", "the DHT nodes on the way see this device's address and the key asked for"),
    p("hp-net/hook.rs", "install", 1, "its callers: QUIC on the DHT's socket", "as there"),
    p("hp-net/invitedht.rs", "fetch", 1, "nobody: a DHT get under the invite's key", "the DHT nodes on the way see this device's address and the key asked for"),
    p("hp-net/nat.rs", "ping", 1, "the caller; no product code calls it", "this device's address"),
    p("hp-net/node.rs", "circuit_end", 1, "nobody: a stream on a link that is up. `RelayIncoming` is taken from any link", "the relay: that the two talk. The other end: the node key"),
    p("hp-net/node.rs", "default_route_ipv6", 1, "nobody: no packet is sent", "nothing"),
    p("hp-net/node.rs", "dial_all", 1, "the contact, by its presence: any address (`tick_peers`)", "that this device is on, and its address"),
    p("hp-net/node.rs", "dial_holders", 1, "its callers: `run` (what `start_lookups` found: public ones, 8 of each lookup at most, within `targets::Budget`) and `visit_past` (this device's own anchors of before)", "this device's address and node key; any key is taken"),
    p("hp-net/node.rs", "dial_last_known", 1, "a contact, by where it was; or whoever has that address now", "that this device tried; a link only for the stored node key"),
    p("hp-net/node.rs", "dial_now", 2, "the contact, by its presence: IPv6 and mapped port", "that this device is on, and its address"),
    p("hp-net/node.rs", "choose_relays", 1, "as `dial_relays`: what `tick_anchors` looked up", "as at `dial_relays`"),
    p("hp-net/node.rs", "dial_relays", 1, "whoever announces in the relays' swarm, and every DHT node asked", "this device's address and node key, before the relay has shown its proof of work"),
    p("hp-net/node.rs", "early_circuit", 1, "nobody: see `circuit_end`", "as there"),
    p("hp-net/node.rs", "fetch", 1, "whoever has the invite link, and every DHT node asked (8203168316)", "the address of who opens the link; every linked peer sees the invite's tag"),
    p("hp-net/node.rs", "fetch_recovery", 1, "every DHT node asked; the tags come from the 24 words", "the address of a device that restores"),
    p("hp-net/node.rs", "knock_connect", 1, "its callers: `run`, `knock_dial`, `on_invite_punch`; some 70 connections in 35 s", "this device's address and node key"),
    p("hp-net/node.rs", "knock_dial", 2, "the contact, by its presence: any address", "that this device is on, and its address"),
    p("hp-net/node.rs", "lookup_few", 1, "its callers: `lookup_each`, `start_lookups`", "the DHT nodes on the way see this device's address and the key asked for"),
    p("hp-net/node.rs", "lookup_each", 1, "its callers: `poll_knocks`, `poll_invites`", "the DHT nodes on the way see this device's address and the key asked for"),
    p("hp-net/node.rs", "on_invite_punch", 2, "an anchor of this device together with somebody who has the invite link", "this device's address"),
    p("hp-net/node.rs", "on_net_msg", 3, "`PunchForward`: an anchor of this device together with a contact. The two circuits: see `circuit_end`", "this device's address"),
    p("hp-net/node.rs", "poll_invites", 2, "whoever has the single-use link, and every DHT node asked; `run` punches and dials what is found", "the DHT nodes on the way see this device's address and the key asked for"),
    p("hp-net/node.rs", "poll_knocks", 1, "a contact, and every DHT node asked; `run` punches what is found", "the DHT nodes on the way see this device's address and the key asked for"),
    p("hp-net/node.rs", "punch", 1, "its callers: `run`, with what `poll_knocks` and `poll_invites` found; public ones, 8 of each lookup at most, within `targets::Budget`", "this device's address; 3 datagrams, 3.8 KB, for each"),
    p("hp-net/node.rs", "punch_now", 1, "its callers: `on_net_msg`, `on_invite_punch`", "this device's address; 3 datagrams, 3.8 KB, for each"),
    p("hp-net/node.rs", "punch_via_anchor", 1, "the contact, by the first anchor in its presence", "the anchor: this device's address, and whom it wants to reach"),
    p("hp-net/node.rs", "relay_open", 1, "the contact, by the first anchor in its presence", "the anchor: this device's address, and whom it wants to reach"),
    p("hp-net/node.rs", "run", 6, "what the lookups found (`punch` twice, `knock_connect`, `dial_holders`), the last known addresses, and the DHT get of an invite", "as at each of them"),
    p("hp-net/node.rs", "send_to_anchor", 1, "its callers: `punch_via_anchor`, `relay_open`, `ask_object`", "this device's address; a link only for the node key named"),
    p("hp-net/node.rs", "start_lookups", 2, "the callers of `look_up`: `fetch`, `fetch_recovery`, `seek`, `tick_tags`; and `tick_anchors`: the relays' swarm", "the DHT nodes on the way see this device's address and the key asked for"),
    p("hp-net/node.rs", "tick", 1, "nobody: this device's presence, onto the DHT", "the DHT nodes on the way see this device's address and the key asked for"),
    p("hp-net/node.rs", "tick_anchors", 1, "nobody: the relays' swarm, announced and looked up", "the DHT nodes on the way see this device's address and the key asked for"),
    p("hp-net/node.rs", "tick_peers", 2, "nobody: a contact's presence, two epochs", "the DHT nodes on the way see this device's address and the key asked for"),
    p("hp-net/node.rs", "tick_tags", 2, "the holders of the own set's tags: the contacts and own devices; and every DHT node asked. The invite's items go onto the DHT", "this device's address; the DHT nodes on the way see this device's address and the key asked for"),
    p("hp-net/node/announce.rs", "run", 1, "nobody: a relay's tags, onto the DHT; its clients choose which", "the DHT nodes on the way see this device's address and the key asked for"),
    p("hp-net/node/beacon.rs", "ask_object", 1, "the contact, by the anchors in its beacon", "the anchor: this device's address, and whose object it wants"),
    p("hp-net/node/beacon.rs", "put_beacon", 1, "nobody: this account's beacon, onto the DHT", "the DHT nodes on the way see this device's address and the key asked for"),
    p("hp-net/node/beacon.rs", "read", 1, "nobody: a contact's beacon", "the DHT nodes on the way see this device's address and the key asked for"),
    p("hp-net/node/past.rs", "visit_past", 1, "whoever has the address of an anchor of the last 7 days now", "this device's address and node key; its tags only after a relay's hello"),
    p("hp-net/node/taking.rs", "go_there", 1, "whoever knows a tag that a client writes to can announce an address there, and every DHT node asked; `Taking::strangers` bounds the tries at those that are no known relay. And whatever address a client names as a relay's (`fetch_there`), bounded by `There::may_name`", "the anchor's address, which is public, and that a client of its writes to that tag, or wants a piece there"),
    p("hp-net/node/taking.rs", "seek", 1, "whoever knows the tag written to: the recipient's contacts; and every DHT node asked. Only from a relay, or from a device that has found no anchor for 60 s, and then for contacts' tags alone", "a relay's public address; or that device's"),
    p("hp-net/portmap.rs", "default_route_ip", 1, "nobody: no packet is sent", "nothing"),
    p("hp-net/portmap.rs", "map", 1, "whoever on the network answers first as a gateway, with any URL", "this device's address there, and its port"),
    p("hp-net/presence.rs", "lookup", 1, "nobody: a DHT get", "the DHT nodes on the way see this device's address and the key asked for"),
    p("hp-net/presence.rs", "publish", 1, "nobody; no product code calls it", "the DHT nodes on the way see this device's address and the key asked for"),
    p("hp-node/engine.rs", "after_account", 1, "the user: `Config::peers`", "this device's address and LAN node key"),
    p("hp-node/engine/linking.rs", "dl_outs", 2, "whoever made the linking code that the user typed; and `Config::peers`", "the new device's address and LAN node key"),
    p("hp-node/engine/linking.rs", "run_link_command", 1, "the simulator", "-"),
    p("hp-node/preview.rs", "fetch_blocking", 1, "whoever wrote the web address that the user typed or pasted, and the sites it leads to; public addresses only", "the name server: the site's name"),
    p("hp-node/preview.rs", "open", 1, "as in `fetch_blocking`: one of the addresses checked there", "the site: this device's address, and that somebody writes about the page"),
    p("hp-node/preview.rs", "resolve", 1, "as in `fetch_blocking`", "the name server: the site's name"),
    p("hp-platform/lan.rs", "default_route_addrs", 1, "nobody: no packet is sent", "nothing"),
];

/// The name of the function that `code` begins.
fn function(code: &str) -> Option<String> {
    let mut rest = code;
    while !rest.starts_with("fn ") {
        let word = ["pub(super) ", "pub(crate) ", "pub ", "async ", "const ", "unsafe "].into_iter().find(|w| rest.starts_with(w))?;
        rest = &rest[word.len()..];
    }
    Some(rest[3..].split(['(', '<']).next().unwrap_or_default().to_string())
}

/// (function, calls) of a source file, its test modules left out.
fn calls(text: &str) -> Vec<(String, usize)> {
    let mut out: BTreeMap<String, usize> = BTreeMap::new();
    let mut f = String::from("-");
    let mut test = false;
    let mut skip = false;
    for line in text.lines() {
        // a test module or function at the outer level, up to its closing brace
        if skip {
            skip = line != "}";
            continue;
        }
        if line == "#[cfg(test)]" {
            test = true;
            continue;
        }
        if std::mem::take(&mut test) && line.ends_with('{') {
            skip = true;
            continue;
        }
        let code = line.trim_start();
        if code.starts_with("//") {
            continue;
        }
        if let Some(name) = function(code) {
            f = name;
            continue;
        }
        let n: usize = CALLS.iter().map(|c| code.matches(c).count()).sum();
        if n > 0 {
            *out.entry(f.clone()).or_default() += n;
        }
    }
    out.into_iter().collect()
}

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let (path, name) = (e.path(), e.file_name().to_string_lossy().into_owned());
        if path.is_dir() {
            if !name.ends_with("tests") {
                sources(&path, out);
            }
        } else if name.ends_with(".rs") && !name.ends_with("tests.rs") {
            out.push(path);
        }
    }
}

#[test]
fn every_place_that_goes_to_an_address_is_on_the_list() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut found = BTreeMap::new();
    for c in CRATES {
        let mut files = Vec::new();
        sources(&crates.join(c).join("src"), &mut files);
        for f in files {
            let name = f.strip_prefix(crates).unwrap().to_string_lossy().replace('\\', "/").replace("/src/", "/");
            for (func, n) in calls(&std::fs::read_to_string(&f).unwrap()) {
                found.insert((name.clone(), func), n);
            }
        }
    }
    let listed: BTreeMap<(String, String), usize> = PLACES.iter().map(|x| ((x.at.0.to_string(), x.at.1.to_string()), x.at.2)).collect();
    assert_eq!(listed.len(), PLACES.len(), "a place is listed twice");
    assert!(PLACES.iter().all(|x| !x.who.is_empty() && !x.learns.is_empty()));
    let new: Vec<_> = found.iter().filter(|(k, n)| listed.get(*k) != Some(*n)).collect();
    let gone: Vec<_> = listed.iter().filter(|(k, n)| found.get(*k) != Some(*n)).collect();
    assert!(new.is_empty() && gone.is_empty(), "not as listed. Say in `PLACES` who can choose the address and what they learn.\nIn the source: {new:#?}\nOn the list: {gone:#?}");
}
