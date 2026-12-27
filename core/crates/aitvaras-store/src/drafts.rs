//! Messages the user hasn't sent yet (chat.md, "Drafts"): one per chat, and
//! one per project for a chat not started yet. This device's own; a chat
//! may run on another device and still have its draft here.

use aitvaras_model::{ChatId, ProjectId};
use rusqlite::{Connection, params};
use uuid::Uuid;

use crate::error::StoreError;
use crate::ops::get_project;
use crate::store::WriteCtx;

/// Whose message field a draft is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Place {
    Chat(ChatId),
    /// A new chat in this project.
    NewChat(ProjectId),
    /// A new subchat of this chat.
    NewSubchat(ChatId),
}

impl Place {
    fn key(&self) -> (&'static str, Uuid) {
        match self {
            Place::Chat(chat) => ("chat", chat.0),
            Place::NewChat(project) => ("project", project.0),
            Place::NewSubchat(parent) => ("subchat", parent.0),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Draft {
    pub place: Place,
    pub text: String,
    /// Staged attachments.
    pub attachments: Vec<Uuid>,
    /// Where and on what a new chat should run, as the user picked it (JSON).
    pub pick: Option<String>,
}

/// Without the text: it's the user's, and never belongs in a log.
impl std::fmt::Debug for Draft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Draft")
            .field("place", &self.place)
            .field("attachments", &self.attachments.len())
            .finish_non_exhaustive()
    }
}

/// Every draft of this device.
pub fn list(conn: &Connection) -> Result<Vec<Draft>, StoreError> {
    let mut statement = conn
        .prepare_cached("SELECT kind, id, text, attachments, pick FROM drafts ORDER BY kind, id")?;
    let mut rows = statement.query([])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let kind: String = row.get(0)?;
        let Ok(id) = Uuid::from_slice(&row.get::<_, Vec<u8>>(1)?) else {
            continue;
        };
        out.push(Draft {
            place: match kind.as_str() {
                "chat" => Place::Chat(ChatId(id)),
                "subchat" => Place::NewSubchat(ChatId(id)),
                _ => Place::NewChat(ProjectId(id)),
            },
            text: row.get(2)?,
            attachments: serde_json::from_str(&row.get::<_, String>(3)?).unwrap_or_default(),
            pick: row.get(4)?,
        });
    }
    Ok(out)
}

/// Keeps the draft. One without anything to send is removed, and one for a
/// chat or project that is gone isn't kept: a save can come after the
/// deletion. Returns whether the chat or project is still there.
pub fn save(ctx: &mut WriteCtx<'_>, draft: &Draft) -> Result<bool, StoreError> {
    let gone = is_gone(ctx.conn(), draft.place)?;
    if gone || draft.text.trim().is_empty() && draft.attachments.is_empty() {
        forget(ctx, draft.place)?;
        return Ok(!gone);
    }
    let (kind, id) = draft.place.key();
    let now = ctx.now_ms() as i64;
    ctx.conn().execute(
        "INSERT INTO drafts (kind, id, text, attachments, updated_ms, pick) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
         ON CONFLICT (kind, id) DO UPDATE SET text = excluded.text, \
         attachments = excluded.attachments, updated_ms = excluded.updated_ms, \
         pick = excluded.pick",
        params![
            kind,
            id.as_bytes().as_slice(),
            draft.text,
            serde_json::to_string(&draft.attachments)?,
            now,
            draft.pick
        ],
    )?;
    Ok(true)
}

/// Removes the draft. Returns its staged attachments, for the caller to
/// remove.
pub fn forget(ctx: &mut WriteCtx<'_>, place: Place) -> Result<Vec<Uuid>, StoreError> {
    let (kind, id) = place.key();
    let mut statement = ctx
        .conn()
        .prepare_cached("DELETE FROM drafts WHERE kind = ?1 AND id = ?2 RETURNING attachments")?;
    let mut rows = statement.query(params![kind, id.as_bytes().as_slice()])?;
    let mut files = Vec::new();
    while let Some(row) = rows.next()? {
        files.extend(
            serde_json::from_str::<Vec<Uuid>>(&row.get::<_, String>(0)?).unwrap_or_default(),
        );
    }
    Ok(files)
}

/// [`forget`] for all that isn't sent yet in a chat: its own message and its
/// next subchat's.
pub fn forget_chat(ctx: &mut WriteCtx<'_>, chat: ChatId) -> Result<Vec<Uuid>, StoreError> {
    let mut files = forget(ctx, Place::Chat(chat))?;
    files.extend(forget(ctx, Place::NewSubchat(chat))?);
    Ok(files)
}

/// Removes the chat's drafts if the chat is known to be deleted. Returns
/// their staged attachments, for the caller to remove.
pub fn forget_deleted(ctx: &mut WriteCtx<'_>, chat: ChatId) -> Result<Vec<Uuid>, StoreError> {
    if is_gone(ctx.conn(), Place::Chat(chat))? {
        forget_chat(ctx, chat)
    } else {
        Ok(Vec::new())
    }
}

/// Whether a chat or project with a draft was deleted, here or on another
/// device.
pub fn any_gone(conn: &Connection) -> Result<bool, StoreError> {
    for draft in list(conn)? {
        if is_gone(conn, draft.place)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Removes the drafts of deleted chats and projects. Returns their staged
/// attachments, for the caller to remove.
pub fn prune(ctx: &mut WriteCtx<'_>) -> Result<Vec<Uuid>, StoreError> {
    let mut files = Vec::new();
    for draft in list(ctx.conn())? {
        if is_gone(ctx.conn(), draft.place)? {
            files.extend(forget(ctx, draft.place)?);
        }
    }
    Ok(files)
}

/// Known to be deleted. A chat this device knows nothing about may run on
/// a device that keeps no copies here.
fn is_gone(conn: &Connection, place: Place) -> Result<bool, StoreError> {
    match place {
        Place::Chat(chat) | Place::NewSubchat(chat) => Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM chat_tombstones WHERE id = ?1) \
             AND NOT EXISTS(SELECT 1 FROM chats WHERE id = ?1) \
             AND NOT EXISTS(SELECT 1 FROM mirrors WHERE id = ?1)",
            [chat.as_bytes().as_slice()],
            |row| row.get(0),
        )?),
        Place::NewChat(ProjectId::GENERAL) => Ok(false),
        Place::NewChat(project) => Ok(get_project(conn, project)?.is_none()),
    }
}
