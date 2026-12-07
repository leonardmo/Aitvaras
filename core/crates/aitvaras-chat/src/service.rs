//! Running chats: sessions, the event loop and the stored transcript.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use aitvaras_agents::transcript::{Marker, Row, Transcript};
use aitvaras_agents::{
    Agent, AgentEvent, AgentKind, Answer, FailureKind, InputId, RequestId, RequestKind,
    SessionStart, TurnInput, TurnOutcome,
};
use aitvaras_model::{ChatId, IdSource, InvocationId, Mode, ProjectId, Provenance, Trigger};
use aitvaras_policy::{CallResult, Engine, PolicyError, ToolCall};
use aitvaras_store::chats::{self, ChatRecord, ChatStatus, NewChat};
use aitvaras_store::{Change, Store, StoreError, ops};
use tokio::runtime::Handle;
use tokio::time::Instant;

use crate::bridge::{AgentApproval, agent_name, agent_title, definition};
use crate::launcher::{LaunchMode, Launcher};
use crate::title::placeholder_title;

/// Live tool output and other frequent changes are stored at most this
/// often; everything else is stored at once.
const FLUSH_EVERY: Duration = Duration::from_millis(100);

/// Longest message, in bytes.
pub const MAX_MESSAGE_BYTES: usize = 256 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum ChatError {
    #[error("no such {0}")]
    NotFound(&'static str),
    #[error("a turn is running; stop it or wait until it ends")]
    Busy,
    #[error("{0}")]
    Invalid(String),
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// What a chat shows besides its stored rows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Live {
    /// Text streaming in before its message completes.
    pub streaming: String,
    /// Streaming text belongs right after this many rows. A screen shows it
    /// only while the stored transcript has exactly this many rows, so it
    /// never shows the text twice (as streaming text and as the stored row).
    pub streaming_after: u64,
    /// Requests (approvals, plans, questions) the agent waits on.
    pub open_requests: Vec<OpenRequest>,
}

/// A request the agent waits on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenRequest {
    /// The agent's ID for it. Unique only within one CLI process: Codex
    /// numbers its requests from 0 in every process.
    pub id: String,
    /// The transcript row that shows it.
    pub seq: Option<u64>,
    /// For an approval, the policy call behind its card. Each request gets
    /// a new one, so a request ID used again by a later process never
    /// meets an earlier card, grant decision or activity entry.
    pub invocation: Option<InvocationId>,
}

impl Live {
    /// The open request a transcript row shows, if it is still open.
    pub fn open_request(&self, seq: u64) -> Option<&OpenRequest> {
        self.open_requests.iter().find(|r| r.seq == Some(seq))
    }
}

/// One chat with its in-memory transcript and, while one runs, its agent.
struct Session {
    chat: ChatId,
    project: ProjectId,
    kind: AgentKind,
    state: tokio::sync::Mutex<SessionState>,
    live: Mutex<Live>,
    agent: Mutex<Option<Arc<dyn Agent>>>,
    /// The mode the running agent was started in. A turn after the user
    /// changed it starts the agent again (resuming its session), so a new
    /// mode and sandbox apply at the next turn (D14, D31).
    launched: Mutex<Option<LaunchMode>>,
    /// The agent's event loop, ended at shutdown.
    events: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// Approval requests waiting on the policy, to stop them with the turn.
    approvals: Mutex<HashMap<RequestId, InvocationId>>,
    /// Counts turns started and stops. A turn whose number is no longer
    /// current was stopped (or replaced) and sends nothing.
    turn: AtomicU64,
    /// Held while the agent starts, so one chat never starts two.
    launching: tokio::sync::Mutex<()>,
    /// Held from Send's status check until the turn is marked running, so
    /// two Sends at once start one turn.
    sending: tokio::sync::Mutex<()>,
}

struct SessionState {
    /// Rows written since this session started. Older rows stay as stored.
    transcript: Transcript,
    /// Stored rows before the transcript's first row.
    base: u64,
    /// Rows whose last write failed; written again with the next change.
    unsaved: BTreeSet<usize>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Session {
    fn agent(&self) -> Option<Arc<dyn Agent>> {
        lock(&self.agent).clone()
    }

    fn live(&self) -> Live {
        lock(&self.live).clone()
    }

    fn is_current(&self, turn: u64) -> bool {
        self.turn.load(Ordering::SeqCst) == turn
    }

    /// Ends the current turn's claim: a starting turn sends nothing.
    fn cancel_turn(&self) {
        self.turn.fetch_add(1, Ordering::SeqCst);
    }
}

/// Every chat this device owns. One per core.
pub struct ChatService {
    store: Store,
    engine: Arc<Engine>,
    launcher: Arc<dyn Launcher>,
    /// Folders for projects without one (General): `<workspace>/<project>`.
    workspace: PathBuf,
    input_ids: Arc<dyn IdSource>,
    runtime: Handle,
    sessions: Mutex<HashMap<ChatId, Arc<Session>>>,
}

impl std::fmt::Debug for ChatService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChatService")
            .field("workspace", &self.workspace)
            .finish_non_exhaustive()
    }
}

impl ChatService {
    /// `input_ids` numbers the user's messages (tests use the IDs their
    /// recordings expect). Call [`ChatService::recover`] once before use.
    pub fn new(
        store: Store,
        engine: Arc<Engine>,
        launcher: Arc<dyn Launcher>,
        workspace: PathBuf,
        input_ids: Arc<dyn IdSource>,
    ) -> Arc<Self> {
        Arc::new(ChatService {
            store,
            engine,
            launcher,
            workspace,
            input_ids,
            runtime: Handle::current(),
            sessions: Mutex::new(HashMap::new()),
        })
    }

    /// At startup: turns don't survive a restart. Chats that were running
    /// or waiting become stopped, each with a note in its transcript.
    pub async fn recover(&self) -> Result<(), ChatError> {
        let marker = serde_json::to_string(&Row::Marker(Marker::Notice(
            "Stopped: Aitvaras quit during this turn.".into(),
        )))
        .map_err(StoreError::from)?;
        self.store
            .write(move |ctx| {
                ctx.ensure_general()?;
                for chat in chats::stop_all_active(ctx)? {
                    let rows = chats::get(ctx.conn(), chat)?.map_or(0, |c| c.rows);
                    chats::write_rows(ctx, chat, &[(rows + 1, marker.clone())])?;
                }
                Ok(())
            })
            .await?;
        Ok(())
    }

    /// Starts a chat in a project with its first message (the first Send
    /// creates the chat, so abandoned drafts leave nothing behind).
    pub async fn start_chat(
        self: &Arc<Self>,
        project: ProjectId,
        kind: AgentKind,
        text: &str,
    ) -> Result<ChatId, ChatError> {
        let text = validate(text)?;
        let known = self
            .read(move |store| store.read(|conn| ops::get_project(conn, project)))
            .await?;
        if known.is_none() {
            return Err(ChatError::NotFound("project"));
        }
        let id = ChatId::new(self.store.ids().as_ref());
        let chat = NewChat::by_user(id, project, agent_name(kind), placeholder_title(&text));
        self.store
            .write(move |ctx| chats::create(ctx, &chat))
            .await?;
        self.send(id, &text).await?;
        Ok(id)
    }

    /// Sends a message. While a turn runs, Send is refused (the queue comes
    /// later); the user can stop the turn.
    pub async fn send(self: &Arc<Self>, chat: ChatId, text: &str) -> Result<(), ChatError> {
        let text = validate(text)?;
        let record = self.record(chat).await?;
        let kind = parse_agent(&record.agent)?;
        let session = self.session(&record, kind);
        let guarded = Arc::clone(&session);
        let _sending = guarded.sending.lock().await;
        let record = self.record(chat).await?;
        if record.status.is_active() {
            return Err(ChatError::Busy);
        }
        let input = InputId(self.input_ids.new_uuid());
        {
            let mut state = session.state.lock().await;
            state.transcript.user_sent(input, text.clone());
            if let Err(error) = self.flush(&session, &mut state).await {
                // Not stored, so not sent: the user sends it again, and it
                // must not be stored twice then.
                let index = state.transcript.rows().len().saturating_sub(1);
                if state.transcript.withdraw(input) {
                    state.unsaved.remove(&index);
                }
                return Err(error);
            }
        }
        // Numbered before the status says running: a Stop that sees the
        // turn running always cancels this number.
        let turn = session.turn.fetch_add(1, Ordering::SeqCst) + 1;
        self.set_status(chat, ChatStatus::Running, Some(false))
            .await?;
        let service = Arc::clone(self);
        self.runtime.spawn(async move {
            service.run_turn(session, record, input, text, turn).await;
        });
        Ok(())
    }

    /// Stops the running turn: interrupts the agent and stops its pending
    /// approvals. Stopping an idle chat does nothing.
    pub async fn stop(&self, chat: ChatId) -> Result<(), ChatError> {
        let record = self.record(chat).await?;
        if !record.status.is_active() {
            return Ok(());
        }
        let session = lock(&self.sessions).get(&chat).cloned();
        let Some(session) = session else {
            self.set_status(chat, ChatStatus::Stopped, None).await?;
            return Ok(());
        };
        session.cancel_turn();
        self.stop_approvals(&session, None).await;
        match session.agent() {
            Some(agent) => {
                if agent.interrupt().await.is_err() {
                    // The CLI is gone: nothing can end the turn but us.
                    self.end_turn(
                        &session,
                        Some(Marker::Stopped(TurnOutcome::Interrupted)),
                        ChatStatus::Stopped,
                    )
                    .await;
                }
            }
            // Still starting: the turn ends here, and the start sees it.
            None => {
                self.end_turn(
                    &session,
                    Some(Marker::Stopped(TurnOutcome::Interrupted)),
                    ChatStatus::Stopped,
                )
                .await;
            }
        }
        Ok(())
    }

    /// Approves or rejects a plan the agent proposed.
    pub async fn answer_plan(
        &self,
        chat: ChatId,
        request: &str,
        approve: bool,
        feedback: Option<String>,
    ) -> Result<(), ChatError> {
        let answer = if approve {
            Answer::ApprovePlan
        } else {
            Answer::RejectPlan {
                feedback: feedback.unwrap_or_default(),
            }
        };
        self.answer(chat, request, answer).await
    }

    /// Answers the agent's questions, keyed by question ID.
    pub async fn answer_questions(
        &self,
        chat: ChatId,
        request: &str,
        answers: BTreeMap<String, Vec<String>>,
    ) -> Result<(), ChatError> {
        self.answer(chat, request, Answer::Answers(answers)).await
    }

    async fn answer(&self, chat: ChatId, request: &str, answer: Answer) -> Result<(), ChatError> {
        let session = lock(&self.sessions)
            .get(&chat)
            .cloned()
            .ok_or(ChatError::NotFound("request"))?;
        if !session.live().open_requests.iter().any(|r| r.id == request) {
            return Err(ChatError::NotFound("request"));
        }
        let agent = session.agent().ok_or(ChatError::NotFound("request"))?;
        agent
            .answer(&RequestId(request.to_owned()), answer)
            .await
            .map_err(|error| ChatError::Invalid(error.to_string()))
    }

    /// The user looked at the chat: it's no longer "finished, unseen".
    pub async fn mark_seen(&self, chat: ChatId) -> Result<(), ChatError> {
        self.store
            .write(move |ctx| chats::mark_seen(ctx, chat))
            .await?;
        Ok(())
    }

    /// Sets the project's folder on this device. It must be an existing
    /// folder; `None` removes it.
    pub async fn set_folder(
        &self,
        project: ProjectId,
        path: Option<String>,
    ) -> Result<(), ChatError> {
        if let Some(path) = &path {
            let candidate = PathBuf::from(path);
            let is_dir = tokio::fs::metadata(&candidate)
                .await
                .map(|meta| meta.is_dir())
                .unwrap_or(false);
            if !candidate.is_absolute() || !is_dir {
                return Err(ChatError::Invalid("Choose an existing folder.".into()));
            }
        }
        let known = self
            .read(move |store| store.read(|conn| ops::get_project(conn, project)))
            .await?;
        if known.is_none() {
            return Err(ChatError::NotFound("project"));
        }
        self.store
            .write(move |ctx| chats::set_folder(ctx, project, path.as_deref()))
            .await?;
        Ok(())
    }

    /// The user chose a mode for the chat (Ask / Auto / Full access). It
    /// applies from the next turn; a running turn keeps its mode. New chats
    /// in the project start in it. Leaving Full access in the user's chat
    /// is refused while a turn runs ([`ChatError::Busy`]) and ends the idle
    /// agent outside the sandbox at once.
    pub async fn set_mode(&self, chat: ChatId, mode: Mode) -> Result<(), ChatError> {
        let record = self.record(chat).await?;
        let wanted = LaunchMode {
            mode,
            user_started: record.user_started,
        };
        // Back into the sandbox: the "outside the sandbox" badge goes with
        // the process outside it (D31). Not while that process runs a
        // turn; once it's idle, it ends now, not at the next message.
        let entering = !record.sandboxed() && wanted.sandboxed();
        let session = lock(&self.sessions).get(&chat).cloned();
        if let (true, Some(session)) = (entering, session) {
            // No turn starts meanwhile (`send` holds the same lock).
            let _sending = session.sending.lock().await;
            if self.record(chat).await?.status.is_active() {
                return Err(ChatError::Busy);
            }
            self.store
                .write(move |ctx| chats::set_mode(ctx, chat, mode))
                .await?;
            let _launching = session.launching.lock().await;
            self.detach(&session).await;
            return Ok(());
        }
        self.store
            .write(move |ctx| chats::set_mode(ctx, chat, mode))
            .await?;
        Ok(())
    }

    /// The chat's live state (streaming text, open requests).
    pub fn live(&self, chat: ChatId) -> Live {
        lock(&self.sessions)
            .get(&chat)
            .map(|session| session.live())
            .unwrap_or_default()
    }

    /// Ends every agent process and its event loop. The app calls this when
    /// it quits; running turns are left as they are and become stopped at
    /// the next start ([`ChatService::recover`]).
    pub async fn shutdown(&self) {
        let sessions: Vec<Arc<Session>> = lock(&self.sessions).drain().map(|(_, s)| s).collect();
        for session in sessions {
            let events = lock(&session.events).take();
            if let Some(events) = events {
                events.abort();
                let _ = events.await;
            }
            let agent = lock(&session.agent).take();
            if let Some(agent) = agent {
                agent.shutdown().await;
            }
        }
    }

    // MARK: Turns

    async fn run_turn(
        self: Arc<Self>,
        session: Arc<Session>,
        record: ChatRecord,
        input: InputId,
        text: String,
        turn: u64,
    ) {
        let agent = {
            // A turn sent while an earlier (stopped) one still starts the
            // agent waits here and then uses that agent.
            let _launching = session.launching.lock().await;
            if !session.is_current(turn) {
                return;
            }
            let wanted = LaunchMode {
                mode: record.mode,
                user_started: record.user_started,
            };
            if session.agent().is_some() && *lock(&session.launched) != Some(wanted) {
                self.detach(&session).await;
            }
            match session.agent() {
                Some(agent) => agent,
                None => match self.attach(&session, &record).await {
                    Ok(agent) => agent,
                    Err(message) => {
                        if session.is_current(turn) {
                            self.end_turn(
                                &session,
                                Some(Marker::Notice(message)),
                                ChatStatus::Failed,
                            )
                            .await;
                        }
                        return;
                    }
                },
            }
        };
        // Stopped while the agent started.
        if !session.is_current(turn) {
            return;
        }
        if let Err(error) = agent.send(TurnInput::text(input, text)).await {
            self.end_turn(
                &session,
                Some(Marker::Notice(format!(
                    "{} didn't take the message: {error}",
                    agent_title(session.kind)
                ))),
                ChatStatus::Failed,
            )
            .await;
        }
    }

    /// Ends the chat's agent and its event loop between turns; the next turn
    /// starts it again and resumes its session.
    async fn detach(&self, session: &Session) {
        let events = lock(&session.events).take();
        if let Some(events) = events {
            events.abort();
            let _ = events.await;
        }
        let agent = lock(&session.agent).take();
        *lock(&session.launched) = None;
        if let Some(agent) = agent {
            agent.shutdown().await;
        }
    }

    /// Starts the chat's agent (resuming its native session if it has one)
    /// and its event loop.
    async fn attach(
        self: &Arc<Self>,
        session: &Arc<Session>,
        record: &ChatRecord,
    ) -> Result<Arc<dyn Agent>, String> {
        let cwd = self.folder(session.project).await?;
        let start = match &record.session {
            Some(native) => SessionStart::Resume {
                session: native.clone(),
            },
            None => SessionStart::New,
        };
        let mode = LaunchMode {
            mode: record.mode,
            user_started: record.user_started,
        };
        let agent = self
            .launcher
            .launch(session.kind, &cwd, start, mode)
            .await
            .map_err(|error| error.to_string())?;
        *lock(&session.agent) = Some(agent.clone());
        *lock(&session.launched) = Some(mode);
        let service = Arc::clone(self);
        let events_session = Arc::clone(session);
        let events_agent = agent.clone();
        let handle = self.runtime.spawn(async move {
            service.events(events_session, events_agent).await;
        });
        *lock(&session.events) = Some(handle);
        Ok(agent)
    }

    /// Where the project's chats run: its folder on this device, or for
    /// General a folder Aitvaras keeps in its own state directory.
    async fn folder(&self, project: ProjectId) -> Result<PathBuf, String> {
        let stored = self
            .read(move |store| store.read(|conn| chats::folder(conn, project)))
            .await
            .map_err(|error| error.to_string())?;
        if let Some(path) = stored {
            let path = PathBuf::from(path);
            let is_dir = tokio::fs::metadata(&path)
                .await
                .map(|meta| meta.is_dir())
                .unwrap_or(false);
            if !is_dir {
                return Err(format!(
                    "The project's folder ({}) isn't there any more. Choose its folder again.",
                    path.display()
                ));
            }
            return Ok(path);
        }
        if project == ProjectId::GENERAL {
            let path = self.workspace.join("general");
            tokio::fs::create_dir_all(&path)
                .await
                .map_err(|error| format!("Can't create General's folder: {error}"))?;
            return Ok(path);
        }
        Err("This project has no folder on this device yet. Choose one first.".into())
    }

    async fn events(self: Arc<Self>, session: Arc<Session>, agent: Arc<dyn Agent>) {
        let mut flush_at: Option<Instant> = None;
        let mut failure: Option<FailureKind> = None;
        loop {
            let next = match flush_at {
                Some(at) => tokio::select! {
                    event = agent.next_event() => Some(event),
                    () = tokio::time::sleep_until(at) => None,
                },
                None => Some(agent.next_event().await),
            };
            let Some(event) = next else {
                self.flush_now(&session).await;
                flush_at = None;
                continue;
            };
            let Some(event) = event else { break };
            if let AgentEvent::Exited { failure: f } = &event {
                failure = *f;
            }
            if self.handle(&session, &agent, event).await {
                self.flush_now(&session).await;
                self.update_live(&session).await;
                flush_at = None;
            } else if flush_at.is_none() {
                flush_at = Some(Instant::now() + FLUSH_EVERY);
            }
        }
        self.flush_now(&session).await;
        // The CLI is gone, and with it every request it asked.
        self.stop_approvals(&session, None).await;
        // The next Send starts it again with its session.
        {
            let mut current = lock(&session.agent);
            if current.as_ref().is_some_and(|a| Arc::ptr_eq(a, &agent)) {
                *current = None;
            }
        }
        if self
            .record(session.chat)
            .await
            .is_ok_and(|r| r.status.is_active())
        {
            let failure = failure.unwrap_or(FailureKind::Crashed);
            self.end_turn(
                &session,
                Some(Marker::Stopped(TurnOutcome::Failed(failure))),
                ChatStatus::Failed,
            )
            .await;
        }
    }

    /// Applies one event. Returns whether it must be stored at once.
    async fn handle(
        self: &Arc<Self>,
        session: &Arc<Session>,
        agent: &Arc<dyn Agent>,
        event: AgentEvent,
    ) -> bool {
        let chat = session.chat;
        match &event {
            AgentEvent::SessionStarted { session: native } => {
                let native = native.clone();
                let _ = self
                    .store
                    .write(move |ctx| chats::set_session(ctx, chat, &native))
                    .await;
                return false;
            }
            AgentEvent::TextDelta { .. } => {
                session.state.lock().await.transcript.apply(&event);
                self.update_live(session).await;
                return false;
            }
            AgentEvent::ToolOutput { .. }
            | AgentEvent::ThinkingDelta { .. }
            | AgentEvent::Usage(_)
            | AgentEvent::RateLimit(_)
            | AgentEvent::PlanUpdated { .. }
            | AgentEvent::Setup(_) => {
                session.state.lock().await.transcript.apply(&event);
                return false;
            }
            AgentEvent::Request { id, kind, .. } => {
                let seq = {
                    let mut state = session.state.lock().await;
                    state.transcript.apply(&event);
                    let base = state.base;
                    state
                        .transcript
                        .rows()
                        .iter()
                        .rposition(|row| matches!(row, Row::Card { request, .. } if request == id))
                        .map(|index| base + 1 + index as u64)
                };
                let invocation = matches!(kind, RequestKind::Approval { .. })
                    .then(|| InvocationId::new(self.store.ids().as_ref()));
                if let Some(invocation) = invocation {
                    // Registered before the policy sees it, so a Stop right
                    // now stops it too.
                    lock(&session.approvals).insert(id.clone(), invocation);
                }
                lock(&session.live).open_requests.push(OpenRequest {
                    id: id.0.clone(),
                    seq,
                    invocation,
                });
                let _ = self.set_status(chat, ChatStatus::NeedsYou, None).await;
                if let (Some(invocation), RequestKind::Approval { tool, input }) =
                    (invocation, kind)
                {
                    let service = Arc::clone(self);
                    let session = Arc::clone(session);
                    let agent = Arc::clone(agent);
                    let (request, tool, input) = (id.clone(), tool.clone(), input.clone());
                    self.runtime.spawn(async move {
                        service
                            .approval(session, agent, request, invocation, tool, input)
                            .await;
                    });
                }
                return true;
            }
            AgentEvent::RequestResolved { id } => {
                // The agent settled it (answered, or gave up on it): a card
                // still waiting for it goes.
                self.stop_approvals(session, Some(id)).await;
                let none_left = {
                    let mut live = lock(&session.live);
                    live.open_requests.retain(|r| r.id != id.0);
                    live.open_requests.is_empty()
                };
                if none_left
                    && self
                        .record(chat)
                        .await
                        .is_ok_and(|r| r.status == ChatStatus::NeedsYou)
                {
                    let _ = self.set_status(chat, ChatStatus::Running, None).await;
                }
            }
            AgentEvent::TurnEnded { outcome, .. } => {
                self.stop_approvals(session, None).await;
                lock(&session.live).open_requests.clear();
                let status = match outcome {
                    TurnOutcome::Completed => ChatStatus::Idle,
                    TurnOutcome::Interrupted | TurnOutcome::UsageLimit { .. } => {
                        ChatStatus::Stopped
                    }
                    TurnOutcome::Failed(_) => ChatStatus::Failed,
                };
                session.state.lock().await.transcript.apply(&event);
                self.flush_now(session).await;
                let _ = self.set_status(chat, status, Some(true)).await;
                return true;
            }
            _ => {}
        }
        session.state.lock().await.transcript.apply(&event);
        true
    }

    /// One approval request through the policy (D14).
    async fn approval(
        self: Arc<Self>,
        session: Arc<Session>,
        agent: Arc<dyn Agent>,
        request: RequestId,
        invocation: InvocationId,
        tool: String,
        input: serde_json::Value,
    ) {
        let call = ToolCall {
            tool: definition(session.kind, &tool).name,
            input: input.clone(),
            project: Some(session.project),
            provenance: Provenance {
                chat: Some(session.chat),
                agent: Some(agent_name(session.kind).to_owned()),
                input: Some(request.0.clone()),
                device: None,
                trigger: Trigger::Agent,
            },
            // The CLI asked, so its own mode already judged this call; the
            // definition is `confirmable` and asks unless a grant covers it.
            // #127 passes the chat's mode once chats have Ask / Auto / Full
            // access.
            mode: Mode::Auto,
        };
        let approval = Arc::new(AgentApproval::new(
            session.kind,
            &tool,
            &input,
            agent.clone(),
            request.clone(),
        ));
        let result = self.engine.invoke_tool(invocation, approval, call).await;
        {
            let mut approvals = lock(&session.approvals);
            if approvals.get(&request) == Some(&invocation) {
                approvals.remove(&request);
            }
        }
        if let Some(reason) = denial(result) {
            let _ = agent.answer(&request, Answer::Deny { reason }).await;
        }
    }

    /// Stops approvals still waiting on the policy: one request's, or all.
    /// Their cards are cancelled; one already decided stays as it is.
    async fn stop_approvals(&self, session: &Session, request: Option<&RequestId>) {
        let invocations: Vec<InvocationId> = {
            let mut approvals = lock(&session.approvals);
            match request {
                Some(request) => approvals.remove(request).into_iter().collect(),
                None => approvals
                    .drain()
                    .map(|(_, invocation)| invocation)
                    .collect(),
            }
        };
        for invocation in invocations {
            let _ = self.engine.stop(invocation).await;
        }
    }

    /// Ends a turn the agent can't end itself (it never started, crashed,
    /// or didn't take the message).
    async fn end_turn(&self, session: &Arc<Session>, marker: Option<Marker>, status: ChatStatus) {
        lock(&session.live).open_requests.clear();
        if let Some(marker) = marker {
            let mut state = session.state.lock().await;
            state.transcript.add_marker(marker);
            let _ = self.flush(session, &mut state).await;
        }
        self.update_live(session).await;
        let _ = self.set_status(session.chat, status, Some(true)).await;
    }

    // MARK: Storage

    async fn flush_now(&self, session: &Arc<Session>) {
        let mut state = session.state.lock().await;
        let _ = self.flush(session, &mut state).await;
    }

    /// Stores the rows added or changed since the last flush. Rows whose
    /// write fails are kept and written with the next one.
    async fn flush(&self, session: &Session, state: &mut SessionState) -> Result<(), ChatError> {
        let mut changed = std::mem::take(&mut state.unsaved);
        changed.extend(state.transcript.take_changed());
        if changed.is_empty() {
            return Ok(());
        }
        let mut rows = Vec::with_capacity(changed.len());
        for index in &changed {
            let row = &state.transcript.rows()[*index];
            let json = serde_json::to_string(row).map_err(StoreError::from)?;
            rows.push((state.base + 1 + *index as u64, json));
        }
        let chat = session.chat;
        match self
            .store
            .write(move |ctx| chats::write_rows(ctx, chat, &rows))
            .await
        {
            Ok(_) => Ok(()),
            Err(error) => {
                state.unsaved = changed;
                Err(error.into())
            }
        }
    }

    /// Copies the streaming text into the live state and tells the screens.
    async fn update_live(&self, session: &Session) {
        let (streaming, after) = {
            let state = session.state.lock().await;
            (
                state.transcript.streaming().to_owned(),
                state.base + state.transcript.rows().len() as u64,
            )
        };
        let changed = {
            let mut live = lock(&session.live);
            let changed = live.streaming != streaming || live.streaming_after != after;
            live.streaming = streaming;
            live.streaming_after = after;
            changed
        };
        if changed {
            self.store.announce(Change::Chat(session.chat));
        }
    }

    async fn set_status(
        &self,
        chat: ChatId,
        status: ChatStatus,
        unseen: Option<bool>,
    ) -> Result<(), ChatError> {
        self.store
            .write(move |ctx| chats::set_status(ctx, chat, status, unseen))
            .await?;
        Ok(())
    }

    fn session(&self, record: &ChatRecord, kind: AgentKind) -> Arc<Session> {
        let mut sessions = lock(&self.sessions);
        sessions
            .entry(record.id)
            .or_insert_with(|| {
                Arc::new(Session {
                    chat: record.id,
                    project: record.project,
                    kind,
                    state: tokio::sync::Mutex::new(SessionState {
                        transcript: Transcript::default(),
                        base: record.rows,
                        unsaved: BTreeSet::new(),
                    }),
                    live: Mutex::new(Live {
                        streaming_after: record.rows,
                        ..Live::default()
                    }),
                    agent: Mutex::new(None),
                    launched: Mutex::new(None),
                    events: Mutex::new(None),
                    approvals: Mutex::new(HashMap::new()),
                    turn: AtomicU64::new(0),
                    launching: tokio::sync::Mutex::new(()),
                    sending: tokio::sync::Mutex::new(()),
                })
            })
            .clone()
    }

    async fn record(&self, chat: ChatId) -> Result<ChatRecord, ChatError> {
        self.read(move |store| store.read(|conn| chats::get(conn, chat)))
            .await?
            .ok_or(ChatError::NotFound("chat"))
    }

    async fn read<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Store) -> Result<T, StoreError> + Send + 'static,
    ) -> Result<T, StoreError> {
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || f(&store))
            .await
            .map_err(|_| StoreError::Closed)?
    }
}

fn validate(text: &str) -> Result<String, ChatError> {
    let text = text.trim();
    if text.is_empty() {
        return Err(ChatError::Invalid("Write a message first.".into()));
    }
    if text.len() > MAX_MESSAGE_BYTES {
        return Err(ChatError::Invalid(format!(
            "Messages can be at most {} KB.",
            MAX_MESSAGE_BYTES / 1024
        )));
    }
    Ok(text.to_owned())
}

/// The agent kind stored with a chat.
pub fn parse_agent(name: &str) -> Result<AgentKind, ChatError> {
    match name {
        "claude" => Ok(AgentKind::Claude),
        "codex" => Ok(AgentKind::Codex),
        _ => Err(ChatError::Invalid(format!("unknown agent {name:?}"))),
    }
}

/// What to tell the agent after the policy decided on its request: a
/// denial reason, or nothing when the tool already answered (allowed), the
/// turn was stopped, or the agent was gone. Fails closed: a request the
/// policy couldn't check is denied, never allowed.
fn denial(result: Result<CallResult, PolicyError>) -> Option<String> {
    match result {
        Ok(CallResult::Succeeded(_) | CallResult::Cancelled | CallResult::Failed(_)) => None,
        Ok(CallResult::Denied { reason }) => {
            Some(reason.unwrap_or_else(|| "The user denied this.".to_owned()))
        }
        Err(_) => Some("Aitvaras couldn't check this request, so it didn't run.".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_the_policy_could_not_check_is_denied() {
        let unknown = denial(Err(PolicyError::UnknownTool("claude.Bash".into())));
        assert!(unknown.is_some_and(|reason| reason.contains("didn't run")));
        assert_eq!(
            denial(Ok(CallResult::Denied { reason: None })).as_deref(),
            Some("The user denied this.")
        );
        assert_eq!(
            denial(Ok(CallResult::Denied {
                reason: Some("Not now".into())
            }))
            .as_deref(),
            Some("Not now")
        );
        // Allowed: the tool itself answered the agent.
        assert_eq!(denial(Ok(CallResult::Cancelled)), None);
        assert_eq!(denial(Ok(CallResult::Failed("gone".into()))), None);
    }
}
