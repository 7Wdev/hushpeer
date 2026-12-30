//! The engine's side of device linking (M5a §2, step 6c): the commands of §8, `CHANNEL_DEVLINK`
//! frames to and from the drivers (`crate::devlink`), their ticks, and what the drivers ask for.
//!
//! **Before an account exists** (a node that runs `JoinWithCode`), the link manager starts with
//! discovery off, announces nothing and dials only the code's hints; discovery starts once the
//! account is open. Such a node answers `CHANNEL_DEVLINK` only: it
//! has no router, and every other frame is dropped, in both directions (the stand-in's point 4).
//! While a link is under way, `CreateAccount`, `RestoreAccount` and a second `JoinWithCode` are
//! refused (point 2). Leftover temporary directories are removed at every start without an
//! account (point 1, `Engine::run`).
//!
//! **E's snapshot** runs on the engine thread for now: the store has one connection. The stand-in
//! measured 0.75 to 1.4 s for 200 000 messages; moving it off the thread needs a second
//! connection (reported to orch).

use std::net::SocketAddr;

use hp_wire::devlink::AbortReason;

use super::*;
use crate::api::{DeviceId, LinkFailure, LinkStage, Secret};
use crate::devlink::{DlEvent, DlOut, ELink, Failure, NLink};
use crate::linkhistory::Snapshot;

/// The device-link state of the engine.
#[derive(Default)]
pub(crate) struct Linking {
    pub(crate) e: ELink,
    pub(crate) n: Option<NLink>,
    /// N's label, from `JoinWithCode`, sent with its accepting `JoinAnswer`.
    label: String,
    /// Conversations copied by a history copy: their graph positions are rewritten once, when
    /// the copy ends.
    copied: BTreeSet<[u8; 32]>,
    /// Own devices revoked since the last tick: a history copy to them ends, and one from them.
    pub(crate) removed: Vec<[u8; 16]>,
    /// For the start of the LAN links: this device was copying its history when it stopped, and the
    /// new device looks for this identity, at this port ([`ELink::restore`]).
    pub(crate) again: Option<(SecretBytes<32>, u16)>,
    /// The link manager holds this device's LAN identity (`Engine::sync_lan_hold`).
    lan_held: bool,
    /// The links that are up and are the LAN's: the only ones on which E hears a new device (V9).
    lan: BTreeSet<u64>,
}

impl Linking {
    /// The node stops: both drivers go, with their sessions' keys, the state read so far, the
    /// history snapshot and a new device's store that is not in place yet.
    pub(crate) fn stop(&mut self) {
        let old = std::mem::take(self);
        if let Some(n) = old.n {
            n.stop();
        }
    }
}

fn failure(f: Failure) -> LinkFailure {
    match f {
        Failure::Aborted(r) => match r {
            AbortReason::Declined => LinkFailure::Declined,
            AbortReason::WrongDigits => LinkFailure::WrongDigits,
            AbortReason::AuthRefused => LinkFailure::AuthRefused,
            AbortReason::Timeout => LinkFailure::Timeout,
            AbortReason::TooManyDevices => LinkFailure::TooManyDevices,
            AbortReason::BadAccount => LinkFailure::BadAccount,
            AbortReason::BadRecord => LinkFailure::BadRecord,
            AbortReason::CodeSeenTwice => LinkFailure::CodeSeenTwice,
            AbortReason::BadCommit => LinkFailure::BadCommit,
            AbortReason::BadMac => LinkFailure::BadMac,
            AbortReason::Cancelled => LinkFailure::Cancelled,
            _ => LinkFailure::Internal,
        },
        Failure::CodeExpired => LinkFailure::CodeExpired,
        Failure::Unreachable => LinkFailure::Unreachable,
        Failure::Storage => LinkFailure::Storage,
        Failure::NotConfirmed => LinkFailure::NotConfirmed,
    }
}

/// A driver event as the UI sees it; `None` for the ones the engine handles itself.
fn api_event(e: DlEvent) -> Option<Event> {
    Some(match e {
        DlEvent::Code(text) => Event::LinkCode { code: Secret::new(text.to_string()) },
        DlEvent::CodeAttacked => Event::LinkCodeAttacked,
        DlEvent::CodeExpired => Event::LinkFailed { reason: LinkFailure::CodeExpired },
        DlEvent::WrongDigits { left } => Event::LinkWrongDigits { left },
        DlEvent::WaitingForDigits => Event::LinkProgress { stage: LinkStage::WaitingForDigits },
        DlEvent::Digits(d) => Event::LinkDigits { digits: d },
        DlEvent::Account { name, existing_label, device_count } => Event::LinkAccount { account_name: name, existing_label, device_count },
        DlEvent::SendingAccount => Event::LinkProgress { stage: LinkStage::SendingAccount },
        DlEvent::Storing => Event::LinkProgress { stage: LinkStage::Storing },
        DlEvent::DeviceAdded { device, label } => Event::DeviceAdded { device: DeviceId(device), label },
        DlEvent::Linked => Event::LinkDone { device: None },
        DlEvent::HistoryCopied { conversations, complete } => Event::HistoryCopied { conversations, complete },
        DlEvent::LinkDone { device } => Event::LinkDone { device: Some(DeviceId(device)) },
        DlEvent::OfferRemove { device } => Event::LinkUnconfirmed { device: DeviceId(device), confirmed: false },
        DlEvent::OfferWithdrawn { device } => Event::LinkUnconfirmed { device: DeviceId(device), confirmed: true },
        DlEvent::Failed(f) => Event::LinkFailed { reason: failure(f) },
        DlEvent::HistoryIncomplete => Event::HistoryCopied { conversations: 0, complete: false },
    })
}

/// Where a link frame goes (the stand-in's point 4).
#[derive(Debug, PartialEq, Eq)]
pub(super) enum FrameRoute {
    /// A `CHANNEL_DEVLINK` control frame's body: to the drivers.
    Devlink(Vec<u8>),
    /// Before an account exists, everything else: dropped unanswered, in both directions (the
    /// node has no router or session layer, and sends nothing but device-link messages).
    Drop,
    /// With an account: the engine's usual paths (the router, the net channel, flow frames).
    Engine,
}

pub(super) fn frame_route(plain: &[u8], has_account: bool) -> FrameRoute {
    match Frame::decode(FrameSize::M, plain) {
        Ok(Frame::Control(body)) if body.first() == Some(&hp_wire::devlink::CHANNEL_DEVLINK) => FrameRoute::Devlink(body),
        _ if has_account => FrameRoute::Engine,
        _ => FrameRoute::Drop,
    }
}

impl Engine {
    /// At a start with an account, before the LAN links come up: a history copy that was under way
    /// goes on, at whichever end this device is ([`crate::linkresume`]). A store that can't be read
    /// there costs the copy, never the start.
    pub(super) fn restore_copies(&mut self, now: u64) {
        let Some(live) = self.live.as_mut() else { return };
        let own = live.account.account_id;
        match self.linking.e.restore(&mut live.store, &own, &live.account.device.dik, now) {
            Ok(again) => self.linking.again = again,
            Err(e) => trace(format_args!("devlink: copies not restored: {e:?}")),
        }
        match NLink::restore(&mut live.store, &own, now) {
            Ok((n, outs)) => {
                if n.is_some() || !outs.is_empty() {
                    // their order is still E's, unless the copy had ended before
                    self.linking.copied = crate::linkresume::in_copied(&live.store).unwrap_or_default().into_iter().collect();
                }
                self.linking.n = n;
                self.dl_outs(outs, now);
            }
            Err(e) => trace(format_args!("devlink: the history copy was not restored: {e:?}")),
        }
    }

    /// The link commands of §8, and the refusals while a link is under way. `true` when `c` was
    /// one of them.
    pub(super) fn link_command(&mut self, id: CommandId, c: &Command, now: u64) -> bool {
        let mine = self.run_link_command(id, c, now);
        if mine {
            self.sync_lan_hold();
        }
        mine
    }

    /// M5a §2.2 (the owners' exception to `NODE_KEY_ROTATION`): the LAN identity is held while a
    /// link is under way, on E from its code until the copy or its resume window is over, on N
    /// from `JoinWithCode` until its copy ends. Then it changes at once. Called after every link
    /// command and at every tick, so no way a link can end is missed.
    fn sync_lan_hold(&mut self) {
        let want = self.linking.e.listening() || self.linking.n.as_ref().is_some_and(NLink::active);
        self.hold_lan(want);
    }

    fn hold_lan(&mut self, want: bool) {
        let Some(m) = self.links.as_ref() else { return };
        if want == self.linking.lan_held {
            return;
        }
        if want {
            m.hold_rotation();
        } else {
            m.release_rotation();
        }
        self.linking.lan_held = want;
    }

    /// The addresses at which the LAN reaches the listeners `listen`. A listener on every address
    /// (`Config::bind`'s default) is reached at each LAN interface's address of its family, the
    /// default route's first; the interfaces are read now, since the network may have changed
    /// since the start.
    fn reachable_at(&self, listen: Vec<SocketAddr>) -> Vec<SocketAddr> {
        let mut out = Vec::new();
        for l in listen {
            if !l.ip().is_unspecified() {
                out.push(l);
                continue;
            }
            let mut ifs = self.cfg.lan.clone().unwrap_or_else(|| self.plat.lan_interfaces.list());
            ifs.sort_by_key(|i| !i.default_route);
            out.extend(ifs.iter().filter(|i| i.addr.is_ipv4() == l.is_ipv4()).map(|i| SocketAddr::new(i.addr, l.port())));
        }
        out
    }

    fn run_link_command(&mut self, id: CommandId, c: &Command, now: u64) -> bool {
        let n_busy = self.linking.n.as_ref().is_some_and(NLink::active);
        match c {
            Command::CreateAccount { .. } | Command::RestoreAccount { .. } if n_busy => {
                err(&self.ev, Some(id), ErrorKind::Busy, "a device link is under way");
            }
            Command::LinkDevice => {
                // M5a §6.3 step 1: not while this device looks for its backups. The user can end
                // the wait for an unlock here
                self.unlock_for_blob(now);
                if self.searching() {
                    err(&self.ev, Some(id), ErrorKind::Restoring, "still looking for your backup");
                    return true;
                }
                if self.live.is_none() || self.links.is_none() {
                    err(&self.ev, Some(id), ErrorKind::NoAccount, "no account");
                    return true;
                }
                // links in a row do not keep one identity: it changes here if the hold is still on
                // from a link that is over, or from a code that this one replaces
                if !self.linking.e.in_session() {
                    self.hold_lan(false);
                }
                self.hold_lan(true);
                let Some(addrs) = self.links.as_ref().and_then(ManagerHandle::current_addrs) else {
                    err(&self.ev, Some(id), ErrorKind::Busy, "the LAN links did not answer");
                    return true;
                };
                let addrs = self.reachable_at(addrs);
                match self.linking.e.start(&addrs, now, &mut *self.plat.rng) {
                    Ok(outs) => self.dl_outs(outs, now),
                    Err(e) => err(&self.ev, Some(id), ErrorKind::Busy, &format!("{e:?}")),
                }
            }
            Command::JoinWithCode { code, label } => {
                // nor into the directory of an account that this device left (M5a §3.4)
                if self.live.is_some() || self.left {
                    err(&self.ev, Some(id), ErrorKind::AlreadyExists, "an account exists");
                    return true;
                }
                if n_busy {
                    err(&self.ev, Some(id), ErrorKind::Busy, "a device link is under way");
                    return true;
                }
                self.start_pre_account_links(now);
                // before the first dial: it goes out from the endpoint that is held
                self.hold_lan(true);
                let (n, outs) = code.with_secret(|text| NLink::start(&self.cfg.dir, text, now));
                self.linking.n = Some(n);
                self.linking.label = label.clone();
                self.dl_outs(outs, now);
            }
            Command::ConfirmJoin { accept } => {
                let label = self.linking.label.clone();
                let outs = match self.linking.n.as_mut() {
                    Some(n) => n.answer(*accept, &label, now, &mut *self.plat.rng),
                    None => {
                        err(&self.ev, Some(id), ErrorKind::NotFound, "no link under way");
                        return true;
                    }
                };
                self.dl_outs(outs, now);
            }
            Command::ConfirmLink { digits, copy_history, auth } => {
                let Some(live) = self.live.as_ref() else {
                    err(&self.ev, Some(id), ErrorKind::NoAccount, "no account");
                    return true;
                };
                if !self.linking.e.busy() {
                    err(&self.ev, Some(id), ErrorKind::NotFound, "no link under way");
                    return true;
                }
                // §3.5: the command's own passphrase, before a try of the digits is used up
                let mut a = auth.with_secret(hp_platform::FixedAuth::new);
                let root = match live.account.root_seed(&live.store, &mut *self.plat.vault, &mut a) {
                    Ok(r) => r,
                    Err(_) => {
                        err(&self.ev, Some(id), ErrorKind::NotAllowed, "user authentication failed");
                        return true;
                    }
                };
                let outs = self.linking.e.confirm(*digits, *copy_history, &live.store, &live.account, root, now);
                self.dl_outs(outs, now);
            }
            #[cfg(feature = "sim")]
            Command::DropDevlinkLink => {
                let mut ids = self.linking.e.links();
                ids.extend(self.linking.n.as_ref().and_then(NLink::link));
                if let Some(m) = self.links.as_ref() {
                    for id in &ids {
                        m.close(*id);
                    }
                }
                trace(format_args!("devlink: {} link(s) closed on purpose", ids.len()));
            }
            #[cfg(feature = "sim")]
            Command::SimLan(up) => {
                let Some(m) = self.links.as_ref() else { return true };
                if *up {
                    for p in &self.cfg.peers {
                        m.add_peer(*p);
                    }
                } else {
                    for id in &self.sim_lan {
                        m.close(*id);
                    }
                }
                trace(format_args!("sim: LAN {}", if *up { "up" } else { "down" }));
            }
            Command::CancelLink => {
                let mut outs = self.linking.e.cancel();
                if let Some(n) = self.linking.n.as_mut() {
                    outs.extend(n.cancel());
                }
                self.dl_outs(outs, now);
            }
            _ => return false,
        }
        true
    }

    /// A node without an account joining by code: the link manager with discovery off (only the
    /// code's hints are dialed) and the ticks.
    fn start_pre_account_links(&mut self, now: u64) {
        if self.links.is_some() {
            return;
        }
        let lan = self.cfg.lan.clone().unwrap_or_else(|| self.plat.lan_interfaces.list());
        let mut mc = ManagerConfig::lan(lan);
        mc.bind = self.cfg.bind;
        mc.discovery = false;
        mc.rotation = self.cfg.rotation;
        mc.port = self.cfg.port;
        let _guard = self.rt.enter();
        match LinkManager::start(mc, Box::new(hp_link::rng::OsRng), now) {
            Ok((h, mut rx)) => {
                let me = self.me.clone();
                self.rt.spawn(async move {
                    while let Some(e) = rx.recv().await {
                        if me.send(EngineInput::Link(e)).is_err() {
                            break;
                        }
                    }
                });
                self.links = Some(h);
            }
            Err(e) => {
                err(&self.ev, None, ErrorKind::Storage, &format!("links: {e}"));
                return;
            }
        }
        let me = self.me.clone();
        self.rt.spawn(async move {
            let mut t = tokio::time::interval(Duration::from_millis(250));
            loop {
                t.tick().await;
                if me.send(EngineInput::Tick).is_err() {
                    break;
                }
            }
        });
    }

    /// A link event for the drivers. `true` when it was a device-link frame (handled here, never
    /// given to the router); link ups and downs go on to the router too.
    pub(super) fn devlink_link_event(&mut self, e: &LinkEvent, now: u64) -> bool {
        match e {
            LinkEvent::Up { id, peer, kind, dialed, .. } => {
                if *kind == hp_link::LinkKind::Lan {
                    self.linking.lan.insert(*id);
                }
                let outs = match self.linking.n.as_mut() {
                    Some(n) => n.on_link_up(*id, peer, *kind == hp_link::LinkKind::Lan, *dialed, now, &mut *self.plat.rng),
                    None => Vec::new(),
                };
                self.dl_outs(outs, now);
                false
            }
            LinkEvent::Down { id, .. } => {
                self.linking.lan.remove(id);
                let mut outs = self.linking.e.on_link_down(*id, now);
                if let Some(n) = self.linking.n.as_mut() {
                    outs.extend(n.on_link_down(*id, now));
                }
                self.dl_outs(outs, now);
                false
            }
            LinkEvent::Frame { id, plain } => {
                let body = match frame_route(&plain[..], self.live.is_some()) {
                    FrameRoute::Devlink(b) => b,
                    FrameRoute::Drop => return true,
                    FrameRoute::Engine => return false,
                };
                let mut outs = Vec::new();
                if let Some(n) = self.linking.n.as_mut().filter(|n| n.active()) {
                    let store = self.live.as_mut().map(|l| &mut l.store);
                    outs.extend(n.on_frame(*id, &body, store, &mut *self.plat.vault, &mut *self.plat.auth, now, &mut *self.plat.rng));
                } else if let Some(live) = self.live.as_mut()
                    && self.linking.e.listening()
                    // V9, §2.9: on the LAN only. From anywhere else no answer, and no wrong proof counted
                    && self.linking.lan.contains(id)
                {
                    outs.extend(self.linking.e.on_frame(*id, &body, &mut live.store, &live.account, now, &mut *self.plat.rng));
                }
                self.dl_outs(outs, now);
                true
            }
            LinkEvent::DiscoveryFailed(e) => {
                err(&self.ev, None, ErrorKind::Storage, &format!("links: {e}"));
                true
            }
            _ => self.live.is_none(),
        }
    }

    /// The drivers' timers, and N's confirmation by its own-device messages.
    pub(super) fn devlink_tick(&mut self, now: u64) {
        let mut outs = self.linking.e.tick(now);
        if let Some(n) = self.linking.n.as_mut() {
            outs.extend(n.tick(now, &mut *self.plat.rng));
        }
        if let Some(live) = self.live.as_mut() {
            let own = live.account.account_id;
            // by this device, and by an own manifest that came
            self.linking.removed.append(&mut live.own_dropped);
            for d in std::mem::take(&mut self.linking.removed) {
                outs.extend(self.linking.e.device_removed(&own, &d));
                if let Some(n) = self.linking.n.as_mut() {
                    outs.extend(n.device_removed(&d));
                }
            }
            for d in std::mem::take(&mut live.own_seen) {
                outs.extend(self.linking.e.seen_device(&own, &d));
            }
        }
        self.dl_outs(outs, now);
        self.sync_lan_hold();
    }

    fn send_devlink(&self, link: u64, body: Vec<u8>) {
        let Some(m) = self.links.as_ref() else { return };
        let Ok(pt) = Frame::Control(body).encode(FrameSize::M) else { return };
        let Ok(b) = <Box<[u8; FRAME_M_PLAIN]>>::try_from(pt.into_boxed_slice()) else { return };
        m.send_urgent(link, b);
    }

    /// Carries out what the drivers ask for.
    pub(super) fn dl_outs(&mut self, outs: Vec<DlOut>, now: u64) {
        let mut queue: std::collections::VecDeque<DlOut> = outs.into();
        while let Some(o) = queue.pop_front() {
            match o {
                DlOut::Frame { link, body } => self.send_devlink(link, body),
                DlOut::Dial(a) => {
                    if let Some(m) = self.links.as_ref() {
                        m.add_peer(a);
                    }
                }
                DlOut::Close(l) => {
                    if let Some(m) = self.links.as_ref() {
                        m.close(l);
                    }
                }
                DlOut::Event(e) => {
                    let copied_all = matches!(e, DlEvent::HistoryCopied { .. } | DlEvent::HistoryIncomplete);
                    if copied_all {
                        self.copy_ended();
                    }
                    if let Some(ev) = api_event(e) {
                        let _ = self.ev.send(ev);
                    }
                }
                DlOut::WantSnapshot { copy } => {
                    let Some(live) = self.live.as_mut() else { continue };
                    match live.store.transaction(|tx, _| Snapshot::take(tx)) {
                        Ok(snap) => queue.extend(self.linking.e.on_snapshot(copy, snap, &mut live.store, now)),
                        Err(e) => {
                            // the new device waits for E's first message after `Stored`
                            trace(format_args!("devlink: snapshot failed: {e:?}"));
                            queue.extend(self.linking.e.on_snapshot_failed(copy, &mut live.store, now));
                        }
                    }
                }
                DlOut::Note(n) => {
                    if let Some(live) = self.live.as_mut() {
                        crate::devlink::note(&mut live.store, n);
                    }
                }
                DlOut::Publish { prekey } => self.publish_link(&prekey, now),
                DlOut::Ready(store, _) => {
                    match self.load(*store) {
                        Ok(()) => {
                            if let Some(live) = self.live.as_mut() {
                                live.dirty = true;
                            }
                            self.after_account();
                            // the account is open: the node's own peers too (before it, only
                            // the code's hints were dialed)
                            if let Some(m) = self.links.as_ref() {
                                for p in &self.cfg.peers {
                                    m.add_peer(*p);
                                }
                                if self.cfg.discovery {
                                    m.start_discovery();
                                }
                            }
                            self.open_link_sessions(now);
                            if self.cfg.internet.is_some()
                                && self.net.is_none()
                                && let Some(l) = self.links.clone()
                            {
                                self.start_net(l, false);
                            }
                        }
                        Err(e) => err(&self.ev, None, ErrorKind::Storage, &e),
                    }
                }
                DlOut::Nodes(v) => {
                    let Some(live) = self.live.as_mut() else { continue };
                    for n in v {
                        self.linking.copied.insert(n.peer);
                        live.dev.restore_message(n.peer, n.id, n.node);
                    }
                }
                DlOut::Effects(fx) => {
                    // written in the import's own transaction: only their events go now, with no
                    // engine commit (which re-encodes every session) for the copy alone
                    if let Some(live) = self.live.as_mut() {
                        live.take_bodies(&fx);
                        for f in &fx {
                            live.emit_effect(f, &self.ev);
                        }
                    }
                }
            }
        }
    }

    /// N, once its account is open (§2.5 step 6): a session with every own device (E first, over
    /// the device link as an ordinary route link) and every contact device, each by the M1b
    /// setup with the stored prekey records. What a device writes before its session with N is
    /// there waits for it (`crate::forward::waiting`).
    ///
    /// Also at the first tick after a start that finds `link_setup_pending` (N stopped between the
    /// rename and the commit of these rows). A device that has a session is left alone.
    pub(super) fn open_link_sessions(&mut self, now: u64) {
        self.refresh_contacts();
        let Some(live) = self.live.as_mut() else { return };
        let me = live.account.device.device_id;
        let own = live.account.account_id;
        let mut todo: Vec<Known> = live.dev.known.iter().filter(|k| k.device_id != me && live.dev.active_session(&k.account, &k.device_id).is_none()).cloned().collect();
        // own devices first: E is the one this device has a link to
        todo.sort_by_key(|k| (k.account != own, k.account, k.device_id));
        let n = todo.len();
        let first = live.out.len();
        for k in todo {
            match live.dev.setup(&k, None, now, &mut *self.plat.rng) {
                Ok(evs) => {
                    live.emit_rows(&k.account, evs);
                }
                Err(e) => trace(format_args!("devlink: no session set up with a device: {e:?}")),
            }
        }
        live.link_setup = false;
        // the commit of these rows clears the mark; one that fails keeps them for the next
        live.link_rows.extend(live.out.drain(first..));
        live.queued_link_setup = true;
        live.dirty = true;
        trace(format_args!("devlink: {n} sessions set up"));
    }

    /// The copy ended: the copied conversations' graph positions are rewritten once, from the
    /// start (the stand-in: copied rows carry E's positions until then).
    fn copy_ended(&mut self) {
        let Some(live) = self.live.as_mut() else { return };
        for conv in std::mem::take(&mut self.linking.copied) {
            live.last_order.remove(&conv);
            live.reorder.entry(conv).or_default();
        }
        live.dirty = true;
    }

    /// E after its commit point (§2.5 step 5): the stored manifest, marked not yet published in
    /// the commit point's transaction, goes out by 6a's `publish_manifest`, with the prekey
    /// records of every device it lists (N's included, stored in the same transaction) to every
    /// final contact and to the own other devices. A stop before its rows commit publishes again
    /// at the next start (`run_publish`).
    ///
    /// The new device has this very manifest and these records from the link: it missed nothing, so
    /// no mark is left for it (`identity_due`). `prekey` is its record.
    fn publish_link(&mut self, prekey: &[u8], now: u64) {
        self.refresh_contacts();
        let Some(live) = self.live.as_mut() else { return };
        live.publish_manifest(now, &mut *self.plat.rng);
        if let Ok(r) = hp_wire::PrekeyRecord::decode(prekey) {
            let own = live.account.account_id;
            live.id_missed.retain(|(a, d, ..)| a != &own || d != &r.device_id);
        }
        // M5a §6.1: the manifest's version is in the backup, and the new device waits for this post
        live.backup_changed();
        live.dirty = true;
        // the new device is an own device now: hp-net's list of devices has it (6b's repair)
        self.net_sync();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::devlink::tests::Pair;

    /// The stand-in's point 4: before an account exists, only `CHANNEL_DEVLINK` gets anywhere; a
    /// route-channel frame, a net-channel frame, a flow frame and an unreadable frame are dropped.
    /// With an account, device-link frames still go to the drivers and the rest to the engine.
    #[test]
    fn before_an_account_only_the_device_link_channel_is_answered() {
        let enc = |f: Frame| f.encode(FrameSize::M).unwrap();
        let devlink = hp_wire::devlink::DevlinkPart { msg_type: hp_wire::devlink::msg_type::HELLO, msg_seq: 0, part: 0, parts: 1, data: vec![1, 2, 3] }.encode().unwrap();
        let route = vec![hp_wire::route::CHANNEL_ROUTE, 1, 0, 0, 0, 0, 0, 1, 9];
        let net = vec![hp_wire::net::CHANNEL_NET, 1, 0, 0, 0, 0, 0, 1, 9];
        let frames = [("route", enc(Frame::Control(route))), ("net", enc(Frame::Control(net))), ("flow", enc(Frame::Flow(vec![0; 408]))), ("junk", vec![0xFF; FRAME_M_PLAIN])];
        for (what, f) in &frames {
            assert_eq!(frame_route(f, false), FrameRoute::Drop, "{what} before an account");
            assert_eq!(frame_route(f, true), FrameRoute::Engine, "{what} with an account");
        }
        let d = enc(Frame::Control(devlink.clone()));
        assert_eq!(frame_route(&d, false), FrameRoute::Devlink(devlink.clone()));
        assert_eq!(frame_route(&d, true), FrameRoute::Devlink(devlink));
    }

    /// The commit-point crash (M5a §2.6, "Crash of E between `Stored` and publishing"): E stops
    /// after its commit transaction, before anything was published. What its next start finds
    /// (`run_publish`, 6a) is the new manifest, listing N, with N's prekey record among the
    /// records it sends.
    #[test]
    fn a_stop_after_the_commit_point_publishes_at_the_next_start() {
        let mut p = Pair::new(0, 10, hp_wire::consts::HISTORY_TXN_RECORDS);
        p.confirm(false);
        let device = p.e_ev.iter().find_map(|e| if let DlEvent::DeviceAdded { device, .. } = e { Some(*device) } else { None }).expect("the commit point");
        // the stop: the publish asked for never ran, nothing cleared the mark
        let pub_ = run_publish(&mut p.es, &p.ea).expect("the next start publishes");
        let m = hp_wire::manifest::Manifest::decode(&pub_.manifest).unwrap();
        assert!(m.devices.iter().any(|d| d.device_id == device), "the manifest lists N");
        let ids: Vec<[u8; 16]> = pub_.prekeys.iter().map(|r| hp_wire::PrekeyRecord::decode(r).unwrap().device_id).collect();
        assert!(ids.contains(&device), "N's prekey record goes with it");
        assert!(ids.contains(&p.ea.device.device_id));
    }
    /// N's vault, the same across its restarts.
    #[derive(Clone)]
    struct SharedVault(Arc<std::sync::Mutex<hp_platform::InMemoryVault>>);
    impl SharedVault {
        fn of(p: &mut Pair) -> Self {
            let empty = hp_platform::InMemoryVault::new(&mut hp_crypto::test_rng::TestRng::seeded(5));
            Self(Arc::new(std::sync::Mutex::new(std::mem::replace(&mut p.nvault, empty))))
        }
    }
    impl hp_platform::KeyVault for SharedVault {
        fn kind(&self) -> hp_platform::VaultKind {
            self.0.lock().unwrap().kind()
        }
        fn wrap(&mut self, slot: hp_platform::VaultSlot, key: &hp_crypto::SecretBytes<32>, auth: &mut dyn hp_platform::UserAuth, rng: &mut dyn rand_core::CryptoRng) -> Result<Vec<u8>, hp_platform::VaultError> {
            self.0.lock().unwrap().wrap(slot, key, auth, rng)
        }
        fn unwrap(&mut self, slot: hp_platform::VaultSlot, blob: &[u8], auth: &mut dyn hp_platform::UserAuth) -> Result<hp_crypto::SecretBytes<32>, hp_platform::VaultError> {
            self.0.lock().unwrap().unwrap(slot, blob, auth)
        }
    }

    /// N's engine on the store its link left behind, as at its next start.
    fn n_restarted(dir: &std::path::Path, vault: SharedVault, now: u64, rt: &tokio::runtime::Runtime) -> Engine {
        use crate::power::{Clock, SimulatedPower};
        struct At(u64);
        impl Clock for At {
            fn now_ms(&self) -> u64 {
                self.0
            }
        }
        let (me, _) = mpsc::unbounded_channel();
        let (ev, _) = mpsc::unbounded_channel();
        let mut cfg = Config::new(dir.to_path_buf());
        cfg.discovery = false;
        let plat = Platform {
            vault: Box::new(vault),
            auth: Box::new(hp_platform::NoAuth),
            power: Arc::new(SimulatedPower::full()),
            lan_interfaces: Box::new(hp_platform::DefaultLanInterfaces),
            clock: Arc::new(At(now)),
            rng: Box::new(hp_crypto::test_rng::TestRng::seeded(7)),
            net: Arc::new(crate::preview::OsNet),
            internet: Arc::new(hp_net::node::ProductionNet),
        };
        let mut eng = Engine::new(cfg, plat, rt.handle().clone(), me, ev);
        eng.open_existing().unwrap();
        eng
    }

    fn ticks(eng: &mut Engine, from: u64) {
        for k in 0..5 {
            eng.tick(from + k * 1000);
            eng.commit_and_release();
        }
    }

    /// What the set-ups leave in N's store: the mark, the sessions, and the outbox rows with their
    /// destination device.
    type SetUps = (i64, Vec<(Vec<u8>, Vec<u8>)>, Vec<(i64, Option<Vec<u8>>)>);
    fn set_ups(s: &Store) -> SetUps {
        let c = s.conn();
        let mark = c.query_row("SELECT count(*) FROM link_setup_pending", [], |r| r.get(0)).unwrap();
        let mut a = c.prepare("SELECT session_id, peer_device_id FROM session ORDER BY session_id").unwrap();
        let sessions = a.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|x| x.unwrap()).collect();
        let mut b = c.prepare("SELECT out_id, to_device FROM outbox ORDER BY out_id").unwrap();
        let rows = b.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|x| x.unwrap()).collect();
        (mark, sessions, rows)
    }

    /// The stand-in's d2: N stops right after its store is renamed into place, before the commit
    /// that writes its set-ups. Its next start makes them; the start after that, and one after a
    /// stop right behind that commit, make nothing twice.
    #[test]
    fn a_new_device_stopped_around_its_set_ups_makes_them_once() {
        let mut p = Pair::new(1, 10, hp_wire::consts::HISTORY_TXN_RECORDS);
        p.confirm(false);
        let now = 1_800_000_060_000;
        let (own, ed, dir) = (p.ea.account_id, p.ea.device.device_id, p.ndir.clone());
        let (mark, sessions, rows) = set_ups(p.ns.as_ref().unwrap());
        assert_eq!((mark, sessions.len(), rows.len()), (1, 0, 0), "renamed, nothing set up, and marked");
        p.ns = None;
        let vault = SharedVault::of(&mut p);
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let mut eng = n_restarted(&dir, vault.clone(), now, &rt);
        // the first tick and its commit; then the stop
        eng.tick(now);
        eng.commit_and_release();
        assert!(eng.live.as_ref().unwrap().dev.active_session(&own, &ed).is_some(), "no session with E after a restart: N can neither send nor receive");
        let first = set_ups(&eng.live.as_ref().unwrap().store);
        assert_eq!(first.0, 0, "the commit that writes the set-ups clears the mark");
        assert_eq!(first.1.len(), 1);
        assert!(!first.2.is_empty() && first.2.iter().any(|(_, d)| d.as_deref() == Some(&ed[..])), "the set-up is in the outbox");
        drop(eng);
        let mut eng = n_restarted(&dir, vault.clone(), now + 60_000, &rt);
        ticks(&mut eng, now + 60_000);
        let after = set_ups(&eng.live.as_ref().unwrap().store);
        assert_eq!(after.1, first.1, "the same session");
        let to_e = |r: &SetUps| r.2.iter().filter(|(i, _)| first.2.iter().any(|(j, _)| i == j)).count();
        assert_eq!((after.0, to_e(&after)), (0, first.2.len()), "the rows wait, once");
    }

    /// A stop after some set-ups only (the mark still there, one session stored): the next start
    /// makes the missing ones and leaves the stored one alone.
    #[test]
    fn a_restart_between_set_ups_makes_only_the_missing_ones() {
        let mut p = Pair::new(1, 10, hp_wire::consts::HISTORY_TXN_RECORDS);
        let me = p.ea.device.device_id;
        p.label(&me, "laptop");
        let other = p.add_own_device(Some("tablet"));
        p.confirm(false);
        let now = 1_800_000_060_000;
        let (own, dir) = (p.ea.account_id, p.ndir.clone());
        p.ns = None;
        let vault = SharedVault::of(&mut p);
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let mut eng = n_restarted(&dir, vault.clone(), now, &rt);
        eng.tick(now);
        eng.commit_and_release();
        // as if only the first set-up had been committed: the other's session gone, the mark back
        {
            let s = &eng.live.as_ref().unwrap().store;
            s.conn().execute("DELETE FROM session WHERE peer_device_id = ?1", [&other[..]]).unwrap();
            s.conn().execute("INSERT INTO link_setup_pending (id) VALUES (1)", []).unwrap();
        }
        let before = set_ups(&eng.live.as_ref().unwrap().store);
        assert_eq!(before.1.len(), 1);
        drop(eng);
        let mut eng = n_restarted(&dir, vault.clone(), now + 60_000, &rt);
        eng.tick(now + 60_000);
        eng.commit_and_release();
        let after = set_ups(&eng.live.as_ref().unwrap().store);
        assert!(eng.live.as_ref().unwrap().dev.active_session(&own, &other).is_some(), "the missing one is made");
        assert_eq!((after.0, after.1.len()), (0, 2));
        assert!(after.1.contains(&before.1[0]), "the stored one is the same session");
        let new: Vec<_> = after.2.iter().filter(|(i, _)| !before.2.iter().any(|(j, _)| i == j)).collect();
        assert!(!new.is_empty() && new.iter().all(|(_, d)| d.as_deref() == Some(&other[..])), "new rows go to the missing one only");
    }
    /// The devices with a whole set-up in the outbox (every fragment of it), one entry for each
    /// set-up, sorted.
    fn whole_set_ups(s: &Store) -> Vec<Vec<u8>> {
        let mut st = s.conn().prepare("SELECT to_device, envelope FROM outbox WHERE to_device IS NOT NULL").unwrap();
        let rows: Vec<(Vec<u8>, Vec<u8>)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|x| x.unwrap()).collect();
        /// By device and object id: how many fragments there are, as the first says, and those found.
        type Parts = std::collections::BTreeMap<(Vec<u8>, [u8; 8]), (usize, std::collections::BTreeSet<u8>)>;
        let mut parts = Parts::new();
        for (d, e) in rows {
            if let Ok(hp_wire::session::Envelope::Fragment(f)) = hp_wire::session::Envelope::decode(&e) {
                let p = parts.entry((d, f.object_id)).or_default();
                p.1.insert(f.index());
                if let hp_wire::session::FragmentPart::First { list, .. } = &f.part {
                    p.0 = list.len() + 1;
                }
            }
        }
        parts.into_iter().filter(|(_, (n, got))| *n == got.len()).map(|((d, _), _)| d).collect()
    }

    /// N with E and a third own device, both still to be set up: its engine, just started.
    fn n_with_two_to_set_up(now: u64, rt: &tokio::runtime::Runtime) -> (Engine, SharedVault, PathBuf, [u8; 32], Vec<[u8; 16]>) {
        let mut p = Pair::new(1, 10, hp_wire::consts::HISTORY_TXN_RECORDS);
        let me = p.ea.device.device_id;
        p.label(&me, "laptop");
        let other = p.add_own_device(Some("tablet"));
        p.confirm(false);
        p.ns = None;
        let vault = SharedVault::of(&mut p);
        let eng = n_restarted(&p.ndir, vault.clone(), now, rt);
        (eng, vault, p.ndir.clone(), p.ea.account_id, vec![me, other])
    }

    /// The first tick, with a storage error in the commit that writes the set-ups.
    fn tick_with_a_failed_commit(eng: &mut Engine, now: u64) {
        eng.live.as_ref().unwrap().store.conn().execute_batch("CREATE TEMP TRIGGER injected BEFORE INSERT ON main.outbox BEGIN SELECT RAISE(ABORT, 'injected'); END").unwrap();
        eng.tick(now);
        eng.commit_and_release();
        let s = &eng.live.as_ref().unwrap().store;
        s.conn().execute_batch("DROP TRIGGER injected").unwrap();
        assert_eq!(set_ups(s), (1, vec![], vec![]), "control: that commit stored nothing");
    }

    /// The commit that writes the set-ups fails (a storage error) and N goes on. Whatever comes
    /// next (another commit, the next tick, or a restart at once), every device gets its set-up,
    /// once: a session is never stored without it, which the next start would skip.
    #[test]
    fn set_ups_whose_commit_failed_are_not_lost() {
        for next in ["a commit", "the next tick", "a restart"] {
            let now = 1_800_000_060_000;
            let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
            let (mut eng, vault, dir, _, devices) = n_with_two_to_set_up(now, &rt);
            tick_with_a_failed_commit(&mut eng, now);
            match next {
                "a commit" => {
                    eng.live.as_mut().unwrap().dirty = true;
                    eng.commit_and_release();
                }
                "the next tick" => {
                    eng.tick(now + 1_000);
                    eng.commit_and_release();
                }
                _ => {}
            }
            let between = (set_ups(&eng.live.as_ref().unwrap().store).1, whole_set_ups(&eng.live.as_ref().unwrap().store));
            drop(eng);
            let mut eng = n_restarted(&dir, vault, now + 120_000, &rt);
            ticks(&mut eng, now + 120_000);
            let s = &eng.live.as_ref().unwrap().store;
            let mut want: Vec<Vec<u8>> = devices.iter().map(|d| d.to_vec()).collect();
            want.sort();
            assert_eq!(whole_set_ups(s), want, "after {next}: a set-up for each device, once");
            let (mark, sessions, _) = set_ups(s);
            assert_eq!((mark, sessions.len()), (0, 2), "after {next}");
            let mut stored: Vec<Vec<u8>> = between.0.into_iter().map(|(_, d)| d).collect();
            stored.sort();
            assert_eq!(stored, between.1, "after {next}: a session was stored without its set-up");
            assert_eq!(stored.len(), if next == "a restart" { 0 } else { 2 }, "after {next}: not only at the next start");
        }
    }

    /// The set-ups and a revocation's manifest (R1) can wait for the same commit, over failed ones.
    /// Both are written once, the set-ups first: the manifest is sealed in the sessions they make.
    /// What else was in that commit comes after them.
    #[test]
    fn set_ups_and_a_revocations_manifest_wait_for_the_same_commit() {
        let now = 1_800_000_060_000;
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let (mut eng, _, _, own, devices) = n_with_two_to_set_up(now, &rt);
        eng.open_link_sessions(now);
        // as a revocation leaves it: the manifest marked, its key set held
        let live = eng.live.as_mut().unwrap();
        let v = account::load_manifest(&live.store, &own).unwrap().unwrap().0.version;
        live.store.conn().execute("INSERT OR REPLACE INTO manifest_publish_pending (id, version) VALUES (1, ?1)", [v as i64]).unwrap();
        live.aks_held = true;
        live.publish_manifest(now, &mut hp_crypto::test_rng::TestRng::seeded(5));
        let waiting = |eng: &Engine| {
            let l = eng.live.as_ref().unwrap();
            l.unwritten.as_ref().map(|s| (s.kept_rows, keys(&s.out)))
        };
        fn keys(r: &[OutRow]) -> Vec<(Option<[u8; 16]>, [u8; ENVELOPE_LEN])> {
            r.iter().map(|r| (r.to_device, r.envelope)).collect()
        }
        let l = eng.live.as_mut().unwrap();
        let first = (keys(&l.link_rows), keys(&l.manifest_rows));
        assert!(!first.0.is_empty() && !first.1.is_empty(), "control: both wait");
        l.send_obj(&own, ctype::PREKEY, vec![1], now, &mut hp_crypto::test_rng::TestRng::seeded(1));
        let all: Vec<_> = first.0.iter().chain(&first.1).copied().chain(keys(&l.out)).collect();
        let kept = first.0.len() + first.1.len();
        assert!(all.len() > kept, "control: another row");
        for k in 0..4 {
            tick_with_a_failed_commit(&mut eng, now + k * 1_000);
            assert!(waiting(&eng) == Some((kept, all.clone())), "the same rows, each kind in its place, after failure {k}");
        }
        eng.live.as_mut().unwrap().dirty = true;
        eng.commit_and_release();
        assert!(waiting(&eng).is_none());
        let live = eng.live.as_ref().unwrap();
        assert!(!live.aks_held);
        let (mark, sessions, rows) = set_ups(&live.store);
        assert_eq!((mark, sessions.len(), whole_set_ups(&live.store).len()), (0, 2, 2));
        let want: Vec<Option<Vec<u8>>> = first.0.iter().chain(&first.1).map(|(d, _)| d.map(|d| d.to_vec())).collect();
        assert_eq!(rows.into_iter().map(|(_, d)| d).take(want.len()).collect::<Vec<_>>(), want, "the set-ups first, then the manifest");
        assert!(devices.iter().all(|d| first.1.iter().any(|(x, _)| x.as_ref() == Some(d))), "control: the manifest goes to both");
        let left: i64 = live.store.conn().query_row("SELECT count(*) FROM manifest_publish_pending", [], |r| r.get(0)).unwrap();
        assert_eq!(left, 0);
    }

    /// A device forgotten (revoked) while its set-up waits after a failed commit gets nothing.
    #[test]
    fn a_waiting_set_up_goes_with_its_device() {
        let now = 1_800_000_060_000;
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let (mut eng, _, _, own, devices) = n_with_two_to_set_up(now, &rt);
        tick_with_a_failed_commit(&mut eng, now);
        let live = eng.live.as_mut().unwrap();
        live.dev.forget_device(&own, &devices[1]);
        live.dirty = true;
        eng.commit_and_release();
        assert_eq!(whole_set_ups(&eng.live.as_ref().unwrap().store), vec![devices[0].to_vec()]);
    }
}

/// The LAN identity while a link is under way (the owners' exception of 2026-12-22 to HLD §7.1's
/// 15 min): the code names E's current endpoint, and a rotation closes the link the session runs
/// on 5 s later, so the identity is held until the link is over and changes at once then.
#[cfg(test)]
mod lan_hold_tests {
    use super::*;
    use crate::devlink::tests::Pair;
    use hp_wire::consts::{HISTORY_RESUME, HISTORY_TXN_RECORDS, LINK_CODE_LIFETIME, LINK_CONFIRM_TIMEOUT};

    const NEVER: Duration = Duration::from_secs(3600);
    const OFTEN: Duration = Duration::from_millis(300);

    struct At(u64);
    impl crate::power::Clock for At {
        fn now_ms(&self) -> u64 {
            self.0
        }
    }

    pub(super) type Rx = mpsc::UnboundedReceiver<Event>;

    pub(super) fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap()
    }

    fn engine(dir: &std::path::Path, vault: hp_platform::InMemoryVault, now: u64, rt: &tokio::runtime::Runtime, rotation: Duration) -> (Engine, Rx) {
        let (eng, rx, _) = engine_with_inputs(dir, vault, now, rt, rotation);
        (eng, rx)
    }

    /// Also the engine's own inputs (the results of its work off the thread).
    pub(super) fn engine_with_inputs(dir: &std::path::Path, vault: hp_platform::InMemoryVault, now: u64, rt: &tokio::runtime::Runtime, rotation: Duration) -> (Engine, Rx, mpsc::UnboundedReceiver<EngineInput>) {
        let (me, inputs) = mpsc::unbounded_channel();
        let (ev, rx) = mpsc::unbounded_channel();
        let mut cfg = Config::new(dir.to_path_buf());
        cfg.discovery = false;
        cfg.bind = std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);
        cfg.lan = Some(Vec::new());
        cfg.rotation = rotation;
        let plat = Platform {
            vault: Box::new(vault),
            auth: Box::new(hp_platform::NoAuth),
            power: Arc::new(crate::power::SimulatedPower::full()),
            lan_interfaces: Box::new(hp_platform::DefaultLanInterfaces),
            clock: Arc::new(At(now)),
            rng: Box::new(hp_crypto::test_rng::TestRng::seeded(7)),
            net: Arc::new(crate::preview::OsNet),
            internet: Arc::new(hp_net::node::ProductionNet),
        };
        (Engine::new(cfg, plat, rt.handle().clone(), me, ev), rx, inputs)
    }

    /// Where a link stands on E.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Stage {
        /// The code is shown, nobody has joined.
        Code,
        /// The digits are on N's screen.
        Digits,
        /// After the commit point: the history copy, all but N's final ack.
        Copy,
    }

    /// E after `LinkDevice`, with a real link manager and its link at `stage`.
    struct E {
        eng: Engine,
        rx: Rx,
        now: u64,
        link: u64,
        /// N's final ack, at `Copy`.
        ack: Vec<Vec<u8>>,
        device: [u8; 16],
        /// What N shows, from `Digits` on.
        digits: u32,
    }

    /// A link that another device made comes up.
    pub(super) fn up(id: u64, kind: hp_link::LinkKind) -> EngineInput {
        EngineInput::Link(LinkEvent::Up { id, peer: [0x55; 32], link_secret: [3; 32], rtt_ms: 40, metered: false, kind, dialed: false, whose: Vec::new() })
    }

    /// A device-link body that comes on link `id`.
    fn on(id: u64, body: &[u8]) -> EngineInput {
        EngineInput::Link(LinkEvent::Frame { id, plain: Frame::Control(body.to_vec()).encode(FrameSize::M).unwrap().into_boxed_slice().try_into().unwrap() })
    }

    fn bodies(outs: Vec<DlOut>) -> Vec<Vec<u8>> {
        outs.into_iter().filter_map(|o| if let DlOut::Frame { body, .. } = o { Some(body) } else { None }).collect()
    }

    fn e_at(stage: Stage, rt: &tokio::runtime::Runtime, rotation: Duration) -> E {
        let mut p = Pair::new(1, 10, HISTORY_TXN_RECORDS);
        match stage {
            Stage::Code => {}
            Stage::Digits => p.run(),
            Stage::Copy => p.confirm_but_the_final_ack(),
        }
        let device = p.e_ev.iter().find_map(|e| if let DlEvent::DeviceAdded { device, .. } = e { Some(*device) } else { None }).unwrap_or_default();
        let digits = p.n_ev.iter().find_map(|e| if let DlEvent::Digits(d) = e { Some(*d) } else { None }).unwrap_or_default();
        let (now, link) = (p.now, p.up.map_or(0, |(e, _)| e));
        let Pair { e, es, evault, lost, .. } = p;
        let (mut eng, rx) = engine(es.dir(), evault, now, rt, rotation);
        eng.load(es).unwrap();
        eng.after_account();
        assert!(eng.link_command(1, &Command::LinkDevice, now));
        if stage != Stage::Code {
            eng.linking.e = e;
            eng.input(up(link, hp_link::LinkKind::Lan));
        }
        E { eng, rx, now, link, ack: lost, device, digits }
    }

    fn lan(eng: &Engine) -> Vec<std::net::SocketAddr> {
        let a = eng.links.as_ref().unwrap().local_addrs();
        assert_eq!(a.len(), 1);
        a
    }

    /// Whether the identity becomes another one within a second, the engine's ticks
    /// running at `now`.
    fn changes(eng: &mut Engine, from: &[std::net::SocketAddr], now: u64) -> bool {
        for _ in 0..20 {
            eng.devlink_tick(now);
            if lan(eng) != from {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    fn codes(rx: &mut Rx) -> Vec<hp_wire::devlink::LinkCode> {
        let mut v = Vec::new();
        while let Ok(e) = rx.try_recv() {
            if let Event::LinkCode { code } = e {
                v.push(code.with_secret(|t| hp_wire::devlink::LinkCode::from_text(t).unwrap()));
            }
        }
        v
    }

    #[test]
    fn e_keeps_its_lan_identity_while_a_link_is_under_way() {
        let rt = runtime();
        for stage in [Stage::Code, Stage::Digits, Stage::Copy] {
            let mut e = e_at(stage, &rt, OFTEN);
            let shown = codes(&mut e.rx).pop().expect("a code");
            let a = lan(&e.eng);
            assert_eq!(shown.hints, crate::devlink::hints_of(&a), "{stage:?}: the code names the identity that is held");
            assert!(!changes(&mut e.eng, &a, e.now), "{stage:?}: the identity changed under the link");
            if stage == Stage::Copy {
                // the link is lost: N may dial the code's hints again for `HISTORY_RESUME`
                e.eng.devlink_link_event(&LinkEvent::Down { id: e.link, reason: None }, e.now);
                assert!(!changes(&mut e.eng, &a, e.now + 1_000), "changed in the resume window");
            }
            // control: with the link over, it changes again and again
            e.eng.linking.e = ELink::new();
            assert!(changes(&mut e.eng, &a, e.now), "{stage:?}: control");
            let b = lan(&e.eng);
            assert!(changes(&mut e.eng, &b, e.now), "{stage:?}: control, a second time");
        }
    }

    /// A vault whose account slot opens for the passphrase "right" alone.
    struct Asks(Box<dyn hp_platform::KeyVault + Send>);
    impl hp_platform::KeyVault for Asks {
        fn kind(&self) -> hp_platform::VaultKind {
            self.0.kind()
        }
        fn wrap(&mut self, slot: hp_platform::VaultSlot, key: &SecretBytes<32>, auth: &mut dyn hp_platform::UserAuth, rng: &mut dyn CryptoRng) -> Result<Vec<u8>, hp_platform::VaultError> {
            self.0.wrap(slot, key, auth, rng)
        }
        fn unwrap(&mut self, slot: hp_platform::VaultSlot, blob: &[u8], auth: &mut dyn hp_platform::UserAuth) -> Result<SecretBytes<32>, hp_platform::VaultError> {
            if slot == hp_platform::VaultSlot::Account && auth.passphrase(hp_platform::AuthPurpose::UnlockAccount)?.expose_secret() != b"right" {
                return Err(hp_platform::VaultError::AuthFailed);
            }
            self.0.unwrap(slot, blob, auth)
        }
    }

    /// §3.5: `ConfirmLink` unlocks the account slot with its own passphrase, never with the one given
    /// at the start. A wrong one is told and changes nothing: the link goes on, and none of the three
    /// tries of the digits is used up.
    #[test]
    fn a_link_is_confirmed_with_the_commands_own_passphrase_only() {
        let rt = runtime();
        let mut e = e_at(Stage::Digits, &rt, NEVER);
        let none = Box::new(hp_platform::InMemoryVault::new(&mut hp_crypto::test_rng::TestRng::seeded(1)));
        e.eng.plat.vault = Box::new(Asks(std::mem::replace(&mut e.eng.plat.vault, none)));
        // what the node was started with is right, and doesn't count
        e.eng.plat.auth = Box::new(hp_platform::FixedAuth::new("right"));
        let digits = e.digits;
        let mut n = 10;
        let mut said = |e: &mut E, digits: u32, auth: &str| -> Vec<Event> {
            while e.rx.try_recv().is_ok() {}
            n += 1;
            assert!(e.eng.link_command(n, &Command::ConfirmLink { digits, copy_history: false, auth: crate::api::Secret::new(auth.into()) }, e.now));
            std::iter::from_fn(|| e.rx.try_recv().ok()).collect()
        };
        for wrong in ["wrong", "", "right ", "Right"] {
            for d in [digits, 1_000_000] {
                let got = said(&mut e, d, wrong);
                assert!(matches!(&got[..], [Event::Error { command: Some(_), kind: ErrorKind::NotAllowed, .. }]), "{got:?}");
                assert!(e.eng.linking.e.busy(), "the link goes on");
            }
        }
        let got = said(&mut e, 1_000_000, "right");
        assert!(matches!(&got[..], [Event::LinkWrongDigits { left: 2 }]), "all three tries were left: {got:?}");
        assert_eq!(said(&mut e, digits, "right"), []);
        assert!(e.eng.linking.e.busy());
        assert_eq!(said(&mut e, 1_000_000, "right"), [], "the digits were taken: they are asked for no more");
    }

    /// M3 §7.3: the 24 words are shown for the command's own passphrase, not for the one given at the
    /// start; and a right one doesn't serve the next command.
    #[test]
    fn the_words_are_shown_for_the_commands_own_passphrase_only() {
        let rt = runtime();
        let mut e = e_at(Stage::Code, &rt, NEVER);
        let none = Box::new(hp_platform::InMemoryVault::new(&mut hp_crypto::test_rng::TestRng::seeded(1)));
        e.eng.plat.vault = Box::new(Asks(std::mem::replace(&mut e.eng.plat.vault, none)));
        e.eng.plat.auth = Box::new(hp_platform::FixedAuth::new("right"));
        for (n, auth) in ["wrong", "", "right ", "Right", "right", "wrong"].into_iter().enumerate() {
            while e.rx.try_recv().is_ok() {}
            e.eng.command(20 + n as u64, Command::ShowPhrase { auth: crate::api::Secret::new(auth.into()) });
            let got: Vec<Event> = std::iter::from_fn(|| e.rx.try_recv().ok()).collect();
            match &got[..] {
                [Event::Phrase(p)] => assert!(auth == "right" && p.word_count() == 24, "{auth:?}"),
                [Event::Error { command: Some(_), kind: ErrorKind::NotAllowed, .. }] => assert_ne!(auth, "right"),
                _ => panic!("{auth:?}: {got:?}"),
            }
        }
    }

    /// Every way a link can end on E: the identity changes at once, not when 15 min are over.
    #[test]
    fn e_changes_its_lan_identity_at_once_when_the_link_is_over() {
        let rt = runtime();
        let ms = |d: Duration| d.as_millis() as u64;
        type End = Box<dyn Fn(&mut E)>;
        let after = |d: Duration| -> End { Box::new(move |e: &mut E| e.now += ms(d)) };
        let down: fn(&mut E) = |e| {
            e.eng.devlink_link_event(&LinkEvent::Down { id: e.link, reason: None }, e.now);
        };
        let cases: Vec<(&str, Stage, End)> = vec![
            ("the code is cancelled", Stage::Code, Box::new(|e| assert!(e.eng.link_command(2, &Command::CancelLink, e.now)))),
            ("the code runs out", Stage::Code, after(LINK_CODE_LIFETIME)),
            ("the session is cancelled", Stage::Digits, Box::new(|e| assert!(e.eng.link_command(2, &Command::CancelLink, e.now)))),
            (
                "three times wrong digits",
                Stage::Digits,
                Box::new(|e| {
                    for i in 0..3 {
                        assert!(e.eng.link_command(2 + i, &Command::ConfirmLink { digits: 1_000_000 + i as u32, copy_history: false, auth: crate::api::Secret::new("any".into()) }, e.now));
                    }
                }),
            ),
            ("nobody confirms", Stage::Digits, after(LINK_CONFIRM_TIMEOUT)),
            ("the link is lost before the commit point", Stage::Digits, Box::new(down)),
            (
                "the final ack",
                Stage::Copy,
                Box::new(|e| {
                    for b in std::mem::take(&mut e.ack) {
                        let plain: Box<[u8; FRAME_M_PLAIN]> = Frame::Control(b).encode(FrameSize::M).unwrap().into_boxed_slice().try_into().unwrap();
                        assert!(e.eng.devlink_link_event(&LinkEvent::Frame { id: e.link, plain }, e.now));
                    }
                }),
            ),
            ("the new device is removed", Stage::Copy, Box::new(|e| e.eng.linking.removed.push(e.device))),
            (
                "the resume window ends",
                Stage::Copy,
                Box::new(move |e| {
                    down(e);
                    e.now += ms(HISTORY_RESUME);
                }),
            ),
        ];
        for (what, stage, end) in cases {
            let mut e = e_at(stage, &rt, NEVER);
            let a = lan(&e.eng);
            e.eng.devlink_tick(e.now);
            std::thread::sleep(Duration::from_millis(100));
            assert_eq!(lan(&e.eng), a, "{what}: control: held");
            end(&mut e);
            assert!(changes(&mut e.eng, &a, e.now), "{what}: the identity did not change");
            assert!(!e.eng.linking.e.listening(), "{what}: control: the link is over");
            let b = lan(&e.eng);
            assert!(!changes(&mut e.eng, &b, e.now), "{what}: once");
        }
    }

    /// Several links in a row do not hold one identity for ever, and each code names the
    /// identity that E has while the code is good.
    #[test]
    fn each_link_in_a_row_gets_its_own_lan_identity() {
        let rt = runtime();
        let mut e = e_at(Stage::Code, &rt, NEVER);
        let mut seen = vec![lan(&e.eng)];
        for k in 0..4u64 {
            // a new code while the old one is unused, or right after a cancel (no tick between)
            if k % 2 == 1 {
                assert!(e.eng.link_command(10 + k, &Command::CancelLink, e.now));
            }
            assert!(e.eng.link_command(20 + k, &Command::LinkDevice, e.now));
            let a = lan(&e.eng);
            assert!(!seen.contains(&a), "link {k}: the same identity again");
            let shown = codes(&mut e.rx).pop().expect("a code");
            assert_eq!(shown.hints, crate::devlink::hints_of(&a), "link {k}: the code names another identity");
            assert!(!changes(&mut e.eng, &a, e.now), "link {k}: changed after the code was shown");
            seen.push(a);
        }
    }

    /// A second code while a history copy runs: the copy keeps its link, so nothing changes until
    /// both are over.
    #[test]
    fn a_new_code_during_a_copy_does_not_cut_the_copy() {
        let rt = runtime();
        let mut e = e_at(Stage::Copy, &rt, NEVER);
        let a = lan(&e.eng);
        assert!(e.eng.link_command(5, &Command::LinkDevice, e.now));
        assert!(!changes(&mut e.eng, &a, e.now), "the copy's link was cut");
        assert!(e.eng.link_command(6, &Command::CancelLink, e.now));
        assert!(!changes(&mut e.eng, &a, e.now), "the copy still runs");
        e.eng.linking.removed.push(e.device);
        assert!(changes(&mut e.eng, &a, e.now), "both are over");
    }

    /// M5a V9, §2.9: a new device that isn't on the LAN says hello with the code.
    #[test]
    fn the_old_device_takes_a_hello_on_the_lan_only() {
        let rt = runtime();
        for kind in [hp_link::LinkKind::Lan, hp_link::LinkKind::Internet, hp_link::LinkKind::PeerRelay] {
            let mut e = e_at(Stage::Code, &rt, NEVER);
            let mut text = None;
            while let Ok(ev) = e.rx.try_recv() {
                if let Event::LinkCode { code } = ev {
                    text = Some(code.with_secret(|t| t.to_string()));
                }
            }
            let dir = std::env::temp_dir().join(format!("hp-node-hello-n-{}", std::process::id()));
            let mut rng = hp_crypto::test_rng::TestRng::seeded(77);
            let (mut n, outs) = crate::devlink::NLink::with_txn(&dir, &text.expect("a code"), e.now, HISTORY_TXN_RECORDS);
            drop(outs);
            // a changed client takes any link for one of the LAN's; the code names E's node key
            let hello = bodies(n.on_link_up(501, &[0xE0; 32], true, true, e.now, &mut rng));
            assert!(!hello.is_empty(), "control");
            let here = kind == hp_link::LinkKind::Lan;
            e.eng.input(up(900, kind));
            // as many wrong ones as `LinkCodeAttacked` takes, each on its link: nobody far away sets it off
            let mut wrong = hello.clone();
            *wrong.last_mut().and_then(|b| b.last_mut()).unwrap() ^= 1;
            for k in 1..=u64::from(hp_wire::consts::LINK_BAD_HELLO_MAX) {
                e.eng.input(up(700 + k, kind));
                wrong.iter().for_each(|b| e.eng.input(on(700 + k, b)));
            }
            let told = std::iter::from_fn(|| e.rx.try_recv().ok()).any(|ev| matches!(ev, Event::LinkCodeAttacked));
            assert_eq!(told, here, "{kind:?}: whether the user hears of wrong proofs");
            let say = |eng: &mut Engine, id: u64| hello.iter().for_each(|b| eng.input(on(id, b)));
            say(&mut e.eng, 900);
            assert_eq!(e.eng.linking.e.in_session(), here, "{kind:?}: whether the old device answers");
            if !here {
                // the code is as good as before for the device that is here
                e.eng.input(up(901, hp_link::LinkKind::Lan));
                say(&mut e.eng, 901);
                assert!(e.eng.linking.e.in_session(), "{kind:?}: the code still works on the LAN");
            }
        }
    }

    /// The same for a history copy that goes on after its link was lost (§2.7).
    #[test]
    fn the_old_device_goes_on_with_a_copy_on_the_lan_only() {
        let rt = runtime();
        for kind in [hp_link::LinkKind::Lan, hp_link::LinkKind::Internet, hp_link::LinkKind::PeerRelay] {
            let mut p = Pair::new(400, 2_000, 50);
            p.confirm_and_lose_the_link_in_the_copy();
            let Pair { e, mut n, es, evault, now, .. } = p;
            let mut rng = hp_crypto::test_rng::TestRng::seeded(78);
            let hello = bodies(n.on_link_up(501, &[0xE0; 32], true, true, now, &mut rng));
            assert!(!hello.is_empty(), "control: the new device asks to go on");
            let (mut eng, _rx) = engine(es.dir(), evault, now, &rt, NEVER);
            eng.load(es).unwrap();
            eng.after_account();
            eng.linking.e = e;
            assert!(eng.linking.e.in_session() && eng.linking.e.links().is_empty(), "control: a copy without a link");
            eng.input(up(900, kind));
            hello.iter().for_each(|b| eng.input(on(900, b)));
            assert_eq!(eng.linking.e.links().contains(&900), kind == hp_link::LinkKind::Lan, "{kind:?}: whether the copy goes on");
        }
    }

    /// The stand-in, 8116574800: what comes on the link of a copy waits while the storage is blocked,
    /// whatever a stranger sends meanwhile, and the copy ends as it would have. So does what comes to
    /// a device that is being linked. A frame of any other link is not kept.
    #[test]
    fn a_copy_goes_on_after_a_blocked_storage_and_a_strangers_frames() {
        let rt = runtime();
        let mut e = e_at(Stage::Copy, &rt, NEVER);
        let frame = |id: u64, b: Vec<u8>| on(id, &b);
        let fails = |eng: &Engine, on: bool| eng.live.as_ref().unwrap().store.conn().execute_batch(&format!("PRAGMA query_only = {}", u8::from(on))).unwrap();
        let commit = |eng: &mut Engine| {
            eng.live.as_mut().unwrap().dirty = true;
            eng.commit_and_release();
        };
        e.eng.commit_and_release();
        assert_eq!(e.eng.linking.e.links(), vec![e.link], "control: the copy is open");
        fails(&e.eng, true);
        commit(&mut e.eng);
        let kept = |eng: &Engine| eng.live.as_ref().unwrap().kept_inputs();
        let other = e.link + 1_000;
        for _ in 0..300 {
            e.eng.input(frame(other, vec![hp_wire::devlink::CHANNEL_DEVLINK, 1, 2, 3]));
        }
        assert_eq!(kept(&e.eng), 0);
        let ack = std::mem::take(&mut e.ack);
        let n = ack.len();
        for b in ack {
            e.eng.input(frame(e.link, b));
        }
        assert!(n > 0 && kept(&e.eng) == n && !e.eng.linking.e.links().is_empty(), "the last answer waits");
        // this device as the one that is linked
        let mut p = Pair::new(1, 10, HISTORY_TXN_RECORDS);
        p.run();
        let l = p.n.link().expect("control: N's link is up");
        assert_ne!(l, e.link);
        e.eng.linking.n = Some(p.n);
        e.eng.input(frame(l, vec![hp_wire::devlink::CHANNEL_DEVLINK, 1, 2, 3]));
        e.eng.input(frame(l + 1_000, vec![hp_wire::devlink::CHANNEL_DEVLINK, 1, 2, 3]));
        assert_eq!(kept(&e.eng), n + 1);
        e.eng.linking.n = None;
        fails(&e.eng, false);
        commit(&mut e.eng);
        assert!(e.eng.linking.e.links().is_empty(), "the copy is over");
        drop(e.rx);
    }

    fn n_engine(name: &str, now: u64, rt: &tokio::runtime::Runtime, rotation: Duration) -> (Engine, Rx) {
        let dir = std::env::temp_dir().join(format!("hp-node-hold-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        engine(&dir, hp_platform::InMemoryVault::new(&mut hp_crypto::test_rng::TestRng::seeded(5)), now, rt, rotation)
    }

    /// N holds from `JoinWithCode` until its copy ends, and changes at once then.
    #[test]
    fn n_keeps_its_lan_identity_until_its_copy_ends() {
        let rt = runtime();
        let ms = |d: Duration| d.as_millis() as u64;
        // a code whose E is not there
        let gone = std::net::UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let join = |eng: &mut Engine, now: u64| {
            let outs = ELink::new().start(&[gone], now, &mut hp_crypto::test_rng::TestRng::seeded(3)).unwrap();
            let Some(DlOut::Event(DlEvent::Code(text))) = outs.into_iter().next() else { panic!("a code") };
            assert!(eng.link_command(1, &Command::JoinWithCode { code: Secret::new(text.to_string()), label: "phone".into() }, now));
            assert!(eng.linking.n.as_ref().is_some_and(NLink::active));
        };
        for copy in [false, true] {
            for rotation in [OFTEN, NEVER] {
                let mut p = if copy { Pair::new(400, 2_000, 50) } else { Pair::new(1, 10, HISTORY_TXN_RECORDS) };
                let now = p.now;
                let (mut eng, _rx) = n_engine(&format!("n{copy}{}", rotation.as_millis()), now, &rt, rotation);
                join(&mut eng, now);
                if copy {
                    p.confirm_and_lose_the_link_in_the_copy();
                    eng.linking.n = Some(p.n);
                }
                let a = lan(&eng);
                assert!(!changes(&mut eng, &a, now), "copy {copy}: changed under the link");
                assert!(eng.linking.n.as_ref().is_some_and(NLink::active), "copy {copy}: control: under way");
                // E stays unreachable, or the copy's resume window ends
                let end = now + ms(HISTORY_RESUME) + 1_000;
                assert!(changes(&mut eng, &a, end), "copy {copy}: not changed at the end");
                assert!(!eng.linking.n.as_ref().is_some_and(NLink::active), "copy {copy}: control: over");
            }
        }
    }

    /// A node listens on every address (`Config::new`'s default, what the app runs with): the code
    /// names the LAN interfaces' addresses with the listener's port, never `0.0.0.0`.
    #[test]
    fn a_code_names_the_lan_interfaces_when_the_node_listens_on_every_address() {
        let rt = runtime();
        let mut p = Pair::new(1, 10, HISTORY_TXN_RECORDS);
        let now = p.now;
        p.run();
        let (mut eng, mut rx) = engine(p.es.dir(), p.evault, now, &rt, NEVER);
        eng.cfg.bind = std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED);
        let lan_if = |a: &str, default_route| hp_platform::LanIf { name: "test".into(), addr: a.parse().unwrap(), default_route };
        // the default route's interface first; a public address never goes into a code (§2.1), and
        // the listener is an IPv4 one
        eng.cfg.lan = Some(vec![lan_if("10.1.2.3", false), lan_if("203.0.113.9", false), lan_if("fd00::7", false), lan_if("192.168.4.5", true)]);
        eng.load(p.es).unwrap();
        eng.after_account();
        let port = lan(&eng)[0].port();
        assert!(eng.link_command(1, &Command::LinkDevice, now));
        let code = codes(&mut rx).pop().expect("a code");
        let want: Vec<_> = [[192, 168, 4, 5], [10, 1, 2, 3]].into_iter().map(|addr| hp_wire::devlink::LinkHint::V4 { addr, port }).collect();
        assert_eq!(code.hints, want);
    }

    /// Fix 3: a device being linked announces nothing until its account is open, and then does,
    /// without a restart. Watched by mDNS on this machine's own LAN; the port says who it is.
    #[test]
    fn a_new_device_is_announced_once_its_account_is_open_and_not_before() {
        let lan_ifs = hp_platform::LanInterfaces::list(&hp_platform::DefaultLanInterfaces);
        if lan_ifs.is_empty() {
            println!("SKIPPED a_new_device_is_announced_once_its_account_is_open_and_not_before: this machine has no LAN interface");
            return;
        }
        let rt = runtime();
        let mut p = Pair::new(1, 10, HISTORY_TXN_RECORDS);
        let now = p.now;
        let (mut eng, _rx) = n_engine("disc", now, &rt, NEVER);
        eng.cfg.discovery = true;
        eng.cfg.bind = std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED);
        eng.cfg.lan = Some(lan_ifs.clone());
        let (watch, mut seen) = hp_link::mdns::Mdns::start(&lan_ifs).unwrap();
        let gone = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let outs = ELink::new().start(&[gone.local_addr().unwrap()], now, &mut hp_crypto::test_rng::TestRng::seeded(3)).unwrap();
        let Some(DlOut::Event(DlEvent::Code(text))) = outs.into_iter().next() else { panic!("a code") };
        assert!(eng.link_command(1, &Command::JoinWithCode { code: Secret::new(text.to_string()), label: "phone".into() }, now));
        let port = lan(&eng)[0].port();
        let mut found = |secs: u64| {
            let end = std::time::Instant::now() + Duration::from_secs(secs);
            while std::time::Instant::now() < end {
                while let Ok(e) = seen.try_recv() {
                    if matches!(&e, hp_link::mdns::MdnsEvent::Resolved { addrs, .. } if addrs.iter().any(|a| a.port() == port)) {
                        return true;
                    }
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            false
        };
        assert!(!found(4), "announced without an account");
        // the link's own end: the store is in place and the account opens
        p.confirm(false);
        let store = p.ns.take().unwrap();
        let account = Account::load(&store).unwrap();
        eng.dl_outs(vec![DlOut::Ready(Box::new(store), Box::new(account))], now);
        assert!(eng.live.is_some(), "control: the account is open");
        assert!(found(15), "not found on the LAN after the account opened");
        watch.shutdown();
    }
}

/// A revocation whose manifest is being signed off the engine thread (R1) while a link reaches
/// its commit point. Both were made from the same own manifest, so whichever commits first makes
/// the other's stale: that one stores nothing and says so. The removed device never comes back.
#[cfg(test)]
mod revoke_race_tests {
    use super::lan_hold_tests::{engine_with_inputs, runtime, up, Rx};
    use super::*;
    use crate::devlink::tests::Pair;
    use hp_wire::consts::HISTORY_TXN_RECORDS;
    use std::time::Instant;

    struct Race {
        eng: Engine,
        rx: Rx,
        inputs: mpsc::UnboundedReceiver<EngineInput>,
        log: Vec<Event>,
        now: u64,
        own: [u8; 32],
        /// The device that is removed.
        r: [u8; 16],
        /// The new device's `Stored`, on `link`.
        stored: Vec<Vec<u8>>,
        link: u64,
    }

    impl Race {
        /// E one message before its commit point, and `RevokeDevice` for its other device just
        /// given: the signature is under way.
        fn new(rt: &tokio::runtime::Runtime) -> Self {
            let mut p = Pair::new(1, 10, HISTORY_TXN_RECORDS);
            let r = p.add_own_device(None);
            let stored = p.stored_of_n();
            let (now, own, link) = (p.now, p.ea.account_id, p.up.unwrap().0);
            let Pair { e, es, evault, .. } = p;
            let dir = es.dir().to_path_buf();
            let (mut eng, rx, inputs) = engine_with_inputs(&dir, evault, now, rt, Duration::from_secs(3600));
            eng.load(es).unwrap();
            eng.linking.e = e;
            eng.input(up(link, hp_link::LinkKind::Lan));
            let mut x = Race { eng, rx, inputs, log: Vec::new(), now, own, r, stored, link };
            x.revoke(1);
            assert_eq!(x.eng.live.as_ref().unwrap().revoking, Some(r), "control: being signed");
            x
        }

        fn revoke(&mut self, id: CommandId) {
            self.eng.input(EngineInput::Command(id, Command::RevokeDevice { device: DeviceId(self.r), auth: Secret::new("passphrase".into()) }));
            self.step();
        }

        fn step(&mut self) {
            self.eng.commit_and_release();
            while let Ok(e) = self.rx.try_recv() {
                self.log.push(e);
            }
        }

        /// The signature comes back.
        fn signed(&mut self) {
            let end = Instant::now() + Duration::from_secs(900);
            loop {
                assert!(Instant::now() < end, "no signature");
                match self.inputs.try_recv() {
                    Ok(i @ EngineInput::RevocationSigned(..)) => {
                        self.eng.input(i);
                        return self.step();
                    }
                    Ok(_) => {}
                    Err(_) => std::thread::sleep(Duration::from_millis(20)),
                }
            }
        }

        /// The new device's `Stored` arrives.
        fn stored(&mut self) {
            for b in std::mem::take(&mut self.stored) {
                let plain: Box<[u8; FRAME_M_PLAIN]> = Frame::Control(b).encode(FrameSize::M).unwrap().into_boxed_slice().try_into().unwrap();
                self.eng.input(EngineInput::Link(LinkEvent::Frame { id: self.link, plain }));
            }
            self.step();
        }

        fn ticks(&mut self) {
            for k in 0..5 {
                self.eng.tick(self.now + k * 1_000);
                self.step();
            }
        }

        fn manifest(&self) -> hp_wire::Manifest {
            account::load_manifest(&self.eng.live.as_ref().unwrap().store, &self.own).unwrap().unwrap().0
        }

        fn lists(&self, d: &[u8; 16]) -> bool {
            self.manifest().devices.iter().any(|x| x.device_id == *d)
        }

        fn has(&self, f: impl Fn(&Event) -> bool) -> bool {
            self.log.iter().any(f)
        }

        fn added(&self) -> Option<[u8; 16]> {
            self.log.iter().find_map(|e| if let Event::DeviceAdded { device, .. } = e { Some(device.0) } else { None })
        }
    }

    #[test]
    fn a_revocation_that_commits_first_ends_the_link() {
        let rt = runtime();
        let mut x = Race::new(&rt);
        x.signed();
        let r = x.r;
        assert!(x.has(|e| matches!(e, Event::DeviceRevoked { device, .. } if device.0 == r)), "{:?}", x.log);
        let after = x.manifest();
        x.stored();
        x.ticks();
        assert!(x.has(|e| matches!(e, Event::LinkFailed { reason: LinkFailure::Internal })), "{:?}", x.log);
        assert!(x.added().is_none(), "{:?}", x.log);
        assert_eq!(x.manifest(), after, "the revocation's manifest stands");
        assert!(!x.lists(&r) && after.revoked.contains(&r) && after.devices.len() == 1);
        assert!(!x.eng.linking.e.busy() && x.eng.live.as_ref().unwrap().revoking.is_none(), "both are over");
    }

    #[test]
    fn a_link_that_commits_first_makes_the_revocation_busy() {
        let rt = runtime();
        let mut x = Race::new(&rt);
        x.stored();
        let n = x.added().expect("the commit point");
        let r = x.r;
        assert!(x.lists(&n) && x.lists(&r), "control: linked, not removed yet");
        // E has a session with neither: the third device missed the new manifest, the new one
        // got it with its link. Bob's devices are not known here: it is due to whichever his first
        // manifest names (M5a §6.3 step 3)
        let (bob, unknown) = ([0xB0; 32], account::DEVICES_UNKNOWN);
        let marks = crate::forward::identity_due(x.eng.live.as_ref().unwrap().store.conn(), &|_, _| true).unwrap();
        let (m, p) = (hp_wire::session::ctype::MANIFEST, hp_wire::session::ctype::PREKEY);
        assert_eq!(marks, vec![(x.own, r, m, 0), (x.own, r, p, 0), (bob, unknown, m, 0), (bob, unknown, p, 0)]);
        let linked = x.manifest();
        x.signed();
        x.ticks();
        assert!(x.has(|e| matches!(e, Event::Error { command: Some(1), kind: ErrorKind::Busy, .. })), "{:?}", x.log);
        assert!(!x.has(|e| matches!(e, Event::DeviceRevoked { .. })), "{:?}", x.log);
        assert_eq!(x.manifest(), linked, "nothing of the revocation is stored");
        // the user removes it again, as told: it goes, and the new device stays
        x.revoke(2);
        x.signed();
        x.ticks();
        assert!(x.has(|e| matches!(e, Event::DeviceRevoked { device, .. } if device.0 == r)), "{:?}", x.log);
        assert!(!x.lists(&r) && x.manifest().revoked.contains(&r) && x.lists(&n));
        assert!(!x.has(|e| matches!(e, Event::LinkFailed { .. })), "{:?}", x.log);
    }

    /// M5a §6.1: a link changes the backup (the manifest's floor), and the new device leaves that
    /// post to this one: it is looked at right after the commit point, not an hour later.
    #[test]
    fn a_link_is_looked_at_for_the_backup_at_once() {
        let rt = runtime();
        let mut x = Race::new(&rt);
        let live = x.eng.live.as_mut().unwrap();
        live.backup_dirty = false;
        *live.poster.looks() = false;
        x.stored();
        assert!(x.added().is_some(), "the commit point");
        let live = x.eng.live.as_mut().unwrap();
        assert!(live.backup_dirty && *live.poster.looks());
    }

    /// The new device itself is removed right after it was linked, its copy still open: the copy
    /// ends once the revocation has committed.
    #[test]
    fn removing_the_new_device_ends_its_copy() {
        let rt = runtime();
        let mut p = Pair::new(1, 10, HISTORY_TXN_RECORDS);
        p.confirm_but_the_final_ack();
        let n = p.e_ev.iter().find_map(|e| if let DlEvent::DeviceAdded { device, .. } = e { Some(*device) } else { None }).unwrap();
        let (now, own, link) = (p.now, p.ea.account_id, p.up.unwrap().0);
        let Pair { e, es, evault, .. } = p;
        let dir = es.dir().to_path_buf();
        let (mut eng, rx, inputs) = engine_with_inputs(&dir, evault, now, &rt, Duration::from_secs(3600));
        eng.load(es).unwrap();
        eng.linking.e = e;
        let mut x = Race { eng, rx, inputs, log: Vec::new(), now, own, r: n, stored: Vec::new(), link };
        assert_eq!(x.eng.linking.e.links(), vec![x.link], "control: the copy is open");
        x.revoke(1);
        x.signed();
        x.ticks();
        assert!(!x.lists(&n));
        assert!(x.eng.linking.e.links().is_empty() && !x.eng.linking.e.listening(), "the copy went on to a removed device");
    }
}
