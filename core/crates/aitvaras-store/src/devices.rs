//! The user's devices, replicated in the op log (D9): when each was
//! paired and removed, by mesh ID. Every device learns of every other
//! one this way, also of devices it never met, so it can tell whether a
//! chat mirror's owner is one of the user's devices that wasn't removed
//! (devices-and-sync.md, "Mirrors").
//!
//! A device counts once it was recorded as paired, and never again once
//! any device recorded its removal: a removed key stays removed, whatever
//! is recorded after, so a removed device can't put itself back through a
//! device that still trusts it. Pairing it again takes a new device key.
//! Pairing records both devices; removing one records it. A device
//! recorded only at startup, from before this list existed, counts the
//! same way.
//!
//! The records travel as [`EntityKind::ToolMark`] ops, told apart by their
//! fields: devices on protocol 1.3 refuse a batch with a kind they don't
//! know, and keep and pass on fields they don't know.

use rusqlite::{Connection, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::error::StoreError;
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
