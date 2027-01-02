//! Moving a chat between devices (D11, devices-and-sync.md, "Move").
//!
//! A Move has a row on each side. The source's row decides who owns the
//! chat: until it says `committed`, the source does. The source freezes the
//! chat (status `moving`), the target stages a hidden copy (`arriving`),
//! and only once the target said it has everything does the source commit,
//! in one transaction with deleting its copy. An abort keeps the source
//! as owner. If the user unpairs an unreachable source, the target can
//! recover a fully received chat.

use aitvaras_model::{ChatId, Mode, ProjectId};
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

use crate::chats::{self, COLUMNS, ChatRecord, ChatStatus};
use crate::error::StoreError;
use crate::restricted::Mark;
use crate::store::{Change, WriteCtx};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Source,
    Target,
}

impl Role {
    fn as_str(self) -> &'static str {
        match self {
            Role::Source => "source",
            Role::Target => "target",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveState {
    /// Source: frozen and offered; the source still owns the chat.
    Offered,
    /// Source: the target owns the chat now.
    Committed,
    /// Source: the Move failed; the source owns the chat again.
    Aborted,
    /// Target: receiving; not yet told the source it has everything.
    Staged,
    /// Target: told the source it has everything; waits for its answer.
    Ready,
    /// Target: owns the chat.
    Owned,
    /// Target: dropped what it received.
    Dropped,
}

impl MoveState {
    fn as_str(self) -> &'static str {
        match self {
            MoveState::Offered => "offered",
            MoveState::Committed => "committed",
            MoveState::Aborted => "aborted",
            MoveState::Staged => "staged",
            MoveState::Ready => "ready",
            MoveState::Owned => "owned",
            MoveState::Dropped => "dropped",
        }
    }

    fn parse(text: &str) -> Result<Self, StoreError> {
        Ok(match text {
            "offered" => MoveState::Offered,
            "committed" => MoveState::Committed,
            "aborted" => MoveState::Aborted,
            "staged" => MoveState::Staged,
            "ready" => MoveState::Ready,
            "owned" => MoveState::Owned,
            "dropped" => MoveState::Dropped,
            other => return Err(StoreError::Corrupt(format!("move state {other:?}"))),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MoveRecord {
    pub id: Uuid,
    pub chat: ChatId,
    pub role: Role,
    /// The other device's mesh ID (hex).
    pub peer: String,
    pub state: MoveState,
    pub recovery_requested: bool,
}

/// What the target stores for an arriving chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArrivingChat {
    pub id: ChatId,
    pub project: ProjectId,
    pub agent: String,
    pub title: String,
    pub glyph: String,
    pub archived: bool,
    pub automation_paused: bool,
    pub title_pending: bool,
    pub mode: Mode,
    pub user_started: bool,
    pub created_ms: u64,
    /// How often the chat changed owners, this Move included (mirrors
    /// order their copies by it).
    pub hops: u32,
    /// The chat it continues, with that chat's owner.
    pub continued_from: Option<(ChatId, String)>,
    /// Its handovers (JSON), the one to this device last.
    pub handovers: String,
    pub mark: Mark,
    /// Its subchats and their devices; `None`: this one.
    pub subchats: Vec<(ChatId, Option<String>)>,
}

fn move_record(row: &rusqlite::Row<'_>) -> Result<MoveRecord, StoreError> {
    let id: Vec<u8> = row.get(0)?;
    let chat: Vec<u8> = row.get(1)?;
    let role: String = row.get(2)?;
    let state: String = row.get(4)?;
    Ok(MoveRecord {
        id: Uuid::from_slice(&id).map_err(|_| StoreError::Corrupt("move id".into()))?,
        chat: ChatId::from_slice(&chat).ok_or_else(|| StoreError::Corrupt("move chat".into()))?,
        role: match role.as_str() {
            "source" => Role::Source,
            "target" => Role::Target,
            other => return Err(StoreError::Corrupt(format!("move role {other:?}"))),
        },
        peer: row.get(3)?,
        state: MoveState::parse(&state)?,
        recovery_requested: row.get(5)?,
    })
}

const MOVE_COLUMNS: &str = "id, chat, role, peer, state, recovery_requested";

pub fn get(conn: &Connection, id: Uuid) -> Result<Option<MoveRecord>, StoreError> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {MOVE_COLUMNS} FROM chat_moves WHERE id = ?1"
    ))?;
    let mut rows = statement.query([id.as_bytes().as_slice()])?;
    match rows.next()? {
        Some(row) => Ok(Some(move_record(row)?)),
        None => Ok(None),
    }
}

/// Moves of one role in the given states, oldest first.
pub fn in_states(
    conn: &Connection,
    role: Role,
    states: &[MoveState],
) -> Result<Vec<MoveRecord>, StoreError> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {MOVE_COLUMNS} FROM chat_moves WHERE role = ?1 ORDER BY created_ms, id"
    ))?;
    let mut rows = statement.query([role.as_str()])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let record = move_record(row)?;
        if states.contains(&record.state) {
            out.push(record);
        }
    }
    Ok(out)
}

/// The device a chat this device owned was moved to, if it was.
pub fn moved_to(conn: &Connection, chat: ChatId) -> Result<Option<String>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT peer FROM chat_moves WHERE chat = ?1 AND role = 'source' \
             AND state = 'committed' ORDER BY updated_ms DESC LIMIT 1",
            [chat.as_bytes().as_slice()],
            |row| row.get(0),
        )
        .optional()?)
}

fn set_state(ctx: &mut WriteCtx<'_>, id: Uuid, state: MoveState) -> Result<(), StoreError> {
    let now = ctx.now_ms() as i64;
    ctx.conn().execute(
        "UPDATE chat_moves SET state = ?2, updated_ms = ?3 WHERE id = ?1",
        params![id.as_bytes().as_slice(), state.as_str(), now],
    )?;
    Ok(())
}

fn insert(
    ctx: &mut WriteCtx<'_>,
    id: Uuid,
    chat: ChatId,
    role: Role,
    peer: &str,
    state: MoveState,
    prior: Option<ChatStatus>,
) -> Result<(), StoreError> {
    let now = ctx.now_ms() as i64;
    ctx.conn().execute(
        "INSERT INTO chat_moves (id, chat, role, peer, state, prior_status, created_ms, updated_ms) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
        params![
            id.as_bytes().as_slice(),
            chat.as_bytes().as_slice(),
            role.as_str(),
            peer,
            state.as_str(),
            prior.map(ChatStatus::as_str),
            now
        ],
    )?;
    Ok(())
}

// MARK: Source

pub fn check_worker_move(conn: &rusqlite::Connection, chat: ChatId) -> Result<(), StoreError> {
    if crate::workers::pending(conn, chat)? {
        return Err(StoreError::Refused(
            "Answer the subchat's start card, or wait for its start, before moving this chat.",
        ));
    }
    if crate::reviews::runs(conn, chat)? {
        return Err(StoreError::Refused(crate::reviews::RUNS));
    }
    if chats::get(conn, chat)?.is_some_and(|record| record.reads_only) {
        return Err(StoreError::Refused(
            "A review stays on the device it was started on.",
        ));
    }
    // Move does not yet carry the parent.
    if crate::subchats::parent(conn, chat)?.is_some() {
        return Err(StoreError::Refused(
            "A subchat stays on the device it was started on.",
        ));
    }
    Ok(())
}

/// Freezes an idle chat for a Move to `peer`. Refused while a turn runs or
/// waits, while a message is held for its handover card, or while another
/// Move of it is open.
pub fn freeze(
    ctx: &mut WriteCtx<'_>,
    id: Uuid,
    chat: ChatId,
    peer: &str,
) -> Result<ChatRecord, StoreError> {
    let record = chats::get(ctx.conn(), chat)?.ok_or(StoreError::NotFound("chat"))?;
    if record.status.is_active() {
        return Err(StoreError::Refused("a turn is running"));
    }
    if record.status == ChatStatus::Moving {
        return Err(StoreError::Refused("the chat is already moving"));
    }
    check_worker_move(ctx.conn(), chat)?;
    // The card for a held message stays here, so the message does too.
    if crate::backends::wait(ctx.conn(), chat)?.is_some() {
        return Err(StoreError::Refused("Answer the waiting card first."));
    }
    if crate::proposals::has_unresolved(ctx.conn(), chat)? {
        return Err(StoreError::Refused(
            "Resolve the chat's configuration proposal before moving it.",
        ));
    }
    insert(
        ctx,
        id,
        chat,
        Role::Source,
        peer,
        MoveState::Offered,
        Some(record.status),
    )?;
    chats::set_status(ctx, chat, ChatStatus::Moving, None)?;
    chats::get(ctx.conn(), chat)?.ok_or(StoreError::NotFound("chat"))
}

/// Keeps the signed handovers of a Move this device is the source of,
/// sent to the target only once it commits.
pub fn set_handovers(ctx: &mut WriteCtx<'_>, id: Uuid, handovers: &str) -> Result<(), StoreError> {
    ctx.conn().execute(
        "UPDATE chat_moves SET handovers = ?2 WHERE id = ?1 AND role = 'source'",
        params![id.as_bytes().as_slice(), handovers],
    )?;
    Ok(())
}

/// The chat arriving with Move `id` and how often it changed owners.
pub fn arriving_chat(conn: &Connection, id: Uuid) -> Result<Option<(ChatId, u32)>, StoreError> {
    let found: Option<(Vec<u8>, u32)> = conn
        .query_row(
            "SELECT id, hops FROM chats WHERE arriving = ?1",
            [id.as_bytes().as_slice()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    Ok(found.and_then(|(chat, hops)| Some((ChatId::from_slice(&chat)?, hops))))
}

/// The handovers kept for a committed Move this device was the source of.
pub fn committed_handovers(conn: &Connection, id: Uuid) -> Result<Option<String>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT handovers FROM chat_moves WHERE id = ?1 AND role = 'source' \
             AND state = 'committed'",
            [id.as_bytes().as_slice()],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten())
}

/// Ends an offered Move without handing the chat over: the chat is
/// unfrozen and stays here. Returns false when the Move wasn't offered
/// (already committed or aborted).
pub fn abort(ctx: &mut WriteCtx<'_>, id: Uuid) -> Result<bool, StoreError> {
    let (state, chat, prior): (String, Vec<u8>, Option<String>) = match ctx
        .conn()
        .query_row(
            "SELECT state, chat, prior_status FROM chat_moves WHERE id = ?1 AND role = 'source'",
            [id.as_bytes().as_slice()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?
    {
        Some(found) => found,
        None => return Ok(false),
    };
    if state != MoveState::Offered.as_str() {
        return Ok(false);
    }
    set_state(ctx, id, MoveState::Aborted)?;
    let chat = ChatId::from_slice(&chat).ok_or_else(|| StoreError::Corrupt("move chat".into()))?;
    let prior = match prior.as_deref() {
        Some(text) => ChatStatus::parse(text)?,
        None => ChatStatus::Idle,
    };
    if chats::get(ctx.conn(), chat)?.is_some() {
        chats::set_status(ctx, chat, prior, None)?;
    }
    Ok(true)
}

/// The target has everything: the chat is its now. Deletes this device's
/// copy in the same transaction. Returns whether the Move is committed
/// (also when it already was); false when it was aborted.
pub fn commit(ctx: &mut WriteCtx<'_>, id: Uuid, peer: &str) -> Result<bool, StoreError> {
    let Some(record) = get(ctx.conn(), id)? else {
        return Ok(false);
    };
    if record.role != Role::Source || record.peer != peer {
        return Ok(false);
    }
    match record.state {
        MoveState::Committed => return Ok(true),
        MoveState::Offered => {}
        _ => return Ok(false),
    }
    set_state(ctx, id, MoveState::Committed)?;
    crate::subchats::parent_leaves(ctx, record.chat, peer)?;
    let chat = record.chat.as_bytes().as_slice().to_vec();
    ctx.conn()
        .execute("DELETE FROM transcript WHERE chat = ?1", [&chat])?;
    ctx.conn()
        .execute("DELETE FROM chats WHERE id = ?1", [&chat])?;
    // Its queue and wake-ups went with it.
    crate::turns::forget(ctx, &chat)?;
    ctx.changed(Change::Chats);
    ctx.changed(Change::Chat(record.chat));
    Ok(true)
}

/// At startup: an offered Move can't finish once the source restarted,
/// so each is aborted and its chat unfrozen.
pub fn abort_offered(ctx: &mut WriteCtx<'_>) -> Result<Vec<MoveRecord>, StoreError> {
    let open = in_states(ctx.conn(), Role::Source, &[MoveState::Offered])?;
    for record in &open {
        abort(ctx, record.id)?;
    }
    Ok(open)
}

// MARK: Target

/// Stages an arriving chat, hidden until the Move commits. Refused when
/// this device already has the chat (or another Move of it). Staging the
/// same Move again changes nothing.
pub fn stage(
    ctx: &mut WriteCtx<'_>,
    id: Uuid,
    chat: &ArrivingChat,
    peer: &str,
) -> Result<(), StoreError> {
    if let Some(existing) = get(ctx.conn(), id)? {
        return if existing.role == Role::Target
            && existing.peer == peer
            && existing.chat == chat.id
            && existing.state == MoveState::Staged
        {
            Ok(())
        } else {
            Err(StoreError::Refused("this Move was already handled"))
        };
    }
    let present: bool = ctx.conn().query_row(
        "SELECT EXISTS(SELECT 1 FROM chats WHERE id = ?1)",
        [chat.id.as_bytes().as_slice()],
        |row| row.get(0),
    )?;
    if present {
        return Err(StoreError::Refused("this device already has the chat"));
    }
    insert(
        ctx,
        id,
        chat.id,
        Role::Target,
        peer,
        MoveState::Staged,
        None,
    )?;
    ctx.conn().execute(
        "INSERT INTO chats (id, project, agent, title, status, created_ms, updated_ms, mode, \
         user_started, arriving, hops, continued_from, continued_owner, handovers, glyph, archived, title_pending, automation_paused, queue_paused, restricted, web_answer) \
         VALUES (?1, ?2, ?3, ?4, 'idle', ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?17, ?18, ?19)",
        params![
            chat.id.as_bytes().as_slice(),
            chat.project.as_bytes().as_slice(),
            chat.agent,
            chat.title,
            chat.created_ms as i64,
            ctx.now_ms() as i64,
            chat.mode.as_str(),
            i64::from(chat.user_started),
            id.as_bytes().as_slice(),
            chat.hops,
            chat.continued_from
                .as_ref()
                .map(|(from, _)| from.as_bytes().to_vec()),
            chat.continued_from.as_ref().map(|(_, owner)| owner.clone()),
            chat.handovers,
            chat.glyph,
            chat.archived,
            chat.title_pending,
            chat.automation_paused,
            chat.mark.restricted,
            chat.mark.web,
        ],
    )?;
    for (child, device) in &chat.subchats {
        crate::subchats::record_moved(ctx, chat.id, *child, device.as_deref())?;
    }
    Ok(())
}

/// Stores an arriving chat's transcript, numbered from 1 without gaps.
pub fn write_arriving_rows(
    ctx: &mut WriteCtx<'_>,
    id: Uuid,
    chat: ChatId,
    rows: &[String],
) -> Result<(), StoreError> {
    let arriving: Option<Vec<u8>> = ctx
        .conn()
        .query_row(
            "SELECT arriving FROM chats WHERE id = ?1",
            [chat.as_bytes().as_slice()],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    if arriving.as_deref() != Some(id.as_bytes().as_slice()) {
        return Err(StoreError::NotFound("arriving chat"));
    }
    let key = chat.as_bytes().as_slice().to_vec();
    ctx.conn()
        .execute("DELETE FROM transcript WHERE chat = ?1", [&key])?;
    {
        let mut insert = ctx.conn().prepare_cached(
            "INSERT INTO transcript (chat, seq, rev, row) VALUES (?1, ?2, 1, ?3)",
        )?;
        for (index, row) in rows.iter().enumerate() {
            insert.execute(params![key, index as i64 + 1, row])?;
        }
    }
    ctx.conn().execute(
        "UPDATE chats SET rows = ?2, rev = 1 WHERE id = ?1",
        params![key, rows.len() as i64],
    )?;
    Ok(())
}

/// The target is about to tell the source it has everything. From here on
/// the target awaits the source's answer or an explicit unpair.
pub fn mark_ready(ctx: &mut WriteCtx<'_>, id: Uuid) -> Result<(), StoreError> {
    match get(ctx.conn(), id)? {
        Some(record) if record.role == Role::Target && record.state == MoveState::Staged => {
            set_state(ctx, id, MoveState::Ready)
        }
        Some(record) if record.role == Role::Target && record.state == MoveState::Ready => Ok(()),
        _ => Err(StoreError::NotFound("staged move")),
    }
}

/// Records an explicit unpair for the peer's incomplete arrivals. A staged
/// copy still needs to finish receiving before it can be recovered.
pub fn request_recovery(ctx: &mut WriteCtx<'_>, peer: &str) -> Result<(), StoreError> {
    ctx.conn().execute(
        "UPDATE chat_moves SET recovery_requested = 1 \
         WHERE role = 'target' AND peer = ?1 AND state IN ('staged', 'ready')",
        [peer],
    )?;
    Ok(())
}

/// [`request_recovery`] for every peer's arrivals.
pub fn request_all_recovery(ctx: &mut WriteCtx<'_>) -> Result<(), StoreError> {
    ctx.conn().execute(
        "UPDATE chat_moves SET recovery_requested = 1 \
         WHERE role = 'target' AND state IN ('staged', 'ready')",
        [],
    )?;
    Ok(())
}

/// Takes ownership after commit, or under a new ID after explicit unpair.
/// The Move record keeps the original chat ID and source as provenance.
pub fn own(
    ctx: &mut WriteCtx<'_>,
    id: Uuid,
    recovered_as: Option<ChatId>,
    catch_up: &str,
    row: &str,
) -> Result<bool, StoreError> {
    let Some(record) = get(ctx.conn(), id)? else {
        return Ok(false);
    };
    if record.role != Role::Target {
        return Ok(false);
    }
    match record.state {
        MoveState::Owned => return Ok(true),
        MoveState::Ready if recovered_as.is_none() || record.recovery_requested => {}
        _ => return Ok(false),
    }
    let chat = recovered_as.unwrap_or(record.chat);
    let original = record.chat.as_bytes().as_slice();
    let key = chat.as_bytes().as_slice();
    let now = ctx.now_ms() as i64;
    let updated = ctx.conn().execute(
        "UPDATE chats SET id = ?2, arriving = NULL, catch_up = ?3, updated_ms = ?4 \
         WHERE id = ?1 AND arriving = ?5",
        params![original, key, catch_up, now, id.as_bytes().as_slice()],
    )?;
    if updated == 0 {
        return Err(StoreError::NotFound("arriving chat"));
    }
    // Its subchats are the original's, wherever that went on.
    if recovered_as.is_some() {
        crate::subchats::forget_children(ctx, record.chat)?;
        ctx.conn().execute(
            "UPDATE transcript SET chat = ?2 WHERE chat = ?1",
            params![original, key],
        )?;
        // A new chat: the original's Moves don't prove anything about it.
        ctx.conn().execute(
            "UPDATE chats SET hops = 0, handovers = NULL WHERE id = ?1",
            params![key],
        )?;
    }
    // Those on this device have their parent beside them now.
    ctx.conn().execute(
        "UPDATE chats SET parent_device = NULL, parent_state = NULL, parent_said = NULL WHERE parent = ?1",
        params![key],
    )?;
    crate::subchats::follow_all(ctx, chat)?;
    set_state(ctx, id, MoveState::Owned)?;
    // The mirror this device had of the chat is its own chat now.
    crate::mirrors::drop_mirror(ctx, record.chat)?;
    let length = chats::get(ctx.conn(), chat)?
        .ok_or(StoreError::NotFound("chat"))?
        .rows;
    chats::write_rows(ctx, chat, &[(length + 1, row.to_owned())])?;
    ctx.changed(Change::Chats);
    Ok(true)
}

/// The Move failed: drops what arrived. Returns whether there was
/// something to drop.
pub fn drop_arriving(ctx: &mut WriteCtx<'_>, id: Uuid) -> Result<bool, StoreError> {
    let Some(record) = get(ctx.conn(), id)? else {
        return Ok(false);
    };
    if record.role != Role::Target || !matches!(record.state, MoveState::Staged | MoveState::Ready)
    {
        return Ok(false);
    }
    set_state(ctx, id, MoveState::Dropped)?;
    let key = record.chat.as_bytes().as_slice().to_vec();
    let mine: bool = ctx.conn().query_row(
        "SELECT EXISTS(SELECT 1 FROM chats WHERE id = ?1 AND arriving = ?2)",
        params![key, id.as_bytes().as_slice()],
        |row| row.get(0),
    )?;
    if mine {
        crate::subchats::forget_children(ctx, record.chat)?;
        ctx.conn()
            .execute("DELETE FROM transcript WHERE chat = ?1", [&key])?;
        ctx.conn()
            .execute("DELETE FROM chats WHERE id = ?1", [&key])?;
    }
    Ok(true)
}

/// An arriving chat as stored (for tests and the target's checks).
pub fn arriving(conn: &Connection, chat: ChatId) -> Result<Option<ChatRecord>, StoreError> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM chats WHERE id = ?1 AND arriving IS NOT NULL"
    ))?;
    let mut rows = statement.query([chat.as_bytes().as_slice()])?;
    match rows.next()? {
        Some(row) => Ok(Some(chats::record(row)?)),
        None => Ok(None),
    }
}

/// Whether a chat of `project` is arriving here (a Move not yet owned).
pub fn arriving_in(conn: &Connection, project: ProjectId) -> Result<bool, StoreError> {
    Ok(conn
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM chats WHERE project = ?1 AND arriving IS NOT NULL)",
            [project.0.as_bytes().as_slice()],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(false))
}

// MARK: Catch-up

/// The note waiting for the chat's next turn.
pub fn catch_up(conn: &Connection, chat: ChatId) -> Result<Option<String>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT catch_up FROM chats WHERE id = ?1",
            [chat.as_bytes().as_slice()],
            |row| row.get(0),
        )
        .optional()?
        .flatten())
}

/// The agent got the note.
pub fn clear_catch_up(ctx: &mut WriteCtx<'_>, chat: ChatId) -> Result<(), StoreError> {
    ctx.conn().execute(
        "UPDATE chats SET catch_up = NULL WHERE id = ?1",
        [chat.as_bytes().as_slice()],
    )?;
    Ok(())
}

/// Last owner this device handed the chat to. Keep the hop number so a
/// later owner can prove continuation even when no mirror is retained.
pub fn last_handover(conn: &Connection, chat: ChatId) -> Result<Option<(String, u32)>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT peer,coalesce(json_array_length(handovers),1) AS hop FROM chat_moves
         WHERE chat=?1 AND role='source' AND state='committed'
         ORDER BY hop DESC,updated_ms DESC LIMIT 1",
            [chat.as_bytes().as_slice()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}
