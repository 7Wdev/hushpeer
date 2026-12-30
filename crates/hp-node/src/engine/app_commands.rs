//! The app's commands on own devices and mailboxes (M5a §8): `ListOwnDevices`, `ListMailboxes`,
//! `ExcludeMailbox`. The first two only read. None of them, nor any other command, changes what this
//! device does for others (D17): an exclusion is about who holds this account's own bundles.

use super::*;
use crate::api::{DeviceId, MailboxItem, MailboxState, OwnDeviceItem};
use hp_identity::mailbox_store;
use hp_identity::syncstore::OwnDevices;

#[cfg(test)]
mod tests;

/// How far the stored sighting of an own device may lag behind: at most one write an hour for each.
const SEEN_WRITE_EVERY_MS: u64 = 3_600_000;

impl Live {
    /// Answers one of the commands above, with an event or an error; any other is refused.
    pub(super) fn app_command(&mut self, id: CommandId, c: &Command, ev: &mpsc::UnboundedSender<Event>, now: u64, rng: &mut dyn CryptoRng) {
        let answer = match c {
            Command::ListOwnDevices => self.own_devices(now).map(|items| Some(Event::OwnDevices { items })),
            Command::ListMailboxes => self.mailboxes().map(Some),
            Command::ExcludeMailbox { conv, excluded } => self.exclude_mailbox(conv, *excluded, now, rng).map(|()| None),
            _ => Err((ErrorKind::Invalid, "not a command on devices or mailboxes".into())),
        };
        match answer {
            Ok(Some(e)) => {
                let _ = ev.send(e);
            }
            Ok(None) => {}
            Err((kind, detail)) => err(ev, Some(id), kind, &detail),
        }
    }

    /// The devices of the current own manifest: this one first, the others by their id. A revoked one
    /// is not listed, though its label may still be stored.
    fn own_devices(&self, now: u64) -> Result<Vec<OwnDeviceItem>, (ErrorKind, String)> {
        let own = OwnDevices::load(&self.store, &self.account).map_err(storage)?;
        let c = self.store.conn();
        let me: Option<String> = c.query_row("SELECT label FROM device_self WHERE id = 1", [], |r| r.get(0)).map_err(storage)?;
        let mut items = vec![OwnDeviceItem { device: DeviceId(own.device), label: me.unwrap_or_default(), this_device: true, last_seen_ms: Some(now) }];
        for d in own.others() {
            let (label, stored) = own_device_row(&self.store, &d).map_err(storage)?.unwrap_or_default();
            let heard = self.duty.heard_ms(&d);
            items.push(OwnDeviceItem { device: DeviceId(d), label, this_device: false, last_seen_ms: stored.max(heard) });
        }
        Ok(items)
    }

    /// This account's own mailboxes, and how much this device does for others.
    fn mailboxes(&mut self) -> Result<Event, (ErrorKind, String)> {
        let mine = account::current_mailboxes(&self.store)
            .map_err(storage)?
            .into_iter()
            .map(|m| MailboxItem { conv: ConvId(conv_of(&m.account_id)), state: if m.active { MailboxState::Active } else { MailboxState::Asked } })
            .collect();
        let serving = mailbox_store::duties(&self.store).map_err(storage)?.iter().filter(|d| d.serving).count();
        let relay = self.store.relay();
        let used_bytes = relay.kind_used(BucketKind::Mailbox).map_err(storage)?.saturating_add(relay.kind_used(BucketKind::Recovery).map_err(storage)?);
        Ok(Event::Mailboxes { mine, serving: u32::try_from(serving).unwrap_or(u32::MAX), used_bytes })
    }

    /// §5.1: `conv`'s contact is not to be one of this account's mailboxes, or may be one again. The
    /// other own devices get it as an op. If it is a mailbox now, the choice is due
    /// (`mailbox_store::choice_due`): the own device that chooses releases it at its next check.
    fn exclude_mailbox(&mut self, conv: &ConvId, excluded: bool, now: u64, rng: &mut dyn CryptoRng) -> Result<(), (ErrorKind, String)> {
        let peer = self.peer_of(&conv.0).filter(|p| *p == self.account.account_id || account::contact_state(&self.store, p).ok().flatten().is_some());
        let Some(peer) = peer else { return Err((ErrorKind::NotFound, "conversation".into())) };
        if peer == self.account.account_id {
            return Err((ErrorKind::Invalid, "own account".into()));
        }
        if mailbox_store::is_excluded(&self.store, &peer).map_err(storage)? == excluded {
            return Ok(());
        }
        let Some(hk) = self.repair.hash_key() else { return Err((ErrorKind::Busy, "the key of the own devices' sync is not here yet".into())) };
        let own = OwnDevices::load(&self.store, &self.account).map_err(storage)?;
        mailbox_store::set_excluded(&mut self.store, hk, &own, &peer, excluded, now, rng).map_err(storage)
    }

    /// Own other device `d` was heard from: kept for the choice's chooser (§5.2), and stored for
    /// `ListOwnDevices` if what is stored is an hour old or more, or ahead of the clock.
    pub(super) fn own_device_heard(&mut self, d: [u8; 16], now: u64) {
        self.duty.heard_from(d, now);
        let stored = match own_device_row(&self.store, &d) {
            Ok(r) => r.and_then(|(_, seen)| seen),
            Err(_) => return,
        };
        if stored.is_none_or(|t| now.abs_diff(t) >= SEEN_WRITE_EVERY_MS) {
            // not worth an error: it is written with the next one heard
            let _ = self.store.transaction(|tx, _| {
                Ok(tx.execute(
                    "INSERT INTO own_device (device_id, last_seen_ms) VALUES (?1, ?2) ON CONFLICT (device_id) DO UPDATE SET last_seen_ms = excluded.last_seen_ms",
                    params![&d[..], now as i64],
                )?)
            });
        }
    }

    /// Another own device's manifest is stored: the app hears of the devices that it adds and removes.
    /// `had`: the devices before it.
    pub(super) fn own_devices_changed(&self, had: &[[u8; 16]], removed: &[[u8; 16]], ev: &mpsc::UnboundedSender<Event>) {
        for d in removed {
            let _ = ev.send(Event::DeviceRevoked { device: DeviceId(*d), root_exposed_if_unlocked: true });
        }
        for d in own_device_ids(&self.store, &self.account.account_id).into_iter().filter(|d| !had.contains(d)) {
            let label = own_device_row(&self.store, &d).ok().flatten().map_or_else(String::new, |(l, _)| l);
            let _ = ev.send(Event::DeviceAdded { device: DeviceId(d), label });
        }
    }
}

fn storage(e: impl std::fmt::Debug) -> (ErrorKind, String) {
    (ErrorKind::Storage, format!("{e:?}"))
}

/// The label of own other device `d` and when it was last heard, as stored.
fn own_device_row(store: &Store, d: &[u8; 16]) -> Result<Option<(String, Option<u64>)>, hp_store::StoreError> {
    let r = store
        .conn()
        .query_row("SELECT label, last_seen_ms FROM own_device WHERE device_id = ?1", [&d[..]], |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<i64>>(1)?)))
        .optional()?;
    Ok(r.map(|(l, t)| (l.unwrap_or_default(), t.and_then(|t| u64::try_from(t).ok()))))
}
