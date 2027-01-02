//! How turns flow in a chat (chat.md, #202): the queue of messages that
//! wait for their turn, the journal of Continue / Retry attempts, and the
//! chat's triggers (auto-continue after a usage limit, wake-ups the agent
//! set).
//!
//! All of it is the chat's own state: owned by the device that owns the
//! chat, carried by a Move, and never replicated as ops.

use aitvaras_model::{ChatId, attachment::AttachmentRef, handed};
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

use crate::error::StoreError;
use crate::store::{Change, WriteCtx};

// MARK: Queue

/// A message waiting for its turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Queued {
    pub id: Uuid,
    pub text: String,
    /// The user is editing it: it and everything behind it wait.
    pub held: bool,
    pub created_ms: u64,
    pub attachments: Vec<AttachmentRef>,
    /// For the running turn: the agent gets it without waiting for its end.
    pub into_turn: bool,
}

fn uuid(bytes: &[u8], what: &str) -> Result<Uuid, StoreError> {
    Uuid::from_slice(bytes).map_err(|_| StoreError::Corrupt(what.into()))
}

fn chat_id(bytes: &[u8]) -> Result<ChatId, StoreError> {
    ChatId::from_slice(bytes).ok_or_else(|| StoreError::Corrupt("chat id".into()))
}

/// The chat's queue, in the order it goes out.
pub fn queue(conn: &Connection, chat: ChatId) -> Result<Vec<Queued>, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT id, text, held, created_ms, attachments, into_turn FROM chat_queue \
         WHERE chat = ?1 ORDER BY into_turn DESC, pos",
    )?;
    let mut rows = statement.query(params![chat.as_bytes().as_slice()])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let id: Vec<u8> = row.get(0)?;
        out.push(Queued {
            id: uuid(&id, "queued message id")?,
            text: row.get(1)?,
            held: row.get::<_, i64>(2)? != 0,
            created_ms: row.get::<_, i64>(3)? as u64,
            attachments: serde_json::from_str(&row.get::<_, String>(4)?)?,
            into_turn: row.get(5)?,
        });
    }
    Ok(out)
}

/// Adds a message at the end of the queue. Returns its ID.
pub fn enqueue(ctx: &mut WriteCtx<'_>, chat: ChatId, text: &str) -> Result<Uuid, StoreError> {
    enqueue_with(ctx, chat, text, &[])
}

pub fn enqueue_with(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    text: &str,
    attachments: &[AttachmentRef],
) -> Result<Uuid, StoreError> {
    enqueue_as(ctx, chat, text, attachments, false)
}

/// Adds a message. With `into_turn` it goes before those that wait for the
/// turn's end, behind others like it.
pub fn enqueue_as(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    text: &str,
    attachments: &[AttachmentRef],
    into_turn: bool,
) -> Result<Uuid, StoreError> {
    let id = ctx.ids().new_uuid();
    let now = ctx.now_ms() as i64;
    ctx.conn().execute(
        "INSERT INTO chat_queue (id, chat, pos, text, held, created_ms, attachments, into_turn) \
         VALUES (?1, ?2, (SELECT coalesce(max(pos), 0) + 1 FROM chat_queue WHERE chat = ?2), \
                 ?3, 0, ?4, ?5, ?6)",
        params![
            id.as_bytes().as_slice(),
            chat.as_bytes().as_slice(),
            text,
            now,
            serde_json::to_string(attachments)?,
            into_turn
        ],
    )?;
    ctx.changed(Change::Chat(chat));
    Ok(id)
}

/// The user gives a waiting message to the running turn: it goes behind
/// others like it, before those that wait for the turn's end. False when
/// it isn't in the queue any more.
pub fn join_turn(ctx: &mut WriteCtx<'_>, chat: ChatId, id: Uuid) -> Result<bool, StoreError> {
    let changed = ctx.conn().execute(
        "UPDATE chat_queue SET into_turn = 1, \
         pos = (SELECT max(pos) + 1 FROM chat_queue WHERE chat = ?2) \
         WHERE id = ?1 AND chat = ?2 AND into_turn = 0",
        params![id.as_bytes().as_slice(), chat.as_bytes().as_slice()],
    )?;
    if changed > 0 {
        ctx.changed(Change::Chat(chat));
    }
    Ok(changed > 0)
}

/// The turn stopped or failed: messages meant for it wait like the others,
/// still ahead of them. None goes into a later turn by itself.
pub fn leave_turn(ctx: &mut WriteCtx<'_>, chat: ChatId) -> Result<(), StoreError> {
    let queue = queue(ctx.conn(), chat)?;
    if !queue.iter().any(|message| message.into_turn) {
        return Ok(());
    }
    for (pos, message) in queue.iter().enumerate() {
        ctx.conn().execute(
            "UPDATE chat_queue SET into_turn = 0, pos = ?2 WHERE id = ?1",
            params![message.id.as_bytes().as_slice(), pos as i64 + 1],
        )?;
    }
    ctx.changed(Change::Chat(chat));
    Ok(())
}

/// The next message that may go out: the first one, unless it is held.
/// A held message holds everything behind it too.
pub fn next_ready(conn: &Connection, chat: ChatId) -> Result<Option<Queued>, StoreError> {
    Ok(queue(conn, chat)?.into_iter().next().filter(|q| !q.held))
}

/// Takes a message out of the queue. False when it wasn't there (already
/// sent or deleted).
pub fn dequeue(ctx: &mut WriteCtx<'_>, chat: ChatId, id: Uuid) -> Result<bool, StoreError> {
    let removed = ctx.conn().execute(
        "DELETE FROM chat_queue WHERE id = ?1 AND chat = ?2",
        params![id.as_bytes().as_slice(), chat.as_bytes().as_slice()],
    )?;
    if removed > 0 {
        ctx.changed(Change::Chat(chat));
    }
    Ok(removed > 0)
}

/// Takes `id` out of the queue only if it's still the next to go out: the
/// user may have started editing it, or one ahead of it, since it was
/// read. A saved edit keeps its ID, so compare the input as well.
pub fn dequeue_ready(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    id: Uuid,
    text: &str,
) -> Result<bool, StoreError> {
    if next_ready(ctx.conn(), chat)?.is_none_or(|q| q.id != id || q.text != text) {
        return Ok(false);
    }
    dequeue(ctx, chat, id)
}

/// Takes `id` out of the queue unless the user is editing it. False when
/// it's held or gone.
pub fn dequeue_unheld(ctx: &mut WriteCtx<'_>, chat: ChatId, id: Uuid) -> Result<bool, StoreError> {
    let removed = ctx.conn().execute(
        "DELETE FROM chat_queue WHERE id = ?1 AND chat = ?2 AND held = 0",
        params![id.as_bytes().as_slice(), chat.as_bytes().as_slice()],
    )?;
    if removed > 0 {
        ctx.changed(Change::Chat(chat));
    }
    Ok(removed > 0)
}

/// Edited, a command's output would pass for the user's words (D39).
fn may_be_edited(conn: &Connection, chat: ChatId, id: Uuid) -> Result<(), StoreError> {
    let output = queue(conn, chat)?
        .iter()
        .any(|q| q.id == id && crate::chats::is_command_output(&q.text));
    if output {
        return Err(StoreError::Invalid(
            "A command's output can't be edited. Delete it, or send it as it is.".into(),
        ));
    }
    Ok(())
}

/// Holds a message while the user edits it (`true`), or lets it go again.
pub fn set_held(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    id: Uuid,
    held: bool,
) -> Result<(), StoreError> {
    if held {
        may_be_edited(ctx.conn(), chat, id)?;
    }
    let changed = ctx.conn().execute(
        "UPDATE chat_queue SET held = ?3 WHERE id = ?1 AND chat = ?2",
        params![
            id.as_bytes().as_slice(),
            chat.as_bytes().as_slice(),
            i64::from(held)
        ],
    )?;
    if changed == 0 {
        return Err(StoreError::NotFound("queued message"));
    }
    ctx.changed(Change::Chat(chat));
    Ok(())
}

/// Ends every edit at once: no editor outlives the core that held the
/// message for it. The queues they held wait for the user. Returns their
/// chats.
pub fn release_all_held(ctx: &mut WriteCtx<'_>) -> Result<Vec<ChatId>, StoreError> {
    let chats = {
        let mut statement = ctx
            .conn()
            .prepare("SELECT DISTINCT chat FROM chat_queue WHERE held != 0")?;
        statement
            .query_map([], |row| row.get::<_, Vec<u8>>(0))?
            .map(|id| {
                let id = id?;
                chat_id(&id)
            })
            .collect::<Result<Vec<_>, StoreError>>()?
    };
    for chat in &chats {
        ctx.conn().execute(
            "UPDATE chat_queue SET held = 0 WHERE chat = ?1",
            [chat.as_bytes().as_slice()],
        )?;
        set_queue_paused(ctx, *chat, true)?;
    }
    Ok(chats)
}

/// Saves an edited message and lets it go. One that is a command now leaves
/// the running turn, since it needs a turn of its own: it waits like the
/// others, ahead of them. The task of a subchat stays one,
/// changed by the user: most of it is still the other agent's text (D19).
pub fn edit(ctx: &mut WriteCtx<'_>, chat: ChatId, id: Uuid, text: &str) -> Result<(), StoreError> {
    may_be_edited(ctx.conn(), chat, id)?;
    let before = queue(ctx.conn(), chat)?.into_iter().find(|q| q.id == id);
    let task = before.and_then(|q| match handed::read(&q.text)?.kind {
        handed::Kind::Task { parent, .. } => {
            let brief = handed::read(text).map_or(text, |new| new.text);
            Some(handed::task(parent, true, brief))
        }
        handed::Kind::Continue => None,
    });
    let text = task.as_deref().unwrap_or(text);
    let changed = ctx.conn().execute(
        "UPDATE chat_queue SET text = ?3, held = 0, into_turn = into_turn AND NOT ?4, \
         pos = CASE WHEN into_turn AND ?4 \
             THEN (SELECT min(pos) - 1 FROM chat_queue WHERE chat = ?2) ELSE pos END \
         WHERE id = ?1 AND chat = ?2",
        params![
            id.as_bytes().as_slice(),
            chat.as_bytes().as_slice(),
            text,
            text.trim_start().starts_with('/')
        ],
    )?;
    if changed == 0 {
        return Err(StoreError::NotFound("queued message"));
    }
    ctx.changed(Change::Chat(chat));
    Ok(())
}

// MARK: Attempts

/// What a journaled attempt was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttemptKind {
    Continue,
    Retry,
    AutoContinue,
}

impl AttemptKind {
    fn as_str(self) -> &'static str {
        match self {
            AttemptKind::Continue => "continue",
            AttemptKind::Retry => "retry",
            AttemptKind::AutoContinue => "auto_continue",
        }
    }

    fn parse(text: &str) -> Result<Self, StoreError> {
        Ok(match text {
            "continue" => AttemptKind::Continue,
            "retry" => AttemptKind::Retry,
            "auto_continue" => AttemptKind::AutoContinue,
            other => return Err(StoreError::Corrupt(format!("attempt kind {other:?}"))),
        })
    }
}

/// The attempt already made for the stopped row `after_seq`, if any.
pub fn attempt(
    conn: &Connection,
    chat: ChatId,
    after_seq: u64,
) -> Result<Option<AttemptKind>, StoreError> {
    let kind: Option<String> = conn
        .query_row(
            "SELECT kind FROM chat_attempts WHERE chat = ?1 AND after_seq = ?2",
            params![chat.as_bytes().as_slice(), after_seq as i64],
            |row| row.get(0),
        )
        .optional()?;
    kind.as_deref().map(AttemptKind::parse).transpose()
}

/// Journals the one attempt for the stopped row `after_seq`. Refused when
/// that row already had one. Call it in the same write that starts the
/// turn, so the attempt and its turn are stored together or not at all.
pub fn journal(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    after_seq: u64,
    kind: AttemptKind,
) -> Result<(), StoreError> {
    let now = ctx.now_ms() as i64;
    let inserted = ctx.conn().execute(
        "INSERT OR IGNORE INTO chat_attempts (chat, after_seq, kind, created_ms) \
         VALUES (?1, ?2, ?3, ?4)",
        params![
            chat.as_bytes().as_slice(),
            after_seq as i64,
            kind.as_str(),
            now
        ],
    )?;
    if inserted == 0 {
        return Err(StoreError::Refused("already continued"));
    }
    // The stopped row's auto-continue is spent with it.
    ctx.conn().execute(
        "DELETE FROM chat_triggers WHERE chat = ?1 AND kind = 'auto_continue'",
        params![chat.as_bytes().as_slice()],
    )?;
    ctx.changed(Change::Chats);
    ctx.changed(Change::Chat(chat));
    Ok(())
}

/// The text the chat's last turn was started with, for Retry. None after
/// a turn the agent started itself.
pub fn last_input(conn: &Connection, chat: ChatId) -> Result<Option<String>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT last_input FROM chats WHERE id = ?1",
            params![chat.as_bytes().as_slice()],
            |row| row.get(0),
        )
        .optional()?
        .flatten())
}

pub fn set_last_input(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    text: Option<&str>,
) -> Result<(), StoreError> {
    set_last_input_with(ctx, chat, text, &[])
}

pub fn last_input_attachments(
    conn: &Connection,
    chat: ChatId,
) -> Result<Option<Vec<AttachmentRef>>, StoreError> {
    let json: Option<String> = conn
        .query_row(
            "SELECT last_input_attachments FROM chats WHERE id = ?1",
            [chat.as_bytes().as_slice()],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    json.map(|json| serde_json::from_str(&json).map_err(StoreError::from))
        .transpose()
}

pub fn set_last_input_with(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    text: Option<&str>,
    attachments: &[AttachmentRef],
) -> Result<(), StoreError> {
    ctx.conn().execute(
        "UPDATE chats SET last_input = ?2, last_input_attachments = ?3 WHERE id = ?1",
        params![
            chat.as_bytes().as_slice(),
            text,
            serde_json::to_string(attachments)?
        ],
    )?;
    Ok(())
}

/// Keeps the queue paused after an autonomous turn in a stopped or failed
/// chat completes (`true`), or resumes it (`false`).
pub fn set_queue_paused(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    paused: bool,
) -> Result<(), StoreError> {
    ctx.conn().execute(
        "UPDATE chats SET queue_paused = ?2 WHERE id = ?1",
        params![chat.as_bytes().as_slice(), paused],
    )?;
    ctx.changed(Change::Chat(chat));
    Ok(())
}

/// Whether the queue waits for the user although the chat is idle.
pub fn queue_paused(conn: &Connection, chat: ChatId) -> Result<bool, StoreError> {
    Ok(conn
        .prepare_cached("SELECT queue_paused FROM chats WHERE id = ?1")?
        .query_row([chat.as_bytes().as_slice()], |row| row.get::<_, i64>(0))
        .optional()?
        .is_some_and(|paused| paused != 0))
}

/// A user Stop outlives the turn, the agent process and the device.
pub fn pause_automation(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    paused: bool,
) -> Result<(), StoreError> {
    let count = ctx.conn().execute(
        "UPDATE chats SET automation_paused=?2, queue_paused=?2, stop_revision=stop_revision+?2
         WHERE id=?1 AND arriving IS NULL AND status!='moving'",
        params![chat.as_bytes().as_slice(), paused],
    )?;
    if count == 0 {
        return Err(StoreError::Refused("Chat unavailable"));
    }
    ctx.changed(Change::Chat(chat));
    ctx.changed(Change::Chats);
    Ok(())
}

// MARK: Triggers

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TriggerKind {
    /// One continuation after the usage limit stopped row `after_seq`.
    AutoContinue { after_seq: u64 },
    /// A wake-up the agent set: a turn with its prompt.
    Wakeup { prompt: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatTrigger {
    pub id: Uuid,
    pub chat: ChatId,
    pub kind: TriggerKind,
    /// Unix ms. `None`: not known, so it never fires by itself.
    pub due_ms: Option<u64>,
    /// The usage limit an auto-continue waits for ("5-hour limit").
    pub limit: Option<String>,
    pub keep_awake: bool,
    pub created_ms: u64,
}

const TRIGGER_COLUMNS: &str =
    "id, chat, kind, due_ms, prompt, after_seq, keep_awake, created_ms, usage_limit";

fn trigger(row: &rusqlite::Row<'_>) -> Result<ChatTrigger, StoreError> {
    let id: Vec<u8> = row.get(0)?;
    let chat: Vec<u8> = row.get(1)?;
    let kind: String = row.get(2)?;
    let kind = match kind.as_str() {
        "auto_continue" => TriggerKind::AutoContinue {
            after_seq: row
                .get::<_, Option<i64>>(5)?
                .ok_or_else(|| StoreError::Corrupt("auto-continue without its row".into()))?
                as u64,
        },
        "wakeup" => TriggerKind::Wakeup {
            prompt: row.get::<_, Option<String>>(4)?.unwrap_or_default(),
        },
        other => return Err(StoreError::Corrupt(format!("trigger kind {other:?}"))),
    };
    Ok(ChatTrigger {
        id: uuid(&id, "trigger id")?,
        chat: chat_id(&chat)?,
        kind,
        due_ms: row.get::<_, Option<i64>>(3)?.map(|ms| ms as u64),
        keep_awake: row.get::<_, i64>(6)? != 0,
        created_ms: row.get::<_, i64>(7)? as u64,
        limit: row.get(8)?,
    })
}

fn collect(
    conn: &Connection,
    sql: &str,
    args: impl rusqlite::Params,
) -> Result<Vec<ChatTrigger>, StoreError> {
    let mut statement = conn.prepare_cached(sql)?;
    let mut rows = statement.query(args)?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(trigger(row)?);
    }
    Ok(out)
}

/// Adds a trigger. An auto-continue replaces the chat's earlier one: a
/// chat waits for at most one continuation.
pub fn add_trigger(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    kind: &TriggerKind,
    due_ms: Option<u64>,
) -> Result<Uuid, StoreError> {
    if crate::chats::get(ctx.conn(), chat)?.is_some_and(|chat| chat.archived) {
        return Err(StoreError::Refused("the chat is archived"));
    }
    let id = ctx.ids().new_uuid();
    let now = ctx.now_ms() as i64;
    let (name, prompt, after_seq) = match kind {
        TriggerKind::AutoContinue { after_seq } => {
            ctx.conn().execute(
                "DELETE FROM chat_triggers WHERE chat = ?1 AND kind = 'auto_continue'",
                params![chat.as_bytes().as_slice()],
            )?;
            ("auto_continue", None, Some(*after_seq as i64))
        }
        TriggerKind::Wakeup { prompt } => ("wakeup", Some(prompt.as_str()), None),
    };
    ctx.conn().execute(
        "INSERT INTO chat_triggers (id, chat, kind, due_ms, prompt, after_seq, keep_awake, created_ms) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7)",
        params![
            id.as_bytes().as_slice(),
            chat.as_bytes().as_slice(),
            name,
            due_ms.map(|ms| ms as i64),
            prompt,
            after_seq,
            now
        ],
    )?;
    ctx.changed(Change::Chats);
    ctx.changed(Change::Chat(chat));
    Ok(id)
}

/// Every trigger of one chat, soonest first (unknown times last).
pub fn chat_triggers(conn: &Connection, chat: ChatId) -> Result<Vec<ChatTrigger>, StoreError> {
    collect(
        conn,
        &format!(
            "SELECT {TRIGGER_COLUMNS} FROM chat_triggers WHERE chat = ?1 \
             ORDER BY due_ms IS NULL, due_ms, created_ms"
        ),
        params![chat.as_bytes().as_slice()],
    )
}

/// Every trigger, soonest first.
pub fn all_triggers(conn: &Connection) -> Result<Vec<ChatTrigger>, StoreError> {
    collect(
        conn,
        &format!(
            "SELECT {TRIGGER_COLUMNS} FROM chat_triggers WHERE chat IN (SELECT id FROM chats WHERE automation_paused=0) \
             ORDER BY due_ms IS NULL, due_ms, created_ms"
        ),
        [],
    )
}

/// Triggers due at `now_ms`, soonest first.
pub fn due(conn: &Connection, now_ms: u64) -> Result<Vec<ChatTrigger>, StoreError> {
    collect(
        conn,
        &format!(
            "SELECT {TRIGGER_COLUMNS} FROM chat_triggers \
             WHERE chat IN (SELECT id FROM chats WHERE automation_paused=0) AND due_ms IS NOT NULL AND due_ms <= ?1 ORDER BY due_ms, created_ms"
        ),
        params![now_ms as i64],
    )
}

/// When the next trigger is due, if any has a time.
pub fn next_due(conn: &Connection) -> Result<Option<u64>, StoreError> {
    let next: Option<i64> = conn.query_row("SELECT min(due_ms) FROM chat_triggers WHERE chat IN (SELECT id FROM chats WHERE automation_paused=0)", [], |row| {
        row.get(0)
    })?;
    Ok(next.map(|ms| ms as u64))
}

/// Removes one trigger. False when it was already gone (fired, cancelled),
/// so whoever removes it is the one that fires it.
pub fn take_trigger(ctx: &mut WriteCtx<'_>, id: Uuid) -> Result<Option<ChatTrigger>, StoreError> {
    let found = collect(
        ctx.conn(),
        &format!("SELECT {TRIGGER_COLUMNS} FROM chat_triggers WHERE id = ?1"),
        params![id.as_bytes().as_slice()],
    )?
    .pop();
    if let Some(found) = &found {
        ctx.conn().execute(
            "DELETE FROM chat_triggers WHERE id = ?1",
            params![id.as_bytes().as_slice()],
        )?;
        ctx.changed(Change::Chats);
        ctx.changed(Change::Chat(found.chat));
    }
    Ok(found)
}

/// What the chat's auto-continue waits for, and until when. Nothing when it
/// has none.
pub fn plan_auto_continue(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    due_ms: Option<u64>,
    limit: Option<&str>,
) -> Result<(), StoreError> {
    let changed = ctx.conn().execute(
        "UPDATE chat_triggers SET due_ms = ?2, usage_limit = ?3 \
         WHERE chat = ?1 AND kind = 'auto_continue' \
         AND (due_ms IS NOT ?2 OR usage_limit IS NOT ?3)",
        params![
            chat.as_bytes().as_slice(),
            due_ms.map(|ms| ms as i64),
            limit
        ],
    )?;
    if changed > 0 {
        ctx.changed(Change::Chats);
        ctx.changed(Change::Chat(chat));
    }
    Ok(())
}

/// Removes the chat's auto-continue (the user cancelled it, or continued
/// another way). Returns whether there was one.
pub fn cancel_auto_continue(ctx: &mut WriteCtx<'_>, chat: ChatId) -> Result<bool, StoreError> {
    let removed = ctx.conn().execute(
        "DELETE FROM chat_triggers WHERE chat = ?1 AND kind = 'auto_continue'",
        params![chat.as_bytes().as_slice()],
    )?;
    if removed > 0 {
        ctx.changed(Change::Chats);
        ctx.changed(Change::Chat(chat));
    }
    Ok(removed > 0)
}

/// Keeps the Mac awake until the chat's auto-continue fires (or stops
/// doing so). Refused when the chat waits for none.
pub fn set_keep_awake(ctx: &mut WriteCtx<'_>, chat: ChatId, on: bool) -> Result<(), StoreError> {
    let changed = ctx.conn().execute(
        "UPDATE chat_triggers SET keep_awake = ?2 WHERE chat = ?1 AND kind = 'auto_continue'",
        params![chat.as_bytes().as_slice(), i64::from(on)],
    )?;
    if changed == 0 {
        return Err(StoreError::Refused("the chat waits for no continuation"));
    }
    ctx.changed(Change::Chats);
    ctx.changed(Change::Chat(chat));
    Ok(())
}

/// The chats that asked to keep this Mac awake.
pub fn keep_awake_chats(
    conn: &Connection,
) -> Result<std::collections::HashSet<ChatId>, StoreError> {
    let mut statement =
        conn.prepare_cached("SELECT DISTINCT chat FROM chat_triggers WHERE keep_awake != 0 AND chat IN (SELECT id FROM chats WHERE automation_paused=0)")?;
    let mut rows = statement.query([])?;
    let mut out = std::collections::HashSet::new();
    while let Some(row) = rows.next()? {
        let id: Vec<u8> = row.get(0)?;
        out.insert(chat_id(&id)?);
    }
    Ok(out)
}

/// Whether any chat asked to keep this Mac awake.
pub fn keep_awake(conn: &Connection) -> Result<bool, StoreError> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM chat_triggers WHERE keep_awake != 0 AND chat IN (SELECT id FROM chats WHERE automation_paused=0) LIMIT 1",
            [],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// Clears every trigger of a chat (archiving it). Returns how many.
pub fn clear_triggers(ctx: &mut WriteCtx<'_>, chat: ChatId) -> Result<usize, StoreError> {
    let removed = ctx.conn().execute(
        "DELETE FROM chat_triggers WHERE chat = ?1",
        params![chat.as_bytes().as_slice()],
    )?;
    if removed > 0 {
        ctx.changed(Change::Chats);
        ctx.changed(Change::Chat(chat));
    }
    Ok(removed)
}

// MARK: Moves

/// The chat's wake-ups as (due, prompt), soonest first, to move them.
pub fn wakeups(conn: &Connection, chat: ChatId) -> Result<Vec<(Option<u64>, String)>, StoreError> {
    Ok(chat_triggers(conn, chat)?
        .into_iter()
        .filter_map(|t| match t.kind {
            TriggerKind::Wakeup { prompt } => Some((t.due_ms, prompt)),
            TriggerKind::AutoContinue { .. } => None,
        })
        .collect())
}

/// The queue and wake-ups that came with a Move, behind anything already
/// there.
pub fn import_moved_with_attachments(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    queue: &[String],
    attachments: &[Vec<AttachmentRef>],
    wakeups: &[(Option<u64>, String)],
) -> Result<(), StoreError> {
    for (index, text) in queue.iter().enumerate() {
        let refs = attachments.get(index).map_or(&[][..], Vec::as_slice);
        enqueue_with(ctx, chat, text, refs)?;
    }
    for (due_ms, prompt) in wakeups {
        add_trigger(
            ctx,
            chat,
            &TriggerKind::Wakeup {
                prompt: prompt.clone(),
            },
            *due_ms,
        )?;
    }
    Ok(())
}

/// Removes everything of the chat's turn flow: it moved away.
pub(crate) fn forget(ctx: &mut WriteCtx<'_>, chat: &[u8]) -> Result<(), StoreError> {
    discard(ctx, chat)?;
    ctx.conn()
        .execute("DELETE FROM chat_deliveries WHERE chat = ?1", [chat])?;
    Ok(())
}

/// Removes what a deleted chat still had to do. Its deliveries stay, which
/// are only IDs: another device that didn't hear that its message arrived
/// sends it again, and would keep it forever if this one didn't know it.
pub(crate) fn discard(ctx: &mut WriteCtx<'_>, chat: &[u8]) -> Result<(), StoreError> {
    for table in ["chat_queue", "chat_triggers", "chat_attempts"] {
        ctx.conn()
            .execute(&format!("DELETE FROM {table} WHERE chat = ?1"), [chat])?;
    }
    Ok(())
}

// MARK: Deliveries from another device's outbox

/// Records that the message `id` from another device's outbox reached this
/// chat. False when it already had: a resent delivery whose reply was lost.
pub fn mark_delivered(ctx: &mut WriteCtx<'_>, chat: ChatId, id: Uuid) -> Result<bool, StoreError> {
    let now = ctx.now_ms() as i64;
    let added = ctx.conn().execute(
        "INSERT OR IGNORE INTO chat_deliveries (id, chat, created_ms) VALUES (?1, ?2, ?3)",
        params![id.as_bytes().as_slice(), chat.as_bytes().as_slice(), now],
    )?;
    Ok(added == 1)
}

/// Whether the message `id` from another device's outbox already arrived.
pub fn was_delivered(conn: &Connection, id: Uuid) -> Result<bool, StoreError> {
    Ok(conn
        .prepare_cached("SELECT 1 FROM chat_deliveries WHERE id = ?1")?
        .query_row([id.as_bytes().as_slice()], |_| Ok(()))
        .optional()?
        .is_some())
}

// MARK: Outbox for chats on other devices

/// Why a kept message can't reach its chat any more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gone {
    /// The chat's project was deleted.
    Project,
    /// The chat was deleted, or moved to a device that isn't known here.
    Chat,
    /// Its device isn't one of the user's any more.
    Device,
}

impl Gone {
    fn as_str(self) -> &'static str {
        match self {
            Gone::Project => "project",
            Gone::Chat => "chat",
            Gone::Device => "device",
        }
    }

    fn parse(text: &str) -> Self {
        match text {
            "project" => Gone::Project,
            "device" => Gone::Device,
            _ => Gone::Chat,
        }
    }
}

/// A message for a chat another device runs, waiting here while that
/// device is offline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outgoing {
    pub id: Uuid,
    /// The device it waits for (hex).
    pub device: String,
    pub chat: ChatId,
    pub text: String,
    pub attachments: Vec<Uuid>,
    /// Set once it can't go there any more: it stays, and isn't sent again.
    pub gone: Option<Gone>,
    /// The chat's title when the message was written, if it was known.
    pub chat_title: Option<String>,
    /// Its device's name when the message was given up.
    pub device_name: Option<String>,
    pub created_ms: i64,
    /// Sent once without an answer, so it may have arrived.
    pub tried: bool,
    /// Not into a running turn: the user chose "Send after this turn".
    pub after_turn: bool,
}

/// Puts a message for `chat` on `device` (its hex ID) at the end of its
/// outbox.
pub fn outbox_add(
    ctx: &mut WriteCtx<'_>,
    device: &str,
    chat: ChatId,
    text: &str,
    after_turn: bool,
) -> Result<Uuid, StoreError> {
    let id = ctx.ids().new_uuid();
    outbox_add_with(ctx, device, chat, id, text, &[], after_turn)?;
    Ok(id)
}

pub fn outbox_add_with(
    ctx: &mut WriteCtx<'_>,
    device: &str,
    chat: ChatId,
    id: Uuid,
    text: &str,
    attachments: &[Uuid],
    after_turn: bool,
) -> Result<(), StoreError> {
    let now = ctx.now_ms() as i64;
    let title = crate::mirrors::get(ctx.conn(), chat)?.map(|copy| copy.head.title);
    ctx.conn().execute(
        "INSERT INTO remote_outbox \
         (id, device, chat, pos, text, created_ms, attachments, after_turn, chat_title) \
         VALUES (?1, ?2, ?3, \
                 (SELECT coalesce(max(pos), 0) + 1 FROM remote_outbox \
                  WHERE device = ?2 AND chat = ?3), \
                 ?4, ?5, ?6, ?7, ?8)",
        params![
            id.as_bytes().as_slice(),
            device,
            chat.as_bytes().as_slice(),
            text,
            now,
            serde_json::to_string(attachments)?,
            after_turn,
            title,
        ],
    )?;
    ctx.changed(Change::Chat(chat));
    Ok(())
}

pub fn outbox_contains(conn: &Connection, id: Uuid) -> Result<bool, StoreError> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM remote_outbox WHERE id = ?1",
            [id.as_bytes().as_slice()],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// What waits for `device`, per chat in the order it goes out. With
/// `chat`, only that chat's messages.
pub fn outbox(
    conn: &Connection,
    device: &str,
    chat: Option<ChatId>,
) -> Result<Vec<Outgoing>, StoreError> {
    let chat = chat.map(|c| c.as_bytes().to_vec());
    outgoing(
        conn,
        "WHERE device = ?1 AND (?2 IS NULL OR chat = ?2) ORDER BY chat, pos",
        params![device, chat],
    )
}

/// What waits for any device and may still go out.
pub fn outbox_waiting(conn: &Connection) -> Result<Vec<Outgoing>, StoreError> {
    outgoing(conn, "WHERE undelivered = 0 ORDER BY device, chat, pos", [])
}

/// The messages that can't reach their chat any more, the newest first.
pub fn undelivered(conn: &Connection) -> Result<Vec<Outgoing>, StoreError> {
    outgoing(
        conn,
        "WHERE undelivered = 1 ORDER BY created_ms DESC, pos DESC, id",
        [],
    )
}

fn outgoing(
    conn: &Connection,
    which: &str,
    params: impl rusqlite::Params,
) -> Result<Vec<Outgoing>, StoreError> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT id, device, chat, text, attachments, undelivered, problem, chat_title, \
         device_name, created_ms, after_turn, tried FROM remote_outbox {which}"
    ))?;
    let mut rows = statement.query(params)?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let id: Vec<u8> = row.get(0)?;
        let chat: Vec<u8> = row.get(2)?;
        let problem: Option<String> = row.get(6)?;
        out.push(Outgoing {
            id: uuid(&id, "outbox message id")?,
            device: row.get(1)?,
            chat: chat_id(&chat)?,
            text: row.get(3)?,
            attachments: serde_json::from_str(&row.get::<_, String>(4)?)?,
            gone: row
                .get::<_, bool>(5)?
                .then(|| Gone::parse(problem.as_deref().unwrap_or_default())),
            chat_title: row.get(7)?,
            device_name: row.get(8)?,
            created_ms: row.get(9)?,
            after_turn: row.get(10)?,
            tried: row.get(11)?,
        });
    }
    Ok(out)
}

/// The message can't be delivered any more: it stays, and isn't sent again.
/// `device_name`: what to call its device once that is gone too. False when
/// it wasn't there or was given up before.
pub fn outbox_give_up(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    id: Uuid,
    why: Gone,
    device_name: &str,
) -> Result<bool, StoreError> {
    let changed = ctx.conn().execute(
        "UPDATE remote_outbox SET undelivered = 1, problem = ?3, device_name = ?4 \
         WHERE id = ?1 AND chat = ?2 AND undelivered = 0",
        params![
            id.as_bytes().as_slice(),
            chat.as_bytes().as_slice(),
            why.as_str(),
            device_name
        ],
    )?;
    if changed == 1 {
        ctx.changed(Change::Chat(chat));
        ctx.changed(Change::Undelivered);
    }
    Ok(changed == 1)
}

/// Whether the message may have arrived although no answer came.
pub fn outbox_tried(ctx: &mut WriteCtx<'_>, id: Uuid, tried: bool) -> Result<(), StoreError> {
    ctx.conn().execute(
        "UPDATE remote_outbox SET tried = ?2 WHERE id = ?1",
        params![id.as_bytes().as_slice(), tried],
    )?;
    Ok(())
}

/// `chat` runs on `to` now: what waits for it on `from` waits for `to`, in
/// the same order, after what already does.
pub fn outbox_follow(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    from: &str,
    to: &str,
) -> Result<(), StoreError> {
    let moved = ctx.conn().execute(
        "UPDATE remote_outbox SET device = ?3, pos = pos + \
             (SELECT coalesce(max(pos), 0) FROM remote_outbox WHERE device = ?3 AND chat = ?1) \
         WHERE chat = ?1 AND device = ?2 AND undelivered = 0",
        params![chat.as_bytes().as_slice(), from, to],
    )?;
    if moved > 0 {
        ctx.changed(Change::Chat(chat));
    }
    Ok(())
}

/// Removes a message from the outbox: delivered, or deleted by the user.
/// False when it wasn't there.
pub fn outbox_remove(ctx: &mut WriteCtx<'_>, chat: ChatId, id: Uuid) -> Result<bool, StoreError> {
    let removed = ctx.conn().execute(
        "DELETE FROM remote_outbox WHERE id = ?1 AND chat = ?2",
        params![id.as_bytes().as_slice(), chat.as_bytes().as_slice()],
    )?;
    if removed == 1 {
        ctx.changed(Change::Chat(chat));
        ctx.changed(Change::Undelivered);
    }
    Ok(removed == 1)
}
