//! Which keys this device accepts as the user's own devices (D9).
//!
//! The replicated list of devices can be written by any device that syncs,
//! so an entry there proves nothing. A key is accepted only through records
//! signed with device keys ([`Signed`]): the device that ran the pairing
//! introduces it, and another one, with a screen, approves it after asking
//! the user. The records travel in the op log, and every device checks them
//! for itself ([`WriteCtx::settle_devices`]) against the keys it already
//! accepted:
//!
//! - an introduction and an approval by two different accepted devices, the
//!   approving one with a screen; or
//! - one record by the only device with a screen there is; or
//! - if no device with a screen is left, an introduction of one by any
//!   accepted device.
//!
//! Nothing a removed device signed counts for a key that isn't in yet.
//!
//! An accepted key stays accepted until it's removed, whatever happens to
//! the devices that signed for it. A removal (`devices`) wins over
//! everything. A device that joins takes the keys its group accepted from
//! the device it paired with ([`WriteCtx::join_group`]).
//!
//! **Upgrade.** The devices this one pinned before records were signed
//! stay accepted; the unsigned list never counts. Their role is unknown until they sign it themselves, which counts once
//! and only for them; until then such a device counts as one that may have
//! a screen, but its approval doesn't count.

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::devices::{self, Standing};
use crate::error::StoreError;
use crate::ops::{EntityKind, field};
use crate::store::{Change, WriteCtx};

/// The longest device name kept, in characters.
const MAX_NAME: usize = 64;
/// The most devices taken from the group this device joins.
const MAX_GROUP: usize = 256;

/// Whether a device has a screen where the user can approve others.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeviceRole {
    Screen,
    Server,
}

impl DeviceRole {
    fn as_str(self) -> &'static str {
        match self {
            DeviceRole::Screen => "screen",
            DeviceRole::Server => "server",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "screen" => Some(DeviceRole::Screen),
            "server" => Some(DeviceRole::Server),
            _ => None,
        }
    }
}

/// What a signed record says about its key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RecordKind {
    /// The signer paired with it.
    Introduce,
    /// The user said yes to it on the signer.
    Approve,
    /// The signer's own role, from a device trusted before approvals.
    Role,
}

impl RecordKind {
    fn as_str(self) -> &'static str {
        match self {
            RecordKind::Introduce => "introduce",
            RecordKind::Approve => "approve",
            RecordKind::Role => "role",
        }
    }
}

/// A statement about one key, signed by one device. Mesh IDs are hex,
/// lowercase.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Signed {
    pub kind: RecordKind,
    pub key: String,
    pub role: DeviceRole,
    pub name: String,
    pub signer: String,
    pub at_ms: u64,
    /// The signer's certificate and signature, hex.
    pub cert: String,
    pub sig: String,
}

/// Checks a signature: signer (mesh ID), certificate, message, signature.
pub type Verify<'a> = dyn Fn(&str, &[u8], &[u8], &[u8]) -> bool + 'a;

impl Signed {
    /// A record still to be signed with [`Signed::sign_with`].
    pub fn new(
        kind: RecordKind,
        key: &str,
        role: DeviceRole,
        name: &str,
        signer: &str,
        at_ms: u64,
    ) -> Self {
        Signed {
            kind,
            key: key.to_ascii_lowercase(),
            role,
            name: clean_name(name),
            signer: signer.to_ascii_lowercase(),
            at_ms,
            cert: String::new(),
            sig: String::new(),
        }
    }

    /// What is signed: a tag of its own per kind, so a signature is good
    /// for nothing else, then every field.
    pub fn message(&self) -> Vec<u8> {
        let mut out = format!("aitvaras/device/{}/1\0", self.kind.as_str()).into_bytes();
        let fields = serde_json::json!([self.key, self.role, self.name, self.signer, self.at_ms]);
        out.extend(serde_json::to_vec(&fields).unwrap_or_default());
        out
    }

    #[must_use]
    pub fn sign_with(mut self, cert: &[u8], sig: &[u8]) -> Self {
        self.cert = hex(cert);
        self.sig = hex(sig);
        self
    }

    /// Whether the record is well formed and its signer signed it.
    pub fn holds(&self, verify: &Verify<'_>) -> bool {
        let (Some(cert), Some(sig)) = (unhex(&self.cert), unhex(&self.sig)) else {
            return false;
        };
        is_mesh_id(&self.key)
            && is_mesh_id(&self.signer)
            && (self.kind == RecordKind::Role) == (self.key == self.signer)
            && i64::try_from(self.at_ms).is_ok()
            && self.name == clean_name(&self.name)
            && verify(&self.signer, &cert, &self.message(), &sig)
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    // A certificate or signature is never larger than this.
    if text.len() > 8192 || !text.len().is_multiple_of(2) || !text.is_ascii() {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).ok())
        .collect()
}

fn is_mesh_id(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A device's name as plain text to show: no control characters, none that
/// change the direction or hide, at most [`MAX_NAME`] characters.
pub fn clean_name(name: &str) -> String {
    let kept: String = name
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(
                    c,
                    '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
                        | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
                )
        })
        .collect();
    let cut: String = kept.trim().chars().take(MAX_NAME).collect();
    cut.trim_end().to_owned()
}

/// The short code both the waiting device and the approval show, so the
/// user can tell that it's the same device: 40 bits of the key's hash.
pub fn short_code(mesh_id: &str) -> String {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut hasher = Sha256::new();
    hasher.update(b"aitvaras/device-code/1\0");
    hasher.update(mesh_id.to_ascii_lowercase().as_bytes());
    let digest = hasher.finalize();
    let bits = digest[..5]
        .iter()
        .fold(0u64, |bits, byte| (bits << 8) | u64::from(*byte));
    let mut code = String::with_capacity(9);
    for at in 0..8 {
        if at == 4 {
            code.push('-');
        }
        code.push(char::from(ALPHABET[(bits >> (35 - 5 * at)) as usize & 31]));
    }
    code
}

/// One accepted key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Accepted {
    pub mesh_id: String,
    /// `None` until a device from before approvals said it.
    pub role: Option<DeviceRole>,
    pub name: String,
    /// Trusted before devices needed an approval.
    #[serde(default)]
    pub upgraded: bool,
}

/// A key some accepted device introduced, that isn't accepted yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waiting {
    pub mesh_id: String,
    pub role: DeviceRole,
    pub name: String,
    /// The mesh ID of the device that introduced it first.
    pub introduced_by: String,
    pub at_ms: u64,
}

/// Every key ever accepted here, the removed ones too.
pub(crate) fn rows(conn: &Connection) -> Result<Vec<Accepted>, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT mesh_id, role, name, upgraded FROM accepted_devices ORDER BY mesh_id",
    )?;
    let rows = statement.query_map([], |row| {
        Ok(Accepted {
            mesh_id: row.get(0)?,
            role: row
                .get::<_, Option<String>>(1)?
                .as_deref()
                .and_then(DeviceRole::parse),
            name: row.get(2)?,
            upgraded: row.get(3)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub(crate) fn is_accepted(conn: &Connection, mesh_id: &str) -> Result<bool, StoreError> {
    Ok(conn
        .prepare_cached("SELECT 1 FROM accepted_devices WHERE mesh_id = ?1")?
        .exists([mesh_id.to_ascii_lowercase()])?)
}

/// The user's devices: every accepted key that wasn't removed, this
/// device's too, by mesh ID.
pub fn group(conn: &Connection) -> Result<Vec<Accepted>, StoreError> {
    let mut out = Vec::new();
    for device in rows(conn)? {
        if devices::standing(conn, &device.mesh_id)? == Standing::Paired {
            out.push(device);
        }
    }
    Ok(out)
}

/// What this device knows about an accepted key, also a removed one.
pub fn accepted(conn: &Connection, mesh_id: &str) -> Result<Option<Accepted>, StoreError> {
    let id = mesh_id.to_ascii_lowercase();
    Ok(rows(conn)?.into_iter().find(|d| d.mesh_id == id))
}

/// Whether this device belongs to a group: it accepts another one that
/// wasn't removed.
pub fn is_grouped(conn: &Connection, me: &str) -> Result<bool, StoreError> {
    Ok(group(conn)?
        .iter()
        .any(|d| !d.mesh_id.eq_ignore_ascii_case(me)))
}

fn proofs(conn: &Connection, key: Option<&str>) -> Result<Vec<Signed>, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT record FROM device_proofs WHERE ?1 IS NULL OR mesh_id = ?1 \
         ORDER BY at_ms, mesh_id, kind, signer",
    )?;
    let rows = statement.query_map([key], |row| row.get::<_, String>(0))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(serde_json::from_str(&row?)?);
    }
    Ok(out)
}

/// Whether a checked record already says the same, by the same signer. A
/// device's word about itself counts again when it's newer: its name.
fn has_proof(conn: &Connection, record: &Signed) -> Result<bool, StoreError> {
    Ok(conn
        .prepare_cached(
            "SELECT 1 FROM device_proofs \
             WHERE kind = ?1 AND mesh_id = ?2 AND role = ?3 AND signer = ?4 \
             AND (kind <> 'role' OR at_ms >= ?5)",
        )?
        .exists(params![
            record.kind.as_str(),
            record.key,
            record.role.as_str(),
            record.signer,
            // `holds` refuses a time out of range.
            i64::try_from(record.at_ms).unwrap_or(i64::MAX)
        ])?)
}

/// The checked records about `mesh_id`.
pub fn proofs_about(conn: &Connection, mesh_id: &str) -> Result<Vec<Signed>, StoreError> {
    proofs(conn, Some(&mesh_id.to_ascii_lowercase()))
}

/// The keys that wait for the user's OK: introduced by a device this one
/// accepts, not accepted, not removed. One entry per key and role, as the
/// first introduction that wasn't by a removed device says.
pub fn waiting(conn: &Connection) -> Result<Vec<Waiting>, StoreError> {
    let mut out: Vec<Waiting> = Vec::new();
    let forgotten = forgotten(conn)?;
    for proof in proofs(conn, None)? {
        if proof.kind != RecordKind::Introduce
            || forgotten.contains(&proof.key)
            || devices::standing(conn, &proof.key)? != Standing::Unknown
            || devices::standing(conn, &proof.signer)? != Standing::Paired
            || out
                .iter()
                .any(|w| w.mesh_id == proof.key && w.role == proof.role)
        {
            continue;
        }
        out.push(Waiting {
            mesh_id: proof.key,
            role: proof.role,
            name: proof.name,
            introduced_by: proof.signer,
            at_ms: proof.at_ms,
        });
    }
    Ok(out)
}

/// Whether the records about `key` let it in now, and as what. `all` is
/// every accepted key with whether it was removed.
fn admits(all: &[(Accepted, bool)], records: &[Signed]) -> Option<(DeviceRole, String)> {
    let find = |id: &str| all.iter().find(|(d, _)| d.mesh_id == id);
    let removed = |id: &str| find(id).is_none_or(|(_, removed)| *removed);
    let has_screen = |id: &str| find(id).is_some_and(|(d, _)| d.role == Some(DeviceRole::Screen));
    let mut screens = all
        .iter()
        .filter(|(d, removed)| !removed && d.role != Some(DeviceRole::Server));
    let (first, second) = (screens.next(), screens.next());
    let of = |kind, role| {
        records
            .iter()
            .filter(move |r| r.kind == kind && r.role == role)
            // Nothing a removed device signed counts.
            .filter(|r| !removed(&r.signer))
    };
    for role in [DeviceRole::Screen, DeviceRole::Server] {
        let introduced = || of(RecordKind::Introduce, role);
        let approved = || of(RecordKind::Approve, role);
        // Two devices, the approving one with a screen.
        for yes in approved().filter(|r| has_screen(&r.signer)) {
            for by in introduced() {
                if by.signer != yes.signer {
                    return Some((role, by.name.clone()));
                }
            }
        }
        match (first, second) {
            // The only device with a screen is enough by itself.
            (Some((only, _)), None) if only.role == Some(DeviceRole::Screen) => {
                if let Some(record) = introduced()
                    .chain(approved())
                    .find(|r| r.signer == only.mesh_id)
                {
                    return Some((role, record.name.clone()));
                }
            }
            // None left: any device may bring in the first one again.
            (None, _) if role == DeviceRole::Screen => {
                if let Some(record) = introduced().next() {
                    return Some((role, record.name.clone()));
                }
            }
            _ => {}
        }
    }
    None
}

/// Whether `record` was taken back, as far as this device's log says: by the
/// one who signed it ([`WriteCtx::set_forgotten`]), or by a hacked device,
/// which can make a key wait for a new introduction that way (D9). The key
/// it's about may still have a copy.
pub fn taken_back(conn: &Connection, record: &Signed) -> Result<bool, StoreError> {
    let value: Option<String> = conn
        .query_row(
            "SELECT value FROM registers WHERE kind = 'toolMark' AND entity = ?1 AND field = ?2",
            params![record_entity(record).as_bytes().as_slice(), field::SIGNED],
            |row| row.get(0),
        )
        .optional()?;
    Ok(value.as_deref() == Some("null"))
}

/// Whether `record` no longer counts on this device (`me`), since it was
/// taken back. Not for a key that is in, and not for what this device signed
/// itself: any device can write into the log, so only its own
/// [`WriteCtx::set_forgotten`] ends that.
fn ended(conn: &Connection, record: &Signed, me: Option<&str>) -> Result<bool, StoreError> {
    Ok(record.kind != RecordKind::Role
        && me != Some(record.signer.as_str())
        && taken_back(conn, record)?
        && devices::standing(conn, &record.key)? != Standing::Paired)
}

/// The entity ID of a signed record in the op log: what it says about
/// which key, and who signed it.
fn record_entity(record: &Signed) -> Uuid {
    let mut hasher = Sha256::new();
    hasher.update(b"aitvaras/device-record\0");
    for part in [
        record.kind.as_str(),
        &record.key,
        record.role.as_str(),
        &record.signer,
    ] {
        hasher.update(part.as_bytes());
        hasher.update([0]);
    }
    let digest = hasher.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    uuid::Builder::from_custom_bytes(bytes).into_uuid()
}

const UPGRADED: &str = "deviceApprovals";
const JOINING: &str = "deviceJoining";
const REMOVED_BY: &str = "deviceRemovedBy";
/// Local: what the user was told about their devices.
const ANNOUNCED: &str = "devices_announced";
/// The key this device's list of accepted ones belongs to.
const OWN: &str = "deviceOwnKey";
/// Local: the devices that paired here and haven't heard since whether
/// they are in.
const TO_TELL: &str = "devicesToTell";
/// Local: keys this device forgot while it didn't belong to the user's
/// devices (it records no removal then).
const FORGOTTEN: &str = "devicesForgotten";

/// The keys this device forgot without removing them
/// ([`WriteCtx::set_forgotten`]).
pub fn forgotten(conn: &Connection) -> Result<Vec<String>, StoreError> {
    Ok(meta(conn, FORGOTTEN)?
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default())
}

fn meta(conn: &Connection, key: &str) -> Result<Option<String>, StoreError> {
    let value: Option<Vec<u8>> = conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
            row.get(0)
        })
        .optional()?;
    Ok(value.and_then(|bytes| String::from_utf8(bytes).ok()))
}

/// The devices that paired with this one and haven't asked it since
/// whether they are in: this device stays reachable for them (D9).
pub fn to_tell(conn: &Connection) -> Result<Vec<String>, StoreError> {
    Ok(meta(conn, TO_TELL)?
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default())
}

/// The device whose group this one asked to join, as the caller stored it.
pub fn joining(conn: &Connection) -> Result<Option<String>, StoreError> {
    meta(conn, JOINING)
}

/// The key this device had before, if `me` isn't the one its accepted keys
/// belong to: the old one was lost (a reset Keychain).
pub fn other_key(conn: &Connection, me: &str) -> Result<Option<String>, StoreError> {
    Ok(meta(conn, OWN)?.filter(|own| !own.eq_ignore_ascii_case(me)))
}

/// The name of the device that removed this one, if it was told.
pub fn removed_by(conn: &Connection) -> Result<Option<String>, StoreError> {
    meta(conn, REMOVED_BY)
}

/// What the user was told about their devices, as the caller stored it.
pub fn announced(conn: &Connection) -> Result<Option<String>, StoreError> {
    meta(conn, ANNOUNCED)
}

/// When a device has to say its name again, because the others know it by
/// another one: the time for the new record, after every earlier one.
/// `None` while the others know it as `name`, or there are none.
pub fn renamed(
    conn: &Connection,
    me: &str,
    name: &str,
    now_ms: u64,
) -> Result<Option<u64>, StoreError> {
    let me = me.to_ascii_lowercase();
    let known = proofs_about(conn, &me)?;
    let own = known.iter().rfind(|r| r.kind == RecordKind::Role);
    let before = match own.or(known.last()) {
        Some(record) => record.name.clone(),
        // The first of the group: the others took its name when they joined.
        None => accepted(conn, &me)?.map(|d| d.name).unwrap_or_default(),
    };
    if name.is_empty() || before == clean_name(name) || !is_grouped(conn, &me)? {
        return Ok(None);
    }
    Ok(Some(
        own.map_or(now_ms, |r| now_ms.max(r.at_ms.saturating_add(1))),
    ))
}

impl WriteCtx<'_> {
    /// Notes whether `device`, which paired here, still has to hear whether
    /// it is in.
    pub fn set_to_tell(&mut self, device: &str, pending: bool) -> Result<(), StoreError> {
        let device = device.to_ascii_lowercase();
        let mut all = to_tell(self.conn())?;
        let had = all.contains(&device);
        if pending == had {
            return Ok(());
        }
        if pending {
            if all.len() >= MAX_GROUP {
                all.remove(0);
            }
            all.push(device);
        } else {
            all.retain(|d| *d != device);
        }
        let json = serde_json::to_string(&all).map_err(|_| StoreError::Refused("can't encode"))?;
        self.set_meta(TO_TELL, Some(&json))
    }

    /// Notes what the user was told about their devices.
    pub fn set_announced(&mut self, text: &str) -> Result<(), StoreError> {
        self.set_meta(ANNOUNCED, Some(text))
    }

    /// Notes that this device forgot `device` (or no longer does, once it
    /// pairs with it again): a key that waits here isn't offered then. Only
    /// on this device; the log hears of no removal. Of a key that isn't in,
    /// this device also takes back what it signed.
    pub fn set_forgotten(&mut self, device: &str, forgotten: bool) -> Result<(), StoreError> {
        let device = device.to_ascii_lowercase();
        if forgotten {
            self.take_back(&device)?;
        } else {
            self.make_way(&device)?;
        }
        let mut all = self::forgotten(self.conn())?;
        if all.contains(&device) == forgotten {
            return Ok(());
        }
        if forgotten {
            if all.len() >= MAX_GROUP {
                all.remove(0);
            }
            all.push(device);
        } else {
            all.retain(|d| *d != device);
        }
        let json = serde_json::to_string(&all).map_err(|_| StoreError::Refused("can't encode"))?;
        self.set_meta(FORGOTTEN, Some(&json))
    }

    /// Lets this device sign anew for `key` when it pairs with it again: its
    /// kept record would stand in the way, though the log no longer has it.
    fn make_way(&mut self, key: &str) -> Result<(), StoreError> {
        let me = meta(self.conn(), OWN)?;
        for record in proofs_about(self.conn(), key)? {
            if me.as_deref() == Some(record.signer.as_str()) && ended(self.conn(), &record, None)? {
                self.drop_proof(&record)?;
            }
        }
        Ok(())
    }

    fn drop_proof(&mut self, record: &Signed) -> Result<(), StoreError> {
        self.conn().execute(
            "DELETE FROM device_proofs \
             WHERE kind = ?1 AND mesh_id = ?2 AND role = ?3 AND signer = ?4",
            params![
                record.kind.as_str(),
                record.key,
                record.role.as_str(),
                record.signer
            ],
        )?;
        self.changed(Change::Devices);
        Ok(())
    }

    /// Ends what this device signed for `key`, which isn't in: on a server
    /// without a screen left, its old introduction alone would let the key
    /// in. Also in the log, where it ends for the other devices, those that
    /// join later too ([`WriteCtx::settle_devices`]).
    fn take_back(&mut self, key: &str) -> Result<(), StoreError> {
        if devices::standing(self.conn(), key)? == Standing::Paired {
            return Ok(());
        }
        let Some(me) = meta(self.conn(), OWN)? else {
            return Ok(());
        };
        for record in proofs_about(self.conn(), key)? {
            if record.signer == me {
                let entity = record_entity(&record);
                self.local_op(EntityKind::ToolMark, entity, field::SIGNED, Value::Null)?;
            }
        }
        self.conn().execute(
            "DELETE FROM device_proofs WHERE mesh_id = ?1 AND signer = ?2",
            params![key, me],
        )?;
        self.changed(Change::Devices);
        Ok(())
    }

    fn set_meta(&mut self, key: &str, value: Option<&str>) -> Result<(), StoreError> {
        match value {
            Some(value) => self.conn().execute(
                "INSERT INTO meta (key, value) VALUES (?1, ?2) \
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                params![key, value.as_bytes()],
            )?,
            None => self
                .conn()
                .execute("DELETE FROM meta WHERE key = ?1", [key])?,
        };
        Ok(())
    }

    /// Notes (or forgets) whose group this device asked to join.
    pub fn set_joining(&mut self, joining: Option<&str>) -> Result<(), StoreError> {
        self.set_meta(JOINING, joining)?;
        self.changed(Change::Devices);
        Ok(())
    }

    /// Notes (or forgets) which device said that it removed this one.
    pub fn set_removed_by(&mut self, name: Option<&str>) -> Result<(), StoreError> {
        let name = name.map(clean_name);
        if removed_by(self.conn())? != name {
            self.set_meta(REMOVED_BY, name.as_deref())?;
            self.changed(Change::Devices);
        }
        Ok(())
    }

    /// Puts a key in the accepted ones, without any check: for this device
    /// itself, and for what the rules above let in. Nothing changes for a
    /// key that's there already. Returns whether it was new.
    pub fn accept_device(
        &mut self,
        mesh_id: &str,
        role: Option<DeviceRole>,
        name: &str,
        upgraded: bool,
    ) -> Result<bool, StoreError> {
        let new = self.conn().execute(
            "INSERT OR IGNORE INTO accepted_devices (mesh_id, role, name, upgraded) \
             VALUES (?1, ?2, ?3, ?4)",
            params![
                mesh_id.to_ascii_lowercase(),
                role.map(DeviceRole::as_str),
                clean_name(name),
                upgraded,
            ],
        )? > 0;
        if new {
            self.changed(Change::Devices);
        }
        Ok(new)
    }

    /// Gets the accepted keys ready when this device's mesh starts: this
    /// device is one of them, and on the first start with approvals, so are
    /// the keys it pinned until then. The synced list of devices is never
    /// trusted: any device that syncs could have written it. Returns whether this device has to sign its own role
    /// for others that trusted it before.
    pub fn start_accepting(
        &mut self,
        me: &str,
        role: DeviceRole,
        pinned: &[String],
    ) -> Result<bool, StoreError> {
        let me = me.to_ascii_lowercase();
        if let Some(old) = other_key(self.conn(), &me)? {
            self.restart_accepting(&old, &me)?;
        } else if meta(self.conn(), UPGRADED)?.is_none() {
            let mut trusted: Vec<String> =
                pinned.iter().map(|id| id.to_ascii_lowercase()).collect();
            trusted.retain(|id| *id != me && is_mesh_id(id));
            let before = !trusted.is_empty();
            for id in trusted {
                self.accept_device(&id, None, "", true)?;
            }
            self.accept_device(&me, Some(role), "", before)?;
            self.set_meta(UPGRADED, Some("1"))?;
        }
        self.set_meta(OWN, Some(&me))?;
        self.accept_device(&me, Some(role), "", false)?;
        self.conn().execute(
            "UPDATE accepted_devices SET role = ?2 WHERE mesh_id = ?1",
            params![me, role.as_str()],
        )?;
        let signed = proofs_about(self.conn(), &me)?
            .iter()
            .any(|r| r.kind == RecordKind::Role);
        Ok(!signed && accepted(self.conn(), &me)?.is_some_and(|d| d.upgraded))
    }

    /// What this device calls itself, for the devices that join it.
    pub fn set_own_name(&mut self, me: &str, name: &str) -> Result<(), StoreError> {
        self.conn().execute(
            "UPDATE accepted_devices SET name = ?2 WHERE mesh_id = ?1",
            params![me.to_ascii_lowercase(), clean_name(name)],
        )?;
        Ok(())
    }

    /// This device has a new key, which nobody accepts yet and which
    /// accepts nobody: what its old key accepted or signed is gone.
    pub(crate) fn restart_accepting(&mut self, old: &str, new: &str) -> Result<(), StoreError> {
        let role = accepted(self.conn(), old)?.and_then(|d| d.role);
        self.conn().execute("DELETE FROM accepted_devices", [])?;
        self.conn().execute("DELETE FROM device_proofs", [])?;
        self.conn().execute("DELETE FROM device_access", [])?;
        crate::project_code::forget_devices(self)?;
        self.conn().execute("DELETE FROM access_asks", [])?;
        self.set_meta(JOINING, None)?;
        self.set_meta(REMOVED_BY, None)?;
        self.set_meta(TO_TELL, None)?;
        self.set_meta(FORGOTTEN, None)?;
        // What the old key trusted never counts as an upgrade again.
        self.set_meta(UPGRADED, Some("1"))?;
        self.set_meta(OWN, Some(&new.to_ascii_lowercase()))?;
        self.accept_device(new, role, "", false)?;
        Ok(())
    }

    /// Takes the keys of the group this device joins, from the device it
    /// paired with. Refused for a device that has a group already. Removed
    /// keys are left out.
    pub fn join_group(&mut self, me: &str, devices: &[Accepted]) -> Result<(), StoreError> {
        if is_grouped(self.conn(), me)? {
            return Err(StoreError::Refused("this device already has a group"));
        }
        for device in devices.iter().take(MAX_GROUP) {
            let id = device.mesh_id.to_ascii_lowercase();
            if is_mesh_id(&id) && devices::standing(self.conn(), &id)? != Standing::Removed {
                self.accept_device(&id, device.role, &device.name, device.upgraded)?;
            }
        }
        self.set_removed_by(None)?;
        self.set_joining(None)
    }

    /// Keeps a record whose signature was checked. Returns whether it was
    /// new; a device's word about itself replaces its older one.
    pub fn keep_proof(&mut self, record: &Signed) -> Result<bool, StoreError> {
        let at_ms = i64::try_from(record.at_ms)
            .map_err(|_| StoreError::Corrupt("record time out of range".into()))?;
        let new = self.conn().execute(
            "INSERT INTO device_proofs \
             (kind, mesh_id, role, signer, at_ms, record) VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
             ON CONFLICT (kind, mesh_id, role, signer) \
             DO UPDATE SET at_ms = excluded.at_ms, record = excluded.record \
             WHERE kind = 'role' AND excluded.at_ms > at_ms",
            params![
                record.kind.as_str(),
                record.key,
                record.role.as_str(),
                record.signer,
                at_ms,
                serde_json::to_string(record)?,
            ],
        )? > 0;
        if new {
            self.changed(Change::Devices);
        }
        Ok(new)
    }

    /// Keeps a checked record and passes it on to every other device.
    pub fn record_signed(&mut self, record: &Signed) -> Result<(), StoreError> {
        if self.keep_proof(record)? {
            self.local_op(
                EntityKind::ToolMark,
                record_entity(record),
                field::SIGNED,
                serde_json::to_value(record)?,
            )?;
        }
        Ok(())
    }

    /// Reads the records the op log holds by now, keeps those an accepted
    /// device signed, and accepts every key they let in, oldest first.
    /// Returns the newly accepted ones.
    pub fn settle_devices(&mut self, verify: &Verify<'_>) -> Result<Vec<String>, StoreError> {
        let all: Vec<(Uuid, Signed)> = {
            let mut statement = self.conn().prepare_cached(
                "SELECT entity, value FROM registers WHERE kind = 'toolMark' AND field = ?1",
            )?;
            let rows = statement.query_map([field::SIGNED], |row| {
                Ok((row.get::<_, [u8; 16]>(0)?, row.get::<_, String>(1)?))
            })?;
            let mut out = Vec::new();
            for row in rows {
                // Any syncing device can write here: what isn't a record is
                // skipped.
                let (entity, value) = row?;
                if let Ok(record) = serde_json::from_str::<Signed>(&value) {
                    out.push((Uuid::from_bytes(entity), record));
                }
            }
            out
        };
        let (me, forgotten) = (meta(self.conn(), OWN)?, forgotten(self.conn())?);
        let mut candidates = Vec::new();
        for (entity, record) in all {
            if me.as_deref() != Some(record.signer.as_str()) || !forgotten.contains(&record.key) {
                // Another copy in the log doesn't bring back what ended:
                // it would be kept and dropped again in every round.
                if !ended(self.conn(), &record, me.as_deref())? {
                    candidates.push(record);
                }
            } else if devices::standing(self.conn(), &record.key)? != Standing::Paired {
                // What this device took back, written again by one that
                // hadn't heard of that: it ends again, for every device.
                self.local_op(EntityKind::ToolMark, entity, field::SIGNED, Value::Null)?;
            }
        }
        self.drop_ended(me.as_deref())?;
        let mut accepted_now = Vec::new();
        loop {
            // Only what an accepted device signed is checked and kept.
            let mut later = Vec::new();
            for record in candidates {
                if !is_accepted(self.conn(), &record.signer)? {
                    later.push(record);
                } else if !has_proof(self.conn(), &record)? && record.holds(verify) {
                    self.keep_proof(&record)?;
                }
            }
            candidates = later;
            self.take_roles()?;
            let Some(key) = self.accept_next()? else {
                return Ok(accepted_now);
            };
            accepted_now.push(key);
        }
    }

    /// Drops the records kept here that [`ended`].
    fn drop_ended(&mut self, me: Option<&str>) -> Result<(), StoreError> {
        for record in proofs(self.conn(), None)? {
            if ended(self.conn(), &record, me)? {
                self.drop_proof(&record)?;
            }
        }
        Ok(())
    }

    /// A device trusted before approvals says once what it is, and every
    /// device what it calls itself now.
    fn take_roles(&mut self) -> Result<(), StoreError> {
        let own = meta(self.conn(), OWN)?;
        // Oldest first, so its newest name stays.
        let mut names = std::collections::BTreeMap::new();
        for record in proofs(self.conn(), None)? {
            if record.kind != RecordKind::Role {
                continue;
            }
            // This device's own name is what it calls itself now.
            if own.as_deref() != Some(record.key.as_str()) {
                names.insert(record.key.clone(), record.name.clone());
            }
            let set = self.conn().execute(
                "UPDATE accepted_devices SET role = ?2, name = ?3 \
                 WHERE mesh_id = ?1 AND upgraded = 1 AND role IS NULL",
                params![record.key, record.role.as_str(), record.name],
            )?;
            if set > 0 {
                self.changed(Change::Devices);
            }
        }
        for (key, name) in names {
            let set = self.conn().execute(
                "UPDATE accepted_devices SET name = ?2 WHERE mesh_id = ?1 AND name <> ?2",
                params![key, name],
            )?;
            if set > 0 {
                self.changed(Change::Devices);
            }
        }
        Ok(())
    }

    /// Accepts the key with the oldest record among those let in now.
    fn accept_next(&mut self) -> Result<Option<String>, StoreError> {
        let mut all = Vec::new();
        for device in rows(self.conn())? {
            let removed = devices::standing(self.conn(), &device.mesh_id)? == Standing::Removed;
            all.push((device, removed));
        }
        let records = proofs(self.conn(), None)?;
        let mut tried: Vec<&str> = Vec::new();
        for record in &records {
            let key = record.key.as_str();
            if record.kind == RecordKind::Role || tried.contains(&key) {
                continue;
            }
            tried.push(key);
            if devices::standing(self.conn(), key)? != Standing::Unknown {
                continue;
            }
            let about: Vec<Signed> = records.iter().filter(|r| r.key == key).cloned().collect();
            if let Some((role, name)) = admits(&all, &about) {
                self.accept_device(key, Some(role), &name, false)?;
                return Ok(Some(key.to_owned()));
            }
        }
        Ok(None)
    }

    /// Notes for every device which one removed `mesh_id`.
    pub fn record_removed_by(&mut self, mesh_id: &str, by: &str) -> Result<(), StoreError> {
        self.local_op(
            EntityKind::ToolMark,
            devices::entity(mesh_id),
            field::REMOVED_BY,
            Value::from(by.to_ascii_lowercase()),
        )?;
        Ok(())
    }
}

/// The name of the device that removed `mesh_id`, as its record says. Any
/// device that syncs could write it, so it's only for display.
pub fn remover(conn: &Connection, mesh_id: &str) -> Result<Option<String>, StoreError> {
    let value: Option<String> = conn
        .query_row(
            "SELECT value FROM registers WHERE kind = 'toolMark' AND entity = ?1 AND field = ?2",
            params![
                devices::entity(mesh_id).as_bytes().as_slice(),
                field::REMOVED_BY
            ],
            |row| row.get(0),
        )
        .optional()?;
    let Some(by) = value.and_then(|v| serde_json::from_str::<String>(&v).ok()) else {
        return Ok(None);
    };
    Ok(accepted(conn, &by)?
        .map(|d| d.name)
        .filter(|name| !name.is_empty()))
}
