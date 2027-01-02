use aitvaras_contain::{caught, lock};
use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, RwLock};

use aitvaras_model::{
    ApprovalCard, ApprovalScope, CardId, CardState, ChatId, CommandWarning, DecidedBy, Grant,
    InvocationId, Mode, Notification, NotificationKind, Notifier, Outcome, ProjectId, Provenance,
    Risk, Tool, ToolOutput,
};
use aitvaras_store::activity::{self, NewActivity};
use aitvaras_store::approvals::{self, Decide};
use aitvaras_store::ops::has_grant;
use aitvaras_store::{Store, StoreError, WriteCtx};
use serde_json::Value;
use tokio::sync::oneshot;

use crate::registry::ToolRegistry;
use crate::review::{CallReview, ReviewVerdict};
use crate::rule::{Review, Verdict, decide, reviews};

/// A tool call as an agent (or the user) makes it.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolCall {
    pub tool: String,
    pub input: Value,
    pub project: Option<ProjectId>,
    pub provenance: Provenance,
    /// The mode it runs in: the chat's, or the user's for their own calls.
    pub mode: Mode,
    /// `mode` is the chat's own, so the chat's Full access as it is now
    /// goes before it ([`Engine::set_full_access`]). False for a call with a
    /// mode of its own, which picking Full access in the chat never releases.
    pub chat_mode: bool,
}

/// What the caller gets back. A denial is a real answer the agent sees, not
/// an error and not a silent end of the turn (#104).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallResult {
    Succeeded(ToolOutput),
    Failed(String),
    Denied { reason: Option<String> },
    Cancelled,
}

impl CallResult {
    /// The text an agent gets as the tool result.
    pub fn message_for_agent(&self) -> String {
        match self {
            CallResult::Succeeded(output) => output.summary.clone(),
            CallResult::Failed(error) => format!("The tool failed: {error}"),
            CallResult::Denied {
                reason: Some(reason),
            } => format!("Blocked by Aitvaras: {reason}"),
            CallResult::Denied { reason: None } => {
                "Blocked by Aitvaras: the user denied this action.".to_owned()
            }
            CallResult::Cancelled => "Stopped before it ran.".to_owned(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PolicyError {
    #[error("no tool named {0:?}")]
    UnknownTool(String),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("{0}")]
    ToolFailed(String),
}

#[derive(Debug, thiserror::Error)]
pub enum DecisionError {
    #[error("no such approval card")]
    NotFound,
    #[error("already decided")]
    AlreadyDecided(CardState),
    #[error("this card has no project, so it can't be allowed for the project")]
    NoProjectForGrant,
    /// The reviewer blocked this call: Allow once runs it, but a verdict
    /// never creates a grant (D33).
    #[error("the reviewer stopped this call, so it can only be allowed once")]
    NoGrantForBlock,
    /// No grant covers the call, so none is stored for it.
    #[error("this call can only be allowed once")]
    OnceOnly,
    #[error("Choose an explicit conversation permission on an updated device")]
    WrongScope,
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// How a pending card was answered, sent to the waiting call.
#[derive(Debug)]
enum Decision {
    Approved(ApprovalScope),
    /// Already logged by `deny`.
    Denied(Option<String>),
    /// Logged by `stop` if the card existed; otherwise by the call.
    Cancelled,
    /// The user picked Full access for the chat, which wouldn't have asked.
    /// The call settles its card, if it has one by now.
    FullAccess,
}

/// A chat's Full access, or what is left of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FullAccess {
    /// Until this time (unix ms).
    Until(u64),
    /// Until the user turns it off.
    Open,
    /// It is over, but the running turn's process still works outside the
    /// sandbox: until it ends every call asks, reads too, and no grant and
    /// no review counts.
    LeftOutside,
}

/// A call that waits for its decision or its card's answer.
struct Waiter {
    answer: oneshot::Sender<Decision>,
    /// Its chat, if the user's picking Full access there may release it.
    released_in: Option<ChatId>,
}

/// The error of an entry whose call was dropped while its tool ran: the
/// effect may or may not have happened, and the log says so.
pub const STOPPED_WHILE_RUNNING: &str = "stopped while it was running; it may have taken effect";

type Waiters = Arc<Mutex<HashMap<InvocationId, Waiter>>>;

/// Why a call ended before its card's answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopReason {
    /// The turn or the launch was stopped.
    Stopped,
    /// The agent no longer waits for the call, so nobody would get its
    /// result: its card has expired.
    GivenUp,
}

impl StopReason {
    fn card(self) -> CardState {
        match self {
            StopReason::Stopped => CardState::Cancelled,
            StopReason::GivenUp => CardState::Expired,
        }
    }

    fn outcome(self) -> Outcome {
        match self {
            StopReason::Stopped => Outcome::Cancelled,
            StopReason::GivenUp => Outcome::Expired,
        }
    }
}

/// Whether whoever made a call has stopped it, and why, asked at any time
/// and from any thread. It never blocks.
pub type Stopped = Arc<dyn Fn() -> Option<StopReason> + Send + Sync>;

/// Calls that end without their card's answer, while the card is still
/// pending: an approval of it comes too late.
#[derive(Default)]
struct StopState {
    /// Callers that stop a call by dropping it, until they have.
    watched: HashMap<InvocationId, Stopped>,
    /// Calls dropped before they ran, until their guard's write (which
    /// cancels the card) is committed.
    dropped: HashMap<InvocationId, StopReason>,
}

impl StopState {
    fn stopped(&self, invocation: InvocationId) -> Option<StopReason> {
        self.dropped
            .get(&invocation)
            .copied()
            .or_else(|| self.watched.get(&invocation).and_then(|stopped| stopped()))
    }
}

type Stops = Arc<Mutex<StopState>>;

fn lock_stops(stops: &Stops) -> std::sync::MutexGuard<'_, StopState> {
    stops
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Keeps a call's [`Stopped`] registered (see [`Engine::watch_stop`]).
#[must_use = "the call is only watched while this is held"]
pub struct StopWatch {
    stops: Stops,
    invocation: InvocationId,
}

impl Drop for StopWatch {
    fn drop(&mut self) {
        lock_stops(&self.stops).watched.remove(&self.invocation);
    }
}

impl fmt::Debug for StopWatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StopWatch").finish_non_exhaustive()
    }
}

/// Runs tool calls through the policy. One per peer.
pub struct Engine {
    pub(crate) store: Store,
    tools: RwLock<ToolRegistry>,
    notifier: Arc<dyn Notifier>,
    waiters: Waiters,
    stops: Stops,
    /// The Full access of each chat whose service reports it, `None` once
    /// it is off. Locked only while `waiters` is, so a call either sees the
    /// user's new choice or is there to be released by it.
    full_access: Mutex<HashMap<ChatId, Option<FullAccess>>>,
    /// Subchats' most from a time on ([`Engine::set_limit`]).
    limits: Mutex<HashMap<ChatId, (u64, Mode)>>,
}

impl fmt::Debug for Engine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Engine").finish_non_exhaustive()
    }
}

/// The caller's yes for exactly one call.
struct Yes {
    by: DecidedBy,
    /// The user was asked the tool's own question and answered it.
    asked: bool,
}

impl From<DecidedBy> for Yes {
    fn from(by: DecidedBy) -> Self {
        Yes { by, asked: false }
    }
}

fn only_the_user() -> CallResult {
    CallResult::Denied {
        reason: Some("Only the user can do this.".into()),
    }
}

impl Engine {
    fn tool(&self, name: &str) -> Result<Arc<dyn Tool>, PolicyError> {
        self.tools
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(name)
            .cloned()
            .ok_or_else(|| PolicyError::UnknownTool(name.to_owned()))
    }

    /// Posts a notification from outside the policy, such as the Auto
    /// reviewer's warning about a call that ran in Full access (D33).
    pub fn notify(&self, notification: aitvaras_model::Notification) {
        self.notifier.notify(notification);
    }

    pub fn withdraw(&self, id: &str) {
        self.notifier.withdraw(id);
    }

    pub fn new(store: Store, tools: ToolRegistry, notifier: Arc<dyn Notifier>) -> Arc<Self> {
        Arc::new(Self {
            store,
            tools: RwLock::new(tools),
            notifier,
            waiters: Arc::new(Mutex::new(HashMap::new())),
            stops: Stops::default(),
            full_access: Mutex::default(),
            limits: Mutex::default(),
        })
    }

    /// The user's Full access in `chat` as it is from now on, `None` when it
    /// is off. Calls that wait there and wouldn't have asked in Full access
    /// run at once, those that ask in every mode keep waiting (D14).
    ///
    /// Once told, the engine goes by this rather than by the mode a call
    /// was made in: a call on its way when the user chose follows the
    /// choice, and one that comes after the time is up asks.
    pub fn set_full_access(&self, chat: ChatId, access: Option<FullAccess>) {
        let mut waiters = self.lock_waiters();
        self.full_access
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(chat, access);
        if !self.holds(access) {
            return;
        }
        let released: Vec<InvocationId> = waiters
            .iter()
            .filter(|(_, waiter)| waiter.released_in == Some(chat))
            .map(|(id, _)| *id)
            .collect();
        for id in released {
            if let Some(waiter) = waiters.remove(&id) {
                let _ = waiter.answer.send(Decision::FullAccess);
            }
        }
    }

    /// From the time in `limit` on, the calls of the subchat `chat` count at
    /// most as made in its mode: the parent's Full access ends then, also
    /// while nothing here is told (#595).
    pub fn set_limit(&self, chat: ChatId, limit: Option<(u64, Mode)>) {
        let mut limits = self
            .limits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match limit {
            Some(limit) => limits.insert(chat, limit),
            None => limits.remove(&chat),
        };
    }

    /// `mode` as the chat's limit leaves it.
    fn limited(&self, chat: Option<ChatId>, mode: Mode) -> Mode {
        let limits = self
            .limits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match chat.and_then(|chat| limits.get(&chat)) {
            Some((from, Mode::Ask)) if self.store.now_ms() >= *from => Mode::Ask,
            Some((from, _)) if self.store.now_ms() >= *from && mode == Mode::FullAccess => {
                Mode::Auto
            }
            _ => mode,
        }
    }

    /// Whether the calls of `chat` come from a turn outside the sandbox that
    /// isn't in Full access any more: then reads ask too. A time limit that
    /// is over counts until the chat's service has said what follows it.
    fn left_outside(&self, chat: ChatId) -> bool {
        let _waiters = self.lock_waiters();
        let known = self
            .full_access
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&chat)
            .copied()
            .flatten();
        match known {
            Some(FullAccess::LeftOutside) => true,
            Some(FullAccess::Until(_)) => !self.holds(known),
            Some(FullAccess::Open) | None => false,
        }
    }

    fn holds(&self, access: Option<FullAccess>) -> bool {
        match access {
            Some(FullAccess::Until(end)) => self.store.now_ms() < end,
            Some(FullAccess::Open) => true,
            Some(FullAccess::LeftOutside) | None => false,
        }
    }

    /// Makes the call stoppable and returns the mode it is decided in, and
    /// whether that is stricter than the one it was made in: then nothing
    /// was prepared to judge it, so no grant and no review counts.
    fn wait(
        &self,
        id: InvocationId,
        chat: Option<ChatId>,
        mode: Mode,
        asks_in_full_access: bool,
        answer: oneshot::Sender<Decision>,
    ) -> (Mode, bool) {
        let mut waiters = self.lock_waiters();
        waiters.insert(
            id,
            Waiter {
                answer,
                released_in: chat.filter(|_| !asks_in_full_access),
            },
        );
        self.mode_now(chat, mode)
    }

    /// Whether a call of `chat` made in `mode` counts as made in Full access
    /// right now. For a tool that itself opens more in Full access: the mode
    /// its launch was told can be a moment old.
    pub fn in_full_access(&self, chat: ChatId, mode: Mode) -> bool {
        self.mode_now(Some(chat), mode).0 == Mode::FullAccess
    }

    /// What [`Engine::wait`] returns.
    fn mode_now(&self, chat: Option<ChatId>, mode: Mode) -> (Mode, bool) {
        let known = chat.and_then(|chat| {
            self.full_access
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(&chat)
                .copied()
        });
        let limited = self.limited(chat, mode);
        if limited != mode {
            return (limited, true);
        }
        match known {
            Some(access) if self.holds(access) => (Mode::FullAccess, false),
            Some(_) if mode == Mode::FullAccess => (Mode::Ask, true),
            Some(Some(FullAccess::LeftOutside)) => (mode, true),
            _ => (mode, false),
        }
    }

    /// For a caller that stops a waiting call by dropping it (a stopped
    /// turn, an ended launch) rather than through [`Engine::stop`]. Between
    /// its stop and the drop the card is still pending; from the moment
    /// `stopped` says so, an approval of it comes too late: the card is
    /// cancelled (or has expired, [`StopReason`]) instead and no grant is
    /// stored. Hold the returned watch
    /// until the call has been dropped; from the drop on, the engine knows
    /// by itself.
    pub fn watch_stop(&self, invocation: InvocationId, stopped: Stopped) -> StopWatch {
        lock_stops(&self.stops).watched.insert(invocation, stopped);
        StopWatch {
            stops: self.stops.clone(),
            invocation,
        }
    }

    /// Adds or replaces a tool at runtime.
    pub fn register_tool(&self, tool: Arc<dyn Tool>) {
        self.tools
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .register(tool);
    }

    /// Call once at startup, before anything else: cards left pending by the
    /// previous run can't be answered any more (the calls that waited for
    /// them are gone), so they become "interrupted", each with its entry.
    pub async fn recover(&self) -> Result<usize, StoreError> {
        self.store
            .write(|ctx| {
                let cards = approvals::interrupt_all_pending(ctx)?;
                for card in &cards {
                    log_once(ctx, entry_for_card(card, Outcome::Interrupted))?;
                }
                Ok(cards.len())
            })
            .await
    }

    /// Runs one call through the policy. `id` identifies it for [`Engine::stop`].
    ///
    /// If the returned future is dropped before it finishes, the call counts
    /// as stopped: a pending card is cancelled and the entry is written.
    pub async fn invoke(
        &self,
        id: InvocationId,
        call: ToolCall,
    ) -> Result<CallResult, PolicyError> {
        let tool = self.tool(&call.tool)?;
        self.invoke_tool(id, tool, call).await
    }

    /// [`Engine::invoke`] with a tool the caller supplies instead of one
    /// from the registry: an agent's tool request, which only that request
    /// can answer. Same policy, cards, grants and entries. `call.tool` is
    /// ignored; the tool's definition names it.
    pub async fn invoke_tool(
        &self,
        id: InvocationId,
        tool: Arc<dyn Tool>,
        call: ToolCall,
    ) -> Result<CallResult, PolicyError> {
        self.invoke_tool_with_approval(id, tool, call, None).await
    }

    /// [`Engine::invoke_tool`] with the Auto reviewer for this call (D33).
    /// It is asked only where the rule uses its verdict ([`reviews`]): a
    /// change in Auto. What it allows runs; what it blocks becomes a card
    /// with its reason. A stop while it judges ends the call.
    pub async fn invoke_reviewed(
        &self,
        id: InvocationId,
        tool: Arc<dyn Tool>,
        call: ToolCall,
        review: Arc<dyn CallReview>,
    ) -> Result<CallResult, PolicyError> {
        self.invoke_with_grant(id, tool, call, None, None, Some(review))
            .await
    }

    /// Runs a reversible write covered by a grant for this exact invocation.
    /// The caller must enforce the grant's scope in the tool itself. This
    /// does not grant anything to a future call or to a different tool.
    pub async fn invoke_scoped_write(
        &self,
        id: InvocationId,
        tool: Arc<dyn Tool>,
        call: ToolCall,
    ) -> Result<CallResult, PolicyError> {
        let definition = tool.definition();
        if definition.risk != Risk::ReversibleWrite || definition.always_asks {
            return Ok(CallResult::Denied {
                reason: Some("Outside the grant's scope.".into()),
            });
        }
        self.invoke_with_grant(
            id,
            tool,
            call,
            Some(Yes::from(DecidedBy::Policy)),
            None,
            None,
        )
        .await
    }

    /// Installs this device's update without a card, on the user's
    /// standing yes: "Update on its own" (D32). Whether they gave it is
    /// read here, right before the call, so no caller can claim it. Logged
    /// like any other call.
    pub async fn invoke_standing_update(
        &self,
        id: InvocationId,
        tool: Arc<dyn Tool>,
        call: ToolCall,
    ) -> Result<CallResult, PolicyError> {
        use aitvaras_model::settings::id::{UPDATES_AUTOMATIC, UPDATES_KEEP_VERSION};
        let wants = self
            .read(|store| {
                store.read(|conn| {
                    let on = |setting: &str| {
                        aitvaras_store::settings::value(conn, setting, None)
                            .map(|value| value.as_bool().unwrap_or(false))
                    };
                    Ok(on(UPDATES_AUTOMATIC)? && !on(UPDATES_KEEP_VERSION)?)
                })
            })
            .await?;
        if !wants || tool.definition().name != "device.update" || tool.definition().always_asks {
            return Ok(CallResult::Denied {
                reason: Some("This device doesn't update on its own.".into()),
            });
        }
        self.invoke_with_grant(
            id,
            tool,
            call,
            Some(Yes::from(DecidedBy::Policy)),
            None,
            None,
        )
        .await
    }

    /// Runs a call the user made with a click of their own that showed them
    /// all of it, such as Run on a suggested command (D39). The click is the
    /// yes, for this call only, so there is no card, and the entry says that
    /// the user decided it. Never for an agent's call, never for a tool that
    /// always asks, and never twice for one `id`.
    pub async fn invoke_clicked(
        &self,
        id: InvocationId,
        tool: Arc<dyn Tool>,
        call: ToolCall,
    ) -> Result<CallResult, PolicyError> {
        if tool.definition().always_asks {
            return Ok(only_the_user());
        }
        self.invoke_answered(id, tool, call, false).await
    }

    /// Runs a call whose own question the user just answered in a dialog,
    /// such as "Delete “Plans”?" (D46). That dialog stands for the card, also
    /// for a tool that always asks: one question, one answer, for this call
    /// only. The entry says that the user decided it. Never for an agent's
    /// call: that gets its card.
    pub async fn invoke_confirmed(
        &self,
        id: InvocationId,
        call: ToolCall,
    ) -> Result<CallResult, PolicyError> {
        let tool = self.tool(&call.tool)?;
        self.invoke_answered(id, tool, call, true).await
    }

    async fn invoke_answered(
        &self,
        id: InvocationId,
        tool: Arc<dyn Tool>,
        call: ToolCall,
        asked: bool,
    ) -> Result<CallResult, PolicyError> {
        let by_user = call.provenance.trigger == aitvaras_model::Trigger::User
            && call.provenance.agent.is_none()
            && !call.chat_mode;
        if !by_user {
            return Ok(only_the_user());
        }
        // The same click again, such as one sent twice. The caller lets one
        // through at a time.
        let ran = self
            .read(move |store| store.read(|conn| activity::by_invocation(conn, id)))
            .await?;
        if ran.is_some() {
            return Ok(CallResult::Denied {
                reason: Some("This already ran.".into()),
            });
        }
        let call = ToolCall {
            mode: Mode::Ask,
            ..call
        };
        let by = DecidedBy::User {
            scope: ApprovalScope::Once,
        };
        self.invoke_with_grant(id, tool, call, Some(Yes { by, asked }), None, None)
            .await
    }

    /// Sends the persisted card ID to the local UI when it presents its own
    /// confirmation dialog for this call.
    pub async fn invoke_tool_with_approval(
        &self,
        id: InvocationId,
        tool: Arc<dyn Tool>,
        call: ToolCall,
        on_approval: Option<Box<dyn FnOnce(CardId, String) + Send>>,
    ) -> Result<CallResult, PolicyError> {
        self.invoke_with_grant(id, tool, call, None, on_approval, None)
            .await
    }

    /// A panic on the way, in the tool or here, ends this call like one that
    /// was dropped: its card is cancelled, never approved, and its entry
    /// written ([`EntryGuard`]).
    async fn invoke_with_grant(
        &self,
        id: InvocationId,
        tool: Arc<dyn Tool>,
        call: ToolCall,
        scope: Option<Yes>,
        on_approval: Option<Box<dyn FnOnce(CardId, String) + Send>>,
        reviewer: Option<Arc<dyn CallReview>>,
    ) -> Result<CallResult, PolicyError> {
        caught(self.decide_and_run(id, tool, call, scope, on_approval, reviewer))
            .await
            .unwrap_or_else(|caught| Err(PolicyError::ToolFailed(caught.to_string())))
    }

    async fn decide_and_run(
        &self,
        id: InvocationId,
        tool: Arc<dyn Tool>,
        call: ToolCall,
        scope: Option<Yes>,
        on_approval: Option<Box<dyn FnOnce(CardId, String) + Send>>,
        reviewer: Option<Arc<dyn CallReview>>,
    ) -> Result<CallResult, PolicyError> {
        let definition = tool.definition().clone();
        // The caller has a yes for exactly this call: who gave it.
        let scoped_grant = scope.is_some();
        let asked = scope.as_ref().is_some_and(|yes| yes.asked);
        let mut provenance = call.provenance;
        provenance.device = Some(self.store.device_hex());
        let (pair, summary) = match tool.conversation_pair(&call.input).await {
            Ok(Some((grant, summary)))
                if Some(grant.project) == call.project && definition.always_asks =>
            {
                (Some(grant), summary)
            }
            Ok(None) => (None, tool.describe(&call.input)),
            _ => {
                return Ok(CallResult::Failed(
                    "Invalid or unavailable conversation".into(),
                ));
            }
        };
        // Only shown and logged; no decision below reads them (D30).
        let warnings = tool.warnings(&call.input);

        let left_outside = !scoped_grant
            && call.chat_mode
            && provenance.chat.is_some_and(|chat| self.left_outside(chat));
        let is_effect = definition.risk.is_effect();
        if !is_effect && !tool.is_logged() && !definition.always_asks && !left_outside {
            // Reads run and aren't logged as effects. A chat's reads are
            // counted per turn and tool instead, so the log stays small
            // (D14).
            let result = match tool.run(call.input).await {
                Ok(output) => CallResult::Succeeded(output),
                Err(error) => CallResult::Failed(error.to_string()),
            };
            if let Some(chat) = provenance.chat {
                let turn = provenance.input.clone().unwrap_or_default();
                let name = definition.name.clone();
                // Counting is best effort: a failed count never fails the
                // read.
                let _ = self
                    .store
                    .write(move |ctx| ctx.record_read(chat, &turn, &name))
                    .await;
            }
            return Ok(result);
        }

        let mut guard = EntryGuard {
            store: self.store.clone(),
            waiters: self.waiters.clone(),
            stops: self.stops.clone(),
            entry: NewActivity {
                invocation: id,
                project: call.project,
                tool: definition.name.clone(),
                risk: definition.risk,
                summary: summary.clone(),
                detail: None,
                warnings: labels(&warnings),
                // Until the call ends otherwise, it counts as stopped.
                outcome: Outcome::Cancelled,
                provenance: provenance.clone(),
            },
            armed: true,
        };
        // Stoppable from here until it runs: a stop that arrives before the
        // card exists still reaches the call.
        let (sender, mut receiver) = oneshot::channel();
        let asks_in_full_access = tool.asks_in_full_access();
        let (mode, stricter) = self.wait(
            id,
            provenance.chat.filter(|_| call.chat_mode),
            call.mode,
            asks_in_full_access,
            sender,
        );
        let always_asks = if mode == Mode::FullAccess {
            asks_in_full_access
        } else {
            // What the caller itself has a scope for runs in every mode.
            (definition.always_asks && !asked)
                || (((stricter && is_effect) || left_outside) && !scoped_grant)
        };

        let hash = match tool.grant_scope() {
            Some(scope) => definition.hash().within(&scope),
            None => definition.hash(),
        };
        // A grant matters only where the mode would ask.
        let could_ask =
            decide(mode, definition.risk, false, false, Review::NotReviewed) == Verdict::Ask;
        // A call that names its parts runs by all of their grants together,
        // never by the one it is offered as.
        let parts = tool.covered_by();
        let by_name = could_ask && !always_asks && parts.is_empty();
        let granted = scoped_grant
            || match (by_name, call.project) {
                (true, Some(project)) => {
                    let grant = Grant {
                        project,
                        tool: definition.name.clone(),
                        definition_hash: hash.clone(),
                    };
                    self.read(move |store| store.read(|conn| has_grant(conn, &grant)))
                        .await?
                }
                _ => false,
            };

        // D34: only the trusted launch-bound tool can supply a pair.
        // Neither Full access nor a generic tool grant creates a connection.
        let connected = if let Some(grant) = pair.clone() {
            let all = Grant {
                project: grant.project,
                tool: definition.name.clone(),
                definition_hash: hash.clone(),
            };
            tool.stands_under(&call.input).await
                || self
                    .read(move |store| {
                        store.read(|conn| Ok(has_grant(conn, &grant)? || has_grant(conn, &all)?))
                    })
                    .await?
        } else {
            false
        };

        // Every part was allowed by itself. Like any grant, that doesn't count
        // once Full access ended under the call (D14).
        let covered = match call.project {
            Some(project) if !parts.is_empty() && !stricter && !left_outside => {
                let grants: Vec<Grant> = parts
                    .into_iter()
                    .map(|part| Grant {
                        project,
                        definition_hash: part.hash(),
                        tool: part.name,
                    })
                    .collect();
                self.read(move |store| {
                    store.read(|conn| {
                        for grant in &grants {
                            if !has_grant(conn, grant)? {
                                return Ok(false);
                            }
                        }
                        Ok(true)
                    })
                })
                .await?
            }
            _ => false,
        };

        // Stopped, or released by Full access, while the grant was read.
        let mut released = false;
        match receiver.try_recv() {
            Ok(Decision::Cancelled) => return Ok(self.finish_stopped(guard).await),
            Ok(Decision::FullAccess) => released = true,
            _ => {}
        }
        // The reviewer, where the rule uses its verdict (D33).
        // A call too long to check says so in every mode.
        let mut blocked = tool.unreviewed();
        // A released call isn't reviewed: its answer is taken already.
        let review =
            match reviewer.filter(|_| !released && reviews(mode, definition.risk, always_asks)) {
                None => Review::NotReviewed,
                Some(reviewer) => tokio::select! {
                    biased;
                    // No card exists yet, so only Full access, a stop or the
                    // engine going away gets here.
                    answer = &mut receiver => match answer {
                        Ok(Decision::FullAccess) => {
                            released = true;
                            Review::NotReviewed
                        }
                        _ => return Ok(self.finish_stopped(guard).await),
                    },
                    verdict = reviewer.review() => match verdict {
                        ReviewVerdict::Allow => Review::Allowed,
                        ReviewVerdict::Block { reason } => {
                            blocked = Some(reason);
                            Review::Blocked
                        }
                    },
                },
            };
        let verdict = if released {
            Verdict::Run(DecidedBy::FullAccess)
        } else {
            decide(
                mode,
                definition.risk,
                granted || connected || covered,
                always_asks && !covered && (!connected || stricter || left_outside),
                review,
            )
        };
        let decided_by = match verdict {
            Verdict::Run(by) => {
                self.lock_waiters().remove(&id);
                // A stop between the check above and the removal.
                if !released && matches!(receiver.try_recv(), Ok(Decision::Cancelled)) {
                    return Ok(self.finish_stopped(guard).await);
                }
                match scope {
                    Some(yes) if by == DecidedBy::Grant => yes.by,
                    _ => by,
                }
            }
            Verdict::Ask => {
                let card = ApprovalCard {
                    id: CardId::new(self.store.ids().as_ref()),
                    invocation: id,
                    project: call.project,
                    tool: definition.name.clone(),
                    tool_title: definition.title.clone(),
                    definition_hash: hash,
                    risk: definition.risk,
                    summary: summary.clone(),
                    detail: serde_json::to_string_pretty(&call.input).unwrap_or_default(),
                    warnings,
                    blocked,
                    once_only: stricter || left_outside || !tool.remembers(),
                    provenance,
                    created_ms: self.store.now_ms(),
                    state: CardState::Pending,
                };
                // The call already waits (above), so no answer to the card
                // is lost.
                let notification = Notification {
                    id: card.id.to_string(),
                    title: "Approval needed".to_owned(),
                    body: format!("{}: {}", card.tool_title, card.summary),
                    kind: NotificationKind::NeedsYou,
                    chat: card.provenance.chat,
                    silent: false,
                };
                let stored = card.clone();
                if let Err(error) = self
                    .store
                    .write(move |ctx| approvals::insert(ctx, &stored))
                    .await
                {
                    self.lock_waiters().remove(&id);
                    guard.disarm();
                    return Err(error.into());
                }
                if let Some(on_approval) = on_approval {
                    on_approval(card.id, card.summary);
                } else {
                    self.notifier.notify(notification);
                }

                match receiver.await {
                    Ok(Decision::Approved(scope)) => {
                        // A recipient can be archived while this card is
                        // open. Never persist an obsolete connection.
                        if let (ApprovalScope::Pair, Some(grant)) = (scope, pair)
                            && matches!(tool.conversation_pair(&call.input).await, Ok(Some((ref current,_))) if *current==grant)
                        {
                            self.store
                                .write(move |ctx| {
                                    if !has_grant(ctx.conn(), &grant)? {
                                        ctx.set_grant(&grant, true)?;
                                    }
                                    Ok(())
                                })
                                .await?;
                        }
                        tool.approved(scope);
                        DecidedBy::User { scope }
                    }
                    Ok(Decision::Denied(reason)) => {
                        guard.disarm();
                        return Ok(CallResult::Denied { reason });
                    }
                    // `stop` wrote the entry, unless it came before the
                    // card existed; then the card is cancelled here.
                    Ok(Decision::Cancelled) => return Ok(self.finish_stopped(guard).await),
                    Ok(Decision::FullAccess) => match self.settle_released(id).await? {
                        CardState::Approved { .. } => DecidedBy::FullAccess,
                        // An answer that was stored first counts, and both
                        // wrote the entry.
                        CardState::Denied { reason, .. } => {
                            guard.disarm();
                            return Ok(CallResult::Denied { reason });
                        }
                        _ => return Ok(self.finish_stopped(guard).await),
                    },
                    // The engine went away without an answer: the guard
                    // records the call as stopped.
                    Err(_) => return Ok(CallResult::Cancelled),
                }
            }
        };

        // From here the effect may happen. If the call is dropped while the
        // tool runs, the entry must not claim it never ran.
        guard.set_outcome(
            Outcome::Failed {
                decided_by: decided_by.clone(),
                error: STOPPED_WHILE_RUNNING.to_owned(),
            },
            None,
        );
        // A mistake in the tool ends the call, not whoever waits for it.
        let result = caught(tool.run(call.input))
            .await
            .unwrap_or_else(|caught| Err(aitvaras_model::ToolError::Failed(caught.to_string())));
        let (outcome, detail, call_result) = match result {
            Ok(output) => (
                Outcome::Succeeded { decided_by },
                output.detail.clone(),
                CallResult::Succeeded(output),
            ),
            Err(error) => (
                Outcome::Failed {
                    decided_by,
                    error: error.to_string(),
                },
                None,
                CallResult::Failed(error.to_string()),
            ),
        };
        let entry = guard.set_outcome(outcome, detail);
        // The tool has run: the agent gets its result even if the entry
        // can't be written now, or it might run the call again. A failed
        // write leaves the guard armed, so it tries once more on drop.
        if self
            .store
            .write(move |ctx| log_once(ctx, entry).map(drop))
            .await
            .is_ok()
        {
            guard.disarm();
        }
        Ok(call_result)
    }

    /// Settles the card of a call Full access released, and returns how the
    /// card ended: an answer or a stop that came first stands.
    async fn settle_released(&self, invocation: InvocationId) -> Result<CardState, StoreError> {
        let stops = self.stops.clone();
        self.store
            .write(move |ctx| {
                let state = match lock_stops(&stops).stopped(invocation) {
                    Some(reason) => reason.card(),
                    None => CardState::Approved {
                        scope: ApprovalScope::Once,
                        on: None,
                    },
                };
                Ok(
                    match approvals::decide_by_invocation(ctx, invocation, &state)? {
                        Decide::Decided(_) => state,
                        Decide::AlreadyDecided(first) => first,
                        Decide::NotFound => CardState::Cancelled,
                    },
                )
            })
            .await
    }

    /// Whether [`Engine::stop`] can still stop this call: it hasn't started
    /// running and waits for its decision or its card's answer.
    pub fn is_stoppable(&self, invocation: InvocationId) -> bool {
        self.lock_waiters().contains_key(&invocation)
    }

    /// Ends a call that was stopped before it ran: cancels its card if one
    /// is still pending and writes the entry once. If the write fails, the
    /// guard tries again on drop.
    async fn finish_stopped(&self, mut guard: EntryGuard) -> CallResult {
        let entry = guard.set_outcome(Outcome::Cancelled, None);
        let invocation = entry.invocation;
        let written = self
            .store
            .write(move |ctx| {
                if let Decide::Decided(card) =
                    approvals::decide_by_invocation(ctx, invocation, &CardState::Cancelled)?
                {
                    return log_once(ctx, entry_for_card(&card, Outcome::Cancelled));
                }
                log_once(ctx, entry)
            })
            .await;
        if written.is_ok() {
            guard.disarm();
        }
        CallResult::Cancelled
    }

    /// Answers a card with "Allow once" or "Always allow in this project".
    ///
    /// A call that was dropped before it ran, or that its caller has
    /// stopped ([`Engine::watch_stop`]), is not approved any more: its card
    /// is cancelled here, with its entry.
    pub async fn approve(&self, card: CardId, scope: ApprovalScope) -> Result<(), DecisionError> {
        self.approve_on(card, scope, None).await
    }

    /// [`Engine::approve`], answered on the other device with this name.
    pub async fn approve_on(
        &self,
        card: CardId,
        scope: ApprovalScope,
        on: Option<String>,
    ) -> Result<(), DecisionError> {
        let stops = self.stops.clone();
        let outcome = self
            .store
            .write(move |ctx| {
                let Some(current) = approvals::get(ctx.conn(), card)? else {
                    return Ok(Err(DecisionError::NotFound));
                };
                let stopped = lock_stops(&stops).stopped(current.invocation);
                if let Some(reason) = stopped {
                    return Ok(Err(match approvals::decide(ctx, card, &reason.card())? {
                        Decide::Decided(card) => {
                            log_once(ctx, entry_for_card(&card, reason.outcome()))?;
                            DecisionError::AlreadyDecided(reason.card())
                        }
                        Decide::AlreadyDecided(state) => DecisionError::AlreadyDecided(state),
                        Decide::NotFound => DecisionError::NotFound,
                    }));
                }
                // Older clients send Once even when they cannot display the
                // connection choices. That click never creates a grant.
                let conversation =
                    current.definition_hash == aitvaras_model::conversation::definition().hash();
                if (scope == ApprovalScope::Once && conversation)
                    || (scope == ApprovalScope::Pair && !conversation)
                    || (matches!(scope, ApprovalScope::Servers { .. })
                        && current.tool != aitvaras_model::ASK_SERVER_TOOL)
                {
                    return Ok(Err(DecisionError::WrongScope));
                }
                if scope == ApprovalScope::Project && current.project.is_none() {
                    return Ok(Err(DecisionError::NoProjectForGrant));
                }
                if scope == ApprovalScope::Project && current.blocked.is_some() {
                    return Ok(Err(DecisionError::NoGrantForBlock));
                }
                if scope == ApprovalScope::Project && current.once_only {
                    return Ok(Err(DecisionError::OnceOnly));
                }
                match approvals::decide(ctx, card, &CardState::Approved { scope, on })? {
                    Decide::Decided(card) => {
                        if let (ApprovalScope::Project, Some(project)) = (scope, card.project) {
                            let grant = Grant {
                                project,
                                tool: card.tool.clone(),
                                definition_hash: card.definition_hash.clone(),
                            };
                            if !conversation || !has_grant(ctx.conn(), &grant)? {
                                ctx.set_grant(&grant, true)?;
                            }
                        }
                        Ok(Ok(card.invocation))
                    }
                    Decide::AlreadyDecided(state) => Ok(Err(DecisionError::AlreadyDecided(state))),
                    Decide::NotFound => Ok(Err(DecisionError::NotFound)),
                }
            })
            .await?;
        let invocation = outcome?;
        self.deliver(invocation, Decision::Approved(scope));
        Ok(())
    }

    /// Answers a card with Deny. The call doesn't run; the agent gets the
    /// reason.
    pub async fn deny(&self, card: CardId, reason: Option<String>) -> Result<(), DecisionError> {
        self.deny_on(card, reason, None).await
    }

    /// [`Engine::deny`], answered on the other device with this name.
    pub async fn deny_on(
        &self,
        card: CardId,
        reason: Option<String>,
        on: Option<String>,
    ) -> Result<(), DecisionError> {
        let state = CardState::Denied {
            reason: reason.clone(),
            on,
        };
        let logged_reason = reason.clone();
        let invocation = self
            .store
            .write(move |ctx| match approvals::decide(ctx, card, &state)? {
                Decide::Decided(card) => {
                    log_once(
                        ctx,
                        entry_for_card(
                            &card,
                            Outcome::Denied {
                                reason: logged_reason,
                            },
                        ),
                    )?;
                    Ok(Ok(card.invocation))
                }
                Decide::AlreadyDecided(state) => Ok(Err(DecisionError::AlreadyDecided(state))),
                Decide::NotFound => Ok(Err(DecisionError::NotFound)),
            })
            .await??;
        self.deliver(invocation, Decision::Denied(reason));
        Ok(())
    }

    /// Stops a call that hasn't run yet: one waiting for its card, or one
    /// still being decided (its card may not exist yet). Races with an
    /// approval have one winner: if the approval came first, this returns
    /// `AlreadyDecided` and the call runs. When the call had no card yet,
    /// its entry is written by the call as it ends, right after this.
    pub async fn stop(&self, invocation: InvocationId) -> Result<(), DecisionError> {
        let cancelled = self
            .store
            .write(move |ctx| {
                match approvals::decide_by_invocation(ctx, invocation, &CardState::Cancelled)? {
                    Decide::Decided(card) => {
                        log_once(ctx, entry_for_card(&card, Outcome::Cancelled))?;
                        Ok(Ok(()))
                    }
                    Decide::AlreadyDecided(state) => Ok(Err(DecisionError::AlreadyDecided(state))),
                    Decide::NotFound => Ok(Err(DecisionError::NotFound)),
                }
            })
            .await?;
        match cancelled {
            Ok(()) => {
                self.deliver(invocation, Decision::Cancelled);
                Ok(())
            }
            // No card yet, but the call is being decided: stop it there.
            Err(DecisionError::NotFound) => {
                let waiter = self.lock_waiters().remove(&invocation);
                match waiter {
                    Some(waiter) => {
                        let _ = waiter.answer.send(Decision::Cancelled);
                        Ok(())
                    }
                    None => Err(DecisionError::NotFound),
                }
            }
            Err(error) => Err(error),
        }
    }

    fn deliver(&self, invocation: InvocationId, decision: Decision) {
        if let Some(waiter) = self.lock_waiters().remove(&invocation) {
            // A dropped receiver means the call was dropped; its guard
            // writes the entry.
            let _ = waiter.answer.send(decision);
        }
    }

    fn lock_waiters(&self) -> std::sync::MutexGuard<'_, HashMap<InvocationId, Waiter>> {
        self.waiters
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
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

/// Writes the call's entry if the call ends without writing it (dropped
/// future, failed write). Every non-read call thus ends with exactly one
/// entry: `log_once` never writes a second.
struct EntryGuard {
    store: Store,
    waiters: Waiters,
    stops: Stops,
    entry: NewActivity,
    armed: bool,
}

impl EntryGuard {
    /// Records how the call ended and returns the entry to write.
    fn set_outcome(&mut self, outcome: Outcome, detail: Option<String>) -> NewActivity {
        self.entry.outcome = outcome;
        self.entry.detail = detail;
        self.entry.clone()
    }

    /// The entry is written (or the call needs none).
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for EntryGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut entry = self.entry.clone();
        let invocation = entry.invocation;
        lock(&self.waiters).remove(&invocation);
        // An approval whose write is queued already runs before the write
        // below: it must find the call gone.
        let reason = {
            let mut stops = lock_stops(&self.stops);
            let reason = stops.stopped(invocation).unwrap_or(StopReason::Stopped);
            stops.dropped.insert(invocation, reason);
            reason
        };
        if entry.outcome == Outcome::Cancelled {
            entry.outcome = reason.outcome();
        }
        // Queued after every write this call made, so it sees them.
        let queued = self.store.write_queued(move |ctx| {
            if let Decide::Decided(card) =
                approvals::decide_by_invocation(ctx, invocation, &reason.card())?
            {
                return log_once(ctx, entry_for_card(&card, reason.outcome()));
            }
            log_once(ctx, entry)
        });
        // The call counts as gone until its card is decided for good. If
        // the write fails, or nothing is left to hear how it ended, it
        // stays gone: an approval then cancels the card itself.
        let stops = self.stops.clone();
        match (queued, tokio::runtime::Handle::try_current()) {
            (Ok(written), Ok(runtime)) => {
                runtime.spawn(async move {
                    if written.await.is_ok() {
                        lock_stops(&stops).dropped.remove(&invocation);
                    }
                });
            }
            (Ok(_), Err(_)) => {}
            // The store is closed: nothing is approved any more.
            (Err(_), _) => {
                lock_stops(&stops).dropped.remove(&invocation);
            }
        }
    }
}

/// Appends `entry` unless its invocation already has one. Returns whether it
/// wrote.
fn log_once(ctx: &mut WriteCtx<'_>, entry: NewActivity) -> Result<bool, StoreError> {
    if activity::by_invocation(ctx.conn(), entry.invocation)?.is_some() {
        return Ok(false);
    }
    activity::append(ctx, entry)?;
    Ok(true)
}

/// Warnings as an entry shows them.
fn labels(warnings: &[CommandWarning]) -> Vec<String> {
    warnings
        .iter()
        .map(|warning| warning.label().into_owned())
        .collect()
}

fn entry_for_card(card: &ApprovalCard, outcome: Outcome) -> NewActivity {
    NewActivity {
        invocation: card.invocation,
        project: card.project,
        tool: card.tool.clone(),
        risk: card.risk,
        summary: card.summary.clone(),
        detail: None,
        warnings: labels(&card.warnings),
        outcome,
        provenance: card.provenance.clone(),
    }
}
