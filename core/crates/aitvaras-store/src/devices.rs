//! The user's devices, replicated in the op log (D9): when each was
//! paired and removed, by mesh ID. Every device learns of every other
//! one this way, also of devices it never met, so it can tell whether a
//! chat mirror's owner is one of the user's devices that wasn't removed
//! (devices-and-sync.md, "Mirrors").
//!
//! A device counts once it was recorded as paired, and never again once
//! any device recorded its removal: a removed key stays removed, whatever
//! is recorded after, so a removed device can't put itself back through a
//! device that still trusts it. It comes back as a new device, with a new
//! key ([`replace_key`]); its removed key's record then names the new one, so
//! settings that name the old key mean the new one ([`successor`]).
//! Pairing records both devices; removing one records it. A device
//! recorded only at startup, from before this list existed, counts the
//! same way.
//!
//! Every device that counts is trusted by every other one ([`paired`]):
//! pairing a device with any of the user's devices pins it everywhere
//! (D9). A device that listens records where it can be reached
//! ([`WriteCtx::record_addrs`]), so the others can reach it directly, also
//! while the server is down.
//!
//! The records travel as [`EntityKind::ToolMark`] ops, told apart by their
//! fields: devices on protocol 1.3 refuse a batch with a kind they don't
//! know, and keep and pass on fields they don't know.

use std::net::{IpAddr, SocketAddr};

use aitvaras_model::ChatId;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::error::StoreError;
use crate::mirrors;
use crate::moves;
use crate::ops::{EntityKind, field};
use crate::store::WriteCtx;

/// Where a device stands in the user's group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    /// No device of the user's has recorded it.
    Unknown,
    Paired,
    /// Removed after it was last paired.
    Removed,
}

/// The entity ID of the device with this mesh ID (hex), the same on every
/// device so records of it merge.
fn entity(mesh_id: &str) -> Uuid {
    let mut hasher = Sha256::new();
    hasher.update(b"aitvaras/device\0");
    hasher.update(mesh_id.to_ascii_lowercase().as_bytes());
    let digest = hasher.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    uuid::Builder::from_custom_bytes(bytes).into_uuid()
}

/// Whether the device was recorded as paired (or known at startup), and
/// whether as removed.
fn fields(conn: &Connection, mesh_id: &str) -> Result<(bool, bool), StoreError> {
    let mut statement =
        conn.prepare_cached("SELECT field FROM registers WHERE kind = 'toolMark' AND entity = ?1")?;
    let mut rows = statement.query(params![entity(mesh_id).as_bytes().as_slice()])?;
    let (mut paired, mut removed) = (false, false);
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        match name.as_str() {
            field::PAIRED_MS | field::KNOWN => paired = true,
            field::REVOKED_MS => removed = true,
            _ => {}
        }
    }
    Ok((paired, removed))
}

/// Where the device with this mesh ID (hex) stands.
pub fn standing(conn: &Connection, mesh_id: &str) -> Result<Standing, StoreError> {
    Ok(match fields(conn, mesh_id)? {
        (_, true) => Standing::Removed,
        (true, false) => Standing::Paired,
        (false, false) => Standing::Unknown,
    })
}

/// Every removed device, by mesh ID.
pub fn removed(conn: &Connection) -> Result<Vec<String>, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT r.entity, m.value FROM registers r \
         JOIN registers m ON m.kind = r.kind AND m.entity = r.entity AND m.field = ?2 \
         WHERE r.kind = 'toolMark' AND r.field = ?1",
    )?;
    let mut rows = statement.query(params![field::REVOKED_MS, field::MESH_ID])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let (id, value): (Vec<u8>, String) = (row.get(0)?, row.get(1)?);
        let mesh_id: String = serde_json::from_str(&value).unwrap_or_default();
        // The record's ID comes from the mesh ID; one that names another
        // device says nothing about either.
        if entity(&mesh_id).as_bytes().as_slice() == id {
            out.push(mesh_id);
        }
    }
    Ok(out)
}

/// Every removed device, by mesh ID, with those of `trusted` (mesh IDs,
/// hex) that were removed. A record's name can be overwritten by any
/// device that syncs, also by the removed one through a device that
/// hasn't heard of it, and then [`removed`] can't tell whose it is. The
/// record's ID can't be changed, so the keys a device trusts are looked
/// up by it. Whoever decides what to trust uses this one.
pub fn removed_with(conn: &Connection, trusted: &[String]) -> Result<Vec<String>, StoreError> {
    let mut out = removed(conn)?;
    for mesh_id in trusted {
        if !out.contains(mesh_id) && standing(conn, mesh_id)? == Standing::Removed {
            out.push(mesh_id.clone());
        }
    }
    Ok(out)
}

/// Every device that counts, by mesh ID (hex, lowercase): recorded as
/// paired or known at startup, and never removed. This device too.
pub fn paired(conn: &Connection) -> Result<Vec<String>, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT entity, value FROM registers WHERE kind = 'toolMark' AND field = ?1",
    )?;
    let mut rows = statement.query(params![field::MESH_ID])?;
    let mut named = Vec::new();
    while let Some(row) = rows.next()? {
        let (id, value): (Vec<u8>, String) = (row.get(0)?, row.get(1)?);
        let Ok(mesh_id) = serde_json::from_str::<String>(&value) else {
            continue;
        };
        // Same check as in `removed`: a record must be about its own key,
        // and a key is 32 bytes of hex.
        if mesh_id.len() == 64
            && mesh_id.bytes().all(|b| b.is_ascii_hexdigit())
            && entity(&mesh_id).as_bytes().as_slice() == id
        {
            named.push(mesh_id.to_ascii_lowercase());
        }
    }
    drop(rows);
    let mut out = Vec::new();
    for mesh_id in named {
        if standing(conn, &mesh_id)? == Standing::Paired {
            out.push(mesh_id);
        }
    }
    out.sort();
    out.dedup();
    Ok(out)
}

/// The most addresses kept for one device.
pub const MAX_ADDRS: usize = 16;

/// Whether another device could reach `addr`: a port, and an address
/// that names one host. Loopback counts: a device that listens only there
/// is reached from its own host (another profile, a test).
fn usable(addr: &SocketAddr) -> bool {
    // An IPv4 address inside an IPv6 one is judged as what it is.
    let ip = addr.ip().to_canonical();
    let link_local = match ip {
        IpAddr::V4(v4) => v4.is_link_local() || v4.is_broadcast(),
        IpAddr::V6(v6) => (v6.segments()[0] & 0xffc0) == 0xfe80,
    };
    addr.port() != 0 && !ip.is_unspecified() && !ip.is_multicast() && !link_local
}

/// Where the device with this mesh ID said it can be reached, best first.
/// Anything that isn't a usable address is left out, and at most
/// [`MAX_ADDRS`] are kept. A paired device could name a wrong address for
/// another one; that only makes connecting fail, since the key is checked
/// in the handshake.
pub fn addresses(conn: &Connection, mesh_id: &str) -> Result<Vec<SocketAddr>, StoreError> {
    let value: Option<String> = conn
        .query_row(
            "SELECT value FROM registers WHERE kind = 'toolMark' AND entity = ?1 AND field = ?2",
            params![entity(mesh_id).as_bytes().as_slice(), field::ADDRS],
            |row| row.get(0),
        )
        .optional()?;
    let listed: Vec<Value> = value
        .and_then(|v| serde_json::from_str(&v).ok())
        .unwrap_or_default();
    let mut out: Vec<SocketAddr> = Vec::new();
    for item in listed {
        let Some(addr) = item
            .as_str()
            .filter(|s| s.len() <= 64)
            .and_then(|s| s.parse::<SocketAddr>().ok())
        else {
            continue;
        };
        if usable(&addr) && !out.contains(&addr) {
            out.push(addr);
            if out.len() == MAX_ADDRS {
                break;
            }
        }
    }
    Ok(out)
}

/// How many keys in a row are followed to the one in use.
const MAX_REPLACED: usize = 32;

/// The device that a setting naming `mesh_id` means: itself, or, once it
/// was removed and came back, the key it uses now, or used last when that
/// one was removed too. Only a removed key is
/// ever replaced, and only by one the user paired that wasn't removed, so
/// nothing recorded about a device in use redirects its settings.
pub fn successor(conn: &Connection, mesh_id: &str) -> Result<String, StoreError> {
    let mut at = mesh_id.to_owned();
    for _ in 0..MAX_REPLACED {
        match standing(conn, &at)? {
            Standing::Paired => return Ok(at),
            Standing::Unknown => break,
            Standing::Removed => {}
        }
        let next: Option<String> = conn
            .query_row(
                "SELECT value FROM registers WHERE kind = 'toolMark' AND entity = ?1 \
                 AND field = ?2",
                params![entity(&at).as_bytes().as_slice(), field::REPLACED_BY],
                |row| row.get(0),
            )
            .optional()?;
        match next.and_then(|value| serde_json::from_str(&value).ok()) {
            Some(next) => at = next,
            None => return Ok(at),
        }
    }
    Ok(mesh_id.to_owned())
}

/// The mesh ID (hex) of the key this device replaced its first one with,
/// if it did. Local: it says which of two stored keys counts.
pub fn key_in_use(conn: &Connection) -> Result<Option<String>, StoreError> {
    let value: Option<Vec<u8>> = conn
        .query_row("SELECT value FROM meta WHERE key = 'meshKey'", [], |row| {
            row.get(0)
        })
        .optional()?;
    Ok(value.and_then(|bytes| String::from_utf8(bytes).ok()))
}

/// This device goes on with the key `new` (mesh IDs, hex), in one
/// transaction: from its commit on, `new` is the key in use.
///
/// The old key is removed for good. `hand_over` gives the handovers, with
/// the old key's signed one to the new key, of a chat with these hops and
/// handovers; `None` leaves the chat as it is. Every chat and deletion of
/// this device's own gets one, as if it moved, so other devices' copies
/// follow the new key. Moves under way end like at a restart, and fully
/// received ones become chats of their own: their sources only know the
/// old key.
pub fn replace_key(
    ctx: &mut WriteCtx<'_>,
    old: &str,
    new: &str,
    hand_over: &mut dyn FnMut(ChatId, u32, &str) -> Option<String>,
) -> Result<(), StoreError> {
    moves::abort_offered(ctx)?;
    moves::request_all_recovery(ctx)?;
    mirrors::hand_over_own(ctx, hand_over)?;
    if standing(ctx.conn(), old)? != Standing::Removed {
        ctx.record_removed(old)?;
    }
    ctx.record_known(new)?;
    ctx.local_op(
        EntityKind::ToolMark,
        entity(old),
        field::REPLACED_BY,
        Value::from(new.to_ascii_lowercase()),
    )?;
    ctx.conn().execute(
        "INSERT INTO meta (key, value) VALUES ('meshKey', ?1) \
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        [new.to_ascii_lowercase().into_bytes()],
    )?;
    Ok(())
}

impl WriteCtx<'_> {
    /// Records that the device was paired now.
    pub fn record_paired(&mut self, mesh_id: &str) -> Result<(), StoreError> {
        let id = mesh_id.to_ascii_lowercase();
        let entity = entity(&id);
        let now = self.now_ms();
        self.local_op(
            EntityKind::ToolMark,
            entity,
            field::MESH_ID,
            Value::from(id),
        )?;
        self.local_op(
            EntityKind::ToolMark,
            entity,
            field::PAIRED_MS,
            Value::from(now),
        )?;
        Ok(())
    }

    /// Records that the device was removed now.
    pub fn record_removed(&mut self, mesh_id: &str) -> Result<(), StoreError> {
        let id = mesh_id.to_ascii_lowercase();
        let entity = entity(&id);
        let now = self.now_ms();
        self.local_op(
            EntityKind::ToolMark,
            entity,
            field::MESH_ID,
            Value::from(id),
        )?;
        self.local_op(
            EntityKind::ToolMark,
            entity,
            field::REVOKED_MS,
            Value::from(now),
        )?;
        Ok(())
    }

    /// Records where the device can be reached now, replacing what was
    /// recorded before; an empty list says it can't be reached. Only usable
    /// addresses are recorded. Returns whether anything changed.
    pub fn record_addrs(
        &mut self,
        mesh_id: &str,
        addrs: &[SocketAddr],
    ) -> Result<bool, StoreError> {
        let id = mesh_id.to_ascii_lowercase();
        let mut kept: Vec<SocketAddr> = Vec::new();
        for addr in addrs.iter().filter(|a| usable(a)) {
            if !kept.contains(addr) && kept.len() < MAX_ADDRS {
                kept.push(*addr);
            }
        }
        if addresses(self.conn(), &id)? == kept {
            let recorded: Option<i64> = self
                .conn()
                .query_row(
                    "SELECT 1 FROM registers WHERE kind = 'toolMark' AND entity = ?1 AND field = ?2",
                    params![entity(&id).as_bytes().as_slice(), field::ADDRS],
                    |row| row.get(0),
                )
                .optional()?;
            // Nothing recorded and nothing to say: no op either.
            if recorded.is_some() || kept.is_empty() {
                return Ok(false);
            }
        }
        let entity = entity(&id);
        self.local_op(
            EntityKind::ToolMark,
            entity,
            field::MESH_ID,
            Value::from(id),
        )?;
        self.local_op(
            EntityKind::ToolMark,
            entity,
            field::ADDRS,
            Value::from(kept.iter().map(ToString::to_string).collect::<Vec<_>>()),
        )?;
        Ok(true)
    }

    /// Records a device paired before devices were recorded, unless any
    /// record of it exists here. It's a field of its own, so it never
    /// replaces a pairing or removal recorded anywhere, even one that
    /// arrives later. Returns whether it wrote.
    pub fn record_known(&mut self, mesh_id: &str) -> Result<bool, StoreError> {
        let id = mesh_id.to_ascii_lowercase();
        if fields(self.conn(), &id)? != (false, false) {
            return Ok(false);
        }
        let entity = entity(&id);
        self.local_op(
            EntityKind::ToolMark,
            entity,
            field::MESH_ID,
            Value::from(id),
        )?;
        self.local_op(
            EntityKind::ToolMark,
            entity,
            field::KNOWN,
            Value::Bool(true),
        )?;
        Ok(true)
    }
}
