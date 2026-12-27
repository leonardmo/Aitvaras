//! The models each agent CLI on this device offers (#282), as reported by
//! the CLI, with the version they came from. Stored as the chat layer's
//! JSON; this device only, never synced.

use rusqlite::{OptionalExtension, params};

use crate::error::StoreError;
use crate::store::WriteCtx;

/// One agent's stored list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentModels {
    pub version: String,
    pub models: String,
    pub updated_ms: u64,
}

pub fn save(
    ctx: &mut WriteCtx<'_>,
    agent: &str,
    version: &str,
    models: &str,
) -> Result<(), StoreError> {
    let now = ctx.now_ms();
    // A chat may have a newer model to offer now (#637).
    if get(ctx.conn(), agent)?.is_none_or(|stored| stored.models != models) {
        ctx.changed(crate::store::Change::Chats);
    }
    ctx.conn().execute(
        "INSERT INTO agent_models (agent, version, models, updated_ms) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT (agent) DO UPDATE SET version = excluded.version, models = excluded.models, \
         updated_ms = excluded.updated_ms",
        params![agent, version, models, now as i64],
    )?;
    Ok(())
}

pub fn get(conn: &rusqlite::Connection, agent: &str) -> Result<Option<AgentModels>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT version, models, updated_ms FROM agent_models WHERE agent = ?1",
            [agent],
            |row| {
                Ok(AgentModels {
                    version: row.get(0)?,
                    models: row.get(1)?,
                    updated_ms: row.get::<_, i64>(2)? as u64,
                })
            },
        )
        .optional()?)
}
