//! What one peer has to send another so their op logs converge (D8).
//!
//! A peer summarizes what it holds as a version vector: for every author
//! device, the greatest timestamp in the exportable prefix from that author.
//! Another peer answers with every op it stores that is newer than that
//! entry (all ops of authors the vector doesn't name), in timestamp order.
//!
//! **Why that is enough although settings keep only the newest op per
//! field.** An op left out because it was superseded is superseded by a
//! newer op, which is either newer than the requester's entry for its
//! author (so it is sent) or not (so the requester already applied it, or
//! something newer still). Either way the requester's register ends at
//! least as new. Ops are sent in timestamp order, so a transfer that stops
//! part way leaves a prefix and the next pull continues from it.
//!
//! **During one sync the puller tracks the vector itself** ([`observe`]):
//! a superseded op is pruned, and a quarantined op is held separately from
//! the applied log. Advancing the in-flight vector keeps either from stalling
//! pagination. The durable vector and outbound batches advertise only the
//! applied log before each author's first quarantined op. Applying a later
//! op while an earlier one waits cannot hide the hole from a downstream peer.

use std::collections::HashMap;

use aitvaras_sync::{DeviceId, HybridClock, Timestamp};
use rusqlite::Connection;

use crate::error::StoreError;
use crate::ops::{Op, device_from, read_ops};
use crate::store::ClockHandle;

/// The newest exportable timestamp per author device.
pub type VersionVector = HashMap<DeviceId, Timestamp>;

/// This peer's version vector.
pub fn version_vector(conn: &Connection) -> Result<VersionVector, StoreError> {
    let mut statement = conn.prepare(
        "SELECT device, wall, MAX(counter) FROM exportable_ops
         WHERE (device, wall) IN (SELECT device, MAX(wall) FROM exportable_ops GROUP BY device)
         GROUP BY device, wall",
    )?;
    let rows = statement.query_map([], |row| {
        Ok((
            row.get::<_, Vec<u8>>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, u32>(2)?,
        ))
    })?;
    let mut vector = VersionVector::new();
    for row in rows {
        let (device, wall, counter) = row?;
        let bytes: [u8; 16] = device
            .as_slice()
            .try_into()
            .map_err(|_| StoreError::Corrupt("device is not 16 bytes".into()))?;
        let wall_ms =
            u64::try_from(wall).map_err(|_| StoreError::Corrupt("negative wall time".into()))?;
        let device = DeviceId(u128::from_be_bytes(bytes));
        vector.insert(
            device,
            Timestamp {
                wall_ms,
                counter,
                device,
            },
        );
    }
    Ok(vector)
}

/// The greatest stored wall time eligible for an HLC retry at `now_ms`.
pub(crate) fn sync_wall_limit(now_ms: u64) -> i64 {
    let allowed = now_ms.saturating_add(HybridClock::<ClockHandle>::DEFAULT_MAX_DRIFT_MS);
    i64::try_from(allowed).unwrap_or(i64::MAX)
}

/// Authors with at least one operation waiting for this peer's clock.
pub fn clock_off_devices(conn: &Connection) -> Result<Vec<DeviceId>, StoreError> {
    let mut statement =
        conn.prepare("SELECT DISTINCT device FROM quarantined_ops ORDER BY device")?;
    let rows = statement.query_map([], |row| row.get::<_, Vec<u8>>(0))?;
    rows.map(|row| Ok(DeviceId(device_from(&row?)?))).collect()
}

/// Ops the holder of `vector` lacks, oldest first, at most `limit`.
/// Returns them and whether more remain.
pub fn ops_missing(
    conn: &Connection,
    vector: &VersionVector,
    limit: usize,
) -> Result<(Vec<Op>, bool), StoreError> {
    // Settings keep one op per field, so the log stays small; a scan is
    // fine until history kinds grow (then: an index on device, wall).
    let mut missing = Vec::new();
    for op in read_ops(
        conn,
        "SELECT id, wall, counter, device, kind, entity, field, value FROM exportable_ops
         ORDER BY wall, counter, device",
        [],
    )? {
        let newer = vector.get(&op.ts.device).is_none_or(|seen| op.ts > *seen);
        if newer {
            if missing.len() == limit {
                return Ok((missing, true));
            }
            missing.push(op);
        }
    }
    Ok((missing, false))
}

/// Raises `vector` to cover `ops`, which the caller has received or sent in this sync.
pub fn observe(vector: &mut VersionVector, ops: &[Op]) {
    for op in ops {
        let seen = vector.entry(op.ts.device).or_insert(op.ts);
        if op.ts > *seen {
            *seen = op.ts;
        }
    }
}
