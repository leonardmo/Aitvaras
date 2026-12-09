//! The chat worktree registry (#204): which chat works in which worktree
//! on this device, and where a project's worktrees go. Per device, never
//! replicated. Git's own state wins over this registry; the chat layer
//! compares the two and marks what disagrees.

use aitvaras_model::{ChatId, ProjectId};
use rusqlite::{Connection, OptionalExtension, params};

use crate::error::StoreError;
use crate::store::{Change, WriteCtx};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreeRecord {
    pub chat: ChatId,
    /// The main checkout's folder.
    pub repo: String,
    pub path: String,
    pub branch: String,
    /// The commit the branch started from.
    pub base: String,
    /// The branch that commit was on, if any.
    pub base_branch: Option<String>,
    /// Git no longer lists the worktree.
    pub gone: bool,
    pub created_ms: u64,
}

const COLUMNS: &str = "chat, repo, path, branch, base, base_branch, gone, created_ms";

fn record(row: &rusqlite::Row<'_>) -> Result<WorktreeRecord, StoreError> {
    let chat: Vec<u8> = row.get(0)?;
    Ok(WorktreeRecord {
        chat: ChatId::from_slice(&chat)
            .ok_or_else(|| StoreError::Corrupt("worktree chat".into()))?,
        repo: row.get(1)?,
        path: row.get(2)?,
        branch: row.get(3)?,
        base: row.get(4)?,
        base_branch: row.get(5)?,
        gone: row.get::<_, i64>(6)? != 0,
        created_ms: row.get::<_, i64>(7)? as u64,
    })
}

/// Registers a chat's worktree. A chat has at most one: a second is
/// refused, and so is a path another chat has.
pub fn insert(ctx: &mut WriteCtx<'_>, worktree: &WorktreeRecord) -> Result<(), StoreError> {
    if get(ctx.conn(), worktree.chat)?.is_some() {
        return Err(StoreError::Invalid(
            "the chat already has a worktree".into(),
        ));
    }
    let now = ctx.now_ms();
    ctx.conn().execute(
        &format!("INSERT INTO chat_worktrees ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7)"),
        params![
            worktree.chat.as_bytes().as_slice(),
            worktree.repo,
            worktree.path,
            worktree.branch,
            worktree.base,
            worktree.base_branch,
            now as i64,
        ],
    )?;
    ctx.changed(Change::Chats);
    Ok(())
}

pub fn get(conn: &Connection, chat: ChatId) -> Result<Option<WorktreeRecord>, StoreError> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM chat_worktrees WHERE chat = ?1"
    ))?;
    let mut rows = statement.query(params![chat.as_bytes().as_slice()])?;
    match rows.next()? {
        Some(row) => Ok(Some(record(row)?)),
        None => Ok(None),
    }
}

/// Every registered worktree, oldest first.
pub fn list(conn: &Connection) -> Result<Vec<WorktreeRecord>, StoreError> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM chat_worktrees ORDER BY created_ms, chat"
    ))?;
    let mut rows = statement.query([])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(record(row)?);
    }
    Ok(out)
}

/// The worktrees of one main checkout.
pub fn for_repo(conn: &Connection, repo: &str) -> Result<Vec<WorktreeRecord>, StoreError> {
    Ok(list(conn)?.into_iter().filter(|w| w.repo == repo).collect())
}

/// Marks a worktree gone (git no longer lists it) or back.
pub fn set_gone(ctx: &mut WriteCtx<'_>, chat: ChatId, gone: bool) -> Result<bool, StoreError> {
    let changed = ctx.conn().execute(
        "UPDATE chat_worktrees SET gone = ?2 WHERE chat = ?1 AND gone != ?2",
        params![chat.as_bytes().as_slice(), i64::from(gone)],
    )?;
    if changed > 0 {
        ctx.changed(Change::Chats);
    }
    Ok(changed > 0)
}

/// The chat's worktree now has `path` (recreated somewhere else) and is
/// there again.
pub fn set_path(ctx: &mut WriteCtx<'_>, chat: ChatId, path: &str) -> Result<(), StoreError> {
    ctx.conn().execute(
        "UPDATE chat_worktrees SET path = ?2, gone = 0 WHERE chat = ?1",
        params![chat.as_bytes().as_slice(), path],
    )?;
    ctx.changed(Change::Chats);
    Ok(())
}

/// Forgets the chat's worktree (removed, or the chat moved away).
pub fn remove(ctx: &mut WriteCtx<'_>, chat: ChatId) -> Result<bool, StoreError> {
    let removed = ctx.conn().execute(
        "DELETE FROM chat_worktrees WHERE chat = ?1",
        params![chat.as_bytes().as_slice()],
    )?;
    if removed > 0 {
        ctx.changed(Change::Chats);
    }
    Ok(removed > 0)
}

/// Where the project's worktrees go on this device, if the user chose a
/// place.
pub fn root(conn: &Connection, project: ProjectId) -> Result<Option<String>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT path FROM project_worktree_roots WHERE project = ?1",
            params![project.as_bytes().as_slice()],
            |row| row.get(0),
        )
        .optional()?)
}

/// Sets (or with `None`, resets to the default) where the project's
/// worktrees go.
pub fn set_root(
    ctx: &mut WriteCtx<'_>,
    project: ProjectId,
    path: Option<&str>,
) -> Result<(), StoreError> {
    match path {
        Some(path) => ctx.conn().execute(
            "INSERT INTO project_worktree_roots (project, path) VALUES (?1, ?2) \
             ON CONFLICT (project) DO UPDATE SET path = excluded.path",
            params![project.as_bytes().as_slice(), path],
        )?,
        None => ctx.conn().execute(
            "DELETE FROM project_worktree_roots WHERE project = ?1",
            params![project.as_bytes().as_slice()],
        )?,
    };
    ctx.changed(Change::Projects);
    Ok(())
}

/// The user accepted git's state after a branch was switched or rebased
/// by hand: the registry follows it.
pub fn update_branch(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    branch: &str,
    base: &str,
) -> Result<(), StoreError> {
    let changed = ctx.conn().execute(
        "UPDATE chat_worktrees SET branch = ?2, base = ?3 WHERE chat = ?1",
        params![chat.as_bytes().as_slice(), branch, base],
    )?;
    if changed == 0 {
        return Err(StoreError::NotFound("worktree"));
    }
    ctx.changed(Change::Chats);
    Ok(())
}
