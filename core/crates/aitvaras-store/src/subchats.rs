//! Subchats (#595; chat.md, "Subchats"): which chat stands under which, what
//! a parent allows its subchats, and what the two are still to be told.
//!
//! - **The cap.** A subchat's mode counts only up to its parent's
//!   ([`ParentState::mode_at`]). [`chats::get`] applies it, so nothing reads a
//!   mode the parent doesn't have. A parent on another device counts as that
//!   device last said it was; one nothing is known about counts as Ask.
//! - **Posts** wait in a table of their own until the other chat has them.
//!   A report is written with the end of the turn it is about, and survives
//!   the subchat.
//! - **Asks** are the questions and proposals the parent has first.

use aitvaras_model::conversation::{self, Draft, Kind, Message, Outcome, Status, Topic};
use aitvaras_model::{ChatId, Mode, ProjectId};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::chats::{self, ChatRecord};
use crate::devices;
use crate::error::StoreError;
use crate::store::{Change, WriteCtx};

/// How long a parent may keep a question or a proposal from the user.
pub const ASK_MS: u64 = 120_000;

/// What counts of a chat for its subchats.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParentState {
    pub mode: Mode,
    /// When its Full access ends; `None` with [`ParentState::open`] or
    /// outside Full access.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_ms: Option<u64>,
    #[serde(default)]
    pub open: bool,
    /// The mode after Full access.
    pub after: Mode,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub restricted: bool,
}

impl ParentState {
    /// A parent nothing is known about.
    pub const UNKNOWN: Self = ParentState {
        mode: Mode::Ask,
        until_ms: None,
        open: false,
        after: Mode::Ask,
        archived: false,
        restricted: true,
    };

    pub fn of(record: &ChatRecord) -> Self {
        let full = record.mode == Mode::FullAccess;
        ParentState {
            mode: record.mode,
            until_ms: record
                .full_access_until_ms
                .filter(|_| full && !record.full_access_open),
            open: full && record.full_access_open,
            after: match (full, record.mode_before) {
                (false, _) => record.mode,
                (true, Some(Mode::Auto)) => Mode::Auto,
                (true, _) => Mode::Ask,
            },
            archived: record.archived,
            restricted: record.mark.restricted,
        }
    }

    /// The highest mode its subchats have at `now_ms`.
    pub fn mode_at(&self, now_ms: u64) -> Mode {
        let ended = !self.open && self.until_ms.is_none_or(|until| now_ms >= until);
        if self.mode != Mode::FullAccess {
            self.mode
        } else if !ended {
            Mode::FullAccess
        } else if self.after == Mode::Auto {
            Mode::Auto
        } else {
            // After Full access never comes Full access.
            Mode::Ask
        }
    }

    /// This state after a device said `word` that may not use this one any
    /// more (D35): it can take rights away, and gives none. The lowest mode
    /// that either state has, now or once its Full access is over, counts at
    /// once: nothing later could end it.
    pub fn lowered(&self, word: &Self, now_ms: u64) -> Self {
        let mode = [self, word]
            .into_iter()
            .flat_map(|state| [state.mode_at(now_ms), state.mode_at(u64::MAX)])
            .fold(Mode::Auto, lower);
        ParentState {
            mode,
            until_ms: None,
            open: false,
            after: mode,
            archived: word.archived,
            restricted: self.restricted || word.restricted,
        }
    }
}

/// The chat a subchat stands under, as this device knows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Parent {
    pub chat: ChatId,
    /// The device it was last known on; `None`: here, or not known.
    pub device: Option<String>,
    pub state: ParentState,
}

pub fn lower(a: Mode, b: Mode) -> Mode {
    let rank = |mode| match mode {
        Mode::Ask => 0,
        Mode::Auto => 1,
        Mode::FullAccess => 2,
    };
    if rank(a) <= rank(b) { a } else { b }
}

fn key(id: &ChatId) -> &[u8] {
    id.as_bytes().as_slice()
}

fn chat_id(bytes: &[u8]) -> Result<ChatId, StoreError> {
    ChatId::from_slice(bytes).ok_or_else(|| StoreError::Corrupt("chat id".into()))
}

fn uuid(bytes: &[u8]) -> Result<Uuid, StoreError> {
    Uuid::from_slice(bytes).map_err(|_| StoreError::Corrupt("subchat id".into()))
}

// MARK: Who stands under whom

/// The parent of a chat of this device's own.
pub fn parent(conn: &Connection, chat: ChatId) -> Result<Option<ChatId>, StoreError> {
    let bytes: Option<Option<Vec<u8>>> = conn
        .prepare_cached("SELECT parent FROM chats WHERE id = ?1")?
        .query_row([key(&chat)], |row| row.get(0))
        .optional()?;
    bytes.flatten().as_deref().map(chat_id).transpose()
}

/// Whether `child` is a subchat of `parent`, by what this device recorded
/// itself: on the subchat's device or on the parent's.
pub fn is_under(conn: &Connection, child: ChatId, parent: ChatId) -> Result<bool, StoreError> {
    Ok(conn
        .prepare_cached(
            "SELECT 1 FROM chats WHERE id = ?1 AND parent = ?2 \
             UNION ALL SELECT 1 FROM subchats WHERE child = ?1 AND parent = ?2",
        )?
        .exists(params![key(&child), key(&parent)])?)
}

/// The subchats of one of this device's own chats with their device, the
/// oldest first.
pub fn children(
    conn: &Connection,
    parent: ChatId,
) -> Result<Vec<(ChatId, Option<String>)>, StoreError> {
    let mut statement =
        conn.prepare_cached("SELECT child, device FROM subchats WHERE parent = ?1 ORDER BY child")?;
    let mut rows = statement.query([key(&parent)])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push((chat_id(&row.get::<_, Vec<u8>>(0)?)?, row.get(1)?));
    }
    Ok(out)
}

/// The subchats of `parent` that are on this device, wherever the parent is.
pub fn here(conn: &Connection, parent: ChatId) -> Result<Vec<ChatId>, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT id FROM chats WHERE parent = ?1 AND arriving IS NULL ORDER BY id",
    )?;
    let mut rows = statement.query([key(&parent)])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(chat_id(&row.get::<_, Vec<u8>>(0)?)?);
    }
    Ok(out)
}

/// Every chat here that may have a card for the user: it waits for them, or an
/// approval or a proposal of it does. In the order they were started.
pub fn needing_user(conn: &Connection) -> Result<Vec<ChatId>, StoreError> {
    let mut out = std::collections::BTreeSet::new();
    let mut statement = conn.prepare_cached(
        "SELECT id FROM chats WHERE status = 'needs_you' AND NOT archived AND arriving IS NULL",
    )?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        out.insert(chat_id(&row.get::<_, Vec<u8>>(0)?)?);
    }
    out.extend(
        crate::approvals::pending(conn)?
            .iter()
            .filter_map(|card| card.provenance.chat),
    );
    out.extend(crate::proposals::chats_needing_user(conn)?);
    Ok(out.into_iter().collect())
}

/// Whether `parent` here started a subchat on `device`: `child`, or any.
/// One a Move of the parent brought along doesn't count (D35).
pub fn runs_on(
    conn: &Connection,
    parent: ChatId,
    child: Option<ChatId>,
    device: &str,
) -> Result<bool, StoreError> {
    Ok(conn
        .prepare_cached(
            "SELECT 1 FROM subchats WHERE parent = ?1 AND device = ?2 AND sent \
             AND (?3 IS NULL OR child = ?3)",
        )?
        .exists(params![
            key(&parent),
            device.to_ascii_lowercase(),
            child.as_ref().map(key)
        ])?)
}

/// The device `child` runs on, by its parent's record here.
pub fn device_of(conn: &Connection, child: ChatId) -> Result<Option<String>, StoreError> {
    Ok(conn
        .prepare_cached("SELECT device FROM subchats WHERE child = ?1")?
        .query_row([key(&child)], |row| row.get(0))
        .optional()?
        .flatten())
}

/// The parent's side of a start: `child` runs on `device` (`None`: here).
pub fn record(
    ctx: &mut WriteCtx<'_>,
    parent: ChatId,
    child: ChatId,
    device: Option<&str>,
) -> Result<(), StoreError> {
    ctx.conn().execute(
        "INSERT OR IGNORE INTO subchats (child, parent, device, sent) \
         VALUES (?1, ?2, ?3, ?3 IS NOT NULL)",
        params![
            key(&child),
            key(&parent),
            device.map(str::to_ascii_lowercase)
        ],
    )?;
    Ok(())
}

/// [`record`] for one that came along with a Move of its parent.
pub(crate) fn record_moved(
    ctx: &mut WriteCtx<'_>,
    parent: ChatId,
    child: ChatId,
    device: Option<&str>,
) -> Result<(), StoreError> {
    record(ctx, parent, child, device)?;
    ctx.conn().execute(
        "UPDATE subchats SET sent = 0 WHERE child = ?1",
        [key(&child)],
    )?;
    Ok(())
}

/// The subchat's side of a start. Refused for a parent that is a subchat
/// itself, and for a chat that has subchats: there is one level.
pub fn attach(
    ctx: &mut WriteCtx<'_>,
    child: ChatId,
    parent: ChatId,
    device: Option<&str>,
    state: Option<&ParentState>,
) -> Result<(), StoreError> {
    if child == parent
        || self::parent(ctx.conn(), parent)?.is_some()
        || !here(ctx.conn(), child)?.is_empty()
        || !children(ctx.conn(), child)?.is_empty()
    {
        return Err(StoreError::Refused("A subchat can't start subchats."));
    }
    let state = state.map(serde_json::to_string).transpose()?;
    ctx.conn().execute(
        "UPDATE chats SET parent = ?2, parent_device = ?3, parent_state = ?4 WHERE id = ?1",
        params![
            key(&child),
            key(&parent),
            device.map(str::to_ascii_lowercase),
            state
        ],
    )?;
    if device.is_none() {
        record(ctx, parent, child, None)?;
    }
    follow(ctx, child)?;
    ctx.changed(Change::Chats);
    Ok(())
}

// MARK: The cap

fn end_full_access(ctx: &mut WriteCtx<'_>, child: ChatId) -> Result<(), StoreError> {
    ctx.conn().execute(
        "UPDATE chats SET mode = CASE mode_before WHEN 'ask' THEN 'ask' ELSE 'auto' END, \
         full_access_until_ms = NULL, mode_before = NULL, full_access_open = 0, \
         full_access_for = NULL WHERE id = ?1",
        [key(&child)],
    )?;
    Ok(())
}

/// Ends a subchat's Full access where its parent has none, or at the
/// parent's end.
pub(crate) fn follow(ctx: &mut WriteCtx<'_>, child: ChatId) -> Result<(), StoreError> {
    let Some(record) = chats::get(ctx.conn(), child)? else {
        return Ok(());
    };
    let Some(parent) = record
        .parent
        .filter(|_| record.own_mode == Mode::FullAccess)
    else {
        return Ok(());
    };
    if parent.state.mode_at(ctx.now_ms()) != Mode::FullAccess {
        end_full_access(ctx, child)?;
    } else if let Some(until) = parent.state.until_ms {
        ctx.conn().execute(
            "UPDATE chats SET full_access_open = 0, \
             full_access_until_ms = MIN(coalesce(full_access_until_ms, ?2), ?2) WHERE id = ?1",
            params![key(&child), until as i64],
        )?;
    }
    ctx.changed(Change::Chats);
    Ok(())
}

/// [`follow`] for every subchat of `parent` on this device.
pub(crate) fn follow_all(ctx: &mut WriteCtx<'_>, parent: ChatId) -> Result<(), StoreError> {
    for child in here(ctx.conn(), parent)? {
        follow(ctx, child)?;
    }
    Ok(())
}

/// What the parent's device said about it. Without `may` it may not use this
/// one and only takes rights away; its word counts in full once it may again
/// ([`allowed_again`]). Returns whether the chat stands under that parent.
pub fn heard(
    ctx: &mut WriteCtx<'_>,
    child: ChatId,
    parent: ChatId,
    device: &str,
    word: &ParentState,
    may: bool,
) -> Result<bool, StoreError> {
    let known = chats::get(ctx.conn(), child)?.and_then(|record| record.parent);
    let state = match known {
        Some(known) if !may => known.state.lowered(word, ctx.now_ms()),
        _ => *word,
    };
    let said = (!may).then(|| serde_json::to_string(word)).transpose()?;
    let changed = ctx.conn().execute(
        "UPDATE chats SET parent_state = ?4, parent_device = ?3, parent_said = ?5 \
         WHERE id = ?1 AND parent = ?2",
        params![
            key(&child),
            key(&parent),
            device.to_ascii_lowercase(),
            serde_json::to_string(&state)?,
            said
        ],
    )?;
    if changed == 0 {
        return Ok(false);
    }
    follow(ctx, child)?;
    ctx.changed(Change::Chats);
    ctx.changed(Change::Chat(child));
    Ok(true)
}

/// Subchats on other devices that haven't confirmed what counts of their
/// parent now: `(child, parent, device, state)`.
pub fn untold(conn: &Connection) -> Result<Vec<(ChatId, ChatId, String, ParentState)>, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT child, parent, device, told FROM subchats WHERE device IS NOT NULL ORDER BY parent",
    )?;
    let mut rows = statement.query([])?;
    let mut last: Option<(ChatId, Option<ParentState>)> = None;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let child = chat_id(&row.get::<_, Vec<u8>>(0)?)?;
        let parent = chat_id(&row.get::<_, Vec<u8>>(1)?)?;
        if last.as_ref().is_none_or(|(id, _)| *id != parent) {
            last = Some((
                parent,
                chats::get(conn, parent)?.map(|record| ParentState::of(&record)),
            ));
        }
        let Some(state) = last.as_ref().and_then(|(_, state)| *state) else {
            continue;
        };
        let told = row
            .get::<_, Option<String>>(3)?
            .and_then(|text| serde_json::from_str::<ParentState>(&text).ok());
        if told != Some(state) {
            out.push((child, parent, row.get(2)?, state));
        }
    }
    Ok(out)
}

/// The start of `child` on another device came to nothing.
pub fn forget(ctx: &mut WriteCtx<'_>, child: ChatId) -> Result<(), StoreError> {
    ctx.conn()
        .execute("DELETE FROM subchats WHERE child = ?1", [key(&child)])?;
    Ok(())
}

pub fn set_told(
    ctx: &mut WriteCtx<'_>,
    child: ChatId,
    state: &ParentState,
) -> Result<(), StoreError> {
    ctx.conn().execute(
        "UPDATE subchats SET told = ?2 WHERE child = ?1",
        params![key(&child), serde_json::to_string(state)?],
    )?;
    Ok(())
}

// MARK: Posts

/// What one of the two chats is still to be told by the app.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Post {
    /// To the parent: a report, a question or a proposal.
    Message { message: Message },
    /// To the parent: the user answered first, or nobody can any more.
    Closed { ask: Uuid },
    /// To the subchat: its parent's answer, or its reason against a proposal.
    Answer { ask: Uuid, text: String },
    /// To the subchat: the user has to answer this one.
    PassOn { ask: Uuid },
    /// To the subchat: its parent was deleted.
    Orphaned,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waiting {
    pub id: Uuid,
    pub project: ProjectId,
    pub source: ChatId,
    pub target: ChatId,
    /// The target's device as last known; `None`: here, or not known.
    pub device: Option<String>,
    pub restricted: bool,
    pub post: Post,
}

pub fn post(ctx: &mut WriteCtx<'_>, waiting: &Waiting) -> Result<(), StoreError> {
    let now = ctx.now_ms() as i64;
    ctx.conn().execute(
        "INSERT OR IGNORE INTO subchat_posts \
         (id, source, target, device, restricted, post, created_ms, project) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            waiting.id.as_bytes().as_slice(),
            key(&waiting.source),
            key(&waiting.target),
            waiting.device,
            waiting.restricted,
            serde_json::to_string(&waiting.post)?,
            now,
            waiting.project.as_bytes().as_slice()
        ],
    )?;
    // Wakes the delivery.
    ctx.changed(Change::Chats);
    ctx.changed(Change::Chat(waiting.target));
    Ok(())
}

/// Everything not told yet, in the order it happened.
pub fn posts(conn: &Connection) -> Result<Vec<Waiting>, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT id, source, target, device, restricted, post, project FROM subchat_posts ORDER BY rowid",
    )?;
    let mut rows = statement.query([])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        // One this version can't read must not hold back the others.
        let Ok(post) = serde_json::from_str(&row.get::<_, String>(5)?) else {
            continue;
        };
        out.push(Waiting {
            id: uuid(&row.get::<_, Vec<u8>>(0)?)?,
            source: chat_id(&row.get::<_, Vec<u8>>(1)?)?,
            target: chat_id(&row.get::<_, Vec<u8>>(2)?)?,
            device: row.get(3)?,
            restricted: row.get(4)?,
            post,
            project: ProjectId::from_slice(&row.get::<_, Vec<u8>>(6)?)
                .ok_or_else(|| StoreError::Corrupt("subchat project".into()))?,
        });
    }
    Ok(out)
}

pub fn posted(ctx: &mut WriteCtx<'_>, id: Uuid) -> Result<(), StoreError> {
    ctx.conn().execute(
        "DELETE FROM subchat_posts WHERE id = ?1",
        [id.as_bytes().as_slice()],
    )?;
    Ok(())
}

/// An answer that hasn't left yet, to an ask somebody else answered.
pub fn drop_answer(ctx: &mut WriteCtx<'_>, parent: ChatId, ask: Uuid) -> Result<(), StoreError> {
    ctx.conn().execute(
        "DELETE FROM subchat_posts WHERE source = ?1 AND json_extract(post, '$.ask') = ?2",
        params![key(&parent), ask.to_string()],
    )?;
    Ok(())
}

/// Posts from the parent to its subchat.
fn post_down(
    ctx: &mut WriteCtx<'_>,
    parent: ChatId,
    child: ChatId,
    post: Post,
) -> Result<(), StoreError> {
    let device = device_of(ctx.conn(), child)?;
    let record = chats::get(ctx.conn(), parent)?.ok_or(StoreError::NotFound("chat"))?;
    let restricted = record.mark.restricted;
    let id = ctx.ids().new_uuid();
    self::post(
        ctx,
        &Waiting {
            id,
            project: record.project,
            source: parent,
            target: child,
            device,
            restricted,
            post,
        },
    )
}

/// Posts from a subchat to its parent; nothing for any other chat.
pub fn post_up(ctx: &mut WriteCtx<'_>, child: ChatId, post: Post) -> Result<bool, StoreError> {
    let Some(record) = chats::get(ctx.conn(), child)? else {
        return Ok(false);
    };
    let Some(parent) = record.parent else {
        return Ok(false);
    };
    let id = match &post {
        Post::Message { message } => message.id,
        _ => ctx.ids().new_uuid(),
    };
    self::post(
        ctx,
        &Waiting {
            id,
            project: record.project,
            source: child,
            target: parent.chat,
            device: parent.device,
            restricted: record.mark.restricted,
            post,
        },
    )?;
    Ok(true)
}

/// Stores what became of a subchat for its parent. Written in the same
/// transaction as what it reports. Nothing for any other chat.
pub fn report(
    ctx: &mut WriteCtx<'_>,
    child: ChatId,
    outcome: Outcome,
    text: String,
    wakes: bool,
) -> Result<bool, StoreError> {
    tell(ctx, child, Topic::Report { outcome }, text, wakes)
}

/// A report that waits until it is known whether its turn goes on.
#[derive(Debug, Deserialize, Serialize)]
struct Held {
    outcome: Outcome,
    text: String,
    wakes: bool,
}

/// Whether the turn of `child` that ends is the parent's, so the parent waits
/// for it. `own`: by the turn itself. `None`: it goes on with the one before
/// and counts like that one.
pub fn parents_turn(
    ctx: &mut WriteCtx<'_>,
    child: ChatId,
    own: Option<bool>,
) -> Result<bool, StoreError> {
    let theirs = ctx.conn().query_row(
        "UPDATE chats SET parents_turn = coalesce(?2, parents_turn) WHERE id = ?1 \
         RETURNING parents_turn",
        params![key(&child), own],
        |row| row.get(0),
    );
    Ok(theirs.optional()?.unwrap_or(false))
}

/// Whether the last turn of `child` that ended was its parent's
/// ([`parents_turn`]).
pub fn last_was_parents(conn: &Connection, child: ChatId) -> Result<bool, StoreError> {
    Ok(conn
        .prepare_cached("SELECT parents_turn FROM chats WHERE id = ?1")?
        .query_row([key(&child)], |row| row.get(0))
        .optional()?
        .unwrap_or(false))
}

/// [`report`] for a turn that is about to go on by itself. Until then the
/// parent hears nothing: the turn that follows reports for both.
pub fn hold_report(
    ctx: &mut WriteCtx<'_>,
    child: ChatId,
    outcome: Outcome,
    text: String,
    wakes: bool,
) -> Result<(), StoreError> {
    if parent(ctx.conn(), child)?.is_none() {
        return Ok(());
    }
    let held = Held {
        outcome,
        text,
        wakes,
    };
    set_held(ctx, child, Some(&serde_json::to_string(&held)?))
}

/// The held report's turn goes on.
pub fn drop_held(ctx: &mut WriteCtx<'_>, child: ChatId) -> Result<(), StoreError> {
    set_held(ctx, child, None)
}

fn set_held(ctx: &mut WriteCtx<'_>, child: ChatId, held: Option<&str>) -> Result<(), StoreError> {
    ctx.conn().execute(
        "UPDATE chats SET held_report = ?2 WHERE id = ?1",
        params![key(&child), held],
    )?;
    Ok(())
}

/// The turn doesn't go on by itself after all: the parent gets the report.
/// `stopped`: because the user stopped the chat. Nothing without one.
pub fn send_held(ctx: &mut WriteCtx<'_>, child: ChatId, stopped: bool) -> Result<(), StoreError> {
    let held: Option<String> = ctx
        .conn()
        .query_row(
            "SELECT held_report FROM chats WHERE id = ?1",
            [key(&child)],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    let Some(held) = held else {
        return Ok(());
    };
    drop_held(ctx, child)?;
    if stopped {
        report_end(ctx, child, Outcome::Stopped)?;
        return answered(ctx, child);
    }
    let held: Held = serde_json::from_str(&held)?;
    report(ctx, child, held.outcome, held.text, held.wakes)?;
    if held.wakes {
        answered(ctx, child)?;
    }
    Ok(())
}

/// [`send_held`] for every chat, when the app starts: nothing goes on by
/// itself any more.
pub fn send_all_held(ctx: &mut WriteCtx<'_>) -> Result<(), StoreError> {
    let chats: Vec<Vec<u8>> = ctx
        .conn()
        .prepare("SELECT id FROM chats WHERE held_report IS NOT NULL")?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    for chat in chats {
        send_held(ctx, chat_id(&chat)?, false)?;
    }
    Ok(())
}

/// Asks the parent first: a question or proposal of a subchat, until
/// [`ASK_MS`] from now. False for any other chat.
pub fn ask(
    ctx: &mut WriteCtx<'_>,
    child: ChatId,
    ask: Uuid,
    kind: AskKind,
    text: String,
) -> Result<bool, StoreError> {
    let Some(parent) = parent(ctx.conn(), child)? else {
        return Ok(false);
    };
    if reads_only(ctx.conn(), child)? {
        return Ok(false);
    }
    let until_ms = Some(ctx.now_ms() + ASK_MS);
    open_ask(
        ctx,
        &Ask {
            ask,
            chat: child,
            other: parent,
            kind,
            until_ms,
        },
    )?;
    let topic = match kind {
        AskKind::Question => Topic::Question { ask },
        AskKind::Proposal => Topic::Proposal { ask },
    };
    tell(ctx, child, topic, text, true)
}

/// The start of `text` of at most `limit` bytes.
pub fn cut(text: &str, limit: usize) -> &str {
    if text.len() <= limit {
        return text;
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// A review's words go to the user, never to the agent it reviews.
fn reads_only(conn: &Connection, child: ChatId) -> Result<bool, StoreError> {
    Ok(chats::get(conn, child)?.is_some_and(|record| record.reads_only))
}

fn tell(
    ctx: &mut WriteCtx<'_>,
    child: ChatId,
    topic: Topic,
    text: String,
    wakes: bool,
) -> Result<bool, StoreError> {
    let Some(record) = chats::get(ctx.conn(), child)? else {
        return Ok(false);
    };
    let Some(parent) = record.parent.filter(|_| !record.reads_only) else {
        return Ok(false);
    };
    let message = Message {
        id: ctx.ids().new_uuid(),
        project: record.project,
        source: child,
        draft: Draft {
            chat: parent.chat,
            kind: if wakes { Kind::Request } else { Kind::Info },
            // A longer one could never arrive, and would hold back the next.
            text: cut(&text, conversation::TOPIC_LIMIT).to_owned(),
            reply_to: None,
            wake_on_receipt: false,
            topic: Some(topic),
        },
        permission: conversation::UNDER.into(),
        status: Status::Delivered,
        reported: false,
        dispatched: true,
    };
    post_up(ctx, child, Post::Message { message })
}

/// `device` may use this one again: what it said meanwhile about the parents
/// it has counts in full.
pub(crate) fn allowed_again(ctx: &mut WriteCtx<'_>, device: &str) -> Result<(), StoreError> {
    let said: Vec<(Vec<u8>, String)> = ctx
        .conn()
        .prepare_cached(
            "SELECT id, parent_device FROM chats \
             WHERE parent_said IS NOT NULL AND parent_device IS NOT NULL",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (child, on) in said {
        if !devices::successor(ctx.conn(), &on)?.eq_ignore_ascii_case(device) {
            continue;
        }
        ctx.conn().execute(
            "UPDATE chats SET parent_state = parent_said, parent_said = NULL WHERE id = ?1",
            [&child],
        )?;
        if let Some(child) = ChatId::from_slice(&child) {
            follow(ctx, child)?;
        }
        ctx.changed(Change::Chats);
    }
    Ok(())
}

/// A turn of `child` ended with a report that says so to the parent: what it
/// asked and the subchat had read is answered.
pub fn answered(ctx: &mut WriteCtx<'_>, child: ChatId) -> Result<(), StoreError> {
    let Some(parent) = parent(ctx.conn(), child)? else {
        return Ok(());
    };
    let unread = unread(ctx.conn(), child, parent)?;
    ctx.conn().execute(
        "UPDATE chats SET parent_answered = json_object('rows', \
             (SELECT coalesce(MAX(seq), 0) FROM transcript WHERE chat = ?1), \
             'unread', json(?2)) WHERE id = ?1",
        params![key(&child), serde_json::to_string(&unread)?],
    )?;
    Ok(())
}

/// Whether the parent of `child` waits for its answer: a request the subchat
/// hasn't read, or hasn't replied to in a message or in a report since
/// ([`answered`]).
pub fn owes_answer(conn: &Connection, child: ChatId) -> Result<bool, StoreError> {
    let Some(parent) = parent(conn, child)? else {
        return Ok(false);
    };
    Ok(conn
        .prepare_cached(
            "SELECT 1 FROM transcript t JOIN chats c ON c.id = t.chat \
             WHERE t.chat = ?1 AND json_valid(t.row) \
             AND json_extract(t.row, '$.row') = 'conversation' \
             AND json_extract(t.row, '$.message.source') = ?2 \
             AND json_extract(t.row, '$.message.draft.kind') = 'request' \
             AND (json_extract(t.row, '$.message.status') = 'delivered' \
                 OR c.parent_answered IS NULL \
                 OR t.seq > json_extract(c.parent_answered, '$.rows') \
                 OR json_extract(t.row, '$.message.id') IN \
                     (SELECT value FROM json_each(c.parent_answered, '$.unread'))) \
             AND NOT EXISTS (SELECT 1 FROM transcript r WHERE r.chat = ?1 \
                 AND json_valid(r.row) AND json_extract(r.row, '$.row') = 'conversation' \
                 AND json_extract(r.row, '$.message.draft.replyTo') = \
                     json_extract(t.row, '$.message.id'))",
        )?
        .exists(params![key(&child), parent.to_string()])?)
}

/// The parent's messages the subchat hasn't read, as their IDs.
fn unread(conn: &Connection, child: ChatId, parent: ChatId) -> Result<Vec<Uuid>, StoreError> {
    Ok(crate::conversation::pending(conn, Some(child))?
        .into_iter()
        .filter(|(_, m)| m.source == parent && m.status == Status::Delivered)
        .map(|(_, m)| m.id)
        .collect())
}

/// The user stopped, archived or deleted the subchat. Written before its
/// mailbox closes, so the report still knows what wasn't read.
pub fn report_end(
    ctx: &mut WriteCtx<'_>,
    child: ChatId,
    outcome: Outcome,
) -> Result<(), StoreError> {
    let Some(parent) = parent(ctx.conn(), child)? else {
        return Ok(());
    };
    let mut text = match outcome {
        Outcome::Archived => "The user archived this subchat. It gets no messages any more.",
        Outcome::Deleted => "The user deleted this subchat.",
        _ => "The user stopped this subchat.",
    }
    .to_owned();
    let unread = unread(ctx.conn(), child, parent)?;
    if !unread.is_empty() {
        let list: Vec<String> = unread.iter().map(Uuid::to_string).collect();
        text.push_str(&format!(
            " It didn't read your messages {}.",
            list.join(", ")
        ));
    }
    // This is the later word.
    drop_held(ctx, child)?;
    let waits = owes_answer(ctx.conn(), child)?;
    report(ctx, child, outcome, text, waits)?;
    Ok(())
}

/// Closes every ask of a subchat its parent still has: nobody waits for
/// them any more.
pub fn close_asks(
    ctx: &mut WriteCtx<'_>,
    child: ChatId,
    kind: Option<AskKind>,
) -> Result<(), StoreError> {
    for ask in asks_where(ctx.conn(), "AND until_ms IS NOT NULL", child)? {
        if kind.is_none_or(|kind| kind == ask.kind) {
            close_ask(ctx, child, ask.ask)?;
            post_up(ctx, child, Post::Closed { ask: ask.ask })?;
        }
    }
    Ok(())
}

// MARK: Asks

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AskKind {
    Question,
    Proposal,
}

impl AskKind {
    fn as_str(self) -> &'static str {
        match self {
            AskKind::Question => "question",
            AskKind::Proposal => "proposal",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ask {
    pub ask: Uuid,
    pub chat: ChatId,
    pub other: ChatId,
    pub kind: AskKind,
    pub until_ms: Option<u64>,
}

/// `chat` here has an open ask with `other`: the subchat until `until_ms`,
/// the parent without an end.
pub fn open_ask(ctx: &mut WriteCtx<'_>, ask: &Ask) -> Result<(), StoreError> {
    ctx.conn().execute(
        "INSERT OR IGNORE INTO subchat_asks (ask, chat, other, kind, until_ms) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            ask.ask.as_bytes().as_slice(),
            key(&ask.chat),
            key(&ask.other),
            ask.kind.as_str(),
            ask.until_ms.map(|ms| ms as i64)
        ],
    )?;
    ctx.changed(Change::Chat(ask.chat));
    ctx.changed(Change::Chats);
    Ok(())
}

/// Closes `chat`'s side of an ask; false when it was closed before, so the
/// first answer counts.
pub fn close_ask(ctx: &mut WriteCtx<'_>, chat: ChatId, ask: Uuid) -> Result<bool, StoreError> {
    let closed = ctx.conn().execute(
        "DELETE FROM subchat_asks WHERE ask = ?1 AND chat = ?2",
        params![ask.as_bytes().as_slice(), key(&chat)],
    )? > 0;
    if closed {
        ctx.changed(Change::Chat(chat));
        ctx.changed(Change::Chats);
    }
    Ok(closed)
}

fn asks_where(conn: &Connection, filter: &str, chat: ChatId) -> Result<Vec<Ask>, StoreError> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT ask, chat, other, kind, until_ms FROM subchat_asks WHERE chat = ?1 {filter} \
         ORDER BY ask"
    ))?;
    let mut rows = statement.query([key(&chat)])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(Ask {
            ask: uuid(&row.get::<_, Vec<u8>>(0)?)?,
            chat: chat_id(&row.get::<_, Vec<u8>>(1)?)?,
            other: chat_id(&row.get::<_, Vec<u8>>(2)?)?,
            kind: match row.get::<_, String>(3)?.as_str() {
                "proposal" => AskKind::Proposal,
                _ => AskKind::Question,
            },
            until_ms: row.get::<_, Option<i64>>(4)?.map(|ms| ms.max(0) as u64),
        });
    }
    Ok(out)
}

/// The asks open for `chat` here.
pub fn asks(conn: &Connection, chat: ChatId) -> Result<Vec<Ask>, StoreError> {
    asks_where(conn, "", chat)
}

/// Whether the parent of `chat` here has the ask, so the user needn't be
/// asked yet.
pub fn with_parent(conn: &Connection, chat: ChatId, ask: Uuid) -> Result<bool, StoreError> {
    Ok(conn
        .prepare_cached(
            "SELECT 1 FROM subchat_asks WHERE ask = ?1 AND chat = ?2 AND until_ms IS NOT NULL",
        )?
        .exists(params![ask.as_bytes().as_slice(), key(&chat)])?)
}

/// Asks of subchats here that their parents kept until `now_ms`.
pub fn overdue(conn: &Connection, now_ms: u64) -> Result<Vec<(ChatId, Uuid)>, StoreError> {
    let mut statement =
        conn.prepare_cached("SELECT chat, ask FROM subchat_asks WHERE until_ms <= ?1")?;
    let mut rows = statement.query([now_ms as i64])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push((
            chat_id(&row.get::<_, Vec<u8>>(0)?)?,
            uuid(&row.get::<_, Vec<u8>>(1)?)?,
        ));
    }
    Ok(out)
}

/// When the next ask goes to the user.
pub fn next_overdue(conn: &Connection) -> Result<Option<u64>, StoreError> {
    let next: Option<i64> =
        conn.query_row("SELECT MIN(until_ms) FROM subchat_asks", [], |row| {
            row.get(0)
        })?;
    Ok(next.map(|ms| ms.max(0) as u64))
}

/// The parent's agent has read the ask: it is due with its turn.
pub(crate) fn seen(ctx: &mut WriteCtx<'_>, chat: ChatId, ask: Uuid) -> Result<(), StoreError> {
    ctx.conn().execute(
        "UPDATE subchat_asks SET seen = 1 WHERE ask = ?1 AND chat = ?2",
        params![ask.as_bytes().as_slice(), key(&chat)],
    )?;
    Ok(())
}

/// A parent's turn ended: what its agent read and didn't answer goes to the
/// user, and everything where it won't go on by itself (`all`).
pub fn pass_on_open(ctx: &mut WriteCtx<'_>, parent: ChatId, all: bool) -> Result<(), StoreError> {
    let filter = if all {
        "AND until_ms IS NULL"
    } else {
        "AND until_ms IS NULL AND seen"
    };
    for ask in asks_where(ctx.conn(), filter, parent)? {
        settle(ctx, &ask, Post::PassOn { ask: ask.ask })?;
    }
    Ok(())
}

/// The parent can't take an ask of its subchat, so the user has it.
pub fn send_on(
    ctx: &mut WriteCtx<'_>,
    parent: ChatId,
    child: ChatId,
    ask: Uuid,
) -> Result<(), StoreError> {
    close_ask(ctx, parent, ask)?;
    post_down(ctx, parent, child, Post::PassOn { ask })
}

/// The parent's word on an ask of its subchat: closes it here and tells the
/// subchat.
pub fn settle(ctx: &mut WriteCtx<'_>, ask: &Ask, word: Post) -> Result<bool, StoreError> {
    if !close_ask(ctx, ask.chat, ask.ask)? {
        return Ok(false);
    }
    post_down(ctx, ask.chat, ask.other, word)?;
    Ok(true)
}

// MARK: The end of one of the two

/// The parent is about to be deleted: its subchats become chats of their
/// own. Each keeps the mode that counted, and Full access ends in what came
/// after it in both.
pub(crate) fn orphan_all(ctx: &mut WriteCtx<'_>, parent: ChatId) -> Result<(), StoreError> {
    for child in here(ctx.conn(), parent)? {
        orphan(ctx, child, parent)?;
    }
    for (child, device) in children(ctx.conn(), parent)? {
        if device.is_some() {
            post_down(ctx, parent, child, Post::Orphaned)?;
        }
    }
    ctx.conn()
        .execute("DELETE FROM subchats WHERE parent = ?1", [key(&parent)])?;
    // Nobody is left to read them.
    ctx.conn().execute(
        "DELETE FROM subchat_posts WHERE target = ?1",
        [key(&parent)],
    )?;
    ctx.conn()
        .execute("DELETE FROM subchat_asks WHERE chat = ?1", [key(&parent)])?;
    Ok(())
}

/// A subchat here has no parent any more.
pub fn orphan(ctx: &mut WriteCtx<'_>, child: ChatId, parent: ChatId) -> Result<(), StoreError> {
    let Some(record) = chats::get(ctx.conn(), child)? else {
        return Ok(());
    };
    let Some(link) = record.parent.clone().filter(|link| link.chat == parent) else {
        return Ok(());
    };
    let keeps = if record.own_mode == Mode::FullAccess {
        // As if both had ended.
        let after = ParentState {
            until_ms: None,
            open: false,
            ..link.state
        };
        lower(record.mode_after_full_access(), after.mode_at(ctx.now_ms()))
    } else {
        lower(record.own_mode, link.state.mode_at(ctx.now_ms()))
    };
    ctx.conn().execute(
        "UPDATE chats SET parent = NULL, parent_device = NULL, parent_state = NULL, \
         parent_said = NULL, \
         mode = ?2, full_access_until_ms = NULL, mode_before = NULL, full_access_open = 0, \
         full_access_for = NULL WHERE id = ?1",
        params![key(&child), keeps.as_str()],
    )?;
    ctx.conn()
        .execute("DELETE FROM subchat_posts WHERE source = ?1", [key(&child)])?;
    // What the parent had, the user has now.
    ctx.conn()
        .execute("DELETE FROM subchat_asks WHERE chat = ?1", [key(&child)])?;
    ctx.changed(Change::Chats);
    ctx.changed(Change::Chat(child));
    Ok(())
}

// MARK: Move

/// Before a parent leaves this device with a Move: its subchats here keep
/// what counts of it, and go by that until the new device says otherwise.
pub(crate) fn parent_leaves(
    ctx: &mut WriteCtx<'_>,
    parent: ChatId,
    to: &str,
) -> Result<(), StoreError> {
    if let Some(record) = chats::get(ctx.conn(), parent)? {
        let mut state = ParentState::of(&record);
        if state.mode == Mode::FullAccess {
            // It ends with the Move.
            state.mode = state.after;
            (state.until_ms, state.open) = (None, false);
        }
        let json = serde_json::to_string(&state)?;
        for child in here(ctx.conn(), parent)? {
            ctx.conn().execute(
                "UPDATE chats SET parent_device = ?2, parent_state = ?3, parent_said = NULL WHERE id = ?1",
                params![key(&child), to, json],
            )?;
            // Its own Full access ends with the parent's, by what was just
            // stored: the parent's row is still here.
            let ended = chats::get(ctx.conn(), child)?
                .is_some_and(|record| record.own_mode == Mode::FullAccess);
            if ended {
                end_full_access(ctx, child)?;
            }
        }
        // What was written while the parent moved goes after it.
        ctx.conn().execute(
            "UPDATE subchat_posts SET device = ?2 WHERE target = ?1 AND device IS NULL",
            params![key(&parent), to.to_ascii_lowercase()],
        )?;
        // An answer nobody can check any more: the user gets the question
        // when its time is up.
        ctx.conn().execute(
            "DELETE FROM subchat_posts WHERE source = ?1",
            [key(&parent)],
        )?;
        ctx.conn()
            .execute("DELETE FROM subchat_asks WHERE chat = ?1", [key(&parent)])?;
    }
    forget_children(ctx, parent)
}

pub(crate) fn forget_children(ctx: &mut WriteCtx<'_>, parent: ChatId) -> Result<(), StoreError> {
    ctx.conn()
        .execute("DELETE FROM subchats WHERE parent = ?1", [key(&parent)])?;
    Ok(())
}
