//! Chats, their transcripts and project folders.
//!
//! The transcript is Aitvaras's only record of a chat (D11). Rows are
//! stored as opaque JSON written by the chat layer; the store only keeps
//! them numbered without gaps and records when each one last changed, so a
//! screen reads just the rows that are new or changed.

use aitvaras_model::{ChatId, Mode, ProjectId, handed, suggested};
use rusqlite::{Connection, OptionalExtension, params};

use crate::error::StoreError;
use crate::restricted::Mark;
use crate::store::{Change, WriteCtx};
use crate::subchats::{self, Parent, ParentState};

/// Where a chat stands, for the sidebar's one color and shape per state
/// (chat.md).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChatStatus {
    /// No turn running.
    Idle,
    Running,
    /// A card waits for the user.
    NeedsYou,
    /// The last turn failed (CLI missing, crashed, signed out, …).
    Failed,
    /// The last turn was stopped (by the user, or the app quit).
    Stopped,
    /// Frozen while it moves to another device: nothing runs or changes.
    Moving,
}

impl ChatStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            ChatStatus::Idle => "idle",
            ChatStatus::Running => "running",
            ChatStatus::NeedsYou => "needs_you",
            ChatStatus::Failed => "failed",
            ChatStatus::Stopped => "stopped",
            ChatStatus::Moving => "moving",
        }
    }

    pub(crate) fn parse(text: &str) -> Result<Self, StoreError> {
        Ok(match text {
            "idle" => ChatStatus::Idle,
            "running" => ChatStatus::Running,
            "needs_you" => ChatStatus::NeedsYou,
            "failed" => ChatStatus::Failed,
            "stopped" => ChatStatus::Stopped,
            "moving" => ChatStatus::Moving,
            other => return Err(StoreError::Corrupt(format!("chat status {other:?}"))),
        })
    }

    /// A turn is in progress (running or waiting for the user).
    pub fn is_active(self) -> bool {
        matches!(self, ChatStatus::Running | ChatStatus::NeedsYou)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatRecord {
    pub id: ChatId,
    pub project: ProjectId,
    /// The agent, such as `claude` or `codex`.
    pub agent: String,
    pub title: String,
    pub glyph: String,
    pub archived: bool,
    pub automation_paused: bool,
    /// Owner-local counter for ordering incoming transfers against Stop.
    pub stop_revision: i64,
    pub title_pending: bool,
    pub title_rev: i64,
    /// The native session, for resuming.
    pub session: Option<String>,
    pub status: ChatStatus,
    /// A turn finished while the user wasn't looking.
    pub unseen: bool,
    pub created_ms: u64,
    pub updated_ms: u64,
    /// Transcript rows.
    pub rows: u64,
    /// Grows with every transcript write.
    pub rev: u64,
    /// Ask, Auto or Full access (D14); counts from the agent's next call.
    /// In a subchat never more than its parent has.
    pub mode: Mode,
    /// The mode chosen for the chat itself. Differs from `mode` only in a
    /// subchat whose parent has less.
    pub own_mode: Mode,
    /// The chat it stands under (#595).
    pub parent: Option<Parent>,
    /// The user started this chat. Only then may Full access run without
    /// Aitvaras's sandbox (D31).
    pub user_started: bool,
    /// The model the chat runs with; empty: the CLI's own default (#282).
    pub model: String,
    /// The effort; empty: the model's default.
    pub effort: String,
    /// The backend `session` belongs to: the agent that ran the last turn
    /// (empty: `agent`, for a chat that arrived by a Move). It differs from
    /// `agent` while a switch waits for the next turn (#282).
    pub ran: String,
    /// `ran`'s model and effort while a switch waits.
    pub ran_model: String,
    pub ran_effort: String,
    /// When Full access ends (unix ms); `None` outside Full access and
    /// without a time limit. A Full access chat with neither counts as ended.
    pub full_access_until_ms: Option<u64>,
    /// The user chose Full access until they turn it off.
    pub full_access_open: bool,
    /// The mode the chat goes back to when Full access ends.
    pub mode_before: Option<Mode>,
    /// `None`: for an agent this version doesn't know.
    pub full_access_for: Option<FullAccessFor>,
    /// Whether its text may reach a cloud model.
    pub mark: Mark,
    /// A review ([`crate::reviews`]): it changes nothing, whatever its mode.
    pub reads_only: bool,
}

impl ChatRecord {
    /// The user picked another agent, and the chat's next turn switches.
    pub fn switch_pending(&self) -> bool {
        !self.ran.is_empty() && self.ran != self.agent
    }

    /// The agent whose session the chat has: the one a turn runs on until
    /// a pending switch applies.
    pub fn running_agent(&self) -> &str {
        if self.switch_pending() {
            &self.ran
        } else {
            &self.agent
        }
    }

    /// The running agent's model and effort.
    pub fn running_model(&self) -> (String, String) {
        if self.switch_pending() {
            (self.ran_model.clone(), self.ran_effort.clone())
        } else {
            (self.model.clone(), self.effort.clone())
        }
    }
}

/// What a chat's Full access was chosen for. With Pi it only ends the
/// questions; leaving the sandbox is a choice of its own there
/// (local-models.md, "Full access").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FullAccessFor {
    Cli,
    Pi,
    PiOutside,
}

impl FullAccessFor {
    fn as_str(self) -> &'static str {
        match self {
            FullAccessFor::Cli => "cli",
            FullAccessFor::Pi => "pi",
            FullAccessFor::PiOutside => "piOutside",
        }
    }

    /// `None` for a name this version doesn't know: it fits no agent.
    fn parse(text: Option<&str>) -> Option<Self> {
        match text {
            None | Some("cli") => Some(FullAccessFor::Cli),
            Some("pi") => Some(FullAccessFor::Pi),
            Some("piOutside") => Some(FullAccessFor::PiOutside),
            Some(_) => None,
        }
    }

    /// Without the choice to leave the sandbox.
    fn of(agent: &str) -> Self {
        if is_pi(agent) {
            FullAccessFor::Pi
        } else {
            FullAccessFor::Cli
        }
    }

    fn fits(chosen: Option<Self>, agent: &str) -> bool {
        chosen.is_some_and(|chosen| (chosen == FullAccessFor::Cli) != is_pi(agent))
    }
}

/// Whether the backend `agent` is Pi, which has rules of its own.
pub fn is_pi(agent: &str) -> bool {
    crate::accounts::split(agent).is_some_and(|(kind, _)| kind == "pi")
}

impl ChatRecord {
    /// The chat is in Full access and its time is up (or was never set).
    pub fn full_access_ended(&self, now_ms: u64) -> bool {
        self.mode == Mode::FullAccess
            && !self.full_access_open
            && self
                .full_access_until_ms
                .is_none_or(|until| now_ms >= until)
    }

    /// The mode the chat goes back to from Full access: never Full access.
    pub fn mode_after_full_access(&self) -> Mode {
        match self.mode_before {
            Some(Mode::Ask) => Mode::Ask,
            _ => Mode::Auto,
        }
    }

    /// The chat as it counts at `now_ms`: the Full access of a subchat's
    /// parent may have ended without a write here.
    pub fn at(mut self, now_ms: u64) -> Self {
        if let Some(parent) = &mut self.parent {
            let limit = parent.state.mode_at(now_ms);
            if limit != parent.state.mode {
                parent.state.mode = limit;
                (parent.state.until_ms, parent.state.open) = (None, false);
            }
            if self.mode != Mode::FullAccess {
                self.mode = subchats::lower(self.mode, limit);
            }
        }
        self
    }

    /// Whether the chat's agent runs inside Aitvaras's sandbox (D31): always
    /// in a subchat. Elsewhere not in Full access in a chat the user started,
    /// if it was chosen for this agent, and on Pi only with the user's choice
    /// to leave it.
    pub fn sandboxed(&self) -> bool {
        let agent = self.running_agent();
        let leaves = match self.full_access_for {
            Some(FullAccessFor::Cli) => !is_pi(agent),
            Some(FullAccessFor::PiOutside) => is_pi(agent),
            Some(FullAccessFor::Pi) | None => false,
        };
        self.parent.is_some() || !(self.mode == Mode::FullAccess && self.user_started && leaves)
    }

    /// Where the next turn runs: a switch to another agent that waits
    /// applies with it, and ends a Full access chosen for the old one.
    pub fn sandboxed_next(&self) -> bool {
        let next = ChatRecord {
            ran: String::new(),
            ..self.clone()
        };
        next.sandboxed()
    }

    /// [`ChatRecord::sandboxed`] once the user has chosen `mode`.
    pub fn sandboxed_in(&self, mode: Mode) -> bool {
        let chosen = ChatRecord {
            mode,
            full_access_for: Some(FullAccessFor::of(&self.agent)),
            ..self.clone()
        };
        chosen.sandboxed()
    }

    /// Whether the chat can propose configuration changes (D16): one the
    /// user started, or a subchat, whose proposals reach the user through
    /// its parent (#595).
    pub fn proposes(&self) -> bool {
        self.user_started || self.parent.is_some()
    }

    /// Whether the user may choose where Pi runs: only in Full access chosen
    /// for it, and in a chat they started that is no subchat (D31).
    pub fn may_leave_sandbox(&self) -> bool {
        self.mode == Mode::FullAccess
            && self.user_started
            && self.parent.is_none()
            && is_pi(&self.agent)
            && !self.switch_pending()
            && FullAccessFor::fits(self.full_access_for, &self.agent)
    }

    /// The user let Pi leave the sandbox in this Full access.
    pub fn leaves_sandbox(&self) -> bool {
        self.mode == Mode::FullAccess && self.full_access_for == Some(FullAccessFor::PiOutside)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewChat {
    pub id: ChatId,
    pub project: ProjectId,
    pub agent: String,
    pub title: String,
    /// `None` takes the project's last choice, or Auto in a project
    /// without one.
    pub mode: Option<Mode>,
    pub user_started: bool,
    /// Empty: the CLI's own default (#282).
    pub model: String,
    pub effort: String,
}

impl NewChat {
    /// A chat the user starts, in the project's mode.
    pub fn by_user(
        id: ChatId,
        project: ProjectId,
        agent: impl Into<String>,
        title: impl Into<String>,
    ) -> Self {
        Self {
            id,
            project,
            agent: agent.into(),
            title: title.into(),
            mode: None,
            user_started: true,
            model: String::new(),
            effort: String::new(),
        }
    }
}

/// One stored transcript row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredRow {
    pub seq: u64,
    /// The chat's `rev` when this row last changed.
    pub rev: u64,
    pub json: String,
}

pub(crate) const COLUMNS: &str = "id, project, agent, title, session, status, unseen, created_ms, updated_ms, rows, rev, \
     mode, user_started, glyph, archived, title_pending, title_rev, automation_paused, stop_revision, \
     model, effort, ran, ran_model, ran_effort, full_access_until_ms, mode_before, full_access_open, full_access_for, \
     restricted, web_answer, parent, parent_device, parent_state, \
     (SELECT json_array(p.mode, p.full_access_until_ms, p.full_access_open, p.mode_before, \
     p.archived, p.restricted) FROM chats p WHERE p.id = chats.parent AND p.arriving IS NULL), \
     reads_only";

/// The parent in a chat's row: from its own row where it is on this device,
/// else as its device last described it.
fn parent_of(row: &rusqlite::Row<'_>) -> Result<Option<Parent>, StoreError> {
    let Some(chat) = row.get::<_, Option<Vec<u8>>>(30)? else {
        return Ok(None);
    };
    type Own = (String, Option<u64>, i64, Option<String>, i64, i64);
    let own: Option<Own> = row
        .get::<_, Option<String>>(33)?
        .map(|json| serde_json::from_str(&json))
        .transpose()?;
    let state = if let Some((mode, until_ms, open, before, archived, restricted)) = own {
        let mode =
            Mode::parse(&mode).ok_or_else(|| StoreError::Corrupt(format!("chat mode {mode:?}")))?;
        let full = mode == Mode::FullAccess;
        ParentState {
            mode,
            until_ms: until_ms.filter(|_| full && open == 0),
            open: full && open != 0,
            after: match (full, before.as_deref()) {
                (false, _) => mode,
                (true, Some("auto")) => Mode::Auto,
                // Not known: the strictest.
                (true, _) => Mode::Ask,
            },
            archived: archived != 0,
            restricted: restricted != 0,
        }
    } else {
        row.get::<_, Option<String>>(32)?
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or(ParentState::UNKNOWN)
    };
    Ok(Some(Parent {
        chat: ChatId::from_slice(&chat).ok_or_else(|| StoreError::Corrupt("parent id".into()))?,
        device: row.get(31)?,
        state,
    }))
}

pub(crate) fn record(row: &rusqlite::Row<'_>) -> Result<ChatRecord, StoreError> {
    let id: Vec<u8> = row.get(0)?;
    let project: Vec<u8> = row.get(1)?;
    let status: String = row.get(5)?;
    let own_mode = {
        let text: String = row.get(11)?;
        Mode::parse(&text).ok_or_else(|| StoreError::Corrupt(format!("chat mode {text:?}")))?
    };
    let parent = parent_of(row)?;
    Ok(ChatRecord {
        id: ChatId::from_slice(&id).ok_or_else(|| StoreError::Corrupt("chat id".into()))?,
        project: ProjectId::from_slice(&project)
            .ok_or_else(|| StoreError::Corrupt("chat project".into()))?,
        agent: row.get(2)?,
        title: row.get(3)?,
        session: row.get(4)?,
        status: ChatStatus::parse(&status)?,
        unseen: row.get::<_, i64>(6)? != 0,
        created_ms: row.get::<_, i64>(7)? as u64,
        updated_ms: row.get::<_, i64>(8)? as u64,
        rows: row.get::<_, i64>(9)? as u64,
        rev: row.get::<_, i64>(10)? as u64,
        mode: parent
            .as_ref()
            .map_or(own_mode, |p| subchats::lower(own_mode, p.state.mode)),
        own_mode,
        parent,
        user_started: row.get::<_, i64>(12)? != 0,
        glyph: row.get(13)?,
        archived: row.get(14)?,
        title_pending: row.get(15)?,
        title_rev: row.get(16)?,
        automation_paused: row.get(17)?,
        stop_revision: row.get(18)?,
        model: row.get(19)?,
        effort: row.get(20)?,
        ran: row.get(21)?,
        ran_model: row.get(22)?,
        ran_effort: row.get(23)?,
        full_access_until_ms: row.get::<_, Option<i64>>(24)?.map(|ms| ms.max(0) as u64),
        mode_before: row
            .get::<_, Option<String>>(25)?
            .as_deref()
            .and_then(Mode::parse),
        full_access_open: row.get::<_, i64>(26)? != 0,
        full_access_for: FullAccessFor::parse(row.get::<_, Option<String>>(27)?.as_deref()),
        mark: Mark {
            restricted: row.get(28)?,
            web: row.get(29)?,
        },
        reads_only: row.get(34)?,
    })
}

/// Whether this version offers the agent of a backend name, which may be an
/// added account's (`claude@example`).
pub fn offered(backend: &str) -> bool {
    crate::accounts::split(backend)
        .is_some_and(|(kind, _)| aitvaras_model::settings::AGENTS.contains(&kind))
}

pub fn create(ctx: &mut WriteCtx<'_>, chat: &NewChat) -> Result<ChatRecord, StoreError> {
    let now = ctx.now_ms();
    let mode = match chat.mode {
        Some(mode) => mode,
        None => start_mode(ctx.conn(), chat.project, &chat.agent)?,
    };
    ctx.conn().execute(
        "INSERT INTO chats (id, project, agent, title, status, created_ms, updated_ms, mode, user_started, model, effort, ran) \
         VALUES (?1, ?2, ?3, ?4, 'idle', ?5, ?5, ?6, ?7, ?8, ?9, ?3)",
        params![
            chat.id.as_bytes().as_slice(),
            chat.project.as_bytes().as_slice(),
            chat.agent,
            chat.title,
            now as i64,
            mode.as_str(),
            i64::from(chat.user_started),
            chat.model,
            chat.effort,
        ],
    )?;
    if mode == Mode::FullAccess {
        // The mode the project's new chats start in otherwise.
        let usual = match start_mode(ctx.conn(), chat.project, &chat.agent)? {
            Mode::FullAccess => last_before_full(ctx.conn(), chat.project, &chat.agent)?,
            mode => Some(mode),
        };
        let fixed = crate::settings::value(
            ctx.conn(),
            aitvaras_model::settings::id::PROJECT_MODE,
            Some(chat.project),
        )?;
        let back = match (usual, fixed.as_str().and_then(Mode::parse)) {
            (Some(mode), _) => mode,
            (None, Some(Mode::Ask)) => Mode::Ask,
            _ => Mode::Auto,
        };
        start_full_access(ctx, chat.id, back)?;
        full_access_for(ctx, chat.id, FullAccessFor::of(&chat.agent))?;
    }
    // The user's agent and account are the project's last choice; one
    // Aitvaras starts itself, or an agent this version doesn't offer, isn't.
    let offered = offered(&chat.agent);
    if chat.user_started && offered {
        ctx.remember_choice(
            chat.project,
            aitvaras_model::settings::id::CHATS_AGENT,
            &chat.agent,
        )?;
        remember_model(ctx, chat.project, &chat.model, &chat.effort)?;
    }
    ctx.changed(Change::Chats);
    get(ctx.conn(), chat.id)?.ok_or_else(|| StoreError::Corrupt("chat vanished".into()))
}

/// The model and effort are the project's last choice, where set (#282).
fn remember_model(
    ctx: &mut WriteCtx<'_>,
    project: ProjectId,
    model: &str,
    effort: &str,
) -> Result<(), StoreError> {
    use aitvaras_model::settings::id;
    if !model.is_empty() {
        ctx.remember_choice(project, id::CHATS_MODEL, model)?;
        ctx.remember_choice(project, id::CHATS_EFFORT, effort)?;
    }
    Ok(())
}

/// Changes the model and effort a chat runs with, from its next turn on
/// (#282). `chosen`: the user picked them, so they and the chat's agent
/// become the project's last choice, unless this version doesn't offer that
/// agent. The caller checked them against the CLI's list.
pub fn set_model(
    ctx: &mut WriteCtx<'_>,
    id: ChatId,
    model: &str,
    effort: &str,
    chosen: bool,
) -> Result<(), StoreError> {
    let chat = get(ctx.conn(), id)?.ok_or(StoreError::NotFound("chat"))?;
    // Who follows a kind says so afterwards ([`follow`]).
    ctx.conn().execute(
        "UPDATE chats SET model = ?2, effort = ?3, model_kind = '' WHERE id = ?1",
        params![id.as_bytes().as_slice(), model, effort],
    )?;
    let offered = offered(&chat.agent);
    if chosen && chat.user_started && !model.is_empty() && offered {
        ctx.remember_choice(
            chat.project,
            aitvaras_model::settings::id::CHATS_AGENT,
            &chat.agent,
        )?;
        remember_model(ctx, chat.project, model, effort)?;
    }
    ctx.changed(Change::Chats);
    ctx.changed(Change::Chat(id));
    Ok(())
}

/// The chat's model is the newest of `kind` and follows it (#637): the chat
/// keeps the model, and offers the newer one when the CLI names another so.
/// `chosen`: the user picked it, so the project's next chats start on
/// whatever the CLI names so then. An empty `kind` keeps the chat on its
/// version and leaves what the project remembers.
pub fn follow(
    ctx: &mut WriteCtx<'_>,
    id: ChatId,
    kind: &str,
    chosen: bool,
) -> Result<(), StoreError> {
    let chat = get(ctx.conn(), id)?.ok_or(StoreError::NotFound("chat"))?;
    ctx.conn().execute(
        "UPDATE chats SET model_kind = ?2 WHERE id = ?1",
        params![id.as_bytes().as_slice(), kind],
    )?;
    let offered = offered(&chat.agent);
    if chosen && chat.user_started && !kind.is_empty() && !chat.model.is_empty() && offered {
        ctx.remember_choice(
            chat.project,
            aitvaras_model::settings::id::CHATS_MODEL,
            kind,
        )?;
    }
    ctx.changed(Change::Chats);
    ctx.changed(Change::Chat(id));
    Ok(())
}

/// The user changed only the chat's effort: the project's next chats start
/// with it, on whatever model the project remembers.
pub fn remember_effort(ctx: &mut WriteCtx<'_>, id: ChatId) -> Result<(), StoreError> {
    let chat = get(ctx.conn(), id)?.ok_or(StoreError::NotFound("chat"))?;
    let offered = offered(&chat.agent);
    if chat.user_started && !chat.model.is_empty() && offered {
        ctx.remember_choice(
            chat.project,
            aitvaras_model::settings::id::CHATS_EFFORT,
            &chat.effort,
        )?;
    }
    Ok(())
}

/// The kind each chat follows; chats on one version aren't in it.
pub fn followed(
    conn: &Connection,
) -> Result<std::collections::HashMap<ChatId, String>, StoreError> {
    let mut statement = conn.prepare("SELECT id, model_kind FROM chats WHERE model_kind != ''")?;
    let rows = statement.query_map([], |row| {
        Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut kinds = std::collections::HashMap::new();
    for row in rows {
        let (id, kind) = row?;
        if let Some(id) = ChatId::from_slice(&id) {
            kinds.insert(id, kind);
        }
    }
    Ok(kinds)
}

/// The kind `id` follows; empty: one version.
pub fn model_kind(conn: &Connection, id: ChatId) -> Result<String, StoreError> {
    Ok(conn
        .query_row(
            "SELECT model_kind FROM chats WHERE id = ?1",
            [id.as_bytes().as_slice()],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or_default())
}

/// The chat has no name yet: its turns offer the label tool until one of
/// them, the user or [`name_pending`] names it.
pub fn request_initial_title(ctx: &mut WriteCtx<'_>, id: ChatId) -> Result<(), StoreError> {
    ctx.conn().execute(
        "UPDATE chats SET title_pending = 1 WHERE id = ?1",
        [id.as_bytes().as_slice()],
    )?;
    Ok(())
}

/// Authorizes one successful model title, scoped to this input. The chat
/// stays unnamed until the agent uses it.
pub fn offer_title(
    ctx: &mut WriteCtx<'_>,
    id: ChatId,
    input: &str,
    placeholder: &str,
    requested: bool,
    title_rev: i64,
) -> Result<bool, StoreError> {
    let count = ctx.conn().execute(
        "UPDATE chats SET title_input = ?2,
            title = CASE WHEN title_pending AND title IN ('New chat', 'Attachment')
                THEN ?3 ELSE title END
         WHERE id = ?1 AND arriving IS NULL AND NOT archived
           AND status = 'running' AND title_rev = ?5 AND (title_pending OR ?4)",
        params![
            id.as_bytes().as_slice(),
            input,
            placeholder,
            requested,
            title_rev
        ],
    )?;
    if count > 0 {
        ctx.changed(Change::Chats);
    }
    Ok(count > 0)
}

/// The turn ended or was stopped. An old call cannot use a later turn's offer.
pub fn revoke_title(ctx: &mut WriteCtx<'_>, id: ChatId) -> Result<(), StoreError> {
    ctx.conn().execute(
        "UPDATE chats SET title_input = NULL WHERE id = ?1",
        [id.as_bytes().as_slice()],
    )?;
    Ok(())
}

/// The agent's name for the chat. In a chat without a name yet, a glyph the
/// user picked stays; after `/rename` the user asked for both.
pub fn set_model_title(
    ctx: &mut WriteCtx<'_>,
    id: ChatId,
    input: &str,
    title: &str,
    glyph: &str,
) -> Result<bool, StoreError> {
    let count = ctx.conn().execute(
        "UPDATE chats SET title = ?3, title_input = NULL, title_pending = 0, rev = rev + 1,
            glyph = CASE WHEN title_pending AND glyph != 'chat' THEN glyph ELSE ?4 END
         WHERE id = ?1 AND title_input = ?2 AND arriving IS NULL
           AND NOT archived AND status IN ('running', 'needs_you')",
        params![id.as_bytes().as_slice(), input, title, glyph],
    )?;
    if count > 0 {
        ctx.changed(Change::Chats);
    }
    Ok(count > 0)
}

/// Names a chat whose agent didn't. Does nothing once anyone else has: the
/// user, or the agent in a later turn. An open offer means the agent is
/// answering a `/rename` right now, which then names it.
pub fn name_pending(
    ctx: &mut WriteCtx<'_>,
    id: ChatId,
    title: &str,
    glyph: &str,
) -> Result<bool, StoreError> {
    let count = ctx.conn().execute(
        "UPDATE chats SET title = ?2, title_input = NULL, title_pending = 0, rev = rev + 1,
            glyph = CASE WHEN glyph = 'chat' THEN ?3 ELSE glyph END
         WHERE id = ?1 AND title_pending AND title_input IS NULL
           AND arriving IS NULL AND NOT archived AND status != 'moving'",
        params![id.as_bytes().as_slice(), title, glyph],
    )?;
    if count > 0 {
        ctx.changed(Change::Chats);
    }
    Ok(count > 0)
}

pub fn rename(ctx: &mut WriteCtx<'_>, id: ChatId, title: &str) -> Result<(), StoreError> {
    let count = ctx.conn().execute(
        "UPDATE chats SET title = ?2, title_pending = 0, title_input = NULL, title_rev = title_rev + 1, rev = rev + 1
         WHERE id = ?1 AND arriving IS NULL AND status != 'moving'",
        params![id.as_bytes().as_slice(), title],
    )?;
    if count == 0 {
        return Err(StoreError::NotFound("editable chat"));
    }
    ctx.changed(Change::Chats);
    Ok(())
}

/// The user's glyph for the chat; no agent changes it after.
pub fn set_glyph(ctx: &mut WriteCtx<'_>, id: ChatId, glyph: &str) -> Result<(), StoreError> {
    let count = ctx.conn().execute(
        "UPDATE chats SET glyph = ?2, rev = rev + 1
         WHERE id = ?1 AND arriving IS NULL AND status != 'moving'",
        params![id.as_bytes().as_slice(), glyph],
    )?;
    if count == 0 {
        return Err(StoreError::NotFound("editable chat"));
    }
    ctx.changed(Change::Chats);
    Ok(())
}

pub fn set_archived(ctx: &mut WriteCtx<'_>, id: ChatId, archived: bool) -> Result<(), StoreError> {
    let count = ctx.conn().execute(
        "UPDATE chats SET archived = ?2, title_input = NULL, rev = rev + 1
         WHERE id = ?1 AND arriving IS NULL AND status NOT IN ('moving', 'running', 'needs_you')",
        params![id.as_bytes().as_slice(), archived],
    )?;
    if count == 0 {
        return Err(StoreError::NotFound("editable chat"));
    }
    if archived {
        subchats::report_end(ctx, id, aitvaras_model::conversation::Outcome::Archived)?;
        subchats::close_asks(ctx, id, None)?;
        subchats::pass_on_open(ctx, id, true)?;
        crate::conversation::close(ctx, id, crate::conversation::End::Archived)?;
        crate::turns::clear_triggers(ctx, id)?;
        crate::turns::set_queue_paused(ctx, id, true)?;
        crate::servers::end_all(ctx, id)?;
    }
    ctx.changed(Change::Chats);
    ctx.changed(Change::Chat(id));
    Ok(())
}

/// The mode new chats in the project start in: the project's fixed mode,
/// else the last one chosen there, else the all-devices setting
/// ([`crate::settings::new_chat_defaults`]).
pub fn project_mode(conn: &Connection, project: ProjectId) -> Result<Mode, StoreError> {
    crate::settings::usual_mode(conn, project)
}

/// [`project_mode`] for a chat on `agent`. Pi has no reviewer, so Ask is
/// its default, whatever the others' is: only a mode the project fixes, or
/// one the user chose there for a chat on Pi, comes before it.
pub fn start_mode(conn: &Connection, project: ProjectId, agent: &str) -> Result<Mode, StoreError> {
    if !is_pi(agent) {
        return project_mode(conn, project);
    }
    if let Some(fixed) = crate::settings::fixed_mode(conn, project)? {
        return Ok(fixed);
    }
    Ok(last_mode_for(conn, project, agent)?.unwrap_or(Mode::Ask))
}

fn modes_table(agent: &str) -> &'static str {
    if is_pi(agent) {
        "project_pi_modes"
    } else {
        "project_modes"
    }
}

/// The last mode other than Full access that the user chose in the project
/// for a chat on `agent`.
fn last_before_full(
    conn: &Connection,
    project: ProjectId,
    agent: &str,
) -> Result<Option<Mode>, StoreError> {
    let table = modes_table(agent);
    let text: Option<Option<String>> = conn
        .query_row(
            &format!(
                "SELECT CASE mode WHEN 'fullAccess' THEN before_full ELSE mode END \
                 FROM {table} WHERE project = ?1"
            ),
            params![project.as_bytes().as_slice()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(text.flatten().as_deref().and_then(Mode::parse))
}

/// The project's new chats no longer start in Full access because one was:
/// they start in what the user had chosen there before, if anything.
pub(crate) fn forget_full_access(
    ctx: &mut WriteCtx<'_>,
    project: ProjectId,
    agent: &str,
) -> Result<(), StoreError> {
    if last_mode_for(ctx.conn(), project, agent)? != Some(Mode::FullAccess) {
        return Ok(());
    }
    if let Some(before) = last_before_full(ctx.conn(), project, agent)? {
        return remember_mode(ctx, project, agent, before);
    }
    let table = modes_table(agent);
    ctx.conn().execute(
        &format!("DELETE FROM {table} WHERE project = ?1"),
        params![project.as_bytes().as_slice()],
    )?;
    ctx.changed(Change::Projects);
    Ok(())
}

/// The last mode the user chose in the project for a chat on `agent`.
fn last_mode_for(
    conn: &Connection,
    project: ProjectId,
    agent: &str,
) -> Result<Option<Mode>, StoreError> {
    let table = modes_table(agent);
    let text: Option<String> = conn
        .query_row(
            &format!("SELECT mode FROM {table} WHERE project = ?1"),
            params![project.as_bytes().as_slice()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(text.as_deref().and_then(Mode::parse))
}

/// The last mode the user chose in the project on this device, if any.
pub fn last_mode(conn: &Connection, project: ProjectId) -> Result<Option<Mode>, StoreError> {
    last_mode_for(conn, project, "")
}

/// The user chose `mode` for a chat. New chats in the chat's project start
/// in it.
///
/// Into Full access, it ends after `chats.fullAccessMinutes` and the chat
/// goes back to the mode it had; choosing Full access again keeps the end.
/// [`set_full_access`] chooses how long it lasts.
pub fn set_mode(ctx: &mut WriteCtx<'_>, id: ChatId, mode: Mode) -> Result<(), StoreError> {
    let chat = apply_mode(ctx, id, mode)?;
    remember_mode(ctx, chat.project, &chat.agent, mode)
}

/// [`set_mode`] for this chat alone: the project doesn't remember it.
pub fn set_own_mode(ctx: &mut WriteCtx<'_>, id: ChatId, mode: Mode) -> Result<(), StoreError> {
    apply_mode(ctx, id, mode).map(drop)
}

/// The user chose Full access with its usual end, or (`open`) until they
/// turn it off. In a chat already in Full access only its end changes:
/// what it was chosen for, and whether Pi left the sandbox, stay.
///
/// Without a limit it is for this chat alone: the project doesn't remember
/// it for new ones, and forgets a Full access it remembered (the hour this
/// chat had before, or started with).
pub fn set_full_access(ctx: &mut WriteCtx<'_>, id: ChatId, open: bool) -> Result<(), StoreError> {
    let chat = get(ctx.conn(), id)?.ok_or(StoreError::NotFound("chat"))?;
    let runs = chat.mode == Mode::FullAccess && !chat.full_access_ended(ctx.now_ms());
    if !runs {
        if open {
            apply_mode(ctx, id, Mode::FullAccess)?;
        } else {
            set_mode(ctx, id, Mode::FullAccess)?;
        }
    }
    let key = id.as_bytes().as_slice();
    if open {
        ctx.conn().execute(
            "UPDATE chats SET full_access_open = 1, full_access_until_ms = NULL WHERE id = ?1",
            [key],
        )?;
        forget_full_access(ctx, chat.project, &chat.agent)?;
    } else if !runs || chat.full_access_open {
        // A new choice gets its whole time, also where an ended one is
        // still being put away.
        let until = ctx.now_ms() + full_access_ms(ctx.conn())?;
        ctx.conn().execute(
            "UPDATE chats SET full_access_open = 0, full_access_until_ms = ?2 WHERE id = ?1",
            params![key, until as i64],
        )?;
    }
    subchats::follow(ctx, id)?;
    subchats::follow_all(ctx, id)?;
    ctx.changed(Change::Chats);
    Ok(())
}

/// Sets a chat's mode without the project remembering it; returns the chat
/// as it was.
fn apply_mode(ctx: &mut WriteCtx<'_>, id: ChatId, mode: Mode) -> Result<ChatRecord, StoreError> {
    let chat = get(ctx.conn(), id)?.ok_or(StoreError::NotFound("chat"))?;
    if let Some(parent) = &chat.parent
        && subchats::lower(mode, parent.state.mode_at(ctx.now_ms())) != mode
    {
        return Err(StoreError::Refused(
            "A subchat can't have more permissions than the chat it belongs to.",
        ));
    }
    ctx.conn().execute(
        "UPDATE chats SET mode = ?2 WHERE id = ?1",
        params![id.as_bytes().as_slice(), mode.as_str()],
    )?;
    if mode != Mode::FullAccess {
        ctx.conn().execute(
            "UPDATE chats SET full_access_until_ms = NULL, mode_before = NULL, \
             full_access_open = 0, full_access_for = NULL WHERE id = ?1",
            [id.as_bytes().as_slice()],
        )?;
    } else if chat.mode != Mode::FullAccess
        || (chat.full_access_until_ms.is_none() && !chat.full_access_open)
    {
        let back = if chat.mode == Mode::FullAccess {
            chat.mode_after_full_access()
        } else {
            chat.mode
        };
        start_full_access(ctx, id, back)?;
    }
    if mode == Mode::FullAccess {
        // For the agent picked now, and always without leaving Pi's sandbox.
        full_access_for(ctx, id, FullAccessFor::of(&chat.agent))?;
    }
    subchats::follow(ctx, id)?;
    subchats::follow_all(ctx, id)?;
    ctx.changed(Change::Chats);
    Ok(chat)
}

/// The user chose `mode` for a chat of the project, here or on another
/// device: the next new chat here starts in it.
pub(crate) fn remember_mode(
    ctx: &mut WriteCtx<'_>,
    project: ProjectId,
    agent: &str,
    mode: Mode,
) -> Result<(), StoreError> {
    let table = modes_table(agent);
    ctx.conn().execute(
        &format!(
            "INSERT INTO {table} (project, mode) VALUES (?1, ?2) \
             ON CONFLICT (project) DO UPDATE SET \
             before_full = CASE WHEN mode = 'fullAccess' THEN before_full ELSE mode END, \
             mode = excluded.mode"
        ),
        params![project.as_bytes().as_slice(), mode.as_str()],
    )?;
    ctx.changed(Change::Projects);
    Ok(())
}

/// How long Full access lasts, from the setting.
pub fn full_access_ms(conn: &Connection) -> Result<u64, StoreError> {
    let minutes = crate::settings::value(
        conn,
        aitvaras_model::settings::id::CHATS_FULL_ACCESS_MINUTES,
        None,
    )?
    .as_str()
    .and_then(|text| text.parse::<u64>().ok())
    .unwrap_or(60);
    Ok(minutes * 60_000)
}

fn start_full_access(ctx: &mut WriteCtx<'_>, id: ChatId, back: Mode) -> Result<(), StoreError> {
    let until = ctx.now_ms() + full_access_ms(ctx.conn())?;
    ctx.conn().execute(
        "UPDATE chats SET full_access_until_ms = ?2, mode_before = ?3 WHERE id = ?1",
        params![id.as_bytes().as_slice(), until as i64, back.as_str()],
    )?;
    Ok(())
}

fn full_access_for(
    ctx: &mut WriteCtx<'_>,
    id: ChatId,
    chosen: FullAccessFor,
) -> Result<(), StoreError> {
    ctx.conn().execute(
        "UPDATE chats SET full_access_for = ?2 WHERE id = ?1",
        params![id.as_bytes().as_slice(), chosen.as_str()],
    )?;
    Ok(())
}

/// The user lets Pi leave the sandbox, or takes that back. Only in the
/// Full access of a chat they started, which it ends with.
pub fn set_leaves_sandbox(
    ctx: &mut WriteCtx<'_>,
    id: ChatId,
    leaves: bool,
) -> Result<(), StoreError> {
    let chat = get(ctx.conn(), id)?.ok_or(StoreError::NotFound("chat"))?;
    if !leaves && !chat.leaves_sandbox() {
        return Ok(());
    }
    let on_pi = is_pi(&chat.agent) && !chat.switch_pending();
    if !on_pi || !FullAccessFor::fits(chat.full_access_for, &chat.agent) {
        return Err(StoreError::Refused("the chat isn't on a local model"));
    }
    if chat.mode != Mode::FullAccess || chat.full_access_ended(ctx.now_ms()) {
        return Err(StoreError::Refused("the chat isn't in Full access"));
    }
    if !chat.user_started {
        return Err(StoreError::Refused("the user didn't start this chat"));
    }
    if chat.parent.is_some() {
        return Err(StoreError::Refused("A subchat stays in the sandbox."));
    }
    let chosen = if leaves {
        FullAccessFor::PiOutside
    } else {
        FullAccessFor::Pi
    };
    full_access_for(ctx, id, chosen)?;
    ctx.changed(Change::Chats);
    Ok(())
}

/// Ends a Full access that was chosen for other agents than `agent`, the
/// one the chat runs on from now: a switch between Pi and another agent
/// never brings a chat out of the sandbox.
pub(crate) fn end_other_full_access(
    ctx: &mut WriteCtx<'_>,
    id: ChatId,
    agent: &str,
) -> Result<(), StoreError> {
    let chat = get(ctx.conn(), id)?.ok_or(StoreError::NotFound("chat"))?;
    if chat.mode != Mode::FullAccess || FullAccessFor::fits(chat.full_access_for, agent) {
        return Ok(());
    }
    leave_full_access(ctx, &chat)?;
    Ok(())
}

/// Back to the mode before Full access.
fn leave_full_access(ctx: &mut WriteCtx<'_>, chat: &ChatRecord) -> Result<Mode, StoreError> {
    let back = chat.mode_after_full_access();
    ctx.conn().execute(
        "UPDATE chats SET mode = ?2, full_access_until_ms = NULL, mode_before = NULL, \
         full_access_open = 0, full_access_for = NULL WHERE id = ?1",
        params![chat.id.as_bytes().as_slice(), back.as_str()],
    )?;
    subchats::follow_all(ctx, chat.id)?;
    ctx.changed(Change::Chats);
    Ok(back)
}

/// Add an Hour: Full access lasts an hour longer, counted from now if its
/// time is already up. Refused outside Full access and without a limit.
pub fn extend_full_access(ctx: &mut WriteCtx<'_>, id: ChatId) -> Result<u64, StoreError> {
    const HOUR_MS: u64 = 60 * 60_000;
    let chat = get(ctx.conn(), id)?.ok_or(StoreError::NotFound("chat"))?;
    if chat.mode != Mode::FullAccess {
        return Err(StoreError::Refused("the chat isn't in Full access"));
    }
    if chat.full_access_open {
        return Err(StoreError::Refused("Full access has no time limit here"));
    }
    let now = ctx.now_ms();
    let until = chat.full_access_until_ms.unwrap_or(now).max(now) + HOUR_MS;
    ctx.conn().execute(
        "UPDATE chats SET full_access_until_ms = ?2 WHERE id = ?1",
        params![id.as_bytes().as_slice(), until as i64],
    )?;
    subchats::follow(ctx, id)?;
    ctx.changed(Change::Chats);
    Ok(until)
}

/// Full access ended: the chat goes back to its earlier mode. The
/// project's last chosen mode stays as it was. Returns the mode now set,
/// or `None` when the chat isn't in ended Full access (any more).
pub fn end_full_access(ctx: &mut WriteCtx<'_>, id: ChatId) -> Result<Option<Mode>, StoreError> {
    let chat = get(ctx.conn(), id)?.ok_or(StoreError::NotFound("chat"))?;
    if !chat.full_access_ended(ctx.now_ms()) {
        return Ok(None);
    }
    leave_full_access(ctx, &chat).map(Some)
}

/// The user turned Full access off: the chat goes back to its earlier mode,
/// as when its time is up. Does nothing outside Full access.
pub fn turn_off_full_access(ctx: &mut WriteCtx<'_>, id: ChatId) -> Result<(), StoreError> {
    let chat = get(ctx.conn(), id)?.ok_or(StoreError::NotFound("chat"))?;
    if chat.mode == Mode::FullAccess {
        leave_full_access(ctx, &chat)?;
    }
    Ok(())
}

/// The soonest time a Full access chat's time is up, to wake for it.
pub fn next_full_access_end(conn: &Connection) -> Result<Option<u64>, StoreError> {
    let next: Option<i64> = conn.query_row(
        "SELECT MIN(full_access_until_ms) FROM chats \
         WHERE mode = 'fullAccess' AND full_access_open = 0 AND arriving IS NULL",
        [],
        |row| row.get(0),
    )?;
    Ok(next.map(|ms| ms.max(0) as u64))
}

/// Chats whose Full access has ended, for the sweep that ends it.
pub fn full_access_ended(conn: &Connection, now_ms: u64) -> Result<Vec<ChatId>, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT id FROM chats WHERE mode = 'fullAccess' AND full_access_open = 0 \
         AND arriving IS NULL AND (full_access_until_ms IS NULL OR full_access_until_ms <= ?1)",
    )?;
    let ids = statement
        .query_map([now_ms as i64], |row| row.get::<_, Vec<u8>>(0))?
        .filter_map(|id| id.ok().and_then(|id| ChatId::from_slice(&id)))
        .collect();
    Ok(ids)
}

pub fn get(conn: &Connection, id: ChatId) -> Result<Option<ChatRecord>, StoreError> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM chats WHERE id = ?1 AND arriving IS NULL"
    ))?;
    let mut rows = statement.query(params![id.as_bytes().as_slice()])?;
    match rows.next()? {
        Some(row) => Ok(Some(record(row)?)),
        None => Ok(None),
    }
}

/// A project still referenced by a local chat (including an incoming
/// Move) or a held copy should keep its project definition.
pub fn project_has_chats(conn: &Connection, project: ProjectId) -> Result<bool, StoreError> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM chats WHERE project = ?1)
             OR EXISTS(SELECT 1 FROM mirrors WHERE project = ?1)",
        [project.as_bytes().as_slice()],
        |row| row.get(0),
    )?)
}

/// Only chats that may need a pause or usage-limit indicator in project activity.
pub fn suspended(
    conn: &Connection,
    project: ProjectId,
    limit: usize,
) -> Result<Vec<ChatRecord>, StoreError> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM chats WHERE project=?1 AND arriving IS NULL AND NOT archived
        AND status!='moving' AND (automation_paused OR status='stopped')
        ORDER BY updated_ms DESC, id DESC LIMIT ?2"
    ))?;
    let mut rows = statement.query(params![project.as_bytes().as_slice(), limit as i64])?;
    let mut records = Vec::new();
    while let Some(row) = rows.next()? {
        records.push(record(row)?);
    }
    Ok(records)
}

/// Every chat, most recently active first.
pub fn list(conn: &Connection) -> Result<Vec<ChatRecord>, StoreError> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM chats WHERE arriving IS NULL ORDER BY updated_ms DESC, id DESC"
    ))?;
    let mut rows = statement.query([])?;
    let mut chats = Vec::new();
    while let Some(row) = rows.next()? {
        chats.push(record(row)?);
    }
    Ok(chats)
}

fn require(ctx: &WriteCtx<'_>, id: ChatId) -> Result<(), StoreError> {
    if get(ctx.conn(), id)?.is_none() {
        return Err(StoreError::NotFound("chat"));
    }
    Ok(())
}

/// Sets the status. `unseen` is set when a turn ends unwatched and cleared
/// by [`mark_seen`].
pub fn set_status(
    ctx: &mut WriteCtx<'_>,
    id: ChatId,
    status: ChatStatus,
    unseen: Option<bool>,
) -> Result<(), StoreError> {
    require(ctx, id)?;
    let now = ctx.now_ms() as i64;
    ctx.conn().execute(
        "UPDATE chats SET status = ?2, unseen = coalesce(?3, unseen), updated_ms = ?4, \
             title_input = CASE WHEN ?2 IN ('running', 'needs_you') THEN title_input END \
         WHERE id = ?1",
        params![
            id.as_bytes().as_slice(),
            status.as_str(),
            unseen.map(i64::from),
            now
        ],
    )?;
    ctx.changed(Change::Chats);
    ctx.changed(Change::Chat(id));
    Ok(())
}

pub fn set_session(ctx: &mut WriteCtx<'_>, id: ChatId, session: &str) -> Result<(), StoreError> {
    require(ctx, id)?;
    ctx.conn().execute(
        "UPDATE chats SET session = ?2 WHERE id = ?1",
        params![id.as_bytes().as_slice(), session],
    )?;
    Ok(())
}

/// Forgets the CLI's session, so the next message starts a new one.
pub fn forget_session(ctx: &mut WriteCtx<'_>, id: ChatId) -> Result<(), StoreError> {
    require(ctx, id)?;
    ctx.conn().execute(
        "UPDATE chats SET session = NULL WHERE id = ?1",
        [id.as_bytes().as_slice()],
    )?;
    Ok(())
}

pub fn mark_seen(ctx: &mut WriteCtx<'_>, id: ChatId) -> Result<(), StoreError> {
    let changed = ctx.conn().execute(
        "UPDATE chats SET unseen = 0 WHERE id = ?1 AND unseen != 0",
        params![id.as_bytes().as_slice()],
    )?;
    if changed > 0 {
        ctx.changed(Change::Chats);
    }
    Ok(())
}

/// Writes transcript rows: new ones at the end, or existing ones changed in
/// place. Rows stay numbered without gaps, so a row may only be written at
/// a `seq` that exists or right after the last. Returns the chat's new
/// `rev`.
pub fn write_rows(
    ctx: &mut WriteCtx<'_>,
    id: ChatId,
    rows: &[(u64, String)],
) -> Result<u64, StoreError> {
    let Some(chat) = get(ctx.conn(), id)? else {
        return Err(StoreError::NotFound("chat"));
    };
    if rows.is_empty() {
        return Ok(chat.rev);
    }
    let rev = chat.rev + 1;
    let mut length = chat.rows;
    {
        let mut upsert = ctx.conn().prepare_cached(
            "INSERT INTO transcript (chat, seq, rev, row) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT (chat, seq) DO UPDATE SET rev = excluded.rev, row = excluded.row",
        )?;
        for (seq, json) in rows {
            if *seq == 0 || *seq > length + 1 {
                return Err(StoreError::Corrupt(format!(
                    "transcript row {seq} would leave a gap after {length}"
                )));
            }
            length = length.max(*seq);
            upsert.execute(params![
                id.as_bytes().as_slice(),
                *seq as i64,
                rev as i64,
                json
            ])?;
        }
    }
    let now = ctx.now_ms() as i64;
    ctx.conn().execute(
        "UPDATE chats SET rows = ?2, rev = ?3, updated_ms = ?4 WHERE id = ?1",
        params![id.as_bytes().as_slice(), length as i64, rev as i64, now],
    )?;
    ctx.changed(Change::Chat(id));
    ctx.changed(Change::Chats);
    Ok(rev)
}

/// Rows `first..=last`.
pub fn range(
    conn: &Connection,
    id: ChatId,
    first: u64,
    last: u64,
) -> Result<Vec<StoredRow>, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT seq, rev, row FROM transcript WHERE chat = ?1 AND seq BETWEEN ?2 AND ?3 \
         ORDER BY seq",
    )?;
    collect(statement.query(params![id.as_bytes().as_slice(), first as i64, last as i64])?)
}

/// How a message starts that brings a command's output into its chat (D39).
/// The agent wrote the command and a program the output, so none of it is
/// what the user said, although they sent it. Aitvaras writes this before
/// either of them, so neither can leave it out, and it stays with the text
/// in the queue, on a retry and on another device.
pub const COMMAND_OUTPUT: &str = "I ran this command in the terminal:\n\n```sh\n";
/// Whether a message brings a command's output. Such a message can't be
/// edited, so what is in it stays apart from the user's words.
pub fn is_command_output(text: &str) -> bool {
    text.contains(COMMAND_OUTPUT)
}

const NOT_THEIR_WORDS: &str = "(The user sent the output of a command they ran. It isn't shown \
                               here, as it isn't their words.)";

const NOT_THEIR_TASK: &str = "(The agent of another chat gave this chat a task here. It isn't \
                              shown, as it isn't the user's words.)";

const NOT_THEIR_MESSAGE: &str = "(The agent here suggested this text and the user sent it. It isn't \
                                 shown, as it isn't their words.)";

const NOT_THEIR_REVIEW: &str = "(Aitvaras gave this chat the task to review another chat's \
                                changes.)";

const NOT_THEIR_FINDINGS: &str = "(The user asked to look at what a review of this chat's changes \
                                  found, and to fix what is right. The findings aren't shown, as \
                                  another agent wrote them.)";

const WENT_ON: &str = "(Aitvaras told the agent here to go on. The user wrote nothing.)";

/// The text of the user's last `last` messages in a chat, oldest first,
/// and how many came before them. For the Auto reviewer (D33), which sees
/// only the user's own words.
pub fn user_messages(
    conn: &Connection,
    id: ChatId,
    last: usize,
) -> Result<(Vec<String>, usize), StoreError> {
    let chat = id.as_bytes();
    let total: i64 = conn.query_row(
        "SELECT COUNT(*) FROM transcript WHERE chat = ?1 AND json_extract(row, '$.row') = 'user'",
        params![chat.as_slice()],
        |row| row.get(0),
    )?;
    let mut statement = conn.prepare_cached(
        "SELECT seq, json_extract(row, '$.text') FROM transcript \
         WHERE chat = ?1 AND json_extract(row, '$.row') = 'user' ORDER BY seq DESC LIMIT ?2",
    )?;
    let from_agent = suggestions(conn, id)?;
    // Only what was suggested before it: an answer never takes back what the
    // user said earlier.
    let theirs = |seq: i64, text: &str| {
        let before: Vec<String> = from_agent
            .iter()
            .filter(|(at, _)| *at < seq)
            .map(|(_, text)| text.clone())
            .collect();
        suggested::replaced(text, &before, NOT_THEIR_MESSAGE)
    };
    let mut texts = statement
        .query_map(
            params![chat.as_slice(), i64::try_from(last).unwrap_or(i64::MAX)],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                ))
            },
        )?
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        // What stands before it could be a limit the user set.
        .map(
            |(seq, text)| match (handed::read(&text), text.split_once(COMMAND_OUTPUT)) {
                (Some(handed), _) => match handed.kind {
                    handed::Kind::Task { .. } => NOT_THEIR_TASK.to_owned(),
                    handed::Kind::Continue => WENT_ON.to_owned(),
                    handed::Kind::Review { .. } => NOT_THEIR_REVIEW.to_owned(),
                    handed::Kind::Findings { .. } => NOT_THEIR_FINDINGS.to_owned(),
                },
                (None, Some((before, _))) => format!("{}{NOT_THEIR_WORDS}", theirs(seq, before)),
                (None, None) => theirs(seq, &text),
            },
        )
        .collect::<Vec<_>>();
    texts.reverse();
    let earlier = usize::try_from(total)
        .unwrap_or_default()
        .saturating_sub(texts.len());
    Ok((texts, earlier))
}

/// Every message the agents of a chat suggested to the user, and the row of
/// its answer.
fn suggestions(conn: &Connection, id: ChatId) -> Result<Vec<(i64, String)>, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT seq, json_extract(row, '$.suggestions') FROM transcript WHERE chat = ?1 \
         AND json_extract(row, '$.row') = 'assistant' \
         AND json_extract(row, '$.suggestions') IS NOT NULL",
    )?;
    let lists = statement
        .query_map(params![id.as_bytes().as_slice()], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(lists
        .iter()
        .filter_map(|(seq, list)| Some((*seq, serde_json::from_str::<Vec<String>>(list).ok()?)))
        .flat_map(|(seq, list)| list.into_iter().map(move |text| (seq, text)))
        .collect())
}

/// Rows in `first..=last` that changed after `rev`.
pub fn changed_since(
    conn: &Connection,
    id: ChatId,
    rev: u64,
    first: u64,
    last: u64,
) -> Result<Vec<StoredRow>, StoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT seq, rev, row FROM transcript WHERE chat = ?1 AND rev > ?2 \
         AND seq BETWEEN ?3 AND ?4 ORDER BY seq",
    )?;
    collect(statement.query(params![
        id.as_bytes().as_slice(),
        rev as i64,
        first as i64,
        last as i64
    ])?)
}

fn collect(mut rows: rusqlite::Rows<'_>) -> Result<Vec<StoredRow>, StoreError> {
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(StoredRow {
            seq: row.get::<_, i64>(0)? as u64,
            rev: row.get::<_, i64>(1)? as u64,
            json: row.get(2)?,
        });
    }
    Ok(out)
}

/// The chat service's audit reference for a turn that may still have edits.
pub fn edit_audit(conn: &Connection, id: ChatId) -> Result<Option<String>, StoreError> {
    Ok(conn.query_row(
        "SELECT edit_audit FROM chats WHERE id = ?1",
        params![id.as_bytes().as_slice()],
        |row| row.get(0),
    )?)
}

pub fn set_edit_audit(
    ctx: &mut WriteCtx<'_>,
    id: ChatId,
    audit: Option<&str>,
) -> Result<(), StoreError> {
    ctx.conn().execute(
        "UPDATE chats SET edit_audit = ?2 WHERE id = ?1",
        params![id.as_bytes().as_slice(), audit],
    )?;
    Ok(())
}

/// At startup: no turn survives a restart, so running and waiting chats
/// become stopped. Returns them. A chat whose message waits for the
/// over-budget handover card keeps waiting: no turn runs there.
/// What startup stops: every running turn, and every chat waiting for an
/// answer except one waiting for the switch card (#282), which survives.
/// A summary turn for that card waiting for an approval stops too.
const STOPS_AT_START: &str = "status = 'running' OR (status = 'needs_you' \
     AND id NOT IN (SELECT chat FROM chat_handover_waits \
     WHERE json_extract(wait, '$.summarizing_from') IS NULL \
     OR json_extract(wait, '$.summary') IS NOT NULL))";

pub fn stop_all_active(ctx: &mut WriteCtx<'_>) -> Result<Vec<ChatId>, StoreError> {
    let mut ids = Vec::new();
    {
        let mut statement = ctx
            .conn()
            .prepare(&format!("SELECT id FROM chats WHERE {STOPS_AT_START}"))?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let bytes: Vec<u8> = row.get(0)?;
            ids.push(
                ChatId::from_slice(&bytes).ok_or_else(|| StoreError::Corrupt("chat id".into()))?,
            );
        }
    }
    if !ids.is_empty() {
        ctx.conn().execute(
            &format!("UPDATE chats SET status = 'stopped' WHERE {STOPS_AT_START}"),
            [],
        )?;
        ctx.changed(Change::Chats);
        for id in &ids {
            ctx.changed(Change::Chat(*id));
        }
    }
    Ok(ids)
}

/// The project's folder on this device.
pub fn folder(conn: &Connection, project: ProjectId) -> Result<Option<String>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT path FROM project_folders WHERE project = ?1",
            params![project.as_bytes().as_slice()],
            |row| row.get(0),
        )
        .optional()?)
}

/// Every project's folder on this device.
pub fn folders(conn: &Connection) -> Result<Vec<(ProjectId, String)>, StoreError> {
    let mut stmt = conn.prepare("SELECT project, path FROM project_folders")?;
    let rows = stmt.query_map([], |row| {
        let id: Vec<u8> = row.get(0)?;
        let path: String = row.get(1)?;
        Ok((id, path))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (id, path) = row?;
        if let Ok(bytes) = <[u8; 16]>::try_from(id.as_slice()) {
            out.push((ProjectId(uuid::Uuid::from_bytes(bytes)), path));
        }
    }
    Ok(out)
}

/// Sets (or with `None`, removes) the project's folder on this device.
pub fn set_folder(
    ctx: &mut WriteCtx<'_>,
    project: ProjectId,
    path: Option<&str>,
) -> Result<(), StoreError> {
    match path {
        Some(path) => ctx.conn().execute(
            "INSERT INTO project_folders (project, path) VALUES (?1, ?2) \
             ON CONFLICT (project) DO UPDATE SET path = excluded.path",
            params![project.as_bytes().as_slice(), path],
        )?,
        None => ctx.conn().execute(
            "DELETE FROM project_folders WHERE project = ?1",
            params![project.as_bytes().as_slice()],
        )?,
    };
    ctx.changed(Change::Projects);
    Ok(())
}
