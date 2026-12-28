//! Which repositories agents may read with the user's own login (#686): the
//! project's remote as Aitvaras noted it, and the ones the user allowed in a
//! chat. Per device, never replicated.

use aitvaras_model::{ChatId, ProjectId};
use rusqlite::{Connection, OptionalExtension};

use crate::error::StoreError;
use crate::store::WriteCtx;

/// The noted remote of `project`: `None` when nobody looked yet, empty when
/// there was none.
pub fn remote(conn: &Connection, project: ProjectId) -> Result<Option<String>, StoreError> {
    Ok(conn
        .prepare_cached("SELECT address FROM project_remotes WHERE project = ?1")?
        .query_row([project.as_bytes().as_slice()], |row| row.get(0))
        .optional()?)
}

/// Notes the remote before the first agent runs in the project. What was
/// noted before stays: an agent may have changed the remote since.
pub fn note(ctx: &mut WriteCtx<'_>, project: ProjectId, address: &str) -> Result<(), StoreError> {
    ctx.conn().execute(
        "INSERT OR IGNORE INTO project_remotes (project, address) VALUES (?1, ?2)",
        rusqlite::params![project.as_bytes().as_slice(), address],
    )?;
    Ok(())
}

/// The user said that this is the project's remote.
pub fn confirm(
    ctx: &mut WriteCtx<'_>,
    project: ProjectId,
    address: &str,
) -> Result<(), StoreError> {
    ctx.conn().execute(
        "INSERT INTO project_remotes (project, address) VALUES (?1, ?2) \
         ON CONFLICT (project) DO UPDATE SET address = excluded.address",
        rusqlite::params![project.as_bytes().as_slice(), address],
    )?;
    Ok(())
}

/// Whether the user allowed `repository` in `chat`.
pub fn is_allowed(conn: &Connection, chat: ChatId, repository: &str) -> Result<bool, StoreError> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM chat_repositories WHERE chat = ?1 AND repository = ?2)",
        rusqlite::params![chat.as_bytes().as_slice(), repository],
        |row| row.get(0),
    )?)
}

pub fn allow(ctx: &mut WriteCtx<'_>, chat: ChatId, repository: &str) -> Result<(), StoreError> {
    ctx.conn().execute(
        "INSERT OR IGNORE INTO chat_repositories (chat, repository) VALUES (?1, ?2)",
        rusqlite::params![chat.as_bytes().as_slice(), repository],
    )?;
    Ok(())
}
