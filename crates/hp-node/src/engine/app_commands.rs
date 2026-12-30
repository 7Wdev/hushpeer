//! The app's commands on own devices and mailboxes (M5a §8), `ListOwnDevices`, `ListMailboxes`,
//! `ExcludeMailbox`, and on a contact (M1a §9, §10), `ShowSafetyCode`, `SetVerified`,
//! `SetNickname`. Those that list or show only read. None of them, nor any other command, changes what this
//! device does for others (D17): an exclusion is about who holds this account's own bundles.

use super::*;
use crate::api::{DeviceId, MailboxItem, MailboxState, OwnDeviceItem};
use hp_identity::mailbox_store;
use hp_identity::syncstore::OwnDevices;

#[cfg(test)]
mod tests;

/// How far the stored sighting of an own device may lag behind: at most one write an hour for each.
const SEEN_WRITE_EVERY_MS: u64 = 3_600_000;

/// A contact, the user's own name for it, and whether its safety code was compared.
type ContactRow = ([u8; 32], Option<String>, bool);

impl Live {
    /// Answers one of the commands above, with an event or an error; any other is refused.
    pub(super) fn app_command(&mut self, id: CommandId, c: &Command, ev: &mpsc::UnboundedSender<Event>, now: u64, rng: &mut dyn CryptoRng) {
        let answer = match c {
            Command::ListOwnDevices => self.own_devices(now).map(|items| Some(Event::OwnDevices { items })),
            Command::ListMailboxes => self.mailboxes().map(Some),
            Command::ExcludeMailbox { conv, excluded } => self.exclude_mailbox(conv, *excluded, now, rng).map(|()| None),
            Command::ShowSafetyCode { conv } => self.safety_code(conv).map(Some),
            Command::SetVerified { conv, verified } => self.change_contact(conv, None, Some(*verified), now, rng),
            Command::SetNickname { conv, nickname } => self.change_contact(conv, Some(nickname), None, now, rng),
            _ => Err((ErrorKind::Invalid, "not a command on devices, mailboxes or a contact".into())),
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

    /// The contact of `conv`, with the user's name for it and whether its safety code was compared.
    fn contact_row(&self, conv: &ConvId) -> Result<ContactRow, (ErrorKind, String)> {
        let row = match self.peer_of(&conv.0) {
            Some(p) if p == self.account.account_id => return Err((ErrorKind::Invalid, "own account".into())),
            Some(p) => contact_marks(&self.store, &p).map_err(storage)?.map(|(nick, verified)| (p, nick, verified)),
            None => None,
        };
        row.ok_or((ErrorKind::NotFound, "conversation".into()))
    }

    /// Nothing has proven yet that `peer`'s device is of the account it claims (M1a §6.9).
    fn unproven(&self, peer: &[u8; 32]) -> Result<bool, (ErrorKind, String)> {
        Ok(account::contact_state(&self.store, peer).map_err(storage)? != Some(false))
    }

    fn safety_code(&self, conv: &ConvId) -> Result<Event, (ErrorKind, String)> {
        let (peer, _, verified) = self.contact_row(conv)?;
        if self.unproven(&peer)? {
            return Err((ErrorKind::NotYet, "the contact's list of devices is not here yet".into()));
        }
        let own = self.account.account_id;
        let words = hp_identity::safety::safety_words(&own, &peer).iter().map(|w| (*w).to_string()).collect();
        Ok(Event::SafetyCode { conv: *conv, words, digits: hp_identity::safety::safety_digits(&own, &peer), verified })
    }

    /// The contact's row, with its op for the own other devices (M5a §4.1, kind 3).
    fn change_contact(&mut self, conv: &ConvId, nickname: Option<&String>, verified: Option<bool>, now: u64, rng: &mut dyn CryptoRng) -> Result<Option<Event>, (ErrorKind, String)> {
        let (peer, nick, was) = self.contact_row(conv)?;
        if verified == Some(true) && self.unproven(&peer)? {
            return Err((ErrorKind::NotYet, "the contact's list of devices is not here yet".into()));
        }
        let new_nick = match nickname {
            Some(n) if n.len() > hp_wire::consts::DISPLAY_NAME_MAX => return Err((ErrorKind::Invalid, "nickname longer than 64 bytes".into())),
            Some(n) => Some(hp_identity::names::normalize_name(n.as_bytes())).filter(|n| !n.is_empty()),
            None => nick.clone(),
        };
        let new_verified = verified.unwrap_or(was);
        if (&new_nick, new_verified) == (&nick, was) {
            return Ok(None);
        }
        hp_identity::syncstore::update_contact_with_op(&mut self.store, &self.account, &peer, new_nick.as_deref(), new_verified, now, rng).map_err(storage)?;
        // both are in the backup (M5a §6.2)
        self.backup_changed();
        Ok(Some(Event::ContactChanged { conv: *conv, nickname: new_nick, verified: new_verified }))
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

/// The user's own name for contact `acc` and its verified mark; `None`: no contact.
pub(super) fn contact_marks(store: &Store, acc: &[u8; 32]) -> Result<Option<(Option<String>, bool)>, hp_store::StoreError> {
    Ok(store.conn().query_row("SELECT nickname, verified FROM contact WHERE account_id = ?1", [&acc[..]], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? != 0))).optional()?)
}

/// The label of own other device `d` and when it was last heard, as stored.
fn own_device_row(store: &Store, d: &[u8; 16]) -> Result<Option<(String, Option<u64>)>, hp_store::StoreError> {
    let r = store
        .conn()
        .query_row("SELECT label, last_seen_ms FROM own_device WHERE device_id = ?1", [&d[..]], |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<i64>>(1)?)))
        .optional()?;
    Ok(r.map(|(l, t)| (l.unwrap_or_default(), t.and_then(|t| u64::try_from(t).ok()))))
}
