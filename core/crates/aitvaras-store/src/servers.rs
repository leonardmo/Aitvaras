//! The servers a chat may work on after the user's yes (D39). Per device,
//! never replicated. No other chat gets them: a fork, a subchat and a moved
//! chat start with none.

use aitvaras_model::ChatId;
use rusqlite::{Connection, OptionalExtension};

use crate::error::StoreError;
use crate::store::{Change, WriteCtx};

/// One server a chat may work on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Area {
    pub server: String,
    /// What the yes is bound to, as the chat layer writes it.
    pub place: String,
    /// Whether it may change anything there, or only look.
    pub changes: bool,
}

fn area(row: &rusqlite::Row<'_>) -> rusqlite::Result<Area> {
    Ok(Area {
        server: row.get(0)?,
        place: row.get(1)?,
        changes: row.get(2)?,
    })
}

/// All of `chat`'s, by name.
pub fn list(conn: &Connection, chat: ChatId) -> Result<Vec<Area>, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT server, place, changes FROM chat_servers WHERE chat = ?1 ORDER BY server",
    )?;
    let rows = statement.query_map([chat.as_bytes().as_slice()], area)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub fn get(conn: &Connection, chat: ChatId, server: &str) -> Result<Option<Area>, StoreError> {
    Ok(conn
        .prepare_cached(
            "SELECT server, place, changes FROM chat_servers WHERE chat = ?1 AND server = ?2",
        )?
        .query_row(rusqlite::params![chat.as_bytes().as_slice(), server], area)
        .optional()?)
}

/// The user's yes. A yes to only looking never takes back a wider one for
/// the same place; for another place it starts anew. An archived or
/// leaving chat gets none.
pub fn allow(ctx: &mut WriteCtx<'_>, chat: ChatId, area: &Area) -> Result<(), StoreError> {
    let count = ctx.conn().execute(
        "INSERT INTO chat_servers (chat, server, place, changes)
         SELECT id, ?2, ?3, ?4 FROM chats
         WHERE id = ?1 AND NOT archived AND arriving IS NULL AND status != 'moving'
         ON CONFLICT (chat, server) DO UPDATE SET
             changes = CASE WHEN place = excluded.place
                            THEN max(changes, excluded.changes)
                            ELSE excluded.changes END,
             place = excluded.place",
        rusqlite::params![
            chat.as_bytes().as_slice(),
            area.server,
            area.place,
            area.changes
        ],
    )?;
    if count == 0 {
        return Err(StoreError::NotFound("editable chat"));
    }
    changed(ctx, chat);
    Ok(())
}

/// Ends one. Whether there was one.
pub fn end(ctx: &mut WriteCtx<'_>, chat: ChatId, server: &str) -> Result<bool, StoreError> {
    let count = ctx.conn().execute(
        "DELETE FROM chat_servers WHERE chat = ?1 AND server = ?2",
        rusqlite::params![chat.as_bytes().as_slice(), server],
    )?;
    if count > 0 {
        changed(ctx, chat);
    }
    Ok(count > 0)
}

/// Ends all of a chat's.
pub(crate) fn end_all(ctx: &mut WriteCtx<'_>, chat: ChatId) -> Result<(), StoreError> {
    ctx.conn().execute(
        "DELETE FROM chat_servers WHERE chat = ?1",
        [chat.as_bytes().as_slice()],
    )?;
    Ok(())
}

fn changed(ctx: &mut WriteCtx<'_>, chat: ChatId) {
    ctx.changed(Change::Chats);
    ctx.changed(Change::Chat(chat));
}
