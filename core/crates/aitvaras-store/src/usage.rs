//! The last usage limits each agent CLI on this device reported. Local:
//! another device's CLI may be signed in to another account.

use aitvaras_model::UsageLimits;
use rusqlite::{Connection, OptionalExtension, params};

use crate::error::StoreError;
use crate::store::{Change, WriteCtx};

fn key(agent: &str) -> String {
    format!("usage.{agent}")
}

/// Empty when the agent reported none yet, or what is stored is from a
/// newer version and unreadable here.
pub fn limits(conn: &Connection, agent: &str) -> Result<UsageLimits, StoreError> {
    let stored: Option<Vec<u8>> = conn
        .query_row(
            "SELECT value FROM meta WHERE key = ?1",
            [key(agent)],
            |row| row.get(0),
        )
        .optional()?;
    Ok(stored
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default())
}

/// Keeps `newer` ([`UsageLimits::updated`]).
pub fn record(ctx: &mut WriteCtx<'_>, agent: &str, newer: UsageLimits) -> Result<(), StoreError> {
    let before = limits(ctx.conn(), agent)?;
    let after = before.clone().updated(newer, ctx.now_ms() / 1000);
    if after == before {
        return Ok(());
    }
    let bytes = serde_json::to_vec(&after).map_err(|e| StoreError::Corrupt(e.to_string()))?;
    ctx.conn().execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2) \
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        params![key(agent), bytes],
    )?;
    ctx.changed(Change::Usage);
    Ok(())
}
