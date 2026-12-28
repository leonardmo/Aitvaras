//! The models each agent CLI on this device offers (#282), as reported by
//! the CLI, with the version they came from. Stored as the chat layer's
//! JSON; this device only, never synced.

use rusqlite::{OptionalExtension, params};

use crate::error::StoreError;
use crate::store::{Change, WriteCtx};

/// One agent's stored list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentModels {
    pub version: String,
    pub models: String,
    pub updated_ms: u64,
    /// Why the last read failed; empty when it worked. The list is then the
    /// one from before, empty when there never was one.
    pub problem: String,
    /// The CLI's version at the last read, when that failed; `version` stays
    /// that of the list.
    pub tried: String,
}

/// A removed account lists nothing: a read that was under way when it was
/// removed must not bring its list back.
fn removed(ctx: &WriteCtx<'_>, agent: &str) -> Result<bool, StoreError> {
    Ok(crate::accounts::get(ctx.conn(), agent)?.is_some_and(|account| account.removed))
}

pub fn save(
    ctx: &mut WriteCtx<'_>,
    agent: &str,
    version: &str,
    models: &str,
) -> Result<(), StoreError> {
    if removed(ctx, agent)? {
        return Ok(());
    }
    let now = ctx.now_ms();
    let stored = get(ctx.conn(), agent)?;
    // A chat may have a newer model to offer now (#637).
    if stored.as_ref().is_none_or(|stored| stored.models != models) {
        ctx.changed(Change::Chats);
    }
    if stored.is_none_or(|stored| {
        stored.models != models || stored.version != version || !stored.problem.is_empty()
    }) {
        ctx.changed(Change::Agents);
    }
    ctx.conn().execute(
        "INSERT INTO agent_models (agent, version, models, updated_ms) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT (agent) DO UPDATE SET version = excluded.version, models = excluded.models, \
         updated_ms = excluded.updated_ms, problem = '', tried = ''",
        params![agent, version, models, now as i64],
    )?;
    Ok(())
}

/// Keeps why a read failed. The list and its version stay, so the next read
/// tries again. Only the first failure is announced: the announcement starts
/// a read, and a reason that differs each time (a temporary folder's name)
/// would keep the CLI starting. `tried` is the CLI's version at this read.
pub fn failed(
    ctx: &mut WriteCtx<'_>,
    agent: &str,
    problem: &str,
    tried: Option<&str>,
) -> Result<(), StoreError> {
    if removed(ctx, agent)? {
        return Ok(());
    }
    let tried = tried.unwrap_or_default();
    let known = get(ctx.conn(), agent)?
        .is_some_and(|stored| !stored.problem.is_empty() && stored.tried == tried);
    let now = ctx.now_ms();
    ctx.conn().execute(
        "INSERT INTO agent_models (agent, version, models, updated_ms, problem, tried) \
         VALUES (?1, '', '[]', ?2, ?3, ?4) \
         ON CONFLICT (agent) DO UPDATE SET problem = excluded.problem, \
         tried = excluded.tried",
        params![agent, now as i64, problem, tried],
    )?;
    if !known {
        ctx.changed(Change::Agents);
    }
    Ok(())
}

/// Whether the user already saw that `agent`'s CLI limits them on `device`
/// in this version (#637).
pub fn limit_seen(
    conn: &rusqlite::Connection,
    device: &str,
    agent: &str,
    version: &str,
) -> Result<bool, StoreError> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM agent_limits_seen \
         WHERE device = ?1 AND agent = ?2 AND version = ?3)",
        [device, agent, version],
        |row| row.get(0),
    )?)
}

pub fn set_limit_seen(
    ctx: &mut WriteCtx<'_>,
    device: &str,
    agent: &str,
    version: &str,
) -> Result<(), StoreError> {
    ctx.conn().execute(
        "INSERT OR IGNORE INTO agent_limits_seen (device, agent, version) VALUES (?1, ?2, ?3)",
        [device, agent, version],
    )?;
    Ok(())
}

/// Forgets every reason: the lists are about to be read again, which
/// [`Change::Agents`] starts. `false` when there was none.
pub fn try_again(ctx: &mut WriteCtx<'_>) -> Result<bool, StoreError> {
    let cleared = ctx.conn().execute(
        "UPDATE agent_models SET problem = '' WHERE problem != ''",
        [],
    )? > 0;
    if cleared {
        ctx.changed(Change::Agents);
    }
    Ok(cleared)
}

/// The account was signed in: what its CLI said before is old, also a list it
/// gave while signed out, and what a read says that is still under way
/// ([`is_from`]). The list stays until the next read, which
/// [`Change::Agents`] starts.
pub fn signed_in(ctx: &mut WriteCtx<'_>, agent: &str) -> Result<(), StoreError> {
    if removed(ctx, agent)? {
        return Ok(());
    }
    // No CLI has this version, so the next read asks.
    let version = format!("{BEFORE}{}", ctx.ids().new_uuid());
    let now = ctx.now_ms();
    ctx.conn().execute(
        "INSERT INTO agent_models (agent, version, models, updated_ms) VALUES (?1, ?2, '[]', ?3) \
         ON CONFLICT (agent) DO UPDATE SET version = excluded.version, problem = '', \
         tried = ''",
        params![agent, version, now as i64],
    )?;
    ctx.changed(Change::Agents);
    Ok(())
}

/// Starts the version of a list from before a sign-in.
const BEFORE: &str = "before ";

impl AgentModels {
    /// The CLI's version at the last read; none since a sign-in.
    pub fn cli_version(&self) -> Option<&str> {
        if !self.tried.is_empty() {
            return Some(&self.tried);
        }
        self.list_version()
    }

    /// The version the list came from.
    pub fn list_version(&self) -> Option<&str> {
        let version = self.version.as_str();
        (!version.is_empty() && !version.starts_with(BEFORE)).then_some(version)
    }
}

/// Whether what a read says still counts: `started` is what was stored when
/// it began, and the account wasn't signed in since.
pub fn is_from(
    conn: &rusqlite::Connection,
    agent: &str,
    started: Option<&AgentModels>,
) -> Result<bool, StoreError> {
    let version = |stored: Option<&AgentModels>| stored.map(|stored| stored.version.clone());
    Ok(version(get(conn, agent)?.as_ref()) == version(started))
}

pub fn get(conn: &rusqlite::Connection, agent: &str) -> Result<Option<AgentModels>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT version, models, updated_ms, problem, tried FROM agent_models WHERE agent = ?1",
            [agent],
            |row| {
                Ok(AgentModels {
                    version: row.get(0)?,
                    models: row.get(1)?,
                    updated_ms: row.get::<_, i64>(2)? as u64,
                    problem: row.get(3)?,
                    tried: row.get(4)?,
                })
            },
        )
        .optional()?)
}
