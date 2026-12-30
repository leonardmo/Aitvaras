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
/// A post an agent made on GitHub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Post {
    /// An hour before it started, as GitHub writes times: nothing older is
    /// this post, also when the clocks differ.
    pub not_before: String,
    /// `None`: nobody knows whether it arrived.
    pub address: Option<String>,
}

/// The same post from `chat`, if one started at or after `since_ms`.
pub fn posted(
    conn: &Connection,
    chat: ChatId,
    post: &str,
    since_ms: u64,
) -> Result<Option<Post>, StoreError> {
    let since = i64::try_from(since_ms).unwrap_or(i64::MAX);
    Ok(conn
        .prepare_cached(
            "SELECT strftime('%Y-%m-%dT%H:%M:%SZ', started_ms / 1000 - 3600, 'unixepoch'), \
             address FROM github_posts \
             WHERE chat = ?1 AND post = ?2 AND started_ms >= ?3",
        )?
        .query_row(
            rusqlite::params![chat.as_bytes().as_slice(), post, since],
            |row| {
                Ok(Post {
                    not_before: row.get(0)?,
                    address: row.get(1)?,
                })
            },
        )
        .optional()?)
}

/// Before it is sent: it may arrive although no answer comes.
pub fn post_started(ctx: &mut WriteCtx<'_>, chat: ChatId, post: &str) -> Result<(), StoreError> {
    let now = i64::try_from(ctx.now_ms()).unwrap_or(i64::MAX);
    ctx.conn().execute(
        "INSERT OR REPLACE INTO github_posts (chat, post, started_ms) VALUES (?1, ?2, ?3)",
        rusqlite::params![chat.as_bytes().as_slice(), post, now],
    )?;
    Ok(())
}

/// How it ended: its address, or `None` when it certainly didn't arrive.
pub fn post_ended(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    post: &str,
    address: Option<&str>,
) -> Result<(), StoreError> {
    let sql = match address {
        Some(_) => "UPDATE github_posts SET address = ?3 WHERE chat = ?1 AND post = ?2",
        None => "DELETE FROM github_posts WHERE chat = ?1 AND post = ?2 AND ?3 IS NULL",
    };
    ctx.conn().execute(
        sql,
        rusqlite::params![chat.as_bytes().as_slice(), post, address],
    )?;
    Ok(())
}
