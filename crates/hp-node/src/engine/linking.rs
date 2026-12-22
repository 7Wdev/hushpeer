//! The engine's side of device linking (M5a §2, step 6c): the commands of §8, `CHANNEL_DEVLINK`
//! frames to and from the drivers (`crate::devlink`), their ticks, and what the drivers ask for.
//!
//! **Before an account exists** (a node that runs `JoinWithCode`), the link manager starts with
//! discovery off and dials only the code's hints. Such a node answers `CHANNEL_DEVLINK` only: it
//! has no router, and every other frame is dropped, in both directions (the stand-in's point 4).
//! While a link is under way, `CreateAccount`, `RestoreAccount` and a second `JoinWithCode` are
//! refused (point 2). Leftover temporary directories are removed at every start without an
//! account (point 1, `Engine::run`).
//!
//! **E's snapshot** runs on the engine thread for now: the store has one connection. The stand-in
//! measured 0.75 to 1.4 s for 200 000 messages; moving it off the thread needs a second
//! connection (reported to orch).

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
    /// Own devices revoked since the last tick: a history copy to them ends.
    pub(crate) removed: Vec<[u8; 16]>,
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
    /// The link commands of §8, and the refusals while a link is under way. `true` when `c` was
    /// one of them.
    pub(super) fn link_command(&mut self, id: CommandId, c: &Command, now: u64) -> bool {
        let n_busy = self.linking.n.as_ref().is_some_and(NLink::active);
        match c {
            Command::CreateAccount { .. } | Command::RestoreAccount { .. } if n_busy => {
                err(&self.ev, Some(id), ErrorKind::Busy, "a device link is under way");
            }
            Command::LinkDevice => {
                let Some(links) = self.links.as_ref() else {
                    err(&self.ev, Some(id), ErrorKind::NoAccount, "no account");
                    return true;
                };
                if self.live.is_none() {
                    err(&self.ev, Some(id), ErrorKind::NoAccount, "no account");
                    return true;
                }
                let addrs = links.local_addrs();
                match self.linking.e.start(&addrs, now, &mut *self.plat.rng) {
                    Ok(outs) => self.dl_outs(outs, now),
                    Err(e) => err(&self.ev, Some(id), ErrorKind::Busy, &format!("{e:?}")),
                }
            }
            Command::JoinWithCode { code, label } => {
                if self.live.is_some() {
                    err(&self.ev, Some(id), ErrorKind::AlreadyExists, "an account exists");
                    return true;
                }
                if n_busy {
                    err(&self.ev, Some(id), ErrorKind::Busy, "a device link is under way");
                    return true;
                }
                self.start_pre_account_links(now);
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
            Command::ConfirmLink { digits, copy_history } => {
                let Some(live) = self.live.as_ref() else {
                    err(&self.ev, Some(id), ErrorKind::NoAccount, "no account");
                    return true;
                };
                if !self.linking.e.busy() {
                    err(&self.ev, Some(id), ErrorKind::NotFound, "no link under way");
                    return true;
                }
                let outs = self.linking.e.confirm(*digits, *copy_history, &live.store, &live.account, &mut *self.plat.vault, &mut *self.plat.auth, now);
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
            LinkEvent::Up { id, .. } => {
                let outs = match self.linking.n.as_mut() {
                    Some(n) => n.on_link_up(*id, now, &mut *self.plat.rng),
                    None => Vec::new(),
                };
                self.dl_outs(outs, now);
                false
            }
            LinkEvent::Down { id, .. } => {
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
                {
                    outs.extend(self.linking.e.on_frame(*id, &body, &mut live.store, &live.account, now, &mut *self.plat.rng));
                }
                self.dl_outs(outs, now);
                true
            }
            _ => self.live.is_none(),
        }
    }

    /// The drivers' timers, and N's confirmation by its own-device messages.
    pub(super) fn devlink_tick(&mut self, now: u64) {
        let mut outs = self.linking.e.tick(now);
        if let Some(n) = self.linking.n.as_mut() {
            outs.extend(n.tick(now));
        }
        if let Some(live) = self.live.as_mut() {
            let own = live.account.account_id;
            for d in std::mem::take(&mut self.linking.removed) {
                outs.extend(self.linking.e.device_removed(&own, &d));
            }
            for d in std::mem::take(&mut live.own_seen) {
                outs.extend(self.linking.e.seen_device(&own, &d));
            }
        }
        self.dl_outs(outs, now);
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
                        Err(e) => trace(format_args!("devlink: snapshot failed: {e:?}")),
                    }
                }
                DlOut::Publish { .. } => self.publish_link(now),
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
                    if let Some(live) = self.live.as_ref() {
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
    /// setup with the stored prekey records. A device's later sends to N need this session: a
    /// send to a device with no session is dropped (`NoSession`).
    fn open_link_sessions(&mut self, now: u64) {
        self.refresh_contacts();
        let Some(live) = self.live.as_mut() else { return };
        let me = live.account.device.device_id;
        let own = live.account.account_id;
        let mut todo: Vec<Known> = live.dev.known.iter().filter(|k| k.device_id != me && live.dev.active_session(&k.account, &k.device_id).is_none()).cloned().collect();
        // own devices first: E is the one this device has a link to
        todo.sort_by_key(|k| (k.account != own, k.account, k.device_id));
        let n = todo.len();
        for k in todo {
            match live.dev.setup(&k, None, now, &mut *self.plat.rng) {
                Ok(evs) => {
                    live.emit_rows(&k.account, evs, now);
                }
                Err(e) => trace(format_args!("devlink: no session set up with a device: {e:?}")),
            }
        }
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
    fn publish_link(&mut self, now: u64) {
        self.refresh_contacts();
        let Some(live) = self.live.as_mut() else { return };
        live.publish_manifest(now, &mut *self.plat.rng);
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
}
