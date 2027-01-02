//! Per-launch tokens. Each CLI launch gets a fresh random token in its
//! environment; the helper presents it, and the gateway serves that launch
//! only while its [`LaunchRegistration`] lives.

use aitvaras_contain::lock;
use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};

use aitvaras_agents::launch::LaunchSpec;
use aitvaras_agents::sandbox::{leaves_sandbox, may_leave_sandbox};
use aitvaras_model::{ChatId, Mode, ProjectId};
use aitvaras_store::restricted::Reach;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

/// What changes during a launch and matters to each call: the chat's mode
/// and the turn that's running (for the read roll-ups).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallState {
    pub mode: Mode,
    pub turn: Option<String>,
}

/// Builds the Auto reviewer (D33) for one call of the launch. The gateway
/// asks for one only where the policy uses its verdict (a change in Auto,
/// `aitvaras_policy::reviews`); `None` leaves the call to D30's rules.
#[derive(Clone)]
pub struct CallReviewer(pub Arc<ReviewerFor>);

/// The tool's definition and the call in, the reviewer for that call out.
pub type ReviewerFor = dyn Fn(
        &aitvaras_model::ToolDefinition,
        &aitvaras_policy::ToolCall,
    ) -> Option<Arc<dyn aitvaras_policy::CallReview>>
    + Send
    + Sync;

impl fmt::Debug for CallReviewer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CallReviewer")
    }
}

/// What a token binds a launch to.
#[derive(Clone, Debug)]
pub struct LaunchContext {
    pub chat: Option<ChatId>,
    /// Servers are on or off per project; a launch without a project sees
    /// none of the user's servers.
    pub project: Option<ProjectId>,
    /// The project's folder: stdio servers start here.
    pub cwd: PathBuf,
    /// The agent, such as `claude` or `codex`, for provenance.
    pub agent: String,
    /// The account profile it runs on.
    pub profile: String,
    pub state: watch::Receiver<CallState>,
    /// The launch may ask to run one command outside Aitvaras's sandbox
    /// (`run_outside_sandbox`, D31). Never for background jobs or the
    /// Aitvaras chat. Private: it comes only from the launch's spec
    /// ([`LaunchContext::new`]), so it can't disagree with the preset its
    /// adapter runs in.
    may_leave_sandbox: bool,
    /// How `run_with_hosts` runs its commands; `None` for a launch without
    /// the tool.
    commands: Option<crate::network::Commands>,
    /// The launch runs without a sandbox (Full access in the user's chat).
    unsandboxed: bool,
    pub(crate) title_input: Option<String>,
    /// The agent has Aitvaras's step list (`steps.rs`).
    pub(crate) steps: bool,
    /// The chat is a subchat (#595).
    pub subchat: bool,
    /// The chat can propose configuration changes (D16).
    proposes: bool,
    /// The Auto reviewer for the launch's calls; `None` without one.
    pub(crate) reviewer: Option<CallReviewer>,
    /// Changes through the user's servers ask in Auto too, or need a grant.
    pub(crate) server_changes_ask: bool,
    /// What it runs with, which decides about sensitive text. Only from the
    /// launch's spec, too.
    pub reach: Reach,
}

impl LaunchContext {
    /// The context for the launch `spec` describes: its folder, and whether
    /// it may leave the sandbox (`aitvaras_agents::sandbox::may_leave_sandbox`).
    /// Build it once the spec's policy, `one_shot` and `unsandboxed` are
    /// final (only the gateway token is added afterwards), and register a
    /// new one for every process the launch starts, so a process restarted
    /// inside or outside the sandbox never keeps the old answer.
    pub fn new(
        spec: &LaunchSpec,
        agent: impl Into<String>,
        chat: Option<ChatId>,
        project: Option<ProjectId>,
        state: watch::Receiver<CallState>,
    ) -> Self {
        Self {
            chat,
            project,
            cwd: spec.cwd.clone(),
            agent: agent.into(),
            profile: spec.profile.name.clone(),
            state,
            may_leave_sandbox: may_leave_sandbox(spec),
            commands: None,
            unsandboxed: leaves_sandbox(spec),
            title_input: None,
            steps: false,
            subchat: false,
            proposes: true,
            reviewer: None,
            server_changes_ask: false,
            reach: Reach {
                local: spec.model_access.as_ref().is_some_and(|model| model.local),
                web: spec.web,
            },
        }
    }

    /// How Aitvaras runs a command of its own that writes where this launch
    /// may; `None` for one that writes nowhere (Lockdown, background jobs).
    pub fn writing(&self) -> Option<crate::network::Commands> {
        self.commands.clone().or_else(|| {
            self.unsandboxed.then(|| crate::network::Commands {
                sandbox: aitvaras_agents::sandbox::SandboxSpec {
                    policy: aitvaras_sandbox::Policy::new(),
                    hosts: Default::default(),
                    env: Vec::new(),
                    gateway: None,
                },
                env: crate::outside::passed_env(std::env::vars()),
            })
        })
    }

    /// Gives the launch `run_with_hosts` (D31), unless it never leaves its
    /// sandbox: Lockdown and background jobs keep their hosts.
    pub fn with_commands(mut self, commands: Option<crate::network::Commands>) -> Self {
        self.commands = commands.filter(|_| self.may_leave_sandbox);
        self
    }

    pub(crate) fn commands(&self) -> Option<&crate::network::Commands> {
        self.commands.as_ref()
    }

    /// Whether the launch's chat stands under another one.
    pub fn with_parent(mut self, subchat: bool) -> Self {
        self.subchat = subchat;
        self
    }

    /// Whether the store takes configuration proposals from the launch's
    /// chat (D16). Only says which tools it is offered: the store decides.
    pub fn with_proposals(mut self, proposes: bool) -> Self {
        self.proposes = proposes;
        self
    }

    pub fn proposes(&self) -> bool {
        self.proposes
    }

    /// The Auto reviewer for the launch's calls (D33).
    pub fn with_reviewer(mut self, reviewer: Option<CallReviewer>) -> Self {
        self.reviewer = reviewer;
        self
    }

    /// For an agent that never has a reviewer (local-models.md, "Ask and
    /// Auto"): what the user's servers change is a card in Auto as in Ask,
    /// unless a grant covers the tool.
    pub fn with_server_changes_asking(mut self, asks: bool) -> Self {
        self.server_changes_ask = asks;
        self
    }

    /// Whether [`LaunchContext::with_server_changes_asking`] is on.
    pub fn server_changes_ask(&self) -> bool {
        self.server_changes_ask
    }

    /// Gives the launch the step list, where the spec offers it
    /// ([`LaunchSpec::offers_steps`]).
    pub fn with_steps(mut self, steps: bool) -> Self {
        self.steps = steps;
        self
    }

    /// Whether [`LaunchContext::with_steps`] is on.
    pub fn has_steps(&self) -> bool {
        self.steps
    }

    /// Binds the title grant to one particular user input for this launch.
    pub fn with_title_input(mut self, input: Option<String>) -> Self {
        self.title_input = input;
        self
    }

    /// Whether the launch runs outside the sandbox as a whole (Full access).
    pub fn unsandboxed(&self) -> bool {
        self.unsandboxed
    }

    /// Whether the launch may ask to run a command outside the sandbox.
    pub fn may_leave_sandbox(&self) -> bool {
        self.may_leave_sandbox
    }
}

/// A launch's token, for the CLI's environment only. Never in `Debug`
/// output, logs or a command line.
#[derive(Clone, PartialEq, Eq)]
pub struct GatewayToken(Zeroizing<String>);

impl GatewayToken {
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for GatewayToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("GatewayToken(…)")
    }
}

/// The longest token the handshake accepts. Real ones are 43 characters.
pub(crate) const MAX_TOKEN_LEN: usize = 128;

/// A token's SHA-256.
pub(crate) type Key = [u8; 32];

pub(crate) struct Launch {
    pub(crate) context: LaunchContext,
    /// Cancelled when the registration drops: every session of the launch
    /// ends.
    pub(crate) ended: CancellationToken,
    /// Stops the calls of the current turn
    /// ([`LaunchRegistration::stop_calls`]).
    calls: Mutex<CancellationToken>,
    /// The calls that haven't been answered, by the agent's own id for them.
    open: Mutex<Vec<(String, CancellationToken)>>,
    memory_receipts: Mutex<VecDeque<(aitvaras_model::InvocationId, aitvaras_model::MemoryReceipt)>>,
    /// Counts the calls that run now: a call that is stopped is dropped, and
    /// ends its command as it goes.
    pub(crate) running: tokio::sync::watch::Sender<usize>,
    /// Its commands with ports; they end with `ended`.
    pub(crate) runs: Arc<crate::ports::Runs>,
}

/// One running call, for as long as this lives.
pub(crate) struct Running<'a>(&'a tokio::sync::watch::Sender<usize>);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.send_modify(|running| *running -= 1);
    }
}

impl Launch {
    pub(crate) fn running(&self) -> Running<'_> {
        self.running.send_modify(|running| *running += 1);
        Running(&self.running)
    }

    /// The token that stops a call made now.
    pub(crate) fn calls(&self) -> CancellationToken {
        self.lock_calls().clone()
    }

    pub(crate) fn keep_memory_receipt(
        &self,
        id: aitvaras_model::InvocationId,
        receipt: aitvaras_model::MemoryReceipt,
    ) {
        let mut receipts = self
            .memory_receipts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if receipts.len() == 128 {
            receipts.pop_front();
        }
        receipts.push_back((id, receipt));
    }

    /// Notes a call under the agent's id for it until the returned guard
    /// drops, so that [`LaunchRegistration::gave_up`] finds it.
    pub(crate) fn open_call(
        self: &Arc<Self>,
        id: Option<String>,
        cancelled: &CancellationToken,
    ) -> Option<OpenCall> {
        let id = id?;
        lock(&self.open).push((id.clone(), cancelled.clone()));
        Some(OpenCall {
            launch: self.clone(),
            id,
        })
    }

    fn lock_calls(&self) -> std::sync::MutexGuard<'_, CancellationToken> {
        self.calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Whether the agent still waits for a call's result: not once its request is
/// cancelled or its connection has closed. Either counts at once, also for an
/// Allow that arrives before the call's own task has noticed (#337, #674).
#[derive(Clone, Debug)]
pub(crate) struct GivenUp {
    request: CancellationToken,
    connection: CancellationToken,
}

impl GivenUp {
    pub(crate) fn new(request: CancellationToken, connection: CancellationToken) -> Self {
        Self {
            request,
            connection,
        }
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.request.is_cancelled() || self.connection.is_cancelled()
    }

    pub(crate) async fn cancelled(&self) {
        tokio::select! {
            () = self.request.cancelled() => {}
            () = self.connection.cancelled() => {}
        }
    }
}

/// One unanswered call of a launch ([`Launch::open_call`]).
pub(crate) struct OpenCall {
    launch: Arc<Launch>,
    id: String,
}

impl Drop for OpenCall {
    fn drop(&mut self) {
        let mut open = lock(&self.launch.open);
        if let Some(index) = open.iter().position(|(id, _)| *id == self.id) {
            open.swap_remove(index);
        }
    }
}

#[derive(Default)]
pub(crate) struct Launches {
    // Keyed by the token's SHA-256, so a lookup never compares token text.
    map: Mutex<HashMap<Key, Arc<Launch>>>,
}

impl Launches {
    pub(crate) fn register(
        self: &Arc<Self>,
        context: LaunchContext,
    ) -> Result<LaunchRegistration, getrandom::Error> {
        let mut bytes = Zeroizing::new([0u8; 32]);
        getrandom::fill(bytes.as_mut())?;
        let token = GatewayToken(Zeroizing::new(URL_SAFE_NO_PAD.encode(bytes.as_ref())));
        let key = key(token.expose());
        let launch = Arc::new(Launch {
            context,
            ended: CancellationToken::new(),
            calls: Mutex::default(),
            open: Mutex::default(),
            memory_receipts: Mutex::default(),
            running: Default::default(),
            runs: Arc::default(),
        });
        self.lock().insert(key, launch.clone());
        Ok(LaunchRegistration {
            token,
            key,
            launch,
            launches: Arc::downgrade(self),
        })
    }

    pub(crate) fn resolve(&self, token: &str) -> Option<Arc<Launch>> {
        if token.is_empty() || token.len() > MAX_TOKEN_LEN {
            return None;
        }
        self.lock().get(&key(token)).cloned()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<Key, Arc<Launch>>> {
        self.map
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

pub(crate) fn key(token: &str) -> Key {
    Sha256::digest(token.as_bytes()).into()
}

/// Keeps one launch's token valid. Drop it when the CLI process ends: the
/// token stops working and the launch's open sessions close.
pub struct LaunchRegistration {
    token: GatewayToken,
    key: Key,
    launch: Arc<Launch>,
    launches: Weak<Launches>,
}

impl LaunchRegistration {
    pub fn token(&self) -> &GatewayToken {
        &self.token
    }

    /// Consumed once and only from this launch. The receipt string itself
    /// does not identify a memory or authorize any action.
    pub fn take_memory_receipt(
        &self,
        id: aitvaras_model::InvocationId,
    ) -> Option<aitvaras_model::MemoryReceipt> {
        let mut receipts = lock(&self.launch.memory_receipts);
        let index = receipts.iter().position(|(key, _)| *key == id)?;
        receipts.remove(index).map(|(_, receipt)| receipt)
    }

    /// The user stopped the turn: ends the launch's waiting and running
    /// calls and refuses new ones until [`LaunchRegistration::allow_calls`].
    pub fn stop_calls(&self) {
        self.launch.lock_calls().cancel();
    }

    /// A new turn starts: calls run again.
    pub fn allow_calls(&self) {
        let mut calls = self.launch.lock_calls();
        if calls.is_cancelled() {
            *calls = CancellationToken::new();
        }
    }

    /// The servers the agent started that run now (`run_with_ports`).
    pub fn servers(&self) -> Vec<crate::ports::RunningServer> {
        self.launch.runs.servers()
    }

    /// Ends the launch, and returns once its commands are gone: for an app
    /// that is about to quit, after which nobody ends them.
    pub async fn end(&self) {
        // No command starts any more.
        self.launch.ended.cancel();
        let gone = async {
            self.launch.runs.end().await;
            let mut running = self.launch.running.subscribe();
            let _ = running.wait_for(|running| *running == 0).await;
        };
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), gone).await;
    }

    /// The user stops one of them. False when it doesn't run.
    pub fn stop_server(&self, id: u64) -> bool {
        self.launch.runs.stop(id)
    }

    /// The agent said that `call`, by its own id, has failed. If the gateway
    /// still works on it, the agent gave up waiting without telling the
    /// gateway, as Claude Code does: the call ends and its card expires.
    pub fn gave_up(&self, call: &str) {
        for (id, cancelled) in lock(&self.launch.open).iter() {
            if id == call {
                cancelled.cancel();
            }
        }
    }

    pub(crate) fn key(&self) -> Key {
        self.key
    }
}

impl fmt::Debug for LaunchRegistration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LaunchRegistration").finish_non_exhaustive()
    }
}

impl Drop for LaunchRegistration {
    fn drop(&mut self) {
        if let Some(launches) = self.launches.upgrade() {
            launches.lock().remove(&self.key);
        }
        self.launch.ended.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> LaunchContext {
        let (_, state) = watch::channel(CallState {
            mode: Mode::Ask,
            turn: None,
        });
        LaunchContext::new(
            &LaunchSpec::new(
                PathBuf::from("/tmp"),
                aitvaras_agents::launch::Profile::default_home("default"),
            ),
            "claude",
            None,
            None,
            state,
        )
    }

    fn spec(policy: aitvaras_agents::PermissionPolicy) -> LaunchSpec {
        let mut spec = LaunchSpec::new(
            PathBuf::from("/tmp"),
            aitvaras_agents::launch::Profile::default_home("default"),
        );
        spec.policy = policy;
        spec
    }

    /// Claude Code and Codex have no model access of their own, so they never
    /// count as local, whatever a caller believes.
    #[test]
    fn only_a_model_access_that_says_so_counts_as_local() {
        let mut spec = spec(aitvaras_agents::PermissionPolicy::Auto);
        let (_, state) = watch::channel(CallState {
            mode: Mode::Auto,
            turn: None,
        });
        let local = |spec: &LaunchSpec| {
            LaunchContext::new(spec, "pi", None, None, state.clone())
                .reach
                .local
        };
        assert!(!local(&spec));
        for counts in [false, true] {
            spec.model_access = Some(aitvaras_agents::launch::ModelAccess {
                token: aitvaras_agents::launch::LaunchToken::new("token"),
                model: "small:1b".into(),
                context_tokens: 32_768,
                images: false,
                tools: true,
                local: counts,
            });
            assert_eq!(local(&spec), counts);
        }
    }

    #[test]
    fn only_a_workspace_launch_may_leave_the_sandbox() {
        use aitvaras_agents::PermissionPolicy;
        let (_, state) = watch::channel(CallState {
            mode: Mode::Ask,
            turn: None,
        });
        let context = |spec: &LaunchSpec| {
            LaunchContext::new(spec, "claude", None, None, state.clone()).may_leave_sandbox()
        };
        assert!(context(&spec(PermissionPolicy::Auto)));
        // Lockdown (the Aitvaras chat) and one-shot runs (background jobs)
        // never may, whatever else the spec says.
        let mut lockdown = spec(PermissionPolicy::Lockdown);
        assert!(!context(&lockdown));
        lockdown.unsandboxed = true;
        assert!(!context(&lockdown));
        let mut one_shot = spec(PermissionPolicy::Auto);
        one_shot.one_shot = true;
        assert!(!context(&one_shot));
        // Already outside: nothing to ask for.
        let mut full = spec(PermissionPolicy::FullAccess);
        assert!(context(&full));
        full.unsandboxed = true;
        assert!(!context(&full));
    }

    #[test]
    fn a_token_works_until_its_registration_drops() {
        let launches = Arc::new(Launches::default());
        let registration = launches.register(context()).unwrap();
        let token = registration.token().expose().to_owned();
        assert_eq!(token.len(), 43);
        assert!(launches.resolve(&token).is_some());
        let ended = launches.resolve(&token).unwrap().ended.clone();
        drop(registration);
        assert!(launches.resolve(&token).is_none());
        assert!(ended.is_cancelled());
    }

    #[test]
    fn tokens_are_unique_and_never_printed() {
        let launches = Arc::new(Launches::default());
        let a = launches.register(context()).unwrap();
        let b = launches.register(context()).unwrap();
        assert_ne!(a.token(), b.token());
        assert!(!format!("{a:?} {:?}", a.token()).contains(a.token().expose()));
    }

    #[test]
    fn bogus_tokens_resolve_to_nothing() {
        let launches = Arc::new(Launches::default());
        let registration = launches.register(context()).unwrap();
        let token = registration.token().expose();
        for bogus in [
            "",
            &token[..42],
            &format!("{token}x"),
            &"a".repeat(MAX_TOKEN_LEN + 1),
        ] {
            assert!(launches.resolve(bogus).is_none(), "{bogus}");
        }
    }
}
