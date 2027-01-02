//! Switching the agent in a running chat (#282, chat.md "Switching the
//! agent"). A backend is an agent (later with its account profile). The
//! chat's current one is `chats.ran`; the others are parked here with their
//! native session and how many transcript rows they had seen.

use aitvaras_model::ChatId;
use rusqlite::{Connection, OptionalExtension, params};

use crate::{Change, StoreError, WriteCtx, chats};

/// A backend the chat ran on before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Parked {
    pub backend: String,
    /// Its native session; `None` when it had none or it can't be resumed.
    pub session: Option<String>,
    /// Transcript rows it had seen.
    pub seen: u64,
}

/// The chat's parked backends, by name.
pub fn parked(conn: &Connection, chat: ChatId) -> Result<Vec<Parked>, StoreError> {
    let mut query = conn.prepare_cached(
        "SELECT backend, session, seen FROM chat_backends WHERE chat = ?1 ORDER BY backend",
    )?;
    let rows = query
        .query_map([chat.as_bytes().as_slice()], |row| {
            Ok(Parked {
                backend: row.get(0)?,
                session: row.get(1)?,
                seen: row.get::<_, i64>(2)?.max(0) as u64,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// One parked backend.
pub fn parked_one(
    conn: &Connection,
    chat: ChatId,
    backend: &str,
) -> Result<Option<Parked>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT backend, session, seen FROM chat_backends WHERE chat = ?1 AND backend = ?2",
            params![chat.as_bytes().as_slice(), backend],
            |row| {
                Ok(Parked {
                    backend: row.get(0)?,
                    session: row.get(1)?,
                    seen: row.get::<_, i64>(2)?.max(0) as u64,
                })
            },
        )
        .optional()?)
}

/// The user picked `agent` with `model` and `effort`. A different agent
/// switches at the chat's next turn; until then the chat's current backend
/// keeps its session. The project remembers the choice.
pub fn pick(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    agent: &str,
    model: &str,
    effort: &str,
) -> Result<(), StoreError> {
    let record = chats::get(ctx.conn(), chat)?.ok_or(StoreError::NotFound("chat"))?;
    if record.status == chats::ChatStatus::Moving {
        return Err(StoreError::Refused("the chat is moving"));
    }
    // The running agent keeps its model until the switch applies; picking
    // it again cancels the switch.
    ctx.conn().execute(
        "UPDATE chats SET \
           ran_model = CASE WHEN ran = '' OR ran = agent THEN model ELSE ran_model END, \
           ran_effort = CASE WHEN ran = '' OR ran = agent THEN effort ELSE ran_effort END, \
           ran = CASE WHEN ran = '' THEN agent ELSE ran END \
         WHERE id = ?1",
        params![chat.as_bytes().as_slice()],
    )?;
    ctx.conn().execute(
        "UPDATE chats SET agent = ?2 WHERE id = ?1",
        params![chat.as_bytes().as_slice(), agent],
    )?;
    // A running turn keeps its mode until it ends; the switch does it then.
    if !record.status.is_active() {
        chats::end_other_full_access(ctx, chat, agent)?;
    }
    chats::set_model(ctx, chat, model, effort, true)
}

/// Ends a Full access the waiting switch leaves behind, once the turn it was
/// for is over.
pub fn end_left_full_access(ctx: &mut WriteCtx<'_>, chat: ChatId) -> Result<(), StoreError> {
    let record = chats::get(ctx.conn(), chat)?.ok_or(StoreError::NotFound("chat"))?;
    if record.switch_pending() && !record.status.is_active() {
        chats::end_other_full_access(ctx, chat, &record.agent)?;
    }
    Ok(())
}

/// What [`apply`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    /// The backend the chat left.
    pub from: String,
    /// The new backend's native session to resume, if it had one.
    pub session: Option<String>,
}

/// Applies a pending switch at the start of a turn: parks the backend the
/// chat ran on with its session and what it saw, unparks the picked one,
/// and stores `catch_up` (the handover from `seen`, its rows already seen)
/// for the turn. Returns `None` when no switch was pending.
pub fn apply(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    seen: u64,
    catch_up: Option<&str>,
) -> Result<Option<Applied>, StoreError> {
    let record = chats::get(ctx.conn(), chat)?.ok_or(StoreError::NotFound("chat"))?;
    if !record.switch_pending() {
        return Ok(None);
    }
    let key = chat.as_bytes().as_slice();
    // A catch-up the leaving backend never acknowledged isn't seen.
    let from: Option<i64> = ctx.conn().query_row(
        "SELECT catch_up_from FROM chats WHERE id = ?1",
        [key],
        |row| row.get(0),
    )?;
    // Without a session it keeps nothing: back on it, it starts fresh on
    // the whole chat (a chat that arrived by Move and never ran here).
    let left_at = if record.session.is_none() {
        0
    } else {
        from.map_or(record.rows, |from| (from.max(0) as u64).min(record.rows))
    };
    ctx.conn().execute(
        "INSERT OR REPLACE INTO chat_backends (chat, backend, session, seen) VALUES (?1, ?2, ?3, ?4)",
        params![key, record.ran, record.session, left_at as i64],
    )?;
    let session = parked_one(ctx.conn(), chat, &record.agent)?.and_then(|p| p.session);
    ctx.conn().execute(
        "DELETE FROM chat_backends WHERE chat = ?1 AND backend = ?2",
        params![key, record.agent],
    )?;
    ctx.conn().execute(
        "UPDATE chats SET ran = agent, session = ?2, catch_up = ?3, \
         catch_up_from = CASE WHEN ?3 IS NULL THEN NULL ELSE ?4 END WHERE id = ?1",
        params![key, session, catch_up, seen as i64],
    )?;
    chats::end_other_full_access(ctx, chat, &record.agent)?;
    ctx.changed(Change::Chats);
    ctx.changed(Change::Chat(chat));
    Ok(Some(Applied {
        from: record.ran,
        session,
    }))
}

/// The provider acknowledged the turn that carried `text`: the catch-up
/// is delivered. A different one stored since stays.
pub fn acknowledged(ctx: &mut WriteCtx<'_>, chat: ChatId, text: &str) -> Result<(), StoreError> {
    ctx.conn().execute(
        "UPDATE chats SET catch_up = NULL, catch_up_from = NULL WHERE id = ?1 AND catch_up = ?2",
        params![chat.as_bytes().as_slice(), text],
    )?;
    Ok(())
}

/// Replaces the catch-up waiting for the next turn, such as a shortened
/// or summarized handover the user chose (`from`: rows seen before it).
pub fn set_catch_up(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    text: &str,
    from: u64,
) -> Result<(), StoreError> {
    ctx.conn().execute(
        "UPDATE chats SET catch_up = ?2, catch_up_from = ?3 WHERE id = ?1",
        params![chat.as_bytes().as_slice(), text, from as i64],
    )?;
    Ok(())
}

// MARK: Context windows

/// Remembers the context window a CLI reported for `model`.
pub fn save_window(
    ctx: &mut WriteCtx<'_>,
    agent: &str,
    model: &str,
    window: u64,
) -> Result<(), StoreError> {
    if model.is_empty() || window == 0 {
        return Ok(());
    }
    let changed = ctx.conn().execute(
        "INSERT INTO model_windows (agent, model, window) VALUES (?1, ?2, ?3) \
         ON CONFLICT (agent, model) DO UPDATE SET window = excluded.window \
         WHERE window != excluded.window",
        params![agent, model, window.min(i64::MAX as u64) as i64],
    )?;
    if changed > 0 {
        ctx.changed(Change::Chats);
    }
    Ok(())
}

/// The last window the CLI reported for `model` on this device.
pub fn window(conn: &Connection, agent: &str, model: &str) -> Result<Option<u64>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT window FROM model_windows WHERE agent = ?1 AND model = ?2",
            params![agent, model],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
        .map(|w| w.max(0) as u64))
}

// MARK: Held messages

/// Holds a message back until the user answers the over-budget card; the
/// chat waits for them.
pub fn hold(ctx: &mut WriteCtx<'_>, chat: ChatId, wait: &str) -> Result<(), StoreError> {
    let record = chats::get(ctx.conn(), chat)?.ok_or(StoreError::NotFound("chat"))?;
    if record.status.is_active() || record.status == chats::ChatStatus::Moving {
        return Err(StoreError::Refused("the chat is busy"));
    }
    let inserted = ctx.conn().execute(
        "INSERT OR IGNORE INTO chat_handover_waits (chat, wait) VALUES (?1, ?2)",
        params![chat.as_bytes().as_slice(), wait],
    )?;
    if inserted == 0 {
        return Err(StoreError::Refused("a message already waits"));
    }
    chats::set_status(ctx, chat, chats::ChatStatus::NeedsYou, None)?;
    ctx.changed(Change::Chat(chat));
    Ok(())
}

/// The message held back, if any.
pub fn wait(conn: &Connection, chat: ChatId) -> Result<Option<String>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT wait FROM chat_handover_waits WHERE chat = ?1",
            [chat.as_bytes().as_slice()],
            |row| row.get(0),
        )
        .optional()?)
}

/// Takes the held message for the user's answer: the chat no longer
/// waits. `None` when another answer took it first.
pub fn release(ctx: &mut WriteCtx<'_>, chat: ChatId) -> Result<Option<String>, StoreError> {
    let Some(wait) = wait(ctx.conn(), chat)? else {
        return Ok(None);
    };
    ctx.conn().execute(
        "DELETE FROM chat_handover_waits WHERE chat = ?1",
        [chat.as_bytes().as_slice()],
    )?;
    if chats::get(ctx.conn(), chat)?.is_some_and(|r| r.status == chats::ChatStatus::NeedsYou) {
        chats::set_status(ctx, chat, chats::ChatStatus::Idle, None)?;
    }
    ctx.changed(Change::Chat(chat));
    Ok(Some(wait))
}

/// Replaces the held message's card state; the chat's status stays.
pub fn set_wait(ctx: &mut WriteCtx<'_>, chat: ChatId, wait: &str) -> Result<(), StoreError> {
    ctx.conn().execute(
        "INSERT INTO chat_handover_waits (chat, wait) VALUES (?1, ?2) \
         ON CONFLICT (chat) DO UPDATE SET wait = excluded.wait",
        params![chat.as_bytes().as_slice(), wait],
    )?;
    ctx.changed(Change::Chat(chat));
    Ok(())
}

/// Drops the card once the switch applied.
pub fn discard_wait(ctx: &mut WriteCtx<'_>, chat: ChatId) -> Result<(), StoreError> {
    let removed = ctx.conn().execute(
        "DELETE FROM chat_handover_waits WHERE chat = ?1",
        [chat.as_bytes().as_slice()],
    )?;
    if removed > 0 {
        ctx.changed(Change::Chat(chat));
    }
    Ok(())
}
