//! Letting a new device in (D9; devices-and-sync.md, "Adding a device").
//!
//! After a pairing both devices may only connect. Each tells the other
//! where it stands ([`JoinInfo`]), and the one that belongs to the user's
//! group signs an introduction of the other. The new device then waits
//! until the rules in [`aitvaras_store::accepted`] let its key in, asks
//! again from time to time, and takes over the group from the device it
//! paired with. Nothing else passes between them before.
//!
//! **Who introduces whom.** The device in a group introduces the one
//! without, whichever of them showed the link. If neither has one, they
//! start one: the device with a screen introduces the server, or the one
//! where the link was pasted the other. Two devices that each belong to a
//! group stay apart, unless one already accepts the other.
//!
//! **Records the new device carries.** It keeps what the devices it paired
//! with signed about it and shows that to the next one. Two devices that
//! reach each other only through this new one (a server with a new key)
//! get each other's signature that way.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use aitvaras_mesh::{DeviceId, Dismissal, Mesh, MeshError, verify};
use aitvaras_peer::{JoinHandler, JoinInfo, PeerClient, PeerHost, ProtocolError};
use aitvaras_store::accepted::{
    self, DeviceRole, RecordKind, Signed, clean_name, is_grouped, proofs_about,
};
use aitvaras_store::devices::{self, Standing};
use aitvaras_store::{Store, StoreError, WriteCtx};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::remote::Network;

/// Deadline for one message about joining.
const DEADLINE: Duration = Duration::from_secs(10);
/// The most rounds until both sides have nothing new to say.
const ROUNDS: usize = 5;
/// The most records read from one message, and names of devices shown.
const MAX_RECORDS: usize = 32;
const MAX_NAMES: usize = 16;

const TWO_GROUPS: &str = "both devices already belong to a group of devices";
const NO_SCREEN: &str = "pair a device with a screen first";

/// How this device stands with the user's other devices.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum GroupState {
    /// It accepts no other device.
    Alone,
    /// It paired and waits for the user's OK on one of the devices `on`
    /// (their names). `code` is the one the approval shows there.
    Waiting {
        on: Vec<String>,
        code: String,
    },
    Member,
    /// It was removed, on the device `by` if that one said so.
    Removed {
        by: Option<String>,
    },
}

/// A device that waits for the user's OK.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct WaitingDevice {
    pub id: String,
    /// What it calls itself.
    pub name: String,
    pub has_screen: bool,
    /// The same on the waiting device itself.
    pub code: String,
    /// The name of the device that paired with it.
    pub introduced_by: String,
    /// Whether the user can say yes here: not on a server, nor on the
    /// device that introduced it.
    pub can_approve: bool,
    /// The names of the other devices where the user can, when not here.
    pub approve_on: Vec<String>,
}

/// Whose group this device asked to join.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Joining {
    device: String,
    on: Vec<String>,
}

fn joining(conn: &rusqlite::Connection) -> Result<Option<Joining>, StoreError> {
    Ok(accepted::joining(conn)?.and_then(|text| serde_json::from_str(&text).ok()))
}

/// This device doesn't wait for `device` any more: it was removed.
pub(crate) fn stop_waiting_for(ctx: &mut WriteCtx<'_>, device: &str) -> Result<(), StoreError> {
    if joining(ctx.conn())?.is_some_and(|j| j.device == device) {
        ctx.set_joining(None)?;
    }
    Ok(())
}

/// Why two devices that paired don't go on.
#[derive(Debug)]
pub(crate) enum JoinError {
    /// They can't join each other.
    Refused(&'static str),
    Protocol(ProtocolError),
    Store(StoreError),
}

impl From<StoreError> for JoinError {
    fn from(e: StoreError) -> Self {
        JoinError::Store(e)
    }
}

impl JoinError {
    pub(crate) fn for_user(&self) -> CoreError {
        let message = match self {
            JoinError::Refused(TWO_GROUPS) => {
                "Both devices already belong to a group of your devices. Remove one of them \
                 from its group first, then pair it again."
                    .into()
            }
            JoinError::Refused(NO_SCREEN) => {
                "Pair a device with a screen first: a server can't let in another server.".into()
            }
            JoinError::Protocol(ProtocolError::UpdateNeeded(_)) => {
                "The other device has a version that doesn't fit this one. Update both, then \
                 pair them again."
                    .into()
            }
            JoinError::Refused(message) => format!("Pairing didn't work: {message}"),
            JoinError::Protocol(e) => format!("Pairing didn't finish: {e}"),
            JoinError::Store(e) => {
                return CoreError::Storage {
                    message: e.to_string(),
                };
            }
        };
        CoreError::Invalid { message }
    }
}

pub(crate) struct Joiner {
    pub(crate) role: DeviceRole,
    store: Store,
    network: Arc<dyn Network>,
    info: Arc<dyn PeerHost>,
    name: tokio::sync::OnceCell<String>,
    /// This device still has to sign what it is, for those that trusted it
    /// before approvals.
    unsigned_role: AtomicBool,
}

impl std::fmt::Debug for Joiner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Joiner")
            .field("role", &self.role)
            .finish_non_exhaustive()
    }
}

/// Checks a record's signature with the signer's key.
pub(crate) fn check(signer: &str, cert: &[u8], message: &[u8], sig: &[u8]) -> bool {
    DeviceId::from_hex(signer).is_some_and(|id| verify(cert, &id, message, sig))
}

impl Joiner {
    /// Gets the accepted keys ready (the upgrade, on the first start with
    /// approvals) and lets every key that still waits connect. Blocking,
    /// before the first connection is served.
    pub(crate) fn start(
        store: Store,
        network: Arc<dyn Network>,
        info: Arc<dyn PeerHost>,
        role: DeviceRole,
        pinned: Vec<String>,
    ) -> Result<Arc<Self>, CoreError> {
        network.hold_pairings();
        let me = network.local_id().to_hex();
        let unsigned = {
            let (store, me) = (store.clone(), me.clone());
            // The store's blocking write must not run on a runtime thread.
            std::thread::spawn(move || {
                store.write_blocking(move |ctx| {
                    let unsigned = ctx.start_accepting(&me, role, &pinned)?;
                    ctx.settle_devices(&check)?;
                    // What's here from before this counts as told.
                    if role == DeviceRole::Screen && accepted::announced(ctx.conn())?.is_none() {
                        crate::remote::news::news(ctx, &me)?;
                    }
                    Ok(unsigned)
                })
            })
            .join()
            .map_err(|_| CoreError::Storage {
                message: "the list of devices couldn't be read".into(),
            })??
        };
        let waiting = store.read(move |conn| {
            let mut out: Vec<String> = accepted::waiting(conn)?
                .into_iter()
                .filter(|w| w.introduced_by == me)
                .map(|w| w.mesh_id)
                .collect();
            out.extend(joining(conn)?.map(|j| j.device));
            Ok(out)
        })?;
        for id in waiting.iter().filter_map(|id| DeviceId::from_hex(id)) {
            network.wait(id);
        }
        Ok(Arc::new(Joiner {
            role,
            store,
            network,
            info,
            name: tokio::sync::OnceCell::new(),
            unsigned_role: AtomicBool::new(unsigned),
        }))
    }

    fn me(&self) -> String {
        self.network.local_id().to_hex()
    }

    pub(crate) async fn own_name(&self) -> String {
        let store = self.store.clone();
        let chosen = tokio::task::spawn_blocking(move || chosen_name(&store)).await;
        if let Ok(Some(name)) = chosen {
            return name;
        }
        self.name
            .get_or_init(async || {
                let info = self.info.clone();
                let name = tokio::task::spawn_blocking(move || info.status().name)
                    .await
                    .unwrap_or_default();
                clean_name(&name)
            })
            .await
            .clone()
    }

    async fn read<T: Send + 'static>(
        &self,
        f: impl FnOnce(&rusqlite::Connection) -> Result<T, StoreError> + Send + 'static,
    ) -> Result<T, StoreError> {
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || store.read(f))
            .await
            .map_err(|_| StoreError::Closed)?
    }

    /// Accepts the keys the signed records let in by now.
    pub(crate) async fn settle(&self) -> Result<Vec<String>, StoreError> {
        let (me, name) = (self.me(), self.own_name().await);
        let role = self.role;
        let network = self.network.clone();
        let sign_role = self.unsigned_role.load(Ordering::Relaxed);
        let got = self
            .store
            .write(move |ctx| {
                let now = ctx.now_ms();
                let renamed = accepted::renamed(ctx.conn(), &me, &name, now)?;
                ctx.set_own_name(&me, &name)?;
                if sign_role || renamed.is_some() {
                    let at = renamed.unwrap_or(now);
                    let record = Signed::new(RecordKind::Role, &me, role, &name, &me, at);
                    if let Some(record) = sign(network.as_ref(), record) {
                        ctx.record_signed(&record)?;
                    }
                }
                ctx.settle_devices(&check)
            })
            .await?;
        self.unsigned_role.store(false, Ordering::Relaxed);
        Ok(got)
    }

    /// What this device tells `peer`, given what that one said last.
    async fn info_for(
        &self,
        peer: DeviceId,
        theirs: Option<&JoinInfo>,
    ) -> Result<JoinInfo, StoreError> {
        let (me, them) = (self.me(), peer.to_hex());
        let (role, name) = (self.role, self.own_name().await);
        let alone = theirs.is_some_and(|info| !info.grouped);
        self.read(move |conn| {
            let grouped = is_grouped(conn, &me)?;
            let accepts = devices::standing(conn, &them)? == Standing::Paired;
            let mut group = if grouped && !accepts || accepts && alone {
                accepted::group(conn)?
            } else {
                Vec::new()
            };
            // Its own name may not be stored yet.
            for own in group.iter_mut().filter(|d| d.mesh_id == me) {
                own.name.clone_from(&name);
            }
            // Not the one that introduced it, as this device does if none
            // did: it can't say yes too.
            let mut introduced: Vec<String> = Vec::new();
            for record in proofs_about(conn, &them)? {
                if record.kind == RecordKind::Introduce
                    && devices::standing(conn, &record.signer)? == Standing::Paired
                {
                    introduced.push(record.signer);
                }
            }
            if introduced.is_empty() {
                introduced.push(me.clone());
            }
            let approvers = if accepts {
                Vec::new()
            } else {
                group
                    .iter()
                    .filter(|d| d.role == Some(DeviceRole::Screen))
                    .filter(|d| introduced.iter().any(|by| *by != d.mesh_id))
                    .map(|d| &d.name)
                    .filter(|name| !name.is_empty())
                    .take(MAX_NAMES)
                    .cloned()
                    .collect()
            };
            // Who signed for this device is only for one it belongs with: a
            // device that waits here doesn't learn other devices' keys.
            let mut records = if accepts || !grouped {
                proofs_about(conn, &me)?
            } else {
                Vec::new()
            };
            records.retain(|r| r.signer != them && r.kind != RecordKind::Role);
            records.truncate(MAX_RECORDS);
            let mut yours = proofs_about(conn, &them)?;
            yours.retain(|r| r.signer == me);
            Ok(JoinInfo {
                role,
                name,
                grouped,
                accepts,
                approvers,
                records,
                yours,
                group: if accepts { group } else { Vec::new() },
            })
        })
        .await
    }

    /// Takes in what `peer` said: keeps the records, introduces it if
    /// that's this device's part, and joins its group once it accepts this
    /// device. `by_user`: the user is pairing with it here right now.
    async fn absorb(
        &self,
        peer: DeviceId,
        info: &JoinInfo,
        by_user: bool,
    ) -> Result<(), JoinError> {
        let (me, them) = (self.me(), peer.to_hex());
        let (role, info) = (self.role, info.clone());
        let network = self.network.clone();
        let refused = self
            .store
            .write(move |ctx| {
                // Read here, in the write: an answer that arrives after the
                // user unpaired `peer` here (Stop Waiting, Unpair) finds it
                // gone, since the unpair drops the key before its own write.
                // It then introduces nobody, joins nothing and makes nothing
                // wait again.
                let paired = network.waiting().contains(&peer);
                let trusted = paired || network.pinned().contains(&peer);
                let standing = devices::standing(ctx.conn(), &them)?;
                let grouped = is_grouped(ctx.conn(), &me)?;
                // Told it was removed, a device with a group lets nobody
                // into it: its list is out of date. One turned down while
                // it waited has none, and may start one.
                let told = grouped && accepted::removed_by(ctx.conn())?.is_some();
                if standing == Standing::Removed
                    || told
                    || devices::standing(ctx.conn(), &me)? == Standing::Removed
                {
                    return Err(StoreError::Refused("this device was removed"));
                }
                // Nor does it end the waiting: a key that is gone for a
                // moment (an unpair that then can't be stored) comes back.
                if !trusted {
                    return Ok(None);
                }
                let introduces = standing == Standing::Unknown
                    && match (grouped, info.grouped) {
                        // Of the same group if it accepts this one.
                        (true, true) if !info.accepts => return Ok(Some(TWO_GROUPS)),
                        (true, _) => true,
                        (false, true) => false,
                        (false, false) => match (role, info.role) {
                            (DeviceRole::Server, DeviceRole::Server) => {
                                return Ok(Some(NO_SCREEN));
                            }
                            (DeviceRole::Screen, DeviceRole::Server) => true,
                            (DeviceRole::Server, DeviceRole::Screen) => false,
                            (DeviceRole::Screen, DeviceRole::Screen) => by_user,
                        },
                    };
                for record in info.yours.iter().take(MAX_RECORDS) {
                    if record.key == me
                        && record.signer == them
                        && record.kind != RecordKind::Role
                        && record.holds(&check)
                    {
                        ctx.keep_proof(record)?;
                    }
                }
                // A removed key signs nothing new that counts: what it signed
                // reaches others only through the log, from before.
                for record in info.records.iter().take(MAX_RECORDS) {
                    if record.key == them
                        && record.kind != RecordKind::Role
                        && accepted::accepted(ctx.conn(), &record.signer)?.is_some()
                        && devices::standing(ctx.conn(), &record.signer)? != Standing::Removed
                        && !accepted::taken_back(ctx.conn(), record)?
                        && record.holds(&check)
                    {
                        ctx.record_signed(record)?;
                    }
                }
                if introduces && paired {
                    introduce(ctx, network.as_ref(), &me, &them, &info, role, by_user)?;
                }
                ctx.settle_devices(&check)?;
                if paired
                    && info.accepts
                    && !is_grouped(ctx.conn(), &me)?
                    && info.group.iter().any(|d| d.mesh_id == them)
                {
                    ctx.join_group(&me, &info.group)?;
                }
                let waits =
                    (trusted && info.grouped && !info.accepts && !introduces).then(|| Joining {
                        device: them.clone(),
                        on: info
                            .approvers
                            .iter()
                            .take(MAX_NAMES)
                            .map(|name| clean_name(name))
                            .filter(|name| !name.is_empty())
                            .collect(),
                    });
                let now = joining(ctx.conn())?;
                let done = now.as_ref().is_some_and(|j| j.device == them);
                if waits.is_some() && waits != now || waits.is_none() && done {
                    let text = waits.map(|j| serde_json::to_string(&j)).transpose()?;
                    ctx.set_joining(text.as_deref())?;
                }
                Ok(None)
            })
            .await?;
        match refused {
            Some(why) => Err(JoinError::Refused(why)),
            None => Ok(()),
        }
    }

    /// Goes back and forth with `peer` until neither has anything new to
    /// say.
    pub(crate) async fn exchange(&self, peer: DeviceId, by_user: bool) -> Result<(), JoinError> {
        let mesh: Arc<dyn Mesh> = self.network.clone();
        let client = PeerClient::new(mesh, peer, DEADLINE);
        let mut mine = self.info_for(peer, None).await?;
        for _ in 0..ROUNDS {
            let theirs = client
                .join(mine.clone())
                .await
                .map_err(JoinError::Protocol)?;
            self.absorb(peer, &theirs, by_user).await?;
            let next = self.info_for(peer, Some(&theirs)).await?;
            if next == mine {
                break;
            }
            mine = next;
        }
        Ok(())
    }

    /// The device this one waits for, if it does.
    pub(crate) async fn asked(&self) -> Option<DeviceId> {
        let joining = self.read(joining).await.ok().flatten()?;
        DeviceId::from_hex(&joining.device)
    }

    /// A device said that this one was removed, and by which. It may be
    /// wrong about it (D9, "What a hacked device can still do"), but from
    /// then on this device records no removals; one with a group lets
    /// nobody into it and takes a new key when it pairs again, while one
    /// turned down as it waited may start a group. Counts only from a device
    /// this one belongs with or waits for, and not once this one has a new
    /// key.
    pub(crate) async fn dismissed(&self, said: Dismissal) -> Result<(), StoreError> {
        let network = self.network.clone();
        self.store
            .write(move |ctx| {
                let me = network.local_id();
                let from = said.from.to_hex();
                let waits = joining(ctx.conn())?.is_some_and(|j| j.device == from);
                // Refused before the goodbye was read: now it has a name.
                let unnamed = accepted::removed_by(ctx.conn())?.is_some_and(|by| by.is_empty());
                let counts =
                    waits || unnamed || devices::standing(ctx.conn(), &from)? == Standing::Paired;
                if said.to == me && counts {
                    stop_waiting_for(ctx, &from)?;
                    // Turned down where it waited, but in a group through
                    // another device by now: nothing was removed.
                    let elsewhere = waits && is_grouped(ctx.conn(), &me.to_hex())?;
                    if !elsewhere {
                        ctx.set_removed_by(Some(&said.by))?;
                        // End the pairing in the same writer turn. Otherwise
                        // a late answer can put us back into Waiting and the
                        // next refusal erases the name. Keep members' pins.
                        if (waits || unnamed) && network.waiting().contains(&said.from) {
                            network.revoke(&said.from);
                        }
                    }
                }
                Ok(())
            })
            .await
    }

    /// Asks `peer` again how things stand.
    pub(crate) async fn ask(&self, peer: DeviceId) {
        if let Err(JoinError::Protocol(ProtocolError::Mesh(MeshError::NotPaired(_)))) =
            self.exchange(peer, false).await
        {
            let _ = self.refused(peer).await;
        }
    }

    /// `peer` doesn't know this device any more. If this one waits for it,
    /// the user turned it down while it was away. A key this device dropped
    /// itself is another error (`NotTrusted`): then its own mesh refused.
    async fn refused(&self, peer: DeviceId) -> Result<(), StoreError> {
        let me = self.me();
        self.store
            .write(move |ctx| {
                let from = peer.to_hex();
                if joining(ctx.conn())?.is_some_and(|j| j.device == from) {
                    stop_waiting_for(ctx, &from)?;
                    if !is_grouped(ctx.conn(), &me)? {
                        ctx.set_removed_by(Some(""))?;
                    }
                }
                Ok(())
            })
            .await
    }

    pub(crate) async fn state(&self) -> Result<GroupState, StoreError> {
        let me = self.me();
        self.read(move |conn| state_of(conn, &me)).await
    }

    pub(crate) async fn waiting(&self) -> Result<Vec<WaitingDevice>, StoreError> {
        let (me, own, role) = (self.me(), self.own_name().await, self.role);
        self.read(move |conn| waiting_at(conn, &me, &own, role))
            .await
    }

    /// Signs the user's OK for a waiting device. Whether that let it in.
    pub(crate) async fn approve(&self, device: &str, has_screen: bool) -> Result<bool, CoreError> {
        if self.role != DeviceRole::Screen {
            return Err(CoreError::Invalid {
                message: "A server can't approve devices. Do it on a device with a screen.".into(),
            });
        }
        let role = if has_screen {
            DeviceRole::Screen
        } else {
            DeviceRole::Server
        };
        let (me, id) = (self.me(), device.to_ascii_lowercase());
        let network = self.network.clone();
        self.store
            .write(move |ctx| {
                if devices::standing(ctx.conn(), &me)? != Standing::Paired {
                    return Err(StoreError::Refused("this device was removed"));
                }
                let waiting = accepted::waiting(ctx.conn())?
                    .into_iter()
                    .find(|w| w.mesh_id == id && w.role == role)
                    .ok_or(StoreError::NotFound("waiting device"))?;
                if !introduced_by_another(ctx.conn(), &id, role, &me)? {
                    return Err(StoreError::Refused(
                        "this device paired with it, so another one has to approve it",
                    ));
                }
                let at = ctx.now_ms();
                let record = Signed::new(RecordKind::Approve, &id, role, &waiting.name, &me, at);
                let record = sign(network.as_ref(), record)
                    .ok_or(StoreError::Refused("this device can't sign"))?;
                ctx.record_signed(&record)?;
                Ok(ctx.settle_devices(&check)?.contains(&id))
            })
            .await
            .map_err(Into::into)
    }
}

/// The name the user gave this device ([`aitvaras_model::settings::id::NAME`]).
pub(crate) fn chosen_name(store: &Store) -> Option<String> {
    let name = store
        .read(|conn| {
            aitvaras_store::settings::value(conn, aitvaras_model::settings::id::NAME, None)
        })
        .ok()?;
    Some(clean_name(name.as_str()?)).filter(|name| !name.is_empty())
}

/// How `me` stands with the user's other devices.
pub(crate) fn state_of(conn: &rusqlite::Connection, me: &str) -> Result<GroupState, StoreError> {
    if devices::standing(conn, me)? == Standing::Removed {
        return Ok(GroupState::Removed {
            by: accepted::removed_by(conn)?.filter(|name| !name.is_empty()),
        });
    }
    if let Some(joining) = joining(conn)? {
        return Ok(GroupState::Waiting {
            on: joining.on,
            code: accepted::short_code(me),
        });
    }
    if let Some(by) = accepted::removed_by(conn)? {
        return Ok(GroupState::Removed {
            by: Some(by).filter(|name| !name.is_empty()),
        });
    }
    Ok(if is_grouped(conn, me)? {
        GroupState::Member
    } else {
        GroupState::Alone
    })
}

/// The devices that wait for the user's OK, as `me` shows them.
pub(crate) fn waiting_at(
    conn: &rusqlite::Connection,
    me: &str,
    own_name: &str,
    role: DeviceRole,
) -> Result<Vec<WaitingDevice>, StoreError> {
    let group = accepted::group(conn)?;
    let mut out = Vec::new();
    for w in accepted::waiting(conn)? {
        let can_approve =
            role == DeviceRole::Screen && introduced_by_another(conn, &w.mesh_id, w.role, me)?;
        let mut approve_on = Vec::new();
        if !can_approve {
            for d in &group {
                if d.mesh_id != me
                    && d.role == Some(DeviceRole::Screen)
                    && !d.name.is_empty()
                    && introduced_by_another(conn, &w.mesh_id, w.role, &d.mesh_id)?
                {
                    approve_on.push(d.name.clone());
                }
            }
        }
        let introduced_by = if w.introduced_by == me {
            own_name.to_owned()
        } else {
            group
                .iter()
                .find(|d| d.mesh_id == w.introduced_by)
                .map(|d| d.name.clone())
                .unwrap_or_default()
        };
        out.push(WaitingDevice {
            code: accepted::short_code(&w.mesh_id),
            id: w.mesh_id,
            name: w.name,
            has_screen: w.role == DeviceRole::Screen,
            introduced_by,
            can_approve,
            approve_on,
        });
    }
    Ok(out)
}

/// Whether an accepted device other than `me`, not removed, introduced the
/// key in this role.
fn introduced_by_another(
    conn: &rusqlite::Connection,
    key: &str,
    role: DeviceRole,
    me: &str,
) -> Result<bool, StoreError> {
    for record in proofs_about(conn, key)? {
        if record.kind == RecordKind::Introduce
            && record.role == role
            && record.signer != me
            && devices::standing(conn, &record.signer)? == Standing::Paired
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn sign(network: &dyn Network, record: Signed) -> Option<Signed> {
    let signed = network.sign(&record.message())?;
    Some(record.sign_with(&signed.certificate, &signed.signature))
}

/// Signs the introduction of a device this one paired with, once. If the
/// user pairs with it here and another device introduced it before, this is
/// the second device where the user said yes, so it signs that too.
fn introduce(
    ctx: &mut WriteCtx<'_>,
    network: &dyn Network,
    me: &str,
    them: &str,
    info: &JoinInfo,
    role: DeviceRole,
    by_user: bool,
) -> Result<(), StoreError> {
    let refused = StoreError::Refused("this device can't sign");
    // Paired again: it's offered again if it waits, and trusted if it's in.
    ctx.set_forgotten(them, false)?;
    // A device turned down while it waited starts a group of its own: it
    // belongs to that one.
    if !is_grouped(ctx.conn(), me)? {
        ctx.set_removed_by(None)?;
    }
    let own = proofs_about(ctx.conn(), them)?;
    let said = own
        .iter()
        .find(|r| r.kind == RecordKind::Introduce && r.signer == me)
        .map(|r| (r.role, r.name.clone()));
    let at = ctx.now_ms();
    let (their_role, name) = if let Some(said) = said {
        said
    } else {
        let record = Signed::new(RecordKind::Introduce, them, info.role, &info.name, me, at);
        let record = sign(network, record).ok_or(refused)?;
        ctx.record_signed(&record)?;
        // It hears whether it's in from here, maybe days later.
        ctx.set_to_tell(them, true)?;
        (record.role, record.name)
    };
    if by_user
        && role == DeviceRole::Screen
        && introduced_by_another(ctx.conn(), them, their_role, me)?
    {
        let record = Signed::new(RecordKind::Approve, them, their_role, &name, me, at);
        if let Some(record) = sign(network, record) {
            ctx.record_signed(&record)?;
        }
    }
    Ok(())
}

#[async_trait::async_trait]
impl JoinHandler for Joiner {
    async fn join(&self, from: DeviceId, info: JoinInfo) -> Result<JoinInfo, String> {
        match self.absorb(from, &info, false).await {
            Ok(()) => {}
            Err(JoinError::Refused(why)) => {
                // It hears now that it's out.
                self.told(from).await;
                // After the answer is out.
                let network = self.network.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    if !network.pinned().contains(&from) {
                        network.revoke(&from);
                    }
                });
                return Err(why.into());
            }
            Err(_) => return Err("the answer couldn't be stored".into()),
        }
        let answer = self
            .info_for(from, Some(&info))
            .await
            .map_err(|_| "the list of devices couldn't be read".to_owned())?;
        // Unpaired here while it asked. What this device says now (no group
        // any more, maybe) isn't for it: it would start one with this
        // device. Asking again, it hears from the mesh how it stands. Read
        // after the answer: an unpair drops the key before it's stored.
        if !self.network.waiting().contains(&from) && !self.network.pinned().contains(&from) {
            return Err("this device doesn't know the other one any more".into());
        }
        if answer.accepts {
            self.told(from).await;
        }
        Ok(answer)
    }
}

impl Joiner {
    /// `device` has heard from this one whether it is in.
    async fn told(&self, device: DeviceId) {
        let device = device.to_hex();
        let _ = self
            .store
            .write(move |ctx| ctx.set_to_tell(&device, false))
            .await;
    }
}
