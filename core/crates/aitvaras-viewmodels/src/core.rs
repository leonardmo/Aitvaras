//! The core as an app sees it: subscriptions to screens, and actions.

pub(crate) mod attention;
pub mod commands;
pub mod conversation;
pub mod dictation;
pub mod find;
pub mod history;
#[cfg(test)]
mod live_setup;
#[cfg(test)]
mod live_workers;
pub mod mcp_connect;
pub mod presence;
pub mod subchats;
pub mod work;
pub mod workers;

use crate::remote::changes::GitAct;
use crate::remote::client::run_subscription;
use crate::remote::outbox::KeptMerge;
use crate::turn_flow::SendTiming;
use aitvaras_contain::{Caught, lock, supervised};
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use std::collections::{BTreeMap, BTreeSet};

use aitvaras_chat::{
    ChatError, ChatGateway, ChatService, CliLauncher, Helper, LaunchError, Launcher,
};
use aitvaras_model::{
    ApprovalScope, CardId, ChatId, IdSource, InvocationId, Mode, Notifier, ProjectId, Provenance,
    RandomIds, ToolOutput, Trigger,
};
use aitvaras_policy::{Engine, ToolCall, ToolRegistry};
use aitvaras_store::accepted::{self, DeviceRole};
use aitvaras_store::{
    Change, SharedClock, Store, StoreConfig, StoreError, activity, devices, drafts, memory,
};
use aitvaras_sync::SystemClock;
use aitvaras_tools::devices::DevicesTool;
use aitvaras_tools::memory::MemoryTool;
use aitvaras_tools::{Gateway, MemorySecrets};
use tokio::runtime::Handle;
use tokio::sync::watch;

use crate::accounts::{AgentPick, AgentsListener, AgentsView};
use crate::activity::{ActivityListener, ActivityScreen, ActivitySearch, WindowRequest};
use crate::approvals::ApprovalsPatch;
use crate::approvals::{ApprovalsListener, ApprovalsScreen};
use crate::changes::{ChangesView, PullRequestDraft, WorktreeAction, WorktreeRemovalResult};
use crate::chats::ChatsPatch;
use crate::chats::{
    ChatAgent, ChatDraft, ChatMode, ChatModel, ChatsListener, ChatsScreen, DraftPick, DraftPlace,
};
use crate::demo::{DemoAction, DemoTool};
use crate::error::CoreError;
use crate::folders::{
    self, CREATE_FOLDER_TOOL, CreateFolderTool, FolderListing, SET_FOLDER_TOOL, SetFolderTool,
};
use crate::logins::{
    InstalledLogins, LOGIN_TOOL, LOGIN_WINDOW, LoginRunner, LoginStage, LoginTool, Logins,
    SignInCli,
};
use crate::mcp_servers::{McpServerInput, McpServersListener, McpServersScreen};
use crate::mcp_sign_in::McpSignInsListener;
use crate::memory::{
    MemoryChangeRow, MemoryEditInput, MemoryFilter, MemoryListener, MemoryScopeInput, MemoryScreen,
    MemorySubscription, NewMemoryInput,
};
use crate::metrics::{Metrics, MetricsSnapshot};
use crate::model_servers::{ModelServerRow, ModelServersListener};
use crate::outdated::{OutdatedAgent, THIS_DEVICE};
use crate::projects::ProjectsPatch;
use crate::projects::{
    NewChatsRunOn, NewProject, NewProjectFolder, ProjectRow, ProjectStorage, ProjectsListener,
    ProjectsScreen,
};
use crate::remote::client::RemoteClient;
use crate::remote::devices::{
    DeviceListener, DevicePatch, DevicesListener, DevicesPatch, with_routes,
};
use crate::remote::group::{
    GroupListener, GroupPatch, GroupRequest, GroupScreen, GroupView, PairingOffer,
};
use crate::remote::host::ScreenHost;
use crate::remote::join::{GroupState, Joiner, WaitingDevice};
use crate::remote::rekey;
use crate::remote::wire::{Action, Reply, ScreenSpec};
use crate::remote::{AppRouter, Network};
use crate::subscription::{Subscription, WindowSubscription, spawn};
use crate::transcript::AttachmentView;
use crate::transcript::TranscriptPatch;
use crate::transcript::{TranscriptListener, TranscriptScreen};
use crate::updates::{AgentCopy, UPDATE_TOOL, UpdateTo};
use crate::usage::{UsageListener, UsageScreen};
use aitvaras_mesh::{DeviceId, Incoming, PairingLink};
use aitvaras_peer::{PeerHost, PeerServer};
use std::sync::OnceLock;

/// Longest project name, in characters.
pub const MAX_PROJECT_NAME: usize = 200;
/// The longest project instructions, in characters: they go along with
/// every launch.
pub const MAX_PROJECT_INSTRUCTIONS: usize = 16_000;

fn project_name(name: &str) -> Result<String, CoreError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(CoreError::Invalid {
            message: "A project needs a name.".into(),
        });
    }
    if name.chars().count() > MAX_PROJECT_NAME {
        return Err(CoreError::Invalid {
            message: format!("Project names can be at most {MAX_PROJECT_NAME} characters."),
        });
    }
    Ok(name.to_owned())
}

/// Trimmed; no control characters but line breaks and tabs, which couldn't
/// be passed to a CLI.
fn project_instructions(text: &str) -> Result<String, CoreError> {
    let text = text.trim().replace("\r\n", "\n");
    if text.chars().count() > MAX_PROJECT_INSTRUCTIONS {
        return Err(CoreError::Invalid {
            message: format!("Instructions can be at most {MAX_PROJECT_INSTRUCTIONS} characters."),
        });
    }
    if text
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return Err(CoreError::Invalid {
            message: "Instructions can't contain control characters.".into(),
        });
    }
    Ok(text)
}

/// Most search hits returned at once.
pub const MAX_SEARCH_HITS: u32 = 500;

#[derive(Clone)]
pub struct CoreConfig {
    #[cfg(test)]
    recording_profile: Option<(aitvaras_agents::AgentKind, PathBuf)>,
    /// The shell that runs the user's commands, in place of their own.
    #[cfg(test)]
    pub(crate) shell: Option<PathBuf>,
    /// The database file. Its directory must exist.
    pub db_path: PathBuf,
    /// The shortest gap between two batches to one screen. One display
    /// frame (8 ms at 120 Hz) by default.
    pub frame: Duration,
    /// Physical time; the system clock when `None`. Tests inject a fake.
    pub clock: Option<SharedClock>,
    /// ID source; random UUIDv7 when `None`. Tests inject a fake.
    pub ids: Option<Arc<dyn IdSource>>,
    /// Folders for projects without one of their own (General):
    /// `<workspace>/general`. `projects/` next to the database when `None`.
    pub workspace: Option<PathBuf>,
    /// How agents start.
    pub agents: AgentSource,
    /// The program the installed CLIs start to reach Aitvaras's tools;
    /// without it chats run without them.
    pub gateway_helper: Option<Helper>,
    /// The device's secret store for MCP credentials.
    pub mcp_secrets: Option<Arc<dyn aitvaras_tools::McpSecrets>>,
    /// MCP credentials in the app's device key store instead (D32): locked
    /// until [`Core::connect_devices`] has read the device key from it.
    /// Used when `mcp_secrets` is `None`.
    pub device_secrets: Option<Arc<crate::DeviceSecrets>>,
    /// How CLI sign-ins run; the installed CLIs when `None`.
    pub logins: Option<Arc<dyn LoginRunner>>,
    /// How long a sign-in may take ([`LOGIN_WINDOW`] by default).
    pub login_window: Duration,
    /// This user's home folder: where the folder picker starts and
    /// `~/Aitvaras/Projects` is. `HOME` when `None`.
    pub home: Option<PathBuf>,
    /// How long a Move may take before the source keeps the chat
    /// ([`MOVE_TIMEOUT`] by default).
    pub move_timeout: Duration,
    /// How often a target asks about Moves whose outcome it missed.
    pub move_retry: Duration,
    /// The network the model servers are in; this device's own when `None`.
    pub model_network: Option<Arc<dyn aitvaras_models::Network>>,
    /// Tests: a fake in place of the search services on the internet.
    pub search_at: Option<String>,
    /// Tests: whether every web server has a sign-in, in place of asking it.
    /// A key needs HTTPS, which their servers don't have.
    pub mcp_offer: Option<aitvaras_tools::SignInOffer>,
    /// The network chats watch; the system's when `None` and the installed
    /// CLIs run. Tests inject a fake.
    pub chat_network: Option<Arc<dyn aitvaras_chat::Network>>,
    /// Where to look for this device's own Ollama, which is then added once
    /// ([`crate::OLLAMA_ADDRESS`]); `None` looks for none.
    pub ollama: Option<String>,
    /// This device's own copies of the agent CLIs (D37); in `agents/` next
    /// to the database when `None` and the installed CLIs run. Tests
    /// inject one with a fake source.
    pub copies: Option<Arc<aitvaras_models::copies::Copies>>,
    /// How a new copy is tested; by running it when `None`.
    pub copy_trial: Option<Arc<dyn aitvaras_models::copies::Trial>>,
    /// The speech engine's program. Dictation isn't there without it.
    pub speech_engine: Option<PathBuf>,
    /// Tests: a stand-in for the `ssh` that reaches the user's servers (D42).
    pub ssh: Option<aitvaras_chat::servers::Ssh>,
}

/// How long a Move may take by default: enough for a large branch.
pub const MOVE_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Where chats get their agents.
#[derive(Clone, Debug)]
pub enum AgentSource {
    /// The Claude Code and Codex CLIs installed on this device.
    Installed,
    /// None: every chat says agents are off. For isolated profiles that
    /// must not start anything.
    Disabled,
    /// A test launcher, with the IDs its recordings expect for messages.
    Custom {
        launcher: Arc<dyn Launcher>,
        input_ids: Arc<dyn IdSource>,
    },
}

/// Starts nothing.
#[derive(Debug)]
struct DisabledLauncher;

#[async_trait::async_trait]
impl Launcher for DisabledLauncher {
    async fn launch(
        &self,
        kind: aitvaras_agents::AgentKind,
        _cwd: &std::path::Path,
        _start: aitvaras_agents::SessionStart,
        _mode: aitvaras_chat::LaunchMode,
    ) -> Result<Arc<dyn aitvaras_agents::Agent>, LaunchError> {
        Err(LaunchError::Failed(format!(
            "Agents are turned off in this profile, so {} didn't start.",
            aitvaras_chat::agent_title(kind)
        )))
    }
}

impl CoreConfig {
    pub fn new(db_path: impl Into<PathBuf>) -> Self {
        CoreConfig {
            #[cfg(test)]
            recording_profile: None,
            #[cfg(test)]
            shell: None,
            db_path: db_path.into(),
            frame: Duration::from_millis(8),
            clock: None,
            ids: None,
            workspace: None,
            agents: AgentSource::Installed,
            gateway_helper: None,
            mcp_secrets: None,
            device_secrets: None,
            logins: None,
            login_window: LOGIN_WINDOW,
            home: None,
            move_timeout: MOVE_TIMEOUT,
            move_retry: Duration::from_secs(5),
            model_network: None,
            search_at: None,
            mcp_offer: None,
            chat_network: None,
            ollama: None,
            copies: None,
            copy_trial: None,
            speech_engine: None,
            ssh: None,
        }
    }
}

impl fmt::Debug for CoreConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CoreConfig")
            .field("db_path", &self.db_path)
            .field("frame", &self.frame)
            .finish_non_exhaustive()
    }
}

/// A device the user removes loses its access after this long at the latest,
/// also while the database is busy.
const CUT_OFF_WITHIN: std::time::Duration = std::time::Duration::from_millis(500);

/// One per app process. Cheap to share (`Arc`).
pub struct Core {
    store: Store,
    engine: Arc<Engine>,
    installed_agents: bool,
    worker_ready: Arc<tokio::sync::Notify>,
    worker_start: tokio::sync::Mutex<()>,
    worker_cache: tokio::sync::Mutex<BTreeMap<(ProjectId, String), workers::Capacity>>,
    mail_ready: Arc<tokio::sync::Notify>,
    offers: tokio::sync::Mutex<BTreeMap<uuid::Uuid, (DeviceId, conversation::Offer, bool)>>,
    chats: Arc<ChatService>,
    /// The commands the user runs in a terminal (D39).
    commands: Arc<crate::commands::runs::Runs>,
    /// The MCP gateway every chat launch gets its tools through.
    pub(crate) mcp_secrets: Arc<dyn aitvaras_tools::McpSecrets>,
    device_secrets: Option<Arc<crate::DeviceSecrets>>,
    gateway: Option<Arc<Gateway>>,
    mcp_offer: Option<aitvaras_tools::SignInOffer>,
    runtime: Handle,
    frame: Duration,
    metrics: Arc<Metrics>,
    /// Numbers demo calls ("Note 3"), so their entries can be told apart.
    demo_count: AtomicU64,
    logins: Arc<Logins>,
    /// This device's own copies of the agent CLIs (D37).
    updates: Option<Arc<crate::updates::Updates>>,
    model_servers: Arc<aitvaras_models::ModelServers>,
    search_service: Arc<crate::web_search::SearchServiceTool>,
    dictation: Option<Arc<aitvaras_dictation::Dictation>>,
    /// The devices that asked for a sign-in here: whose sign-ins
    /// [`Core::idle`] looks at.
    sign_in_owners: std::sync::Mutex<BTreeSet<String>>,
    /// Told when other devices open or close chats here.
    served: tokio::sync::watch::Sender<()>,
    home: PathBuf,
    /// The projects' package caches.
    caches_dir: PathBuf,
    /// Other devices, once the app attached the mesh.
    link: OnceLock<MeshLink>,
    /// The connections to the user's servers (D42).
    servers: OnceLock<aitvaras_chat::servers::ServerTools>,
    /// Why the port the user set isn't used.
    network_problem: std::sync::Mutex<Option<String>>,
    /// Where this device's key is kept, for a new one when it was removed.
    device_keys: OnceLock<Arc<dyn aitvaras_mesh::SecretStore>>,
    /// One pairing (and change of keys) at a time.
    pairing: tokio::sync::Mutex<()>,
    /// Bringing the trusted keys in line, or forgetting one here: one at a
    /// time, so a list read before a key was forgotten never trusts it
    /// again.
    trusting: tokio::sync::Mutex<()>,
    /// Where Moves keep what they send and receive.
    moves_dir: PathBuf,
    /// The files the devices send each other (D51).
    pub(crate) files: crate::device_files::Folder,
    pub(crate) arriving: Arc<crate::remote::files::Arriving>,
    move_timeout: Duration,
    move_retry: Duration,
    pub(crate) keeper: Arc<crate::code::Keeper>,
    pub(crate) attachment_reads: crate::remote::attachments::ReadLeases,
    pub(crate) attachment_receives: tokio::sync::Semaphore,
    /// Files of projects that other devices open now.
    pub(crate) file_leases:
        Arc<std::sync::Mutex<std::collections::HashMap<uuid::Uuid, crate::files::FileLease>>>,
    attention: attention::Attention,
}

/// What the user set for a device's updates (D32).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UpdateWishes {
    pub check: bool,
    pub automatic: bool,
}

/// How soon a device that waits for the user's OK asks again, at first
/// and at the slowest. The other one also says it at once when it can.
/// How often the CLIs' model lists are checked again (#282).
const MODEL_REFRESH: Duration = Duration::from_secs(5 * 60);
/// How often the model servers are asked again while their list shows.
const MODEL_SERVERS_REFRESH: Duration = Duration::from_secs(10);
/// How long asking for a sign-in waits for its approval card.
/// How long a device may take to say where a chat went.
const LEARN_MIRRORS: Duration = Duration::from_secs(10);
const LOGIN_CARD_WAIT: Duration = Duration::from_secs(5);
const ASK_FIRST: Duration = Duration::from_secs(5);
const ASK_SLOWEST: Duration = Duration::from_secs(60);

pub(crate) async fn web_search_changed(changes: &mut tokio::sync::broadcast::Receiver<Change>) {
    use tokio::sync::broadcast::error::RecvError;
    loop {
        match changes.recv().await {
            Ok(Change::WebSearch | Change::Settings) | Err(RecvError::Lagged(_)) => return,
            Ok(_) => {}
            Err(RecvError::Closed) => std::future::pending().await,
        }
    }
}

pub(crate) async fn model_servers_changed(changes: &mut tokio::sync::broadcast::Receiver<Change>) {
    use tokio::sync::broadcast::error::RecvError;
    loop {
        match changes.recv().await {
            Ok(Change::ModelServers) | Err(RecvError::Lagged(_)) => return,
            Ok(_) => {}
            Err(RecvError::Closed) => std::future::pending().await,
        }
    }
}

/// Looks for this device's own Ollama until it is in the list once: many
/// have it already, and nothing needs to be set up for it. It vouches for
/// nothing, and removing it holds.
async fn find_ollama(
    ids: Arc<dyn IdSource>,
    engine: std::sync::Weak<Engine>,
    servers: std::sync::Weak<aitvaras_models::ModelServers>,
    address: String,
) {
    let Ok(at) = aitvaras_model::model_server::ServerAddress::parse(&address) else {
        return;
    };
    loop {
        // Kept only while asking, so that a closed core is really gone.
        let Some(servers) = servers.upgrade() else {
            return;
        };
        if !servers.seeks_ollama().await {
            return;
        }
        if servers.finds_ollama(&at).await {
            let Some(engine) = engine.upgrade() else {
                return;
            };
            let change = crate::model_servers::Change::Found {
                address: address.clone(),
            };
            let Ok(input) = serde_json::to_value(change) else {
                return;
            };
            let call = ToolCall {
                tool: crate::model_servers::MODEL_SERVERS_TOOL.to_owned(),
                input,
                project: None,
                provenance: Provenance {
                    trigger: Trigger::Event,
                    ..Provenance::default()
                },
                chat_mode: false,
                mode: Mode::Auto,
            };
            let _ = engine.invoke(InvocationId::new(ids.as_ref()), call).await;
            return;
        }
        drop(servers);
        tokio::time::sleep(MODEL_REFRESH).await;
    }
}

/// The first start with accounts (#344): agents used before stay when
/// their CLI is installed.
async fn settle_agents(store: &Store, logins: &Logins) -> Result<(), CoreError> {
    let reader = store.clone();
    let waiting =
        tokio::task::spawn_blocking(move || reader.read(aitvaras_store::accounts::unchecked))
            .await
            .map_err(|error| CoreError::from(Caught::from(error)))??;
    if waiting.is_empty() {
        return Ok(());
    }
    let installed: Vec<&'static str> = [ChatAgent::ClaudeCode, ChatAgent::Codex]
        .into_iter()
        .filter(|agent| crate::accounts::login_cli(*agent).is_some_and(|cli| logins.installed(cli)))
        .map(|agent| aitvaras_chat::agent_name(agent.kind()))
        .collect();
    store
        .write(move |ctx| aitvaras_store::accounts::settle(ctx, &installed))
        .await?;
    Ok(())
}

/// See [`MeshLink::name`]. The name can change while the app runs.
#[derive(Debug, Default)]
pub(crate) struct Myself(std::sync::RwLock<Option<String>>);

impl Myself {
    pub(crate) fn get(&self) -> Option<String> {
        self.0.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn set(&self, name: String) {
        *self.0.write().unwrap_or_else(|e| e.into_inner()) = Some(name);
    }

    fn rename(&self, new: &str) {
        if let Some(name) = &mut *self.0.write().unwrap_or_else(|e| e.into_inner())
            && name != new
        {
            new.clone_into(name);
        }
    }
}

pub(crate) struct MeshLink {
    /// What this device calls itself, once its status said.
    name: Arc<Myself>,
    /// What it reports to others.
    info: Arc<crate::remote::models::ReportingHost>,
    network: Arc<dyn Network>,
    client: Arc<RemoteClient>,
    host: Option<Arc<ScreenHost>>,
    mover: Arc<crate::moves::Mover>,
    mirrorer: Arc<crate::mirrors::Mirrorer>,
    joiner: Arc<Joiner>,
    /// What the group screen can't read from the store.
    group: tokio::sync::watch::Sender<GroupRequest>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl MeshLink {
    fn show_pairing(&self, open: bool) {
        self.group.send_modify(|g| g.pairing_open = open);
    }

    /// Drops what goes with the paired devices, which knew this device's
    /// old key: copies, screens, and the file of pairings.
    fn forget_pairings(&self) -> Result<(), CoreError> {
        self.mirrorer.forget_all();
        if let Some(host) = &self.host {
            host.forget_all();
        }
        self.client.forget_all()
    }

    /// Drops the device's copies and screens, and its saved pairing.
    fn forget(&self, id: &DeviceId) -> Result<(), CoreError> {
        self.mirrorer.forget(id);
        if let Some(host) = &self.host {
            host.forget(id);
        }
        if self.client.paired().contains(id) {
            self.client.remove_device(id)
        } else {
            Ok(())
        }
    }

    /// The old key doesn't count any more, but the mesh couldn't take the
    /// new one yet. With the old key's pairings still in memory, the
    /// server's next save would write them back to the file (#333).
    fn drop_pairings(&self) {
        self.network.close_pairing();
        for id in [self.network.pinned(), self.network.waiting()].concat() {
            self.network.revoke(&id);
        }
        // The next try empties the file too.
        let _ = self.forget_pairings();
    }
}

impl Drop for MeshLink {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

/// What [`Core::attach_mesh`] needs.
pub struct MeshSetup {
    pub network: Arc<dyn Network>,
    pub inbox: tokio::sync::mpsc::Receiver<Incoming>,
    /// The paired-devices file (public pins and addresses).
    pub peers_file: PathBuf,
    /// This device's version and status, for other devices.
    pub info: Arc<dyn PeerHost>,
    /// Whether this device has a screen, where the user can approve other
    /// devices (D9). A server never can.
    pub role: DeviceRole,
    /// The devices that may use this one can (D35): it serves its screens
    /// and actions, and takes chats, workers and updates. A server and a
    /// Mac do; a phone can't be used, whatever its list says.
    pub serve_screens: bool,
}

impl fmt::Debug for MeshSetup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MeshSetup")
            .field("peers_file", &self.peers_file)
            .field("role", &self.role)
            .field("serve_screens", &self.serve_screens)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for Core {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Core").finish_non_exhaustive()
    }
}

impl Core {
    /// Opens (or creates) the database and gets the policy ready. Must run
    /// inside a Tokio runtime; subscriptions run on that runtime.
    pub async fn open(
        config: CoreConfig,
        notifier: Arc<dyn Notifier>,
    ) -> Result<Arc<Core>, CoreError> {
        // Aitvaras's own state (database, secrets file, logs): no agent
        // may read it, whatever its mode (D31).
        let state_dir = config.db_path.parent().map(std::path::Path::to_path_buf);
        let workspace = config.workspace.clone().unwrap_or_else(|| {
            config
                .db_path
                .parent()
                .map_or_else(|| PathBuf::from("projects"), |dir| dir.join("projects"))
        });
        let scratch = config
            .db_path
            .parent()
            .map_or_else(|| PathBuf::from("logins"), |dir| dir.join("logins"));
        let moves_dir = config
            .db_path
            .parent()
            .map_or_else(|| PathBuf::from("moves"), |dir| dir.join("moves"));
        let files = crate::device_files::Folder::new(
            (config.db_path.parent()).unwrap_or(std::path::Path::new(".")),
        );
        let caches_dir = config.db_path.with_file_name("caches");
        let old_caches = caches_dir.clone();
        tokio::task::spawn_blocking(move || {
            aitvaras_chat::caches::drop_unused(&old_caches, std::time::SystemTime::now());
        });
        // Inside the state folder no agent may read, except each chat's
        // agent its own `<attachments>/<chat>`.
        let attachments_dir = config.db_path.parent().map_or_else(
            || PathBuf::from("attachments"),
            |dir| dir.join("attachments"),
        );
        let (move_timeout, move_retry) = (config.move_timeout, config.move_retry);
        let store_config = StoreConfig {
            path: config.db_path,
            clock: config.clock.unwrap_or_else(|| Arc::new(SystemClock)),
            ids: config.ids.unwrap_or_else(|| Arc::new(RandomIds)),
            readers: 4,
        };
        let store = tokio::task::spawn_blocking(move || Store::open(store_config))
            .await
            .map_err(|error| CoreError::from(Caught::from(error)))??;
        let mut tools = ToolRegistry::new();
        for tool in DemoTool::all() {
            tools.register(Arc::new(tool));
        }
        let home = config.home.unwrap_or_else(folders::home_from_environment);
        tools.register(CreateFolderTool::new(store.clone(), home.clone()));
        tools.register(SetFolderTool::new(store.clone()));
        tools.register(crate::settings::SetSettingTool::new(store.clone()));
        tools.register(crate::caches::ClearCachesTool::new(caches_dir.clone()));
        tools.register(crate::permissions::RemoveGrantTool::new(store.clone()));
        tools.register(crate::permissions::AllowCommandTool::new(
            store.clone(),
            workspace.clone(),
        ));
        let agents_off = matches!(&config.agents, AgentSource::Disabled);
        let copies = match (config.copies, &config.agents, &state_dir) {
            (Some(copies), ..) => Some(copies),
            (None, AgentSource::Installed, Some(dir)) => aitvaras_models::copies::Copies::new(
                dir.join("agents"),
                Arc::new(aitvaras_models::installed::ThisSystem),
            ),
            _ => None,
        };
        let updates = copies.clone().map(crate::updates::Updates::new);
        tools.register(crate::updates::UpdateTool::new(updates.clone()));
        if let (Some(updates), Some(trial)) = (&updates, config.copy_trial) {
            updates.tested_by(trial);
        }
        let runner = config.logins.unwrap_or_else(|| {
            let mut installed = InstalledLogins::from_environment();
            if let Some(copies) = &copies {
                installed = installed.with_copies(Arc::clone(copies));
            }
            Arc::new(if agents_off {
                installed.keeping_first_accounts()
            } else {
                installed
            })
        });
        let logins = Logins::new(store.clone(), runner, scratch, config.login_window);
        tools.register(LoginTool::new(logins.clone()));
        if let Some(updates) = &updates {
            // A CLI that is there now is no longer missing, and another
            // version may offer other models.
            let (logins, store) = (Arc::downgrade(&logins), store.clone());
            updates.then(move || {
                let (Some(logins), store) = (logins.upgrade(), store.clone()) else {
                    return;
                };
                tokio::spawn(async move {
                    logins.refresh(true).await;
                    // Always announced: the lists are read again.
                    let _ = store
                        .write(|ctx| {
                            aitvaras_store::agent_models::try_again(ctx)?;
                            ctx.changed(Change::Agents);
                            Ok(())
                        })
                        .await;
                });
            });
        }
        tools.register(crate::access::AccessTool::new(store.clone()));
        tools.register(crate::accounts::AccountsTool::new(
            store.clone(),
            logins.clone(),
        ));
        settle_agents(&store, &logins).await?;
        let device_secrets = config.device_secrets;
        let mcp_secrets = config
            .mcp_secrets
            .or_else(|| {
                device_secrets
                    .clone()
                    .map(|s| s as Arc<dyn aitvaras_tools::McpSecrets>)
            })
            .unwrap_or_else(|| Arc::new(MemorySecrets::new()));
        let search_service = crate::web_search::SearchServiceTool::new(
            aitvaras_tools::WebSearch::new(store.clone(), mcp_secrets.clone())
                .asking(config.search_at.as_deref()),
        );
        let model_servers = aitvaras_models::ModelServers::new(
            store.clone(),
            config
                .model_network
                .unwrap_or_else(|| Arc::new(aitvaras_models::SystemNetwork)),
        );
        tools.register(crate::model_servers::ModelServersTool::new(
            store.clone(),
            model_servers.clone(),
        ));
        tools.register(search_service.clone());
        let dictation = dictation::open(config.speech_engine, state_dir.as_ref(), &home);
        tools.register(dictation::SpeechModelTool::new(dictation.clone()));
        tools.register(crate::links::LinkTool::new(store.clone()));
        tools.register(crate::moves::MoveTool::sending());
        tools.register(crate::moves::MoveTool::receiving());
        tools.register(crate::mirrors::ChatTool::continuing());
        let notifier = Arc::new(crate::notify::ChosenNotifier {
            store: store.clone(),
            app: notifier,
            core: OnceLock::new(),
        });
        let engine = Engine::new(store.clone(), tools, notifier.clone());
        engine.recover().await?;
        let mut gateway = None;
        let installed_agents = matches!(&config.agents, AgentSource::Installed);
        let new_gateway = || {
            Arc::new(Gateway::new(
                store.clone(),
                engine.clone(),
                mcp_secrets.clone(),
            ))
        };
        let (launcher, input_ids): (Arc<dyn Launcher>, Arc<dyn IdSource>) = match config.agents {
            AgentSource::Installed => {
                let mut launcher = CliLauncher::from_environment()
                    .with_denied(state_dir.iter().cloned().collect())
                    .with_attachments(attachments_dir.clone())
                    .with_caches(caches_dir.clone())
                    .with_memory(store.clone());
                if let Some(pi) = aitvaras_agents::pi_release::bundled() {
                    let models = aitvaras_chat::ServerModels(model_servers.clone());
                    launcher = launcher.with_pi(pi, Arc::new(models));
                }
                if let Some(updates) = &updates {
                    launcher = launcher.with_copies(Arc::clone(updates.copies()));
                }
                #[cfg(test)]
                if let Some((kind, home)) = config.recording_profile.clone() {
                    let profile = aitvaras_agents::launch::Profile {
                        name: "recording".into(),
                        home: Some(home),
                        env: vec![],
                        mcp: Default::default(),
                    };
                    let model = match kind {
                        aitvaras_agents::AgentKind::Claude => {
                            aitvaras_testkit::record::CLAUDE_MODEL
                        }
                        aitvaras_agents::AgentKind::Codex => aitvaras_testkit::record::CODEX_MODEL,
                        aitvaras_agents::AgentKind::Pi => "",
                    };
                    launcher = launcher.with_profile(profile, model);
                }
                if let Some(helper) = config.gateway_helper {
                    let running = new_gateway();
                    let dir = state_dir.clone().unwrap_or_default().join("gateway");
                    launcher = launcher.with_gateway(Arc::new(ChatGateway::new(
                        running.clone(),
                        dir,
                        helper,
                    )));
                    gateway = Some(running);
                }
                if let Some(updates) = &updates {
                    // A copy is tested the way chats would run it.
                    updates.tested_by(Arc::new(aitvaras_chat::copies::CliTrial::new(
                        launcher.clone(),
                    )));
                }
                (Arc::new(launcher), Arc::new(RandomIds))
            }
            AgentSource::Disabled => (Arc::new(DisabledLauncher), Arc::new(RandomIds)),
            AgentSource::Custom {
                launcher,
                input_ids,
            } => {
                // Its agents don't reach it, but its servers and sign-ins
                // work.
                gateway = config.gateway_helper.map(|_| new_gateway());
                (launcher, input_ids)
            }
        };
        // Agents of General's projects read their folders inside the
        // state folder, so files from there may be attached.
        let env: Vec<(String, String)> = std::env::vars().collect();
        let guard = attachment_guard(&home, state_dir.as_deref(), &workspace, &env);
        let chats = ChatService::new(
            store.clone(),
            engine.clone(),
            launcher,
            workspace.clone(),
            input_ids,
        );
        chats.set_attachments(attachments_dir, guard);
        chats.recover().await?;
        let system = || Arc::new(aitvaras_chat::SystemNetwork) as Arc<dyn aitvaras_chat::Network>;
        if let Some(network) = config
            .chat_network
            .or_else(|| installed_agents.then(system))
        {
            chats.watch_network(network);
        }
        engine.register_tool(crate::mirrors::ChatTool::delete(&chats));
        engine.register_tool(crate::mirrors::ChatTool::lifting(&chats));
        chats.set_worktree_home(home.join("Aitvaras").join("Worktrees"));
        // Git's state wins: a worktree deleted while the app was closed
        // shows as gone. A repository that can't be read now is checked
        // again before each turn and git action, so this never blocks.
        let _ = chats.reconcile_worktrees().await;
        // A project deleted on another device takes its draft along here.
        {
            let (chats, store) = (Arc::downgrade(&chats), store.clone());
            tokio::spawn(supervised(move || {
                let chats = chats.clone();
                let mut changes = store.subscribe();
                async move {
                    use tokio::sync::broadcast::error::RecvError;
                    loop {
                        match changes.recv().await {
                            Ok(Change::Projects) | Err(RecvError::Lagged(_)) => {}
                            Ok(_) => continue,
                            Err(RecvError::Closed) => return,
                        }
                        let Some(chats) = chats.upgrade() else {
                            return;
                        };
                        // Tried again at the next start.
                        let _ = chats.prune_drafts().await;
                    }
                }
            }));
        }
        if let Some(address) = config.ollama {
            tokio::spawn(find_ollama(
                store.ids().clone(),
                Arc::downgrade(&engine),
                Arc::downgrade(&model_servers),
                address,
            ));
        }
        // The Model chip's lists (#282): read at start and again every few
        // minutes, so a CLI installed, updated or signed in while the
        // device runs shows up (a server runs for weeks). A read only
        // starts the CLI when its version changed or it has no list yet.
        {
            let chats = Arc::downgrade(&chats);
            let store = store.clone();
            #[cfg(test)]
            let recording = config.recording_profile.as_ref().map(|(kind, _)| *kind);
            tokio::spawn(supervised(move || {
                let (chats, store) = (chats.clone(), store.clone());
                let mut changes = store.subscribe();
                async move {
                    loop {
                        let Some(service) = chats.upgrade() else {
                            return;
                        };
                        let reader = store.clone();
                        // A launcher the app brings itself needs no setup.
                        let unset = !installed_agents;
                        let known = tokio::task::spawn_blocking(move || {
                            reader.read(|conn| crate::accounts::backends(conn, unset))
                        })
                        .await;
                        #[cfg_attr(not(test), allow(unused_mut))]
                        let mut backends = known.ok().and_then(Result::ok).unwrap_or_default();
                        #[cfg(test)]
                        if let Some(kind) = recording {
                            backends = vec![kind.into()];
                        }
                        for backend in backends {
                            let _ = service.refresh_models(backend, false).await;
                        }
                        drop(service);
                        // Sooner when an account was added or signed in.
                        tokio::select! {
                            () = tokio::time::sleep(MODEL_REFRESH) => {}
                            () = crate::remote::host::agents_changed(&mut changes) => {}
                        }
                        // One pass answers all that was announced so far, as
                        // several accounts' failed reads.
                        changes = changes.resubscribe();
                    }
                }
            }));
        }
        let shell = crate::commands::shell::Shell::of_the_user(&home);
        #[cfg(test)]
        let shell = match config.shell.clone() {
            Some(own) => crate::commands::shell::Shell::with(Some(own), &home),
            None => shell,
        };
        let core = Arc::new_cyclic(|weak| Core {
            caches_dir,
            keeper: crate::code::Keeper::new(weak.clone()),
            commands: crate::commands::runs::Runs::new(store.clone(), engine.clone(), shell),
            store,
            engine,
            chats,
            gateway,
            mcp_offer: config.mcp_offer,
            mcp_secrets,
            device_secrets,
            runtime: Handle::current(),
            frame: config.frame,
            metrics: Arc::new(Metrics::default()),
            demo_count: AtomicU64::new(0),
            logins,
            updates,
            model_servers,
            search_service,
            dictation,
            sign_in_owners: std::sync::Mutex::default(),
            served: tokio::sync::watch::Sender::new(()),
            installed_agents,
            worker_ready: Default::default(),
            worker_start: Default::default(),
            worker_cache: Default::default(),
            mail_ready: Default::default(),
            offers: Default::default(),
            link: OnceLock::new(),
            servers: OnceLock::new(),
            network_problem: std::sync::Mutex::default(),
            device_keys: OnceLock::new(),
            pairing: tokio::sync::Mutex::new(()),
            trusting: tokio::sync::Mutex::new(()),
            home,
            moves_dir,
            files,
            arriving: Arc::default(),
            move_timeout,
            move_retry,
            attachment_reads: Default::default(),
            attachment_receives: tokio::sync::Semaphore::new(4),
            file_leases: Arc::default(),
            attention: Default::default(),
        });
        let _ = notifier.core.set(Arc::downgrade(&core));
        core.chats
            .set_context(Arc::new(DeviceFacts(Arc::downgrade(&core))));
        core.keeper.start(&core);
        if let Some(gateway) = &core.gateway {
            gateway.add_tool(Arc::new(DevicesTool::new(core.device_directory())));
            gateway.add_tool(Arc::new(aitvaras_tools::PageTool::new(core.store.clone())));
            let git = Arc::clone(core.chats.git());
            for tool in aitvaras_chat::github::GitHubTools::new(
                core.store.clone(),
                core.engine.clone(),
                git,
            )
            .all()
            {
                gateway.add_tool(tool);
            }
            if let Some(state_dir) = &state_dir {
                let mut servers = aitvaras_chat::servers::ServerTools::new(
                    core.store.clone(),
                    core.engine.clone(),
                    state_dir.join("ssh"),
                );
                if let Some(ssh) = config.ssh {
                    servers = servers.with_ssh(ssh);
                }
                for tool in servers.all() {
                    gateway.add_tool(tool);
                }
                let leftovers = servers.clone();
                tokio::spawn(async move { leftovers.start().await });
                let _ = core.servers.set(servers);
            }
            let search = core.search_service.search.clone();
            gateway.add_tool(Arc::new(aitvaras_tools::SearchTool(search)));
            for tool in
                crate::proposals::ConfigurationTool::all(&core.store, &core.mcp_secrets, &workspace)
            {
                gateway.add_tool(Arc::new(tool));
            }
            for tool in workers::WorkerTool::all(&core) {
                gateway.add_tool(Arc::new(tool));
            }
            for tool in subchats::AskTool::all(&core) {
                gateway.add_tool(Arc::new(tool));
            }
            gateway.add_tool(Arc::new(conversation::MessageTool::new(&core)));
            gateway.add_tool(Arc::new(presence::ProjectChats::new(&core)));
            gateway.add_tool(Arc::new(crate::device_files::SendFileTool::new(&core)));
            for tool in history::HistoryTool::all(&core) {
                gateway.add_tool(Arc::new(tool));
            }
            for tool in crate::links::LinkedTool::all(&core.store) {
                gateway.add_tool(Arc::new(tool));
            }
            let asks = aitvaras_chat::SensitiveQuestion(Arc::downgrade(&core.chats));
            for tool in MemoryTool::all(&core.store, Some(Arc::new(asks))) {
                gateway.add_tool(Arc::new(tool));
            }
        }
        core.register_tool(Arc::new(conversation::Cancel::new(core.store.clone())));
        core.finish_sign_ins();
        core.start_files().await;
        core.start_mail();
        core.start_workers();
        core.start_subchats();
        core.keep_memories_tidy();
        // Wake-ups and auto-continue fire from here (chat.md).
        core.chats.start_triggers();
        Ok(core)
    }

    /// Runs the memories' cleanup now and every hour.
    fn keep_memories_tidy(self: &Arc<Self>) {
        const EVERY: Duration = Duration::from_secs(60 * 60);
        let core = Arc::downgrade(self);
        self.runtime.spawn(supervised(move || {
            let core = core.clone();
            async move {
                loop {
                    let Some(store) = core.upgrade().map(|core| core.store.clone()) else {
                        return;
                    };
                    // A failed run is tried again with the next one.
                    let _ = store.write(memory::cleanup).await;
                    drop(store);
                    tokio::time::sleep(EVERY).await;
                }
            }
        }));
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn engine(&self) -> &Arc<Engine> {
        &self.engine
    }

    pub fn logins(&self) -> &Arc<Logins> {
        &self.logins
    }

    /// Whether each CLI on this device is installed and signed in, for this
    /// device's own app: the rows a paired device is shown for it, from the
    /// same check, run at most every half minute.
    pub async fn sign_in_states(&self) -> Vec<crate::logins::CliRow> {
        self.logins.refresh(false).await;
        self.logins.clis()
    }

    pub(crate) fn chats(&self) -> &Arc<ChatService> {
        &self.chats
    }

    pub(crate) fn home(&self) -> &std::path::Path {
        &self.home
    }

    /// A paired device's name, or its short ID before it said.
    pub(crate) fn device_name(&self, id: &DeviceId) -> String {
        let hex = id.to_hex();
        self.link
            .get()
            .and_then(|l| {
                l.client
                    .devices()
                    .borrow()
                    .iter()
                    .find(|row| row.id == hex)
                    .map(|row| row.name.clone())
            })
            .unwrap_or_else(|| hex.chars().take(8).collect())
    }

    /// What moving `chat` to `device` would do: the Move card.
    pub async fn preview_move(
        &self,
        chat: &str,
        device: &str,
        folder: Option<String>,
    ) -> Result<crate::moves::MovePreview, CoreError> {
        self.mesh_link()?.mover.preview(chat, device, folder).await
    }

    /// Moves `chat` to `device` (D11). While a turn runs, it moves once the
    /// turn ends; a waiting card must be answered first.
    pub async fn move_chat(
        &self,
        chat: &str,
        device: &str,
        options: crate::moves::MoveOptions,
    ) -> Result<crate::moves::MoveStarted, CoreError> {
        self.mesh_link()?
            .mover
            .start(chat, device, options, None)
            .await
    }

    pub(crate) async fn move_chat_for(
        &self,
        chat: &str,
        device: &str,
        options: crate::moves::MoveOptions,
        requested_by: DeviceId,
    ) -> Result<crate::moves::MoveStarted, CoreError> {
        self.mesh_link()?
            .mover
            .start(chat, device, options, Some(requested_by))
            .await
    }

    /// Adds a tool only this peer has (the server's `device.update`).
    pub fn register_tool(&self, tool: Arc<dyn aitvaras_model::Tool>) {
        self.engine.register_tool(tool);
    }

    /// Connects the core to the mesh: answers other devices' requests from
    /// `inbox`, syncs with paired devices, and (with `serve_screens`)
    /// serves this device's screens. Once per core.
    pub fn attach_mesh(self: &Arc<Self>, setup: MeshSetup) -> Result<(), CoreError> {
        if self.link.get().is_some() {
            return Err(CoreError::Invalid {
                message: "The mesh is already attached.".into(),
            });
        }
        let mesh: Arc<dyn aitvaras_mesh::Mesh> = setup.network.clone();
        let client = RemoteClient::new(
            Arc::downgrade(self),
            mesh.clone(),
            self.store.clone(),
            setup.info.app_version(),
            setup.peers_file,
        );
        // With a new key because the old one was lost, this device starts
        // over: nobody accepts it, and it accepts nobody.
        let me = setup.network.local_id().to_hex();
        if self
            .store
            .read(move |conn| accepted::other_key(conn, &me))?
            .is_some()
        {
            for id in setup.network.pinned() {
                setup.network.revoke(&id);
            }
            client.forget_all()?;
        }
        // Which keys count, from before the first connection.
        let pinned = trusted_ids(setup.network.as_ref(), &client);
        let joiner = Joiner::start(
            self.store.clone(),
            setup.network.clone(),
            setup.info.clone(),
            setup.role,
            pinned,
        )?;
        // Removed keys never pair again, from before the first connection.
        let trusted = trusted_ids(setup.network.as_ref(), &client);
        for id in self
            .store
            .read(move |conn| devices::removed_with(conn, &trusted))?
        {
            if let Some(id) = DeviceId::from_hex(&id) {
                setup.network.remove(&id);
            }
        }
        for (id, addrs) in &client.peers().addrs {
            if let Some(id) = DeviceId::from_hex(id) {
                setup.network.set_addrs(id, addrs.clone());
            }
        }
        // Before the first sync round, so it reaches every device it knows.
        let _ = trust_paired(&self.store, setup.network.as_ref(), &client);
        // The server binds before attaching. Only now can it answer a
        // waiting device without turning it down during a restart.
        // Where it answers comes before the first answer (D9): settings that
        // can't be read start nothing.
        self.apply_network(setup.network.as_ref())?;
        if setup.role == DeviceRole::Server && setup.network.listens_on_demand() {
            setup
                .network
                .set_listening(true)
                .map_err(|e| CoreError::Invalid {
                    message: format!("Other devices can't reach this one: {e}"),
                })?;
        }
        let reporting = Arc::new(crate::remote::models::ReportingHost {
            inner: setup.info.clone(),
            store: self.store.clone(),
            logins: self.logins.clone(),
        });
        let info: Arc<dyn PeerHost> = reporting.clone();
        let host = setup
            .serve_screens
            .then(|| ScreenHost::new(self, mesh.clone(), info.clone(), self.logins.clone()));
        let name = Arc::new(Myself::default());
        let mover = crate::moves::Mover::new(
            self,
            mesh.clone(),
            name.clone(),
            self.moves_dir.clone(),
            self.move_timeout,
        );
        let mirrorer =
            crate::mirrors::Mirrorer::new(self, mesh.clone(), client.clone(), name.clone());
        let server = Arc::new(
            PeerServer::new(self.store.clone(), self.engine.clone(), info.clone())
                .with_join(joiner.clone())
                .usable(setup.serve_screens)
                .with_app(Arc::new(AppRouter {
                    host: host.clone(),
                    client: client.clone(),
                    mover: mover.clone(),
                    mirrorer: mirrorer.clone(),
                })),
        );
        let mut inbox = setup.inbox;
        let (network, store) = (setup.network.clone(), self.store.clone());
        let core = Arc::downgrade(self);
        let serve = self.runtime.spawn(async move {
            while let Some(incoming) = inbox.recv().await {
                let (server, network, store) = (server.clone(), network.clone(), store.clone());
                let core = core.clone();
                tokio::spawn(async move {
                    // A removed device gets no answer, even in the moment
                    // before it's cut off or after it paired again here.
                    let from = incoming.from.to_hex();
                    let standing = tokio::task::spawn_blocking(move || {
                        store.read(|conn| devices::standing(conn, &from))
                    })
                    .await;
                    match standing {
                        Ok(Ok(devices::Standing::Removed)) => {
                            if let Some(core) = core.upgrade() {
                                let _ = core.cut_off(&incoming.from).await;
                            }
                            network.revoke(&incoming.from);
                            return;
                        }
                        Ok(Ok(_)) => {}
                        // Unreadable: better no answer than a wrong one.
                        _ => return,
                    }
                    let reply = server.handle(incoming.from, &incoming.body).await;
                    incoming.reply(reply);
                });
            }
        });
        let background = {
            let _guard = self.runtime.enter();
            client.start_background()
        };
        {
            let name = name.clone();
            self.runtime.spawn_blocking(move || {
                name.set(info.status().name);
            });
        }
        let mut tasks = vec![serve, background];
        if let Some(said) = setup.network.farewells() {
            // Removed on another device: which one, for the user.
            let joiner = joiner.clone();
            tasks.push(self.runtime.spawn(supervised(move || {
                let (mut said, joiner) = (said.clone(), joiner.clone());
                async move {
                    while said.changed().await.is_ok() {
                        let farewell = said.borrow_and_update().clone();
                        if let Some(farewell) = farewell {
                            let _ = joiner.dismissed(farewell).await;
                        }
                    }
                }
            })));
        }
        {
            let _guard = self.runtime.enter();
            mover.start_background(self.move_retry);
            mirrorer.start_background();
        }
        let link = MeshLink {
            name,
            info: reporting,
            network: setup.network,
            client,
            host,
            mover,
            mirrorer,
            joiner,
            group: tokio::sync::watch::channel(GroupRequest::default()).0,
            tasks,
        };
        self.link.set(link).map_err(|_| CoreError::Invalid {
            message: "The mesh is already attached.".into(),
        })?;
        let link = self.mesh_link()?;
        self.keeper.attach(self, &link.mover, link.client.devices());
        let (core, store) = (Arc::downgrade(self), self.store.clone());
        let client = self.mesh_link()?.client.clone();
        self.runtime.spawn(supervised(move || {
let (core, client) = (core.clone(), client.clone());
let mut changes = store.subscribe();
async move {
            use tokio::sync::broadcast::error::RecvError;
            let mut pause = ASK_FIRST;
            loop {
                let Some(this) = core.upgrade() else { return };
                // One that fails is tried again in a minute.
                let asked = this.apply_devices().await.unwrap_or_default();
                let waits = this.ask_devices(asked).await;
                drop(this);
                let wait = tokio::time::sleep(if waits { pause } else { ASK_SLOWEST });
                tokio::pin!(wait);
                loop {
                    tokio::select! {
                        () = &mut wait => {
                            pause = (pause * 2).min(ASK_SLOWEST);
                            break;
                        }
                        () = client.ask_again.notified() => break,
                        change = changes.recv() => match change {
                            Ok(
                                aitvaras_store::Change::Devices | aitvaras_store::Change::Settings,
                            )
                            | Err(RecvError::Lagged(_)) => {
                                pause = ASK_FIRST;
                                break;
                            }
                            Ok(_) => {}
                            Err(RecvError::Closed) => return,
                        },
                    }
                }
            }
        }
}));
        Ok(())
    }

    /// Brings the mesh in line with the user's devices (D9): accepts the
    /// keys the signed records let in, cuts off the removed ones, trusts
    /// and syncs with every other one, whichever device paired it, at the
    /// addresses it gave, and tells the others where this one listens.
    /// Returns the devices that were waiting here.
    async fn apply_devices(&self) -> Result<Vec<DeviceId>, CoreError> {
        // Not while this device pairs with a link: both would talk to the
        // other device at once.
        let _one = self.pairing.lock().await;
        self.apply_accepted().await
    }

    /// [`Core::apply_devices`] for a caller that holds `pairing`.
    async fn apply_accepted(&self) -> Result<Vec<DeviceId>, CoreError> {
        let mesh = self.mesh_link()?;
        // Where it answers doesn't depend on its key.
        let reach = self.apply_network(mesh.network.as_ref());
        // A change of keys that broke off: the accepted keys are already
        // the new key's, and the mesh still has the old one, which belongs
        // to nobody. The next pairing or start finishes it.
        let me = mesh.network.local_id().to_hex();
        if self
            .store
            .read(move |conn| accepted::other_key(conn, &me))?
            .is_some()
        {
            return reach.map(|()| Vec::new());
        }
        let settled = mesh.joiner.settle().await.map_err(CoreError::from);
        mesh.name.rename(&mesh.joiner.own_name().await);
        // Read before they are trusted: those hear of it at once.
        let waiting = mesh.network.waiting();
        let removed = self.drop_removed().await;
        let trusted = {
            let _trusting = self.trusting.lock().await;
            trust_paired(&self.store, mesh.network.as_ref(), &mesh.client)
        };
        let listens = self.listen_if_needed().await;
        let told = self.tell_addrs().await;
        let ended = self.store.write(|ctx| ctx.end_asks()).await;
        let said = self.announce_devices().await;
        settled
            .map(drop)
            .and(removed)
            .and(trusted)
            .and(reach)
            .and(listens)
            .and(told)
            .and(ended.map_err(CoreError::from))
            .and(said)?;
        Ok(waiting)
    }

    /// Applies "Reachable on" and "Port". Reads the store.
    fn apply_network(&self, network: &dyn crate::Network) -> Result<(), CoreError> {
        let wanted = crate::network::wanted(&self.store)?;
        let problem = crate::network::apply(network, &wanted);
        {
            let mut slot = lock(&self.network_problem);
            *slot = problem;
        }
        Ok(())
    }

    /// The port the user set for this device, if any: what its mesh starts
    /// with.
    pub fn chosen_port(&self) -> Result<Option<u16>, CoreError> {
        let port = crate::network::wanted(&self.store)?.port;
        Ok((port != 0).then_some(port))
    }

    /// How this device can be reached; `None` before it connects to others.
    pub async fn network(&self) -> Result<Option<crate::NetworkView>, CoreError> {
        let Some(mesh) = self.link.get() else {
            return Ok(None);
        };
        let (store, network) = (self.store.clone(), mesh.network.clone());
        let problem = lock(&self.network_problem).clone();
        rekey::blocking(move || {
            let wanted = crate::network::wanted(&store)?;
            Ok(crate::network::view(network.as_ref(), &wanted, problem))
        })
        .await
    }

    /// What the user set for this device's updates: whether it looks for
    /// them, and whether it installs them on its own.
    pub fn update_wishes(&self) -> Result<UpdateWishes, CoreError> {
        use aitvaras_model::settings::id;
        Ok(self.store.read(|conn| {
            let on = |setting: &str| {
                aitvaras_store::settings::value(conn, setting, None)
                    .map(|value| value.as_bool().unwrap_or(false))
            };
            let kept = on(id::UPDATES_KEEP_VERSION)?;
            let automatic = !kept && on(id::UPDATES_AUTOMATIC)?;
            Ok(UpdateWishes {
                check: automatic || (!kept && on(id::UPDATES_CHECK)?),
                automatic,
            })
        })?)
    }

    /// Whether nothing works here now, so a restart interrupts nothing. A
    /// turn that waits for the user counts as working, and so does an open
    /// sign-in, which a restart would end without a result, and a command
    /// the user runs (D39).
    pub fn idle(&self) -> Result<bool, CoreError> {
        if self.sign_in_open() || self.commands.any_running() {
            return Ok(false);
        }
        Ok(self.store.read(|conn| {
            Ok(!aitvaras_store::chats::list(conn)?
                .iter()
                .any(|chat| chat.status.is_active()))
        })?)
    }

    /// Whether someone is signing an agent in here: asked for, not ended,
    /// and inside its window, so an abandoned one counts only that long.
    fn sign_in_open(&self) -> bool {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_millis() as u64);
        let mut owners = self
            .sign_in_owners
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut open = false;
        owners.retain(|owner| {
            let rows = self.logins.rows_for(owner);
            open |= rows.iter().any(|row| {
                matches!(
                    row.stage,
                    LoginStage::Approval | LoginStage::Starting | LoginStage::Waiting
                ) && now < row.expires_ms
            });
            // Nothing of this device's is listed any more.
            !rows.is_empty()
        });
        open
    }

    /// Runs this device's own update `tool` on the user's standing yes
    /// ("Update on its own"), which the policy checks. Whether it ran.
    pub async fn update_on_its_own(
        &self,
        tool: Arc<dyn aitvaras_model::Tool>,
    ) -> Result<bool, CoreError> {
        let id = InvocationId::new(self.store.ids().as_ref());
        let call = crate::app_update::standing_call(serde_json::json!({"whenIdle": true}));
        match self.engine.invoke_standing_update(id, tool, call).await? {
            aitvaras_policy::CallResult::Succeeded(_) => Ok(true),
            aitvaras_policy::CallResult::Failed(message) => Err(CoreError::Invalid { message }),
            _ => Ok(false),
        }
    }

    /// A Mac listens only while other devices need to reach it (D9): while
    /// it shows a pairing link, while it waits for the user's OK itself,
    /// while a device that paired here hasn't heard yet whether it is in,
    /// as long as none of the user's devices is a server, and while one
    /// with a screen may use it (D35): that takes a connection of its own,
    /// the server passes only synced data on. Once it hears that it was
    /// removed from the user's devices, nobody needs to reach it.
    async fn listen_if_needed(&self) -> Result<(), CoreError> {
        let mesh = self.mesh_link()?;
        if mesh.joiner.role == DeviceRole::Server || !mesh.network.listens_on_demand() {
            return Ok(());
        }
        let me = mesh.network.local_id().to_hex();
        let usable = mesh.host.is_some();
        let (no_server, used, to_tell) = self.store.read(move |conn| {
            let group = if belongs(conn, &me)? {
                accepted::group(conn)?
            } else {
                Vec::new()
            };
            let mut others = group.iter().filter(|d| d.mesh_id != me).peekable();
            // One that didn't say yet what it is may be a server.
            let no_server =
                others.peek().is_some() && others.all(|d| d.role == Some(DeviceRole::Screen));
            // A server that may use it listens itself, so this device
            // connects to it. One that didn't say yet may be a server.
            let mut used = false;
            for device in group.iter().filter(|d| d.mesh_id != me) {
                used |= usable
                    && device.role == Some(DeviceRole::Screen)
                    && aitvaras_store::access::may_use(conn, &device.mesh_id)?;
            }
            // One that was removed hears nothing from here any more.
            let mut to_tell = false;
            for device in accepted::to_tell(conn)? {
                to_tell |= devices::standing(conn, &device)? != devices::Standing::Removed;
            }
            // While it waits itself: the device it paired with may have
            // dialed in and has no address to dial again.
            let waits = accepted::joining(conn)?.is_some();
            Ok((no_server, used, to_tell || waits))
        })?;
        let shows_link = mesh.network.pairing_window().borrow().is_some();
        let needed = no_server || used || shows_link || to_tell;
        mesh.network
            .set_listening(needed)
            .map_err(|e| CoreError::Invalid {
                message: format!("Other devices can't reach this one: {e}"),
            })
    }

    pub(crate) fn notify(&self, notification: aitvaras_model::Notification) {
        self.engine.notify(notification);
    }

    /// Tells the user about devices that wait, ask to use this one, are new or were removed, on
    /// a device with a screen. The caller holds `pairing`.
    async fn announce_devices(&self) -> Result<(), CoreError> {
        let mesh = self.mesh_link()?;
        if mesh.joiner.role != DeviceRole::Screen {
            return Ok(());
        }
        let me = mesh.network.local_id().to_hex();
        let news = self
            .store
            .write(move |ctx| {
                let mut news = crate::remote::news::news(ctx, &me)?;
                let asks = ctx.asks_to_say()?;
                if !asks.is_empty() {
                    let rows = crate::access::rows(ctx.conn(), &me, None, ctx.now_ms())?;
                    news.extend(
                        rows.iter()
                            .filter(|row| asks.contains(&row.device))
                            .map(|row| crate::remote::news::asks(&me, None, row)),
                    );
                }
                Ok(news)
            })
            .await?;
        for notification in news {
            self.engine.notify(notification);
        }
        Ok(())
    }

    /// Asks every device where this one waits, or that waits here, how
    /// things stand, all at once. Whether any is left to ask again.
    async fn ask_devices(&self, waiting: Vec<DeviceId>) -> bool {
        let Ok(mesh) = self.mesh_link() else {
            return false;
        };
        let mut ask = waiting;
        ask.extend(mesh.joiner.asked().await);
        ask.extend(mesh.client.take_refused());
        ask.sort_unstable();
        ask.dedup();
        let mut asking = tokio::task::JoinSet::new();
        for peer in ask {
            // Pairing with it right now does the same.
            if self.pairing.try_lock().is_err() {
                return true;
            }
            let joiner = mesh.joiner.clone();
            asking.spawn(async move {
                // One that's offline or not ready is asked again later.
                joiner.ask(peer).await;
            });
        }
        while asking.join_next().await.is_some() {}
        !mesh.network.waiting().is_empty() || mesh.joiner.asked().await.is_some()
    }

    /// Records where this device listens, so every other one can reach it
    /// directly, also while the server is down (D9). Nothing for a device
    /// that only connects out.
    async fn tell_addrs(&self) -> Result<(), CoreError> {
        let mesh = self.mesh_link()?;
        let me = mesh.network.local_id().to_hex();
        let addrs = mesh.network.listen_addrs();
        self.store
            .write(move |ctx| {
                if devices::standing(ctx.conn(), &me)? == devices::Standing::Removed {
                    return Ok(());
                }
                ctx.record_addrs(&me, &addrs).map(drop)
            })
            .await?;
        Ok(())
    }

    /// Cuts off every device that was removed on any of the user's
    /// devices (D11), as if it was unpaired here.
    async fn drop_removed(&self) -> Result<(), CoreError> {
        let mesh = self.mesh_link()?;
        // A device that only waits is told too.
        let mut trusted = trusted_ids(mesh.network.as_ref(), &mesh.client);
        trusted.extend(mesh.network.waiting().iter().map(DeviceId::to_hex));
        let known = trusted.clone();
        let removed: Vec<DeviceId> = self
            .store
            .read(move |conn| devices::removed_with(conn, &known))?
            .iter()
            .filter_map(|id| DeviceId::from_hex(id))
            .collect();
        let (removed, gone): (Vec<DeviceId>, Vec<DeviceId>) = removed
            .into_iter()
            .partition(|id| trusted.contains(&id.to_hex()));
        for id in &gone {
            mesh.network.remove(id);
        }
        let mut result = Ok(());
        for id in removed {
            result = result.and(self.cut_off(&id).await);
        }
        result
    }

    /// Stops trusting `id`, which was removed on some device, forgets it and
    /// its screens, and records its removal for every device (they stop
    /// taking its chat mirrors, D9). `id` is told which device removed it if
    /// it's connected, without waiting for it. Not trusted any more before
    /// that is stored, so a storage failure can't keep it trusted.
    async fn cut_off(&self, id: &DeviceId) -> Result<(), CoreError> {
        let mesh = self.mesh_link()?;
        let hex = id.to_hex();
        let name = self
            .store
            .read(move |conn| accepted::remover(conn, &hex))
            .ok()
            .flatten()
            .unwrap_or_default();
        mesh.network.dismiss(id, &name);
        let forgotten = mesh.forget(id);
        let peer = id.to_hex();
        self.store
            .write(move |ctx| record_removal(ctx, &peer, None))
            .await?;
        forgotten
    }

    /// Starts this device's mesh the way an app does: its identity from the
    /// OS secret store, paired devices from `peers_file`, listening only
    /// while other devices need to reach it (D9), on a port that stays.
    /// `usable`: the devices that may use this one can (D35); never a phone.
    pub async fn connect_devices(
        self: &Arc<Self>,
        keys: Arc<dyn crate::remote::keys::DeviceKeyStore>,
        peers_file: PathBuf,
        info: Arc<dyn PeerHost>,
        usable: bool,
    ) -> Result<String, CoreError> {
        use aitvaras_mesh::{QuicConfig, QuicMesh};
        let failed = |e: aitvaras_mesh::MeshError| CoreError::Invalid {
            message: format!("Can't connect to other devices: {e}"),
        };
        let secrets = Arc::new(crate::remote::keys::AppSecrets(keys.clone()));
        let identity = self.device_identity(secrets, &peers_file).await?;
        // The store has been read with the user's OK: MCP credentials may
        // use it now, whether or not the mesh starts below (D32).
        if let Some(device_secrets) = &self.device_secrets {
            device_secrets.attach(keys);
            // Its page said that the key can't be read yet.
            self.store.announce(Change::WebSearch);
        }
        let me = identity.id().to_hex();
        let trust = aitvaras_peer::Peers::load(&peers_file).trust();
        let port_file = peers_file.with_file_name("port");
        let bind = {
            let (port_file, chosen) = (port_file.clone(), self.chosen_port()?);
            rekey::blocking(move || Ok(kept_port(&port_file, chosen))).await?
        };
        let (mesh, inbox) = QuicMesh::start(identity, trust, QuicConfig::on_demand(bind))
            .await
            .map_err(failed)?;
        if let Ok(addr) = mesh.local_addr()
            && addr.port() != bind.port()
        {
            // Not kept: the others learn the next port when it listens.
            let _ = rekey::blocking(move || {
                let _ = aitvaras_peer::write_atomic(&port_file, addr.port().to_string().as_bytes());
                Ok(())
            })
            .await;
        }
        self.attach_mesh(MeshSetup {
            network: Arc::new(mesh),
            inbox,
            peers_file,
            info,
            role: DeviceRole::Screen,
            serve_screens: usable,
        })?;
        Ok(me)
    }

    /// The app went off the screen for a while (`true`) or is back. While
    /// it's away this device only hears what can become a notification, and
    /// its devices send it as little as they can. Does nothing before
    /// [`Core::connect_devices`].
    pub fn set_resting(&self, resting: bool) {
        let Some(mesh) = self.link.get() else { return };
        if mesh.client.set_resting(resting) && !resting {
            let (client, mirrorer) = (mesh.client.clone(), mesh.mirrorer.clone());
            self.runtime.spawn(async move {
                client.wake_up().await;
                mirrorer.kick();
            });
        }
    }

    /// Finds out now which devices are there and what changed on them, for
    /// after a sleep or a change of network. Returns when they answered,
    /// after about 12 s at the latest.
    pub async fn look_for_devices(&self) {
        let Some(mesh) = self.link.get() else { return };
        let (client, mirrorer) = (mesh.client.clone(), mesh.mirrorer.clone());
        let look = self.runtime.spawn(async move {
            client.look_now().await;
            mirrorer.kick();
        });
        let _ = look.await;
    }

    /// This device's key from `secrets`, made on first use. Finishes a
    /// change of keys that broke off, and remembers `secrets` for the next
    /// one. `peers_file` is the one [`MeshSetup`] gets.
    pub async fn device_identity(
        &self,
        secrets: Arc<dyn aitvaras_mesh::SecretStore>,
        peers_file: &std::path::Path,
    ) -> Result<aitvaras_mesh::DeviceIdentity, CoreError> {
        let (store, peers_file) = (self.store.clone(), peers_file.to_owned());
        let keys = secrets.clone();
        // Anything left unfinished is tried again before the next pairing.
        let (identity, _) =
            rekey::blocking(move || rekey::settle(&store, secrets.as_ref(), &peers_file)).await?;
        let _ = self.device_keys.set(keys);
        Ok(identity)
    }

    /// For a device that shows a pairing link (the server): gives it a new
    /// key if it was removed, or with `new_key` in any case. That key then
    /// needs the user's OK like any new device's. Whether it did.
    pub async fn prepare_pairing(&self, new_key: bool) -> Result<bool, CoreError> {
        let _one = self.pairing.lock().await;
        self.ready_key(new_key).await
    }

    /// Waits for a pairing or change of keys under way. None starts while
    /// the guard is held, so the pairings in memory are settled.
    pub async fn pairing_settled(&self) -> impl Drop + '_ {
        self.pairing.lock().await
    }

    /// Makes sure this device's key can pair: a new one if it was removed,
    /// or with `renew` in any case (D11). Whether the key changed. The
    /// caller holds `pairing`.
    async fn ready_key(&self, renew: bool) -> Result<bool, CoreError> {
        let mesh = self.mesh_link()?;
        let me = mesh.network.local_id();
        let hex = me.to_hex();
        // Removed, as its own log says, or as another device told it while
        // it has a group: that group is out of date, and only a new key
        // comes back to the user's devices.
        let renew = renew
            || self.store.read(move |conn| {
                Ok(devices::standing(conn, &hex)? == devices::Standing::Removed
                    || accepted::is_grouped(conn, &hex)? && accepted::removed_by(conn)?.is_some())
            })?;
        let Some(secrets) = self.device_keys.get().cloned() else {
            return if renew {
                Err(CoreError::Invalid {
                    message: "This device was removed and can't make a new key.".into(),
                })
            } else {
                Ok(false)
            };
        };
        let settled = || {
            let (store, secrets) = (self.store.clone(), secrets.clone());
            let peers_file = mesh.client.peers_file().to_owned();
            rekey::blocking(move || {
                let (identity, settled) = rekey::settle(&store, secrets.as_ref(), &peers_file)?;
                settled.map(|()| identity)
            })
        };
        let identity = settled().await?;
        // Another ID here is an earlier change of keys that broke off
        // before the mesh took the new one: that one is used.
        if identity.id() == me {
            if !renew {
                return Ok(false);
            }
            rekey::replace(&self.store, secrets.clone(), mesh.network.clone(), identity).await?;
        }
        let taken = async {
            let identity = settled().await?;
            // Not a key this device changed to, but one it found in the
            // secret store: the earlier one was lost, so it starts over,
            // like at a start (`attach_mesh`).
            let (hex, role) = (identity.id().to_hex(), mesh.joiner.role);
            self.store
                .write(move |ctx| {
                    if accepted::other_key(ctx.conn(), &hex)?.is_some() {
                        ctx.start_accepting(&hex, role, &[])?;
                    }
                    Ok(())
                })
                .await?;
            mesh.network.remove(&me);
            mesh.network
                .replace_identity(identity)
                .map_err(rekey::failed)
        };
        taken.await.inspect_err(|_| mesh.drop_pairings())?;
        mesh.forget_pairings()?;
        mesh.group.send_modify(|g| g.turn += 1);
        Ok(true)
    }

    fn mesh_link(&self) -> Result<&MeshLink, CoreError> {
        self.link.get().ok_or_else(|| CoreError::Invalid {
            message: "This device isn't connected to other devices.".into(),
        })
    }

    /// Pairs with the device that showed `link` (a pasted link, D9). The
    /// app asks for the system's user check first. Whichever of the two is
    /// new may still have to wait for the user's OK on another device:
    /// [`Core::group_state`] there, [`Core::waiting_devices`] here.
    pub async fn pair(&self, link: &str) -> Result<String, CoreError> {
        let mesh = self.mesh_link()?;
        let parsed = PairingLink::parse(link.trim()).map_err(|_| CoreError::Invalid {
            message: "That isn't a pairing link.".into(),
        })?;
        let _one = self.pairing.lock().await;
        // A removed key never counts again (D11), so pairing it would look
        // like it worked and mirror nothing.
        let listener = parsed.listener.to_hex();
        let gone = listener.clone();
        if self
            .store
            .read(move |conn| devices::standing(conn, &gone))?
            == devices::Standing::Removed
        {
            return Err(CoreError::Invalid {
                message: "That device was removed, and this link is for its old key. Run \
                          `aitvarasd pair --new-key` on it and paste the new link."
                    .into(),
            });
        }
        self.ready_key(false).await?;
        let paired = match mesh.network.pair(&parsed).await {
            // Removed on another device without hearing of it: the
            // listener says so, and the link still works for a new key.
            Err(aitvaras_mesh::MeshError::Pairing(aitvaras_mesh::PairingError::Removed)) => {
                self.ready_key(true).await?;
                mesh.network.pair(&parsed).await
            }
            paired => paired,
        };
        paired.map_err(|e| CoreError::Invalid {
            message: format!("Pairing didn't work: {e}"),
        })?;
        mesh.network
            .set_addrs(parsed.listener, parsed.addrs.clone());
        mesh.client
            .keep_addrs(parsed.listener, parsed.addrs.clone())?;
        if let Err(e) = mesh.joiner.exchange(parsed.listener, true).await {
            if !mesh.network.pinned().contains(&parsed.listener) {
                // Nor does it wait there any more since an earlier pairing.
                // If that can't be stored, it goes on waiting, with the key.
                let waited = mesh.joiner.asked().await == Some(parsed.listener);
                let listener = parsed.listener.to_hex();
                let _ = self
                    .drop_key(mesh, parsed.listener, waited, move |ctx| {
                        crate::remote::join::stop_waiting_for(ctx, &listener)
                    })
                    .await;
            }
            return Err(e.for_user());
        }
        self.apply_accepted().await?;
        mesh.mirrorer.kick();
        Ok(parsed.listener.to_hex())
    }

    /// Opens a pairing window and returns the link to show (D9). The app
    /// asks for the system's user check first. Another call replaces the
    /// link. The device that uses it may still have to wait for the user's
    /// OK.
    pub async fn open_pairing(self: &Arc<Self>) -> Result<PairingOffer, CoreError> {
        let mesh = self.mesh_link()?;
        let _one = self.pairing.lock().await;
        self.ready_key(false).await?;
        let failed = |e: aitvaras_mesh::MeshError| CoreError::Invalid {
            message: format!("This device can't be paired now: {e}"),
        };
        if mesh.network.listens_on_demand() {
            mesh.network.set_listening(true).map_err(failed)?;
        }
        let mut window = mesh.network.pairing_window();
        let link = mesh.network.open_pairing().map_err(failed)?;
        if link.addrs.is_empty() {
            mesh.network.close_pairing();
            return Err(CoreError::Invalid {
                message: "This device has no network connection, so no other one can reach it."
                    .into(),
            });
        }
        mesh.show_pairing(true);
        let core = Arc::downgrade(self);
        self.runtime.spawn(async move {
            let ends = *window.borrow_and_update();
            if let Some(ends) = ends {
                tokio::select! {
                    () = tokio::time::sleep_until(ends) => {}
                    _ = window.changed() => {}
                }
            }
            let Some(core) = core.upgrade() else { return };
            let Ok(mesh) = core.mesh_link() else { return };
            let now = *window.borrow_and_update();
            // Another link is out: whoever opened that one sees to the end.
            if now.is_some() && now != ends {
                return;
            }
            mesh.network.close_pairing();
            mesh.show_pairing(false);
            let _ = core.apply_devices().await;
        });
        let left = u64::try_from(aitvaras_mesh::PAIRING_WINDOW.as_millis()).unwrap_or_default();
        Ok(PairingOffer {
            link: link.encode(),
            expires_ms: self.store.now_ms() + left,
        })
    }

    /// The link this device shows stops working.
    pub fn close_pairing(&self) {
        if let Ok(mesh) = self.mesh_link() {
            mesh.network.close_pairing();
        }
    }

    /// Whether this device belongs to the user's others or waits, and which
    /// devices wait for the user's OK.
    pub fn subscribe_group(&self, listener: Arc<dyn GroupListener>) -> Subscription {
        let Some(mesh) = self.link.get() else {
            let group = GroupView {
                state: GroupState::Alone,
                waiting: Vec::new(),
                pairing_open: false,
                asks: Vec::new(),
            };
            listener.on_patches(vec![GroupPatch::Reset { group }]);
            return Subscription::from_task(self.runtime.spawn(async {}));
        };
        crate::subscription::spawn(
            &self.runtime,
            GroupScreen {
                network: mesh.network.clone(),
                role: mesh.joiner.role,
                listener,
            },
            self.store.clone(),
            mesh.group.subscribe(),
            self.frame,
            self.metrics.clone(),
        )
    }

    /// How this device stands with the user's other devices.
    pub async fn group_state(&self) -> Result<GroupState, CoreError> {
        Ok(self.mesh_link()?.joiner.state().await?)
    }

    /// The devices that wait for the user's OK, oldest first.
    pub async fn waiting_devices(&self) -> Result<Vec<WaitingDevice>, CoreError> {
        Ok(self.mesh_link()?.joiner.waiting().await?)
    }

    /// The user said yes to a waiting device, as
    /// [`Core::waiting_devices`] showed it. Only the app calls this, after
    /// the system's user check: no tool, proposal or other device can, and
    /// a server refuses. Returns whether the device is in now.
    pub async fn approve_device(&self, device: &str, has_screen: bool) -> Result<bool, CoreError> {
        self.mesh_link()?.joiner.approve(device, has_screen).await
    }

    /// Removes a paired device for good (D11): this device stops trusting
    /// it within [`CUT_OFF_WITHIN`], whether or not that is stored by then,
    /// and every other one as soon as it hears of it.
    pub async fn unpair(&self, device: &str) -> Result<(), CoreError> {
        let id = DeviceId::from_hex(device).ok_or_else(|| CoreError::not_found("device"))?;
        let mesh = self.mesh_link()?;
        let me = mesh.network.local_id().to_hex();
        if !self.store.read(move |conn| belongs(conn, &me))? {
            // Let in while that was stored: forgetting doesn't count for a
            // device that belongs, and a removal for every device isn't
            // what the user asked for.
            if self.forget_here(&id).await? {
                return Err(CoreError::Invalid {
                    message: "This device was let in just now, so that one is still paired. \
                              Remove it again to remove it for all your devices."
                        .into(),
                });
            }
            return Ok(());
        }
        let name = mesh.joiner.own_name().await;
        // Late: whoever the user removes is out now, and hears who did it.
        // Whether that counts for every device is decided in the write.
        let cut_off = || {
            let me = mesh.network.local_id().to_hex();
            if self
                .store
                .read(move |conn| belongs(conn, &me))
                .is_ok_and(|b| !b)
            {
                mesh.network.revoke(&id);
            } else {
                mesh.network.dismiss(&id, &name);
            }
        };
        let deadline = tokio::time::Instant::now() + CUT_OFF_WITHIN;
        // Another removal may hold this for as long as its write waits.
        let _trusting = match tokio::time::timeout_at(deadline, self.trusting.lock()).await {
            Ok(trusting) => trusting,
            Err(_) => {
                cut_off();
                self.trusting.lock().await
            }
        };
        let (network, peer, by) = (mesh.network.clone(), id.to_hex(), name.clone());
        let stored = self.store.write_queued(move |ctx| {
            // Read in the write: this device may have been removed
            // since. Then it only forgets, like above.
            let me = network.local_id().to_hex();
            if belongs(ctx.conn(), &me)? {
                network.dismiss(&id, &by);
                record_removal(ctx, &peer, Some(&me))
            } else {
                network.revoke(&id);
                ctx.set_forgotten(&peer, true)?;
                crate::remote::join::stop_waiting_for(ctx, &peer)
            }
        });
        let stored = match stored {
            Ok(stored) => {
                tokio::pin!(stored);
                match tokio::time::timeout_at(deadline, &mut stored).await {
                    Ok(stored) => stored,
                    // Also after a late lock: a round may have trusted it
                    // again until this had it.
                    Err(_) => {
                        cut_off();
                        stored.await
                    }
                }
            }
            Err(e) => Err(e),
        };
        if stored.is_err() {
            // A storage failure can't keep it trusted.
            mesh.network.dismiss(&id, &name);
        }
        let forgotten = mesh.forget(&id);
        stored?;
        forgotten
    }

    /// Stop Waiting: this device no longer waits for the user's OK. It
    /// forgets the devices it paired with on itself only, and records no
    /// removal, so the user's devices never hear of it; it can pair again.
    /// Refused unless it waits.
    pub async fn stop_waiting(&self) -> Result<(), CoreError> {
        let _one = self.pairing.lock().await;
        let mesh = self.mesh_link()?;
        let Some(on) = mesh.joiner.asked().await else {
            return Err(CoreError::Invalid {
                message: "This device isn't waiting for an OK.".into(),
            });
        };
        let (me, its) = (mesh.network.local_id().to_hex(), on.to_hex());
        let (member, same_group) = self.store.read(move |conn| {
            let paired = devices::standing(conn, &its)? == devices::Standing::Paired;
            Ok((belongs(conn, &me)?, paired))
        })?;
        if member && !same_group {
            // In a group through another device by now: the one it waited
            // for is none of that group, nor are others of its group that it
            // paired with, and their keys would let them in. Those that wait
            // for a yes in this device's own group stay.
            let known = [mesh.network.pinned(), mesh.network.waiting()].concat();
            let mut forget = self.store.read(move |conn| {
                let asking = accepted::waiting(conn)?;
                let mut strangers = Vec::new();
                for device in known {
                    let hex = device.to_hex();
                    if devices::standing(conn, &hex)? == devices::Standing::Unknown
                        && !asking.iter().any(|w| w.mesh_id == hex)
                    {
                        strangers.push(device);
                    }
                }
                Ok(strangers)
            })?;
            // The one it waits for last: until all are gone it goes on
            // waiting, and the user can stop that again.
            forget.sort_unstable();
            forget.dedup();
            forget.retain(|device| *device != on);
            forget.push(on);
            for device in forget {
                self.forget_here(&device).await?;
            }
            return Ok(());
        }
        if member {
            // It belongs with that device anyway, so only the waiting ends.
            let on = on.to_hex();
            self.store
                .write(move |ctx| crate::remote::join::stop_waiting_for(ctx, &on))
                .await?;
            return Ok(());
        }
        // One that doesn't belong yet knows only the devices it paired
        // with, trusted or let in to wait: all of them go, or another one's
        // answer makes it wait again, whichever links it pasted.
        // The one it waits for goes last, as above.
        let mut forget = [mesh.network.pinned(), mesh.network.waiting()].concat();
        forget.sort_unstable();
        forget.dedup();
        forget.retain(|device| *device != on);
        forget.push(on);
        let mut let_in = false;
        for device in forget {
            let_in |= self.forget_here(&device).await?;
        }
        if let_in {
            return Err(CoreError::Invalid {
                message: "This device was let in just now, so it doesn't wait any more.".into(),
            });
        }
        Ok(())
    }

    /// For a device that doesn't belong to the user's devices, yet or any
    /// more: forgets `id` on this one only. A removal in its log would reach
    /// the others once it's let in, and it was never this device's to make;
    /// the key may be paired again later. When that can't be stored, nothing
    /// changes. Whether this device belongs by now.
    async fn forget_here(&self, id: &DeviceId) -> Result<bool, CoreError> {
        let mesh = self.mesh_link()?;
        let _trusting = self.trusting.lock().await;
        let waited = mesh.network.waiting().contains(id);
        let (me, peer) = (mesh.network.local_id().to_hex(), id.to_hex());
        let belongs = self
            .drop_key(mesh, *id, waited, move |ctx| {
                ctx.set_forgotten(&peer, true)?;
                crate::remote::join::stop_waiting_for(ctx, &peer)?;
                belongs(ctx.conn(), &me)
            })
            .await?;
        mesh.forget(id)?;
        Ok(belongs)
    }

    /// Drops `id`'s key and stores what that means with `write`. When that
    /// can't be stored, the key of a device this one `waited` for comes
    /// back, also when this call is dropped meanwhile. (A trusted one is
    /// trusted again in the next round.)
    async fn drop_key<T: Send + 'static>(
        &self,
        mesh: &MeshLink,
        id: DeviceId,
        waited: bool,
        write: impl FnOnce(&mut aitvaras_store::WriteCtx<'_>) -> Result<T, aitvaras_store::StoreError>
        + Send
        + 'static,
    ) -> Result<T, aitvaras_store::StoreError> {
        // Before the write is even queued: an answer from it that is stored
        // first joins nothing (`Joiner::absorb`).
        mesh.network.revoke(&id);
        let stored = self.store.write_queued(write);
        let network = mesh.network.clone();
        let stored = self.runtime.spawn(async move {
            let stored = match stored {
                Ok(stored) => stored.await,
                Err(e) => Err(e),
            };
            if stored.is_err() && waited {
                network.wait(id);
            }
            stored
        });
        stored
            .await
            .map_err(|_| aitvaras_store::StoreError::Closed)?
    }

    /// The paired devices and how they're reached.
    pub fn subscribe_devices(&self, listener: Arc<dyn DevicesListener>) -> Subscription {
        let Some(mesh) = self.link.get() else {
            listener.on_patches(vec![DevicesPatch::Reset { devices: vec![] }]);
            return Subscription::from_task(self.runtime.spawn(async {}));
        };
        let rows = mesh.client.devices();
        Subscription::from_task(self.runtime.spawn(supervised(move || {
            let (mut rows, listener) = (rows.clone(), listener.clone());
            async move {
                loop {
                    let devices = with_routes(rows.borrow_and_update().clone());
                    listener.on_patches(vec![DevicesPatch::Reset { devices }]);
                    if rows.changed().await.is_err() {
                        return;
                    }
                }
            }
        })))
    }

    /// Another device's screens and actions.
    pub fn on(self: &Arc<Self>, device: &str) -> Result<RemoteDevice, CoreError> {
        let mesh = self.mesh_link()?;
        let id = DeviceId::from_hex(device).ok_or_else(|| CoreError::not_found("device"))?;
        if !mesh.client.paired().contains(&id) {
            return Err(CoreError::not_found("device"));
        }
        Ok(RemoteDevice {
            core: Arc::downgrade(self),
            client: mesh.client.clone(),
            device: id,
            runtime: self.runtime.clone(),
        })
    }

    /// Lists folders on this device (the folder picker).
    pub async fn list_folder(
        &self,
        path: Option<String>,
        hidden: bool,
    ) -> Result<FolderListing, CoreError> {
        folders::list(path, hidden, self.home.clone()).await
    }

    /// Creates `~/Aitvaras/Projects/<name>` here and makes it the project's
    /// folder on this device: a change, so it passes the policy.
    pub async fn create_project_folder(
        &self,
        project: &str,
        requested_by: &DeviceId,
    ) -> Result<(), CoreError> {
        let project = project_id(project)?;
        let input = serde_json::json!({ "project": project });
        self.folder_call(CREATE_FOLDER_TOOL, input, project, requested_by)
            .await?;
        self.keeper.set_up(project, Some(*requested_by)).await
    }

    /// Sets (or removes) the project's folder here for another device: a
    /// change, so it passes the policy and is logged (D14).
    pub async fn set_project_folder_for(
        &self,
        project: &str,
        folder: Option<String>,
        requested_by: &DeviceId,
    ) -> Result<(), CoreError> {
        let project = project_id(project)?;
        let input = serde_json::json!({ "project": project, "folder": folder });
        self.folder_call(SET_FOLDER_TOOL, input, project, requested_by)
            .await?;
        self.keeper.set_up(project, Some(*requested_by)).await
    }

    async fn folder_call(
        &self,
        tool: &str,
        input: serde_json::Value,
        project: aitvaras_model::ProjectId,
        requested_by: &DeviceId,
    ) -> Result<(), CoreError> {
        self.user_call(tool, input, Some(project), Some(requested_by))
            .await
    }

    /// Asks for a login: a `confirmable` call, so a card waits here; the
    /// CLI starts once a paired device approves it.
    pub(crate) async fn ask_login(
        &self,
        owner: String,
        cli: SignInCli,
        account: Option<String>,
    ) -> Result<LoginRequest, CoreError> {
        let store = self.store.clone();
        let reader = store.clone();
        let wanted = account.clone();
        let account = match wanted {
            None => None,
            Some(id) => Some(
                tokio::task::spawn_blocking(move || {
                    reader.read(|conn| crate::accounts::for_sign_in(conn, cli, &id))
                })
                .await
                .map_err(|error| CoreError::from(Caught::from(error)))??
                .ok_or_else(|| CoreError::not_found("account"))?,
            ),
        };
        let invocation = InvocationId::new(store.ids().as_ref());
        let login = invocation.to_string();
        {
            // Under the lock `idle` looks with: it never sees the sign-in
            // without its owner.
            let mut owners = self
                .sign_in_owners
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            self.logins
                .request(cli, account.clone(), owner.clone(), login.clone())?;
            owners.insert(owner.clone());
        }
        let call = ToolCall {
            tool: LOGIN_TOOL.to_owned(),
            input: serde_json::json!({
                "cli": cli,
                "login": login,
                "account": account.map(|account| account.id),
            }),
            project: None,
            provenance: Provenance {
                input: Some(format!(
                    "request from device {}",
                    owner.chars().take(12).collect::<String>()
                )),
                trigger: Trigger::User,
                ..Provenance::default()
            },
            // The executing peer picks the mode: a sign-in always asks.
            chat_mode: false,
            mode: Mode::Ask,
        };
        let mut changes = store.subscribe();
        let engine = self.engine.clone();
        let logins = self.logins.clone();
        let id = login.clone();
        let task = tokio::spawn(async move {
            let result = engine.invoke(invocation, call).await;
            match &result {
                Ok(aitvaras_policy::CallResult::Succeeded(_)) => {}
                Ok(other) => logins.declined(&id, other.message_for_agent()),
                Err(e) => logins.declined(&id, e.to_string()),
            }
            result
        });
        let deadline = tokio::time::Instant::now() + LOGIN_CARD_WAIT;
        loop {
            let reader = store.clone();
            let card = tokio::task::spawn_blocking(move || {
                reader.read(|conn| aitvaras_store::approvals::by_invocation(conn, invocation))
            })
            .await
            .map_err(|error| CoreError::from(Caught::from(error)))??;
            if let Some(card) = card {
                return Ok(LoginRequest {
                    login,
                    card: card.id.to_string(),
                });
            }
            if task.is_finished() {
                return Err(CoreError::Invalid {
                    message: "The sign-in couldn't be asked for.".into(),
                });
            }
            match tokio::time::timeout_at(deadline, changes.recv()).await {
                Ok(Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {}
                _ => {
                    return Err(CoreError::Invalid {
                        message: "The sign-in couldn't be asked for.".into(),
                    });
                }
            }
        }
    }

    /// This device's own copies of the agent CLIs (D37); empty where it
    /// keeps none. With `look`, their source is asked for its newest
    /// versions first, at most once a day.
    pub async fn agent_copies(&self, look: bool) -> Vec<AgentCopy> {
        match &self.updates {
            Some(updates) => updates.list(look).await,
            None => Vec::new(),
        }
    }

    /// Changes whenever a state of [`Core::agent_copies`] does.
    pub(crate) fn copies_changed(&self) -> Option<watch::Receiver<u64>> {
        Some(self.updates.as_ref()?.copies().watch())
    }

    /// Asks for an update of `agent`'s own copy: a call that always asks,
    /// so a card waits here, and the update runs once a paired device
    /// approves it. Answers with the card.
    pub(crate) async fn ask_update(
        &self,
        owner: String,
        agent: ChatAgent,
        to: UpdateTo,
    ) -> Result<String, CoreError> {
        let cli = crate::updates::cli_of(agent).ok_or_else(|| CoreError::Invalid {
            message: "Aitvaras keeps no copy of its own for this agent.".into(),
        })?;
        let store = self.store.clone();
        // One card is enough, whoever asked first.
        let reader = store.clone();
        let waiting = tokio::task::spawn_blocking(move || reader.read(crate::programs::waiting))
            .await
            .map_err(|error| CoreError::from(Caught::from(error)))??;
        if let Some((.., card)) = waiting
            .into_iter()
            .find(|(of, wants, _)| (*of, *wants) == (agent, to))
        {
            return Ok(card);
        }
        let invocation = InvocationId::new(store.ids().as_ref());
        let call = ToolCall {
            tool: UPDATE_TOOL.to_owned(),
            input: crate::updates::input(cli, to),
            project: None,
            provenance: Provenance {
                input: Some(format!(
                    "request from device {}",
                    owner.chars().take(12).collect::<String>()
                )),
                trigger: Trigger::User,
                ..Provenance::default()
            },
            chat_mode: false,
            mode: Mode::Ask,
        };
        let mut changes = store.subscribe();
        let engine = self.engine.clone();
        let task = tokio::spawn(async move { engine.invoke(invocation, call).await });
        let failed = || CoreError::Invalid {
            message: "The update couldn't be asked for.".into(),
        };
        let deadline = tokio::time::Instant::now() + LOGIN_CARD_WAIT;
        loop {
            let reader = store.clone();
            let card = tokio::task::spawn_blocking(move || {
                reader.read(|conn| aitvaras_store::approvals::by_invocation(conn, invocation))
            })
            .await
            .map_err(|error| CoreError::from(Caught::from(error)))??;
            if let Some(card) = card {
                return Ok(card.id.to_string());
            }
            if task.is_finished() {
                return Err(failed());
            }
            match tokio::time::timeout_at(deadline, changes.recv()).await {
                Ok(Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {}
                _ => return Err(failed()),
            }
        }
    }

    /// Updates `agent`'s own copy on this device, or goes back, for the
    /// user at this device: asking is their click here, so it answers its
    /// own card. Answers once the update has started;
    /// [`Core::agent_copies`] says how it goes on.
    pub async fn update_agent(
        self: &Arc<Self>,
        agent: ChatAgent,
        to: UpdateTo,
    ) -> Result<(), CoreError> {
        let card = self.ask_update(self.store.device_hex(), agent, to).await?;
        self.approve(&card, false).await
    }

    /// Signs an account of this device in, for the user at this device:
    /// asking is their click on the executing device, so it answers its own
    /// card. The link still opens only on another click.
    pub async fn start_login(
        self: &Arc<Self>,
        cli: SignInCli,
        account: Option<String>,
    ) -> Result<String, CoreError> {
        let request = self
            .ask_login(self.store.device_hex(), cli, account)
            .await?;
        self.approve(&request.card, false).await?;
        Ok(request.login)
    }

    /// Types the code the provider's page showed into this device's login.
    pub async fn paste_login_code(&self, login: &str, code: &str) -> Result<(), CoreError> {
        self.logins
            .paste(login, &self.store.device_hex(), code)
            .await
    }

    pub async fn cancel_login(&self, login: &str) -> Result<(), CoreError> {
        self.logins.cancel(login, &self.store.device_hex()).await
    }

    /// Asks the CLIs again after a check that couldn't tell, and for the
    /// models they couldn't list. The rows show the answer.
    pub fn retry_sign_in_check(&self) {
        self.logins.retry(&self.runtime);
        let store = self.store.clone();
        self.runtime.spawn(async move {
            // Wakes the task that reads the lists.
            let _ = store.write(aitvaras_store::agent_models::try_again).await;
        });
    }

    /// This device's accounts, with each sign-in asked for now. A CLI that
    /// doesn't answer `within` this time shows its last known state.
    pub async fn check_accounts(
        &self,
        within: Duration,
    ) -> Result<Vec<crate::AgentAccount>, CoreError> {
        let _ = tokio::time::timeout(within, self.logins.refresh(true)).await;
        let (store, logins) = (self.store.clone(), self.logins.clone());
        Ok(tokio::task::spawn_blocking(move || {
            store.read(|conn| crate::accounts::load(conn, &logins))
        })
        .await
        .map_err(|error| CoreError::from(Caught::from(error)))??)
    }

    /// This device's agents, their accounts and its own sign-ins.
    pub fn subscribe_agents(&self, listener: Arc<dyn AgentsListener>) -> Subscription {
        let (store, logins) = (self.store.clone(), self.logins.clone());
        let owner = self.store.device_hex();
        let updates = self.updates.clone();
        Subscription::from_task(self.runtime.spawn(supervised(move || {
            let (store, logins, owner) = (store.clone(), logins.clone(), owner.clone());
            let (listener, updates) = (listener.clone(), updates.clone());
            async move {
                let mut changed = logins.watch();
                let mut stored = store.subscribe();
                let mut copies = updates.as_ref().map(|updates| updates.copies().watch());
                let refresh = logins.clone();
                // Ends with this task: it waits in the same select.
                let checking = async move {
                    loop {
                        refresh.refresh(false).await;
                        tokio::time::sleep(Duration::from_secs(60)).await;
                    }
                };
                tokio::pin!(checking);
                let mut last: Option<AgentsView> = None;
                loop {
                    let (reader, states) = (store.clone(), logins.clone());
                    let read = tokio::task::spawn_blocking(move || {
                        reader.read(|conn| {
                            Ok((
                                crate::accounts::load(conn, &states)?,
                                crate::programs::waiting(conn)?,
                            ))
                        })
                    })
                    .await
                    .ok()
                    .and_then(Result::ok);
                    if let Some((accounts, cards)) = read {
                        let clis = logins.clis();
                        let own = match &updates {
                            Some(updates) => updates.list(false).await,
                            None => Vec::new(),
                        };
                        let view = AgentsView {
                            programs: crate::programs::rows(&accounts, &clis, &own, &cards),
                            accounts,
                            clis,
                            logins: logins.rows_for(&owner),
                            pi: Some(crate::accounts::BundledPi::here()),
                        };
                        if last.as_ref() != Some(&view) {
                            listener.on_agents(view.clone());
                            last = Some(view);
                        }
                    }
                    tokio::select! {
                        r = changed.changed() => if r.is_err() { return },
                        () = crate::remote::host::agents_or_cards_changed(&mut stored) => {}
                        () = crate::updates::changed(&mut copies) => {}
                        () = &mut checking => {}
                    }
                }
            }
        })))
    }

    /// The model servers as they last answered, asked again if that is more
    /// than a few seconds ago.
    pub(crate) fn model_servers(&self) -> &Arc<aitvaras_models::ModelServers> {
        &self.model_servers
    }

    /// This device's model servers with their models. They are asked again
    /// every few seconds while someone looks, and not otherwise.
    pub fn subscribe_model_servers(&self, listener: Arc<dyn ModelServersListener>) -> Subscription {
        let (store, servers) = (self.store.clone(), self.model_servers.clone());
        Subscription::from_task(self.runtime.spawn(supervised(move || {
            let (store, servers, listener) = (store.clone(), servers.clone(), listener.clone());
            async move {
                let mut answers = servers.watch();
                let mut stored = store.subscribe();
                // A new server is asked at once; ends with this task.
                let again = tokio::sync::Notify::new();
                let asking = async {
                    loop {
                        let _ = servers.refresh(true).await;
                        tokio::select! {
                            () = tokio::time::sleep(MODEL_SERVERS_REFRESH) => {}
                            () = again.notified() => {}
                        }
                    }
                };
                tokio::pin!(asking);
                let mut last: Option<Vec<ModelServerRow>> = None;
                loop {
                    answers.mark_unchanged();
                    if let Ok(listed) = servers.list().await {
                        let rows: Vec<_> =
                            listed.into_iter().map(crate::model_servers::row).collect();
                        if last.as_ref() != Some(&rows) {
                            listener.on_model_servers(rows.clone());
                            last = Some(rows);
                        }
                    }
                    tokio::select! {
                        r = answers.changed() => if r.is_err() { return },
                        () = model_servers_changed(&mut stored) => again.notify_one(),
                        () = &mut asking => {}
                    }
                }
            }
        })))
    }

    /// Adds a server the user entered; its host and port stand in for an
    /// empty name. Agents don't call this: their changes are proposals (D16).
    pub async fn add_model_server(
        &self,
        name: &str,
        address: &str,
        requested_by: Option<&DeviceId>,
    ) -> Result<(), CoreError> {
        // Read before anything is logged: a login or a key somebody typed
        // into it isn't part of an address.
        let address =
            aitvaras_model::model_server::ServerAddress::parse(address).map_err(|error| {
                CoreError::Invalid {
                    message: error.to_string(),
                }
            })?;
        self.change_model_servers(
            crate::model_servers::Change::Add {
                name: name.to_owned(),
                address: address.to_string(),
            },
            requested_by,
        )
        .await
    }

    pub async fn remove_model_server(
        &self,
        server: &str,
        requested_by: Option<&DeviceId>,
    ) -> Result<(), CoreError> {
        let (server, name) = self.model_server(server).await?;
        self.change_model_servers(
            crate::model_servers::Change::Remove { server, name },
            requested_by,
        )
        .await
    }

    /// The user says that this server is their own machine and passes
    /// nothing on. The app calls this for the user's tap only, with the
    /// row's `confirmable`: if the server is another one by now, or in
    /// another network, it is refused.
    pub async fn confirm_model_server(
        &self,
        server: &str,
        shown: &str,
        requested_by: Option<&DeviceId>,
    ) -> Result<(), CoreError> {
        let (server, name) = self.model_server(server).await?;
        self.change_model_servers(
            crate::model_servers::Change::Confirm {
                server,
                name,
                shown: shown.to_owned(),
            },
            requested_by,
        )
        .await
    }

    /// Takes the user's word for a server back.
    pub async fn unconfirm_model_server(
        &self,
        server: &str,
        requested_by: Option<&DeviceId>,
    ) -> Result<(), CoreError> {
        let (server, name) = self.model_server(server).await?;
        self.change_model_servers(
            crate::model_servers::Change::TakeBack { server, name },
            requested_by,
        )
        .await
    }

    async fn model_server(&self, server: &str) -> Result<(uuid::Uuid, String), CoreError> {
        let missing = || CoreError::not_found("model server");
        let id = uuid::Uuid::parse_str(server).map_err(|_| missing())?;
        let store = self.store.clone();
        let found = tokio::task::spawn_blocking(move || {
            store.read(|conn| aitvaras_store::model_servers::get(conn, id))
        })
        .await
        .map_err(|error| CoreError::from(Caught::from(error)))??;
        Ok((id, found.ok_or_else(missing)?.name))
    }

    async fn change_model_servers(
        &self,
        change: crate::model_servers::Change,
        requested_by: Option<&DeviceId>,
    ) -> Result<(), CoreError> {
        let input = serde_json::to_value(change).map_err(|error| CoreError::Invalid {
            message: error.to_string(),
        })?;
        self.user_call(
            crate::model_servers::MODEL_SERVERS_TOOL,
            input,
            None,
            requested_by,
        )
        .await
    }

    /// The search service of this device, as its page shows it.
    pub(crate) async fn web_search(&self) -> Result<crate::WebSearchView, CoreError> {
        let (store, search) = (self.store.clone(), self.search_service.search.clone());
        tokio::task::spawn_blocking(move || crate::web_search::view(&store, &search))
            .await
            .map_err(|error| CoreError::from(Caught::from(error)))?
    }

    /// This device's search service, now and whenever it changes.
    pub fn subscribe_web_search(
        self: &Arc<Self>,
        listener: Arc<dyn crate::WebSearchListener>,
    ) -> Subscription {
        let core = Arc::downgrade(self);
        Subscription::from_task(self.runtime.spawn(supervised(move || {
            let (core, listener) = (core.clone(), listener.clone());
            async move {
                let Some(mut changes) = core.upgrade().map(|core| core.store.subscribe()) else {
                    return;
                };
                let mut last = None;
                loop {
                    let Some(core) = core.upgrade() else { return };
                    if let Ok(view) = core.web_search().await
                        && last.as_ref() != Some(&view)
                    {
                        listener.on_web_search(view.clone());
                        last = Some(view);
                    }
                    drop(core);
                    web_search_changed(&mut changes).await;
                }
            }
        })))
    }

    /// Sets this device's search service up, after one search with it. The
    /// key goes into the device's secret store and nowhere else.
    pub async fn set_web_search(
        &self,
        input: crate::WebSearchInput,
        requested_by: Option<&DeviceId>,
    ) -> Result<(), CoreError> {
        let id = self.store.ids().new_uuid();
        let mut call = self.search_service.checked(id, input).await?;
        let input = std::mem::take(&mut call.input);
        self.user_call(
            crate::web_search::WEB_SEARCH_SERVICE_TOOL,
            input,
            None,
            requested_by,
        )
        .await
    }

    /// Removes the service and its key.
    pub async fn remove_web_search(
        &self,
        requested_by: Option<&DeviceId>,
    ) -> Result<(), CoreError> {
        self.user_call(
            crate::web_search::WEB_SEARCH_SERVICE_TOOL,
            crate::web_search::SearchServiceTool::removal(),
            None,
            requested_by,
        )
        .await
    }

    /// Lets one of the user's devices use this one, or no longer (D35).
    /// The app asks for the system's user check first. `requested_by`: the
    /// device where the user did it, if another.
    pub async fn set_device_access(
        &self,
        device: &str,
        allowed: bool,
        requested_by: Option<&DeviceId>,
    ) -> Result<(), CoreError> {
        self.change_access(device, allowed, None, requested_by)
            .await
    }

    /// The name of one of the user's devices, for the log.
    async fn device_called(&self, id: &DeviceId) -> Result<String, CoreError> {
        let (hex, store) = (id.to_hex(), self.store.clone());
        let device =
            tokio::task::spawn_blocking(move || store.read(|conn| accepted::accepted(conn, &hex)))
                .await
                .map_err(|error| CoreError::from(Caught::from(error)))??;
        Ok(crate::access::plain_name(
            &device.map(|device| device.name).unwrap_or_default(),
        ))
    }

    /// `device` asks the user to let it use this one (#624). Shows them a
    /// card where they can say yes, and gives nothing. Asking again while
    /// it waits does nothing, so a device can't fill the log either.
    pub(crate) async fn ask_access(&self, device: &DeviceId) -> Result<(), CoreError> {
        let (hex, store) = (device.to_hex(), self.store.clone());
        let before = tokio::task::spawn_blocking(move || {
            let now = store.now_ms();
            store.read(|conn| {
                Ok((
                    aitvaras_store::access::may_use(conn, &hex)?,
                    aitvaras_store::access::ask(conn, &hex, now)?,
                ))
            })
        })
        .await
        .map_err(|error| CoreError::from(Caught::from(error)))??;
        match before {
            (true, _) | (_, Some(aitvaras_store::access::Ask::Waits { .. })) => return Ok(()),
            (_, Some(aitvaras_store::access::Ask::TurnedDown)) => {
                return Err(CoreError::Invalid {
                    message: format!(
                        "This can't be done here: {}.",
                        aitvaras_store::access::TURNED_DOWN
                    ),
                });
            }
            _ => {}
        }
        let input = serde_json::to_value(crate::access::Input {
            device: device.to_hex(),
            name: self.device_called(device).await?,
            allowed: false,
            me: self.mesh_link()?.network.local_id().to_hex(),
            by: Some(device.to_hex()),
            asked_ms: None,
            asks: true,
        })
        .map_err(|error| CoreError::Invalid {
            message: error.to_string(),
        })?;
        self.user_call(crate::access::ACCESS_TOOL, input, None, Some(device))
            .await
    }

    /// [`Core::set_device_access`]; with `asked_ms` it answers the request
    /// made then, and is refused once that one no longer waits.
    pub async fn change_access(
        &self,
        device: &str,
        allowed: bool,
        asked_ms: Option<u64>,
        requested_by: Option<&DeviceId>,
    ) -> Result<(), CoreError> {
        let id = DeviceId::from_hex(device).ok_or_else(|| CoreError::not_found("device"))?;
        let mesh = self.mesh_link()?;
        let input = serde_json::to_value(crate::access::Input {
            device: id.to_hex(),
            name: self.device_called(&id).await?,
            allowed,
            me: mesh.network.local_id().to_hex(),
            by: requested_by.map(DeviceId::to_hex),
            asked_ms,
            asks: false,
        })
        .map_err(|error| CoreError::Invalid {
            message: error.to_string(),
        })?;
        self.user_call(crate::access::ACCESS_TOOL, input, None, requested_by)
            .await?;
        if !allowed && let Some(host) = &mesh.host {
            // What it watches here ends now, not at its next request.
            host.forget_use(&id).await;
        }
        // It asks for its status again and learns it.
        let client = mesh.client.clone();
        self.runtime.spawn(async move { client.hint(id).await });
        Ok(())
    }

    /// The other devices and whether they may use this one.
    pub async fn device_access(&self) -> Result<Vec<crate::AccessRow>, CoreError> {
        let me = self.mesh_link()?.network.local_id().to_hex();
        let store = self.store.clone();
        Ok(tokio::task::spawn_blocking(move || {
            let now = store.now_ms();
            store.read(|conn| crate::access::rows(conn, &me, None, now))
        })
        .await
        .map_err(|error| CoreError::from(Caught::from(error)))??)
    }

    /// Adds an account of `agent` on this device; the first one is the
    /// agent itself. `requested_by`: the device that asked, if another.
    pub async fn add_agent(
        &self,
        agent: ChatAgent,
        name: &str,
        requested_by: Option<&DeviceId>,
    ) -> Result<(), CoreError> {
        let change = crate::accounts::Change::Add {
            agent,
            name: name.to_owned(),
        };
        self.change_accounts(change, requested_by).await.map(drop)
    }

    pub async fn rename_agent(
        &self,
        account: &str,
        name: &str,
        requested_by: Option<&DeviceId>,
    ) -> Result<(), CoreError> {
        let change = crate::accounts::Change::Rename {
            title: self.account_title(account).await?,
            account: account.to_owned(),
            name: name.to_owned(),
        };
        self.change_accounts(change, requested_by).await.map(drop)
    }

    /// Takes an account out of use and signs it out. Its chats stay
    /// readable. Refused while a turn runs on it. An error too when it was
    /// removed but its sign-in is still there: the user has to know.
    pub async fn remove_agent(
        &self,
        account: &str,
        requested_by: Option<&DeviceId>,
    ) -> Result<(), CoreError> {
        let change = crate::accounts::Change::Remove {
            title: self.account_title(account).await?,
            account: account.to_owned(),
        };
        match self.change_accounts(change, requested_by).await?.detail {
            Some(message) => Err(CoreError::Invalid { message }),
            None => Ok(()),
        }
    }

    async fn account_title(&self, account: &str) -> Result<String, CoreError> {
        let backend = aitvaras_chat::Backend::parse(account)
            .ok_or_else(|| CoreError::not_found("account"))?;
        let store = self.store.clone();
        Ok(tokio::task::spawn_blocking(move || {
            store.read(|conn| aitvaras_chat::backend_title(conn, &backend))
        })
        .await
        .map_err(|error| CoreError::from(Caught::from(error)))??)
    }

    async fn change_accounts(
        &self,
        change: crate::accounts::Change,
        requested_by: Option<&DeviceId>,
    ) -> Result<ToolOutput, CoreError> {
        let input = serde_json::to_value(change).map_err(|error| CoreError::Invalid {
            message: error.to_string(),
        })?;
        let tool = crate::accounts::ACCOUNTS_TOOL;
        self.user_call_output(tool, input, None, requested_by, None)
            .await
    }

    /// Runs a tool the user asked for, here or from another device
    /// (`requested_by`), through this device's policy: logged, and asking
    /// only if its risk needs it in Auto.
    async fn user_call(
        &self,
        tool: &str,
        input: serde_json::Value,
        project: Option<aitvaras_model::ProjectId>,
        requested_by: Option<&DeviceId>,
    ) -> Result<(), CoreError> {
        self.user_call_with_context(tool, input, project, requested_by, None)
            .await
    }

    async fn user_call_with_context(
        &self,
        tool: &str,
        input: serde_json::Value,
        project: Option<aitvaras_model::ProjectId>,
        requested_by: Option<&DeviceId>,
        chat: Option<(ChatId, Option<uuid::Uuid>)>,
    ) -> Result<(), CoreError> {
        self.user_call_output(tool, input, project, requested_by, chat)
            .await
            .map(drop)
    }

    async fn user_call_output(
        &self,
        tool: &str,
        input: serde_json::Value,
        project: Option<aitvaras_model::ProjectId>,
        requested_by: Option<&DeviceId>,
        chat: Option<(ChatId, Option<uuid::Uuid>)>,
    ) -> Result<ToolOutput, CoreError> {
        let id = InvocationId::new(self.store.ids().as_ref());
        let mut reference = requested_by.map(asked_by);
        if let Some((_, Some(id))) = chat {
            reference = Some(match reference {
                Some(peer) => format!("{peer}, message {id}"),
                None => format!("message {id}"),
            });
        }
        let call = ToolCall {
            tool: tool.to_owned(),
            input,
            project,
            provenance: Provenance {
                chat: chat.map(|(chat, _)| chat),
                input: reference,
                trigger: Trigger::User,
                ..Provenance::default()
            },
            chat_mode: false,
            mode: Mode::Auto,
        };
        match self.engine.invoke(id, call).await {
            Ok(aitvaras_policy::CallResult::Succeeded(output)) => Ok(output),
            Ok(other) => Err(CoreError::Invalid {
                message: other.message_for_agent(),
            }),
            Err(e) => Err(CoreError::Invalid {
                message: e.to_string(),
            }),
        }
    }

    /// The application calls this after a user clicks Approve or Reject.
    /// No gateway tool exposes this action.
    pub async fn decide_proposal(
        self: &Arc<Self>,
        id: &str,
        revision: u32,
        approve: bool,
        credentials: Vec<crate::proposals::ProposalCredential>,
    ) -> Result<(), CoreError> {
        self.decide_proposal_for(id, revision, approve, credentials, None)
            .await
    }

    pub(crate) async fn decide_proposal_for(
        self: &Arc<Self>,
        id: &str,
        revision: u32,
        approve: bool,
        credentials: Vec<crate::proposals::ProposalCredential>,
        requested_by: Option<&DeviceId>,
    ) -> Result<(), CoreError> {
        if approve {
            // Before the approval is spent.
            self.approved_starts(id, true).await?;
            self.approved_skills(id, true).await?;
        }
        let device = requested_by.map(|device| device.to_hex().chars().take(12).collect());
        let choice =
            crate::proposals::UserDecision::new(id, revision, approve, credentials, device)?;
        crate::proposals::decide(&self.store, &self.engine, self.mcp_secrets.clone(), choice)
            .await?;
        if approve {
            self.approved_skills(id, false).await?;
            self.approved_starts(id, false).await?;
        }
        if approve && let Some(gateway) = self.gateway.clone() {
            let core = self.clone();
            let id = id.to_owned();
            self.runtime.spawn(async move {
                if let Ok(proposal) = core.load_proposal(&id).await {
                    // A slow server does not hold up the approval response.
                    for server in &proposal.servers {
                        let _ = core
                            .check_proposed(gateway.clone(), proposal.id, server.id)
                            .await;
                    }
                }
            });
        }
        Ok(())
    }

    /// Writes the skills of a proposal the user just approved, or with
    /// `check` only says whether that can work.
    async fn approved_skills(&self, id: &str, check: bool) -> Result<(), CoreError> {
        let proposal = self.load_proposal(id).await?;
        crate::remote::attachments::on_disk(move || {
            crate::proposals::write_skills(&proposal, check)
        })
        .await
    }

    /// Starts the chats of a proposal the user just approved, each with the
    /// message its card showed and its project's defaults for new chats.
    /// Only the decision that approved it gets here, so none starts twice.
    /// With `check` it only says whether they may start: the message is text
    /// of the chat that proposed it (local-models.md, "Restricted chats").
    async fn approved_starts(&self, id: &str, check: bool) -> Result<(), CoreError> {
        use aitvaras_store::proposals::ChangeRequest;
        use aitvaras_store::restricted::{self, Mark};
        let proposal = self.load_proposal(id).await?;
        let source = proposal.provenance.chat;
        for request in proposal.requests {
            let ChangeRequest::StartChat { project, message } = request else {
                continue;
            };
            let project = project.to_string();
            let defaults = self.new_chat_defaults(&project).await?;
            let account = defaults.account.unwrap_or(defaults.agent);
            let backend = aitvaras_chat::Backend::parse(&account)
                .ok_or_else(|| CoreError::not_found("agent"))?;
            // Unknown, such as for a chat that is gone, counts as restricted.
            let mark = self
                .read_blocking(move |conn| match source {
                    Some(chat) => restricted::mark(conn, chat),
                    None => Ok(Mark::UNKNOWN),
                })
                .await
                .unwrap_or(Mark::UNKNOWN);
            let options = aitvaras_chat::StartOptions {
                // Never the project's last Full access: the user chooses
                // that chat by chat (D14).
                mode: Some(match defaults.mode {
                    ChatMode::Ask => aitvaras_model::Mode::Ask,
                    _ => aitvaras_model::Mode::Auto,
                }),
                mark,
                ..Default::default()
            };
            let project = project_id(&project)?;
            if check {
                if mark.restricted {
                    let may = self.chats.may_start(project, &backend, &options).await;
                    may.map_err(|error| CoreError::Invalid {
                        message: error.to_string(),
                    })?;
                }
                continue;
            }
            self.chats
                .start_chat_with(project, backend, &message, options)
                .await
                .map_err(|error| CoreError::Invalid {
                    message: format!("Approved, but the new chat didn't start: {error}"),
                })?;
        }
        Ok(())
    }

    pub async fn allow_proposal_again(
        &self,
        id: &str,
        revision: u32,
        requested_by: Option<&DeviceId>,
    ) -> Result<(), CoreError> {
        let device = requested_by.map(|device| device.to_hex().chars().take(12).collect());
        let choice = crate::proposals::UserDecision::allow_again(id, revision, device)?;
        crate::proposals::decide(&self.store, &self.engine, self.mcp_secrets.clone(), choice).await
    }

    async fn load_proposal(
        &self,
        id: &str,
    ) -> Result<aitvaras_store::proposals::Proposal, CoreError> {
        let id = uuid::Uuid::parse_str(id).map_err(|_| CoreError::not_found("proposal"))?;
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || {
            store.read(|conn| aitvaras_store::proposals::get(conn, id))
        })
        .await
        .map_err(|_| CoreError::not_found("proposal"))??
        .ok_or_else(|| CoreError::not_found("proposal"))
    }

    pub async fn review_proposal_server(
        self: &Arc<Self>,
        proposal: &str,
        server: &str,
        picks: Option<Vec<crate::proposals::ProposalToolChoice>>,
    ) -> Result<(), CoreError> {
        let proposal = self.load_proposal(proposal).await?;
        let server = uuid::Uuid::parse_str(server).map_err(|_| CoreError::not_found("server"))?;
        let gateway = self.running_gateway()?;
        let Some(picks) = picks else {
            return self.check_proposed(gateway, proposal.id, server).await;
        };
        let step = crate::proposals::ServerStep::turn_on(picks)?;
        crate::proposals::review_server(self, gateway, proposal, server, step)
            .await
            .map(drop)
    }

    pub fn subscribe_projects(&self, listener: Arc<dyn ProjectsListener>) -> Subscription {
        let (_keep, request) = watch::channel(());
        spawn(
            &self.runtime,
            ProjectsScreen { listener },
            self.store.clone(),
            request,
            self.frame,
            self.metrics.clone(),
        )
    }

    /// Settings → MCP servers.
    pub fn subscribe_mcp_servers(&self, listener: Arc<dyn McpServersListener>) -> Subscription {
        let (_keep, request) = watch::channel(());
        spawn(
            &self.runtime,
            McpServersScreen { listener },
            self.store.clone(),
            request,
            self.frame,
            self.metrics.clone(),
        )
    }

    /// The browser sign-ins to MCP servers on this device.
    pub fn subscribe_mcp_sign_ins(&self, listener: Arc<dyn McpSignInsListener>) -> Subscription {
        let Some(gateway) = &self.gateway else {
            listener.on_sign_ins(Vec::new());
            return Subscription::from_task(self.runtime.spawn(async {}));
        };
        let states = gateway.sign_ins();
        Subscription::from_task(self.runtime.spawn(supervised(move || {
            let (mut states, listener) = (states.clone(), listener.clone());
            async move {
                loop {
                    let views = crate::mcp_sign_in::views(&states.borrow_and_update());
                    listener.on_sign_ins(views);
                    if states.changed().await.is_err() {
                        return;
                    }
                }
            }
        })))
    }

    /// Starts a browser sign-in; the page's host and address arrive through
    /// [`Core::subscribe_mcp_sign_ins`]. The app calls this for the user's
    /// tap, and opens the page only on another one. No agent tool does.
    pub async fn sign_in_to_mcp_server(&self, server: &str) -> Result<(), CoreError> {
        let server = mcp_server_id(server)?;
        crate::mcp_sign_in::run(self, self.running_gateway()?, server, false).await
    }

    /// Ends a sign-in the user no longer waits for.
    pub fn cancel_mcp_sign_in(&self, server: &str) -> Result<(), CoreError> {
        self.running_gateway()?
            .cancel_sign_in(mcp_server_id(server)?);
        Ok(())
    }

    /// Forgets the server's sign-in on this device.
    pub async fn sign_out_of_mcp_server(&self, server: &str) -> Result<(), CoreError> {
        let server = mcp_server_id(server)?;
        crate::mcp_sign_in::run(self, self.running_gateway()?, server, true).await
    }

    fn running_gateway(&self) -> Result<Arc<Gateway>, CoreError> {
        self.gateway.clone().ok_or_else(|| CoreError::Invalid {
            message: "The tool gateway is unavailable on this device.".into(),
        })
    }

    /// Adds a server the user entered. Agents don't call this: their
    /// changes are proposals (D16).
    pub async fn add_mcp_server(&self, input: McpServerInput) -> Result<String, CoreError> {
        let definition = input.definition();
        let all_projects = input.all_projects;
        let id = Arc::new(std::sync::Mutex::new(None));
        let title = format!("Add the MCP server {}", definition.name);
        self.edit_server("mcp.add", &title, {
            let id = id.clone();
            move |ctx| {
                let added = ctx.put_mcp_server(None, &definition, all_projects)?;
                *id.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(added);
                Ok(())
            }
        })
        .await?;
        let added = id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        added
            .map(|id: uuid::Uuid| id.to_string())
            .ok_or_else(|| CoreError::not_found("MCP server"))
    }

    pub async fn delete_mcp_server(&self, server: &str) -> Result<(), CoreError> {
        let server = self.any_server(mcp_server_id(server)?).await?;
        let title = format!("Remove the MCP server {}", server.definition.name);
        self.edit_server("mcp.remove", &title, move |ctx| {
            ctx.delete_mcp_server(server.id)
        })
        .await
    }

    /// The Memory page (D20), with the filters it starts with.
    pub fn subscribe_memories(
        &self,
        filter: MemoryFilter,
        listener: Arc<dyn MemoryListener>,
    ) -> MemorySubscription {
        let (sender, request) = watch::channel(filter);
        let subscription = spawn(
            &self.runtime,
            MemoryScreen { listener },
            self.store.clone(),
            request,
            self.frame,
            self.metrics.clone(),
        );
        MemorySubscription {
            subscription,
            filter: sender,
        }
    }

    /// One memory's history, newest first: what changed, by whom.
    pub async fn memory_history(&self, memory: &str) -> Result<Vec<MemoryChangeRow>, CoreError> {
        let id = memory_id(memory)?;
        self.read_blocking(move |conn| crate::memory::history(conn, id))
            .await
    }

    /// Adds a memory the user wrote. Returns its ID.
    pub async fn add_memory(&self, input: NewMemoryInput) -> Result<String, CoreError> {
        let scope = scope_input(&input.scope)?;
        let new = aitvaras_store::memory::NewMemory {
            title: input.title,
            text: input.text,
            scope,
            always_known: input.always_known,
            sensitive: input.sensitive,
            end_ms: None,
        };
        let id =
            crate::memory::reversible_write(self, "memory.add", "Add memory", None, move |ctx| {
                live_scope(ctx.conn(), scope)?;
                memory::save(ctx, &new, &memory::By::user())
            })
            .await?;
        Ok(id.to_string())
    }

    /// Changes what the user changed of a memory.
    pub async fn edit_memory(&self, memory: &str, input: MemoryEditInput) -> Result<(), CoreError> {
        let id = memory_id(memory)?;
        let scope = input.scope.as_ref().map(scope_input).transpose()?;
        let edit = aitvaras_store::memory::Edit {
            title: input.title,
            text: input.text,
            scope,
            always_known: input.always_known,
            sensitive: input.sensitive,
            end_ms: None,
        };
        crate::memory::reversible_write(self, "memory.edit", "Edit memory", Some(id), move |ctx| {
            if let Some(scope) = scope {
                live_scope(ctx.conn(), scope)?;
            }
            memory::edit(ctx, id, &edit, &memory::By::user())
        })
        .await
    }

    /// Moves a memory to the trash; it is erased after 30 days.
    pub async fn trash_memory(&self, memory: &str) -> Result<(), CoreError> {
        let id = memory_id(memory)?;
        crate::memory::reversible_write(
            self,
            "memory.trash",
            "Move memory to trash",
            Some(id),
            move |ctx| memory::trash(ctx, id, &memory::By::user()),
        )
        .await
    }

    /// Brings a trashed or archived memory back into use.
    pub async fn restore_memory(&self, memory: &str) -> Result<(), CoreError> {
        let id = memory_id(memory)?;
        crate::memory::reversible_write(
            self,
            "memory.restore",
            "Restore memory",
            Some(id),
            move |ctx| memory::restore(ctx, id, &memory::By::user()),
        )
        .await
    }

    /// "Delete Now" applies only to the same revision in the trash.
    pub async fn erase_memory(
        &self,
        memory: &str,
        confirm: impl FnOnce(String, String) + Send + 'static,
    ) -> Result<bool, CoreError> {
        let id = memory_id(memory)?;
        let revision = self
            .read_blocking(move |conn| {
                let item =
                    memory::get(conn, id)?.ok_or(aitvaras_store::StoreError::NotFound("memory"))?;
                if !matches!(item.state, memory::State::Trashed { .. }) {
                    return Err(aitvaras_store::StoreError::Refused(
                        "Only a memory in the trash can be erased.",
                    ));
                }
                memory::revision(conn, id)
            })
            .await?;
        let erase = move |ctx: &mut aitvaras_store::WriteCtx<'_>| {
            let current = memory::get(ctx.conn(), id)?
                .ok_or(aitvaras_store::StoreError::NotFound("memory"))?;
            if memory::revision(ctx.conn(), id)? != revision
                || !matches!(current.state, memory::State::Trashed { .. })
            {
                return Err(aitvaras_store::StoreError::Refused(
                    "The memory changed while awaiting confirmation.",
                ));
            }
            memory::erase(ctx, id)
        };
        let confirmation = Box::new(move |card: aitvaras_model::CardId, summary| {
            confirm(card.to_string(), summary);
        });
        Ok(crate::memory::user_write(
            self,
            "memory.erase",
            "Permanently erase memory",
            Some(id),
            Box::new(erase),
            Some(confirmation),
        )
        .await?
        .is_some())
    }

    /// Takes back a change if it is still the memory's latest.
    pub async fn undo_memory_change(&self, memory: &str, change: &str) -> Result<(), CoreError> {
        let id = memory_id(memory)?;
        let change: uuid::Uuid = change.parse().map_err(|_| CoreError::not_found("change"))?;
        crate::memory::reversible_write(
            self,
            "memory.undo",
            "Undo memory change",
            Some(id),
            move |ctx| memory::undo(ctx, id, change, &memory::By::user()),
        )
        .await
    }

    /// How many memories deleting this project moves to the trash, for its
    /// confirmation.
    pub async fn memories_in_project(&self, project: &str) -> Result<u32, CoreError> {
        let project = project_id(project)?;
        let count = self
            .read_blocking(move |conn| memory::count_in_project(conn, project))
            .await?;
        Ok(u32::try_from(count).unwrap_or(u32::MAX))
    }

    /// A store read on the blocking pool.
    pub(crate) async fn read_blocking<T: Send + 'static>(
        &self,
        f: impl FnOnce(&rusqlite::Connection) -> Result<T, aitvaras_store::StoreError> + Send + 'static,
    ) -> Result<T, CoreError> {
        let store = self.store.clone();
        Ok(tokio::task::spawn_blocking(move || store.read(f))
            .await
            .map_err(|error| CoreError::from(Caught::from(error)))??)
    }

    /// Switches a server on or off in one project.
    pub async fn set_mcp_server_on(
        &self,
        server: &str,
        project: &str,
        on: bool,
    ) -> Result<(), CoreError> {
        let found = self.any_server(mcp_server_id(server)?).await?;
        let server = found.id;
        let project = project_id(project)?;
        let place = self
            .store
            .read(|conn| aitvaras_store::ops::get_project(conn, project))?
            .ok_or_else(|| CoreError::not_found("project"))?;
        let title = format!(
            "Turn {} {} in {}",
            found.definition.name,
            if on { "on" } else { "off" },
            place.name
        );
        self.edit_server("mcp.switch", &title, move |ctx| {
            let record = aitvaras_store::mcp::get_mcp_server(ctx.conn(), server)?
                .ok_or(StoreError::NotFound("MCP server"))?;
            if record.pending_review {
                return Err(StoreError::Refused(
                    "Review the server's tools in its proposal first.",
                ));
            }
            if aitvaras_store::ops::get_project(ctx.conn(), project)?.is_none() {
                return Err(StoreError::NotFound("project"));
            }
            ctx.set_mcp_server_enabled(server, project, on)
        })
        .await
    }

    /// Settings (#232): every setting with the value that applies; with a
    /// project, that project's own too. A project that doesn't exist shows
    /// none.
    pub fn subscribe_settings(
        &self,
        project: Option<&str>,
        listener: Arc<dyn crate::settings::SettingsListener>,
    ) -> Result<Subscription, CoreError> {
        let project = project.map(project_id).transpose()?;
        let (_keep, request) = watch::channel(crate::settings::SettingsRequest {
            project,
            device_only: false,
        });
        Ok(spawn(
            &self.runtime,
            crate::settings::SettingsScreen { listener },
            self.store.clone(),
            request,
            self.frame,
            self.metrics.clone(),
        ))
    }

    /// Changes a setting on this device, or with `value_json` `None` resets
    /// it. It passes the policy and is in the activity log, like every
    /// change; `requested_by` is the device that asked, for another
    /// device's settings page.
    pub async fn set_setting(
        &self,
        setting: &str,
        project: Option<&str>,
        value_json: Option<&str>,
        requested_by: Option<&DeviceId>,
    ) -> Result<(), CoreError> {
        let project = project.map(project_id).transpose()?;
        let value: serde_json::Value = match value_json {
            Some(text) => serde_json::from_str(text).map_err(|_| CoreError::Invalid {
                message: "That isn't a value.".into(),
            })?,
            None => serde_json::Value::Null,
        };
        // A default model follows its kind, like a remembered one (#637).
        let value = match (setting, value.as_str()) {
            (
                aitvaras_model::settings::id::CHATS_MODEL
                | aitvaras_model::settings::id::PROJECT_MODEL,
                Some(model),
            ) => serde_json::Value::from(self.followed_name(model).await),
            _ => value,
        };
        let input = serde_json::json!({
            "setting": setting,
            "project": project,
            "value": value,
        });
        self.user_call(
            crate::settings::SET_SETTING_TOOL,
            input,
            project,
            requested_by,
        )
        .await
    }

    /// This device's own settings, for another device's page of it.
    pub(crate) fn subscribe_device_settings(
        &self,
        listener: Arc<dyn crate::settings::SettingsListener>,
    ) -> Subscription {
        let (_keep, request) = watch::channel(crate::settings::SettingsRequest {
            project: None,
            device_only: true,
        });
        spawn(
            &self.runtime,
            crate::settings::SettingsScreen { listener },
            self.store.clone(),
            request,
            self.frame,
            self.metrics.clone(),
        )
    }

    /// Another device changes one of this device's own settings. Only
    /// this-device settings: the others it changes on itself and they
    /// arrive by sync. Then like any change, through this device's policy.
    pub(crate) async fn set_device_setting_for(
        &self,
        setting: &str,
        value_json: Option<&str>,
        requested_by: &DeviceId,
    ) -> Result<(), CoreError> {
        let own = aitvaras_model::settings::find(setting).is_some_and(|def| {
            def.kind == aitvaras_model::settings::SettingKind::ThisDevice
                && def.has_value()
                && !def.only_here()
        });
        if !own {
            return Err(CoreError::Invalid {
                message: "Only this device's own settings can be changed from another device."
                    .into(),
            });
        }
        self.set_setting(setting, None, value_json, Some(requested_by))
            .await
    }

    /// Settings → Permissions: every "Always allow", per project.
    pub fn subscribe_permissions(
        &self,
        listener: Arc<dyn crate::permissions::PermissionsListener>,
    ) -> Subscription {
        let (_keep, request) = watch::channel(());
        spawn(
            &self.runtime,
            crate::permissions::PermissionsScreen { listener },
            self.store.clone(),
            request,
            self.frame,
            self.metrics.clone(),
        )
    }

    /// Lets chats on Pi run one exact command in the project's folder on this
    /// device (#543). The error says why a command can't be on the list.
    pub async fn allow_command(&self, project: &str, command: &str) -> Result<(), CoreError> {
        self.allow_command_for(project, command, None).await
    }

    pub(crate) async fn allow_command_for(
        &self,
        project: &str,
        command: &str,
        requested_by: Option<&DeviceId>,
    ) -> Result<(), CoreError> {
        let project = project_id(project)?;
        let input = serde_json::json!({ "project": project, "command": command });
        self.user_call(
            crate::permissions::ALLOW_COMMAND_TOOL,
            input,
            Some(project),
            requested_by,
        )
        .await
    }

    /// Removes one "Always allow" (a row's `id`); the tool asks again.
    pub async fn remove_grant(&self, grant: &str) -> Result<(), CoreError> {
        let store = self.store.clone();
        let id = grant.to_owned();
        let found =
            tokio::task::spawn_blocking(move || crate::permissions::find_grant(&store, &id))
                .await
                .map_err(|error| CoreError::from(Caught::from(error)))??;
        let input = match found {
            Some(found) => {
                serde_json::json!({ "grant": grant, "tool": crate::permissions::name(&found.tool) })
            }
            None => serde_json::json!({ "grant": grant }),
        };
        self.user_call(crate::permissions::REMOVE_GRANT_TOOL, input, None, None)
            .await
    }

    /// Settings and pages matching `query`.
    pub fn search_settings(&self, query: &str) -> Vec<crate::settings::SettingsSearchHit> {
        crate::settings::search(query)
    }

    /// What a new chat in the project starts with.
    pub async fn new_chat_defaults(
        &self,
        project: &str,
    ) -> Result<crate::settings::NewChatDefaultsView, CoreError> {
        let project = project_id(project)?;
        let store = self.store.clone();
        let defaults = tokio::task::spawn_blocking(move || {
            store.read(|conn| aitvaras_store::settings::new_chat_defaults(conn, project))
        })
        .await
        .map_err(|error| CoreError::from(Caught::from(error)))??;
        let mut model = defaults.model;
        // Only agents set up here, once any is: else the same agent's other
        // account, else the first of them.
        let store = self.store.clone();
        let set_up =
            tokio::task::spawn_blocking(move || store.read(aitvaras_store::accounts::active))
                .await
                .map_err(|error| CoreError::from(Caught::from(error)))??;
        let mut backend = defaults.agent;
        let used = backend.clone();
        let mut moved = false;
        // Local models need no account.
        let pi = ChatAgent::Pi.kind();
        if backend != aitvaras_chat::agent_name(pi) {
            let kind = aitvaras_store::accounts::split(&backend)
                .map(|(kind, _)| kind.to_owned())
                .unwrap_or_default();
            if let Some(first) = set_up
                .iter()
                .find(|account| account.kind == kind)
                .or_else(|| set_up.first())
                && !set_up.iter().any(|account| account.id == backend)
            {
                backend = first.id.clone();
                moved = true;
            } else if set_up.is_empty() && self.chats.runs_local_models() {
                // Also while no server answers: never an agent nobody set up.
                backend = aitvaras_chat::agent_name(pi).to_owned();
                model = self.chats.pin(&pi.into(), "", "").await?.0;
            }
        } else if self.chats.runs_local_models()
            && self.chats.pin(&pi.into(), &model, "").await.is_err()
        {
            model = String::new();
        }
        // The setting may name an alias; the chip knows only concrete ids.
        // Looked up with the account the chat starts on.
        if backend != aitvaras_chat::agent_name(pi)
            && let Ok(account) = aitvaras_chat::parse_backend(&backend)
        {
            let models = self.chats.agent_models(account).await?;
            match models.into_iter().find(|info| info.is(&model)) {
                Some(info) => model = info.id,
                // Another account's choice, which this one may not have.
                None if moved => model = String::new(),
                None => {}
            }
        }
        let agent_of = |backend: &str| {
            aitvaras_chat::Backend::parse(backend).map_or_else(
                || backend.to_owned(),
                |b| aitvaras_chat::agent_name(b.kind).into(),
            )
        };
        let agent = agent_of(&backend);
        let elsewhere = moved.then(|| {
            let agent = agent_of(&used);
            crate::settings::UsedElsewhere {
                account: (used != agent).then_some(used),
                agent,
            }
        });
        // The agent may be another one than the stored choice now.
        let (store, starts) = (self.store.clone(), backend.clone());
        let mode = tokio::task::spawn_blocking(move || {
            store.read(|conn| aitvaras_store::chats::start_mode(conn, project, &starts))
        })
        .await
        .map_err(|_| CoreError::Storage {
            message: "cancelled".into(),
        })??;
        Ok(crate::settings::NewChatDefaultsView {
            account: (backend != agent).then_some(backend),
            agent,
            model,
            effort: defaults.effort,
            mode: mode.into(),
            elsewhere,
        })
    }

    /// The user chose `value` for a chat in the project (agent, model, effort
    /// or mode) that runs on another device; new chats here start with it.
    /// An empty mode forgets a Full access remembered there.
    pub async fn remember_chat_choice(
        &self,
        project: &str,
        setting: &str,
        value: &str,
    ) -> Result<(), CoreError> {
        let project = project_id(project)?;
        let value = match setting == aitvaras_model::settings::id::CHATS_MODEL {
            true => self.followed_name(value).await,
            false => value.to_owned(),
        };
        let setting = setting.to_owned();
        self.store
            .write(move |ctx| ctx.remember_choice(project, &setting, &value))
            .await?;
        Ok(())
    }

    /// What a remembered or default model is kept as (#637): the name its
    /// CLI offers it under as the newest of a kind, so the choice moves on
    /// with the CLI; a model without one, or one no list here has, as it is.
    async fn followed_name(&self, model: &str) -> String {
        let store = self.store.clone();
        let backends = tokio::task::spawn_blocking(move || {
            store.read(|conn| crate::accounts::backends(conn, true))
        })
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();
        // A local model stands for no kind: one never becomes another.
        let pi = ChatAgent::Pi.kind();
        for backend in backends.into_iter().filter(|b| b.kind != pi) {
            let models = self.chats.agent_models(backend).await.unwrap_or_default();
            if let Some(info) = models.iter().find(|info| info.id == model) {
                return info.kind().unwrap_or(model).to_owned();
            }
        }
        // A device without the CLIs (a phone) picks from another's list.
        // Where the devices that list the model don't agree on its kind,
        // it stays the version that was picked.
        let mut kinds = std::collections::BTreeSet::new();
        if let Some(mesh) = self.link.get() {
            for device in mesh.client.paired() {
                for kind in [
                    aitvaras_agents::AgentKind::Claude,
                    aitvaras_agents::AgentKind::Codex,
                ] {
                    let offered = mesh.client.offered(&device, kind);
                    if let Some(info) = offered.models.iter().find(|info| info.id == model) {
                        kinds.insert(info.kind().unwrap_or(model).to_owned());
                    }
                }
            }
        }
        match (kinds.pop_first(), kinds.is_empty()) {
            (Some(kind), true) => kind,
            _ => model.to_owned(),
        }
    }

    /// A screen without a window.
    pub(crate) fn small_screen<S: crate::subscription::Screen<Request = ()>>(
        &self,
        screen: S,
    ) -> Subscription {
        let (_keep, request) = watch::channel(());
        spawn(
            &self.runtime,
            screen,
            self.store.clone(),
            request,
            self.frame,
            self.metrics.clone(),
        )
    }

    pub(crate) fn remote_client(&self) -> Result<&Arc<RemoteClient>, CoreError> {
        Ok(&self.mesh_link()?.client)
    }

    pub fn subscribe_approvals(&self, listener: Arc<dyn ApprovalsListener>) -> Subscription {
        let (_keep, request) = watch::channel(());
        spawn(
            &self.runtime,
            ApprovalsScreen { listener },
            self.store.clone(),
            request,
            self.frame,
            self.metrics.clone(),
        )
    }

    /// The subchats of `parent` on this device that run, wait or have
    /// something new (#595). `parent` can be on another device.
    pub fn subscribe_subchats(
        &self,
        parent: &str,
        listener: Arc<dyn crate::SubchatsListener>,
    ) -> Result<Subscription, CoreError> {
        let (_keep, request) = watch::channel(());
        Ok(spawn(
            &self.runtime,
            crate::subchats::SubchatsScreen::new(chat_id(parent)?, self.chats.clone(), listener),
            self.store.clone(),
            request,
            self.frame,
            self.metrics.clone(),
        ))
    }

    /// This device's chats with a card the user can answer, for the bar that
    /// shows them in any chat (D41).
    pub fn subscribe_waiting(&self, listener: Arc<dyn crate::SubchatsListener>) -> Subscription {
        let (_keep, request) = watch::channel(());
        spawn(
            &self.runtime,
            crate::subchats::SubchatsScreen::waiting(self.chats.clone(), listener),
            self.store.clone(),
            request,
            self.frame,
            self.metrics.clone(),
        )
    }

    /// This device's usage limits. Another device's come with its
    /// [`DeviceDetails`](crate::DeviceDetails).
    pub fn subscribe_usage(&self, listener: Arc<dyn UsageListener>) -> Subscription {
        let (_keep, request) = watch::channel(());
        spawn(
            &self.runtime,
            UsageScreen { listener },
            self.store.clone(),
            request,
            self.frame,
            self.metrics.clone(),
        )
    }

    pub fn subscribe_activity(
        &self,
        window: WindowRequest,
        listener: Arc<dyn ActivityListener>,
    ) -> WindowSubscription {
        let (sender, request) = watch::channel(window);
        let subscription = spawn(
            &self.runtime,
            ActivityScreen {
                listener,
                metrics: self.metrics.clone(),
            },
            self.store.clone(),
            request,
            self.frame,
            self.metrics.clone(),
        );
        WindowSubscription {
            subscription,
            window: sender,
        }
    }

    /// Every chat, newest activity first.
    pub fn subscribe_chats(&self, listener: Arc<dyn ChatsListener>) -> Subscription {
        let (_keep, request) = watch::channel(());
        spawn(
            &self.runtime,
            ChatsScreen {
                service: self.chats.clone(),
                listener,
            },
            self.store.clone(),
            request,
            self.frame,
            self.metrics.clone(),
        )
    }

    /// One chat's transcript as a window. An unknown chat shows as empty.
    pub fn subscribe_transcript(
        &self,
        chat: &str,
        window: WindowRequest,
        listener: Arc<dyn TranscriptListener>,
    ) -> Result<WindowSubscription, CoreError> {
        self.transcript(chat, (false, true, true, false), window, listener)
    }

    /// The transcript served to another device (`ScreenHost`): the same
    /// screen, without this device's file paths. `runs`: that device can run
    /// suggested commands here (D43); `pictures`: it can ask for pictures.
    pub(crate) fn subscribe_served_transcript(
        &self,
        chat: &str,
        (runs, pictures): (bool, bool),
        window: WindowRequest,
        listener: Arc<dyn TranscriptListener>,
    ) -> Result<WindowSubscription, CoreError> {
        self.transcript(chat, (false, false, runs, pictures), window, listener)
    }

    /// The transcript of another device's chat as mirrored here:
    /// read-only, the same screen as a chat of this device's own.
    pub fn subscribe_mirror_transcript(
        &self,
        chat: &str,
        window: WindowRequest,
        listener: Arc<dyn TranscriptListener>,
    ) -> Result<WindowSubscription, CoreError> {
        self.transcript(chat, (true, true, false, false), window, listener)
    }

    /// Other devices' chats mirrored here.
    pub fn subscribe_mirrors(
        &self,
        listener: Arc<dyn crate::chats::MirrorsListener>,
    ) -> Subscription {
        let (_keep, request) = watch::channel(());
        spawn(
            &self.runtime,
            crate::chats::MirrorsScreen { listener },
            self.store.clone(),
            request,
            self.frame,
            self.metrics.clone(),
        )
    }

    /// Lifts a chat's restriction to local models (local-models.md,
    /// "Restricted chats"). The app warns the user first. Agents have no way
    /// here.
    pub async fn lift_restriction(&self, chat: &str) -> Result<(), CoreError> {
        self.lift_restriction_for(chat, None).await
    }

    pub(crate) async fn lift_restriction_for(
        &self,
        chat: &str,
        requested_by: Option<&DeviceId>,
    ) -> Result<(), CoreError> {
        let chat = chat_id(chat)?;
        let record = self
            .read_blocking(move |conn| aitvaras_store::chats::get(conn, chat))
            .await?
            .ok_or_else(|| CoreError::not_found("chat"))?;
        self.user_call_with_context(
            crate::mirrors::LIFT_TOOL,
            serde_json::json!({"chat": chat.to_string()}),
            Some(record.project),
            requested_by,
            Some((chat, None)),
        )
        .await
    }

    /// Deletes one of this device's chats and its mirrors on every device
    /// (D11), after the user answered the dialog that asked (D46). `stop`: the
    /// dialog said that it works and stops it first.
    pub async fn delete_chat_confirmed(
        self: &Arc<Self>,
        chat: &str,
        stop: bool,
    ) -> Result<(), CoreError> {
        crate::mirrors::delete_confirmed(self, chat_id(chat)?, stop, None).await
    }

    pub(crate) async fn delete_chat_confirmed_for(
        self: &Arc<Self>,
        chat: &str,
        stop: bool,
        requested_by: DeviceId,
    ) -> Result<(), CoreError> {
        crate::mirrors::delete_confirmed(self, chat_id(chat)?, stop, Some(requested_by)).await
    }

    /// Asks to delete one of this device's chats (D11). Deleting can't be
    /// undone, so it waits on an approval card, whose ID comes back; the
    /// chat and its mirrors on every device go once it's approved.
    pub async fn delete_chat(self: &Arc<Self>, chat: &str) -> Result<String, CoreError> {
        crate::mirrors::delete_chat(self, chat_id(chat)?, None).await
    }

    pub(crate) async fn delete_chat_for(
        self: &Arc<Self>,
        chat: &str,
        requested_by: DeviceId,
    ) -> Result<String, CoreError> {
        crate::mirrors::delete_chat(self, chat_id(chat)?, Some(requested_by)).await
    }

    /// Starts a new chat here that continues the mirror of `chat`, whose
    /// device is offline (D11). Returns the new chat's ID.
    pub async fn continue_from_mirror(&self, chat: &str) -> Result<String, CoreError> {
        self.mesh_link()?
            .mirrorer
            .continue_from(chat_id(chat)?)
            .await
    }

    /// Asks `device` for what it knows of moved and deleted chats.
    pub(crate) async fn learn_mirrors_from(&self, device: DeviceId) {
        if let Ok(mesh) = self.mesh_link() {
            let pull = mesh.mirrorer.pull_from(device);
            let _ = tokio::time::timeout(LEARN_MIRRORS, pull).await;
        }
    }

    /// Pulls mirrors from every paired device now (also happens on its
    /// own whenever a device says its chats changed).
    pub async fn pull_mirrors(&self) -> Result<(), CoreError> {
        self.mesh_link()?.mirrorer.pull_all().await;
        Ok(())
    }

    /// Sets which devices keep mirrors of the project's chats (replicated).
    pub async fn set_project_mirrors(
        &self,
        project: &str,
        mirrors: crate::projects::ProjectMirrors,
    ) -> Result<(), CoreError> {
        let project = project_id(project)?;
        if let crate::projects::ProjectMirrors::Selected { devices } = &mirrors {
            // A device already named stays allowed, so the list can still be
            // changed after it was unpaired here.
            let named = match self
                .store
                .read(move |conn| aitvaras_store::ops::project_settings(conn, project))?
                .mirrors
            {
                aitvaras_model::MirrorSetting::Selected { devices } => devices,
                _ => Vec::new(),
            };
            for device in devices.iter().filter(|d| !named.contains(d)) {
                self.known_device(device)?;
            }
        }
        let mirrors: aitvaras_model::MirrorSetting = mirrors.into();
        self.store
            .write(move |ctx| ctx.set_project_mirrors(project, &mirrors))
            .await?;
        Ok(())
    }

    fn transcript(
        &self,
        chat: &str,
        (mirror, local, runs, pictures): (bool, bool, bool, bool),
        window: WindowRequest,
        listener: Arc<dyn TranscriptListener>,
    ) -> Result<WindowSubscription, CoreError> {
        let chat = chat_id(chat)?;
        let (sender, request) = watch::channel(window);
        let subscription = spawn(
            &self.runtime,
            TranscriptScreen {
                chat,
                mirror,
                local,
                runs,
                pictures,
                service: self.chats.clone(),
                listener,
                metrics: self.metrics.clone(),
                stream: crate::streaming::StreamParser::default(),
                stream_after: 0,
                turns: crate::turn_activity::Turns::default(),
                switch: None,
            },
            self.store.clone(),
            request,
            self.frame,
            self.metrics.clone(),
        );
        Ok(WindowSubscription {
            subscription,
            window: sender,
        })
    }

    /// Creates a chat in `project` and sends its first message. Returns
    /// the chat's ID.
    pub async fn start_chat(
        &self,
        project: &str,
        agent: ChatAgent,
        text: &str,
    ) -> Result<String, CoreError> {
        let project = project_id(project)?;
        let chat = self.chats.start_chat(project, agent.kind(), text).await?;
        Ok(chat.to_string())
    }

    pub async fn start_chat_in_mode(
        &self,
        project: &str,
        agent: ChatAgent,
        text: &str,
        mode: ChatMode,
    ) -> Result<String, CoreError> {
        Ok(self
            .chats
            .start_chat_in_mode(project_id(project)?, agent.kind(), text, Some(mode.into()))
            .await?
            .to_string())
    }

    /// Starts a chat, in a worktree of its own when `worktree` is set
    /// (git projects only). `mode` `None` takes the project's; `model` and
    /// `effort` `None` take the project's last choice (#282).
    #[allow(clippy::too_many_arguments)]
    pub async fn start_chat_with(
        &self,
        project: &str,
        agent: impl Into<AgentPick>,
        text: &str,
        mode: Option<ChatMode>,
        worktree: bool,
        attachments: &[String],
        model: Option<String>,
        effort: Option<String>,
    ) -> Result<String, CoreError> {
        let chat = crate::remote::attachments::NewChat {
            project: project.to_owned(),
            agent: agent.into(),
            text: text.to_owned(),
            mode,
            model,
            effort,
            worktree,
            parent: None,
        };
        self.start_new_chat(None, chat, attachments).await
    }

    /// "New subchat": [`Self::start_chat_with`] under the chat `parent` on
    /// this device (#595). It never starts above its parent's mode.
    #[allow(clippy::too_many_arguments)]
    pub async fn start_subchat(
        &self,
        parent: &str,
        project: &str,
        agent: impl Into<AgentPick>,
        text: &str,
        mode: Option<ChatMode>,
        worktree: bool,
        attachments: &[String],
        model: Option<String>,
        effort: Option<String>,
    ) -> Result<String, CoreError> {
        let chat = crate::remote::attachments::NewChat {
            project: project.to_owned(),
            agent: agent.into(),
            text: text.to_owned(),
            mode,
            model,
            effort,
            worktree,
            parent: Some(parent.to_owned()),
        };
        self.start_new_chat(None, chat, attachments).await
    }

    /// [`Self::start_chat_with`], under `id` when it's given.
    pub(crate) async fn start_new_chat(
        &self,
        id: Option<ChatId>,
        chat: crate::remote::attachments::NewChat,
        attachments: &[String],
    ) -> Result<String, CoreError> {
        let parent = chat.parent.as_deref().map(chat_id).transpose()?;
        Ok(self
            .chats
            .start_chat_with(
                project_id(&chat.project)?,
                chat.agent.backend()?,
                &chat.text,
                aitvaras_chat::StartOptions {
                    // The user wrote the message.
                    mark: Default::default(),
                    id,
                    mode: chat.mode.map(Into::into),
                    worktree: chat.worktree,
                    attachments: attachment_ids(attachments)?,
                    model: chat.model,
                    effort: chat.effort,
                    parent,
                },
            )
            .await?
            .to_string())
    }

    /// The composer's default for "Work in a worktree": on while another
    /// chat runs in the project's checkout.
    pub async fn suggests_worktree(&self, project: &str) -> Result<bool, CoreError> {
        Ok(self.chats.suggests_worktree(project_id(project)?).await?)
    }

    /// The Changes view of a chat: status of its worktree or the
    /// project's checkout.
    pub async fn chat_changes(&self, chat: &str) -> Result<ChangesView, CoreError> {
        Ok(self.chats.changes(chat_id(chat)?).await?.into())
    }

    /// One file's diff in the Changes view.
    pub async fn chat_diff(&self, chat: &str, path: &str) -> Result<String, CoreError> {
        Ok(self.chats.diff(chat_id(chat)?, path).await?)
    }

    /// Commits the chat's changes (all of them when `paths` is empty) with
    /// the user's identity and hooks. Returns the commit.
    pub async fn commit_changes(
        &self,
        chat: &str,
        message: &str,
        paths: Vec<String>,
    ) -> Result<String, CoreError> {
        Ok(self.chats.commit(chat_id(chat)?, message, paths).await?)
    }

    /// Discards changes after the user approves the card.
    pub async fn discard_changes(&self, chat: &str, paths: Vec<String>) -> Result<(), CoreError> {
        Ok(self.chats.discard(chat_id(chat)?, paths).await?)
    }

    /// Pushes the chat's branch after the user approves the card. Returns
    /// git's report.
    pub async fn push_chat_branch(&self, chat: &str) -> Result<String, CoreError> {
        Ok(self.chats.push(chat_id(chat)?).await?)
    }

    /// The preview of a pull or merge request for the chat's branch.
    pub async fn pull_request_preview(&self, chat: &str) -> Result<PullRequestDraft, CoreError> {
        Ok(self
            .chats
            .pull_request_preview(chat_id(chat)?)
            .await?
            .into())
    }

    /// Opens the request as edited, after its card. Returns its URL.
    pub async fn open_pull_request(
        &self,
        chat: &str,
        request: PullRequestDraft,
    ) -> Result<String, CoreError> {
        Ok(self
            .chats
            .open_pull_request(chat_id(chat)?, request.into())
            .await?)
    }

    /// What the user does in the Changes view on `device`. All of it passes
    /// the policy here, with that device in the activity log.
    pub(crate) async fn git_act_for(
        &self,
        chat: &str,
        act: GitAct,
        device: &DeviceId,
    ) -> Result<String, CoreError> {
        let chat = chat_id(chat)?;
        let asked = Some(asked_by(device));
        Ok(match act {
            GitAct::Commit { message, paths } => {
                self.chats.commit_for(chat, &message, paths, asked).await?
            }
            GitAct::Discard { paths } => {
                self.chats.discard_for(chat, paths, asked).await?;
                String::new()
            }
            GitAct::Push => self.chats.push_for(chat, asked).await?,
            GitAct::OpenPullRequest { request } => {
                self.chats
                    .open_pull_request_for(chat, request.into(), asked)
                    .await?
            }
            GitAct::AcceptGitState | GitAct::RecreateWorktree => {
                let recreate = act == GitAct::RecreateWorktree;
                self.worktree_action(chat, recreate, Some(device)).await?;
                String::new()
            }
        })
    }

    async fn worktree_action(
        &self,
        chat: ChatId,
        recreate: bool,
        device: Option<&DeviceId>,
    ) -> Result<(), CoreError> {
        let action = Arc::new(WorktreeAction::new(self.chats.clone(), chat, recreate));
        crate::mcp_sign_in::run_for_user_in(self, action, device, Some(chat)).await
    }

    /// The user accepts git's state for the chat's worktree (a branch
    /// switched or rebased by hand).
    pub async fn accept_git_state(&self, chat: &str) -> Result<(), CoreError> {
        self.worktree_action(chat_id(chat)?, false, None).await
    }

    /// "Recreate from branch" for a chat whose worktree is gone.
    pub async fn recreate_worktree(&self, chat: &str) -> Result<(), CoreError> {
        self.worktree_action(chat_id(chat)?, true, None).await
    }

    /// Removes the chat's worktree (on archive). Without `confirmed` only a
    /// clean worktree whose branch is merged or pushed goes.
    pub async fn remove_chat_worktree(
        &self,
        chat: &str,
        confirmed: bool,
    ) -> Result<WorktreeRemovalResult, CoreError> {
        let chat = chat_id(chat)?;
        let _kept = self.no_command_runs(chat)?;
        Ok(self.chats.remove_worktree(chat, confirmed).await?.into())
    }

    /// Aitvaras worktrees of the project's repository that no chat owns,
    /// for the project settings' cleanup list.
    pub async fn unowned_worktrees(&self, project: &str) -> Result<Vec<String>, CoreError> {
        Ok(self
            .chats
            .unowned_worktrees(project_id(project)?)
            .await?
            .into_iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect())
    }

    /// How much room the packages take that agents' builds downloaded in
    /// this project, on this device, in bytes.
    pub async fn project_cache_size(&self, project: &str) -> Result<u64, CoreError> {
        let (root, project) = (self.caches_dir.clone(), project_id(project)?);
        tokio::task::spawn_blocking(move || aitvaras_chat::caches::size(&root, project))
            .await
            .map_err(|error| CoreError::from(Caught::from(error)))
    }

    /// Deletes them; the next build downloads what it needs again. Refused
    /// while an agent works in the project.
    pub async fn clear_project_caches(&self, project: &str) -> Result<(), CoreError> {
        self.clear_project_caches_for(project, None).await
    }

    pub(crate) async fn clear_project_caches_for(
        &self,
        project: &str,
        requested_by: Option<&DeviceId>,
    ) -> Result<(), CoreError> {
        let project = project_id(project)?;
        self.chats.release_caches(project).await?;
        self.user_call(
            crate::caches::CLEAR_CACHES_TOOL,
            serde_json::json!({ "project": project }),
            Some(project),
            requested_by,
        )
        .await
    }

    /// Where the project's chat worktrees go on this device (`None`: the
    /// default `~/Aitvaras/Worktrees/<project>`).
    pub async fn set_project_worktree_root(
        &self,
        project: &str,
        folder: Option<String>,
    ) -> Result<(), CoreError> {
        Ok(self
            .chats
            .set_worktree_root(project_id(project)?, folder)
            .await?)
    }

    pub async fn rename_chat(&self, chat: &str, title: &str) -> Result<(), CoreError> {
        Ok(self.chats.rename(chat_id(chat)?, title).await?)
    }

    pub async fn set_chat_glyph(&self, chat: &str, glyph: &str) -> Result<(), CoreError> {
        Ok(self.chats.set_glyph(chat_id(chat)?, glyph).await?)
    }

    pub async fn set_chat_archived(&self, chat: &str, archived: bool) -> Result<(), CoreError> {
        let chat = chat_id(chat)?;
        let _kept = match archived {
            true => Some(self.no_command_runs(chat)?),
            false => None,
        };
        Ok(self.chats.set_archived(chat, archived).await?)
    }

    /// Sends a message. While a turn runs, it waits in the chat's queue for
    /// the turn's end.
    pub async fn send_message(&self, chat: &str, text: &str) -> Result<(), CoreError> {
        self.send_message_with(chat, text, &[]).await
    }

    /// A message another device kept while this one was offline; a resend
    /// of the same `id` does nothing.
    pub(crate) async fn deliver_message(
        &self,
        chat: &str,
        id: &str,
        text: &str,
        timing: SendTiming,
    ) -> Result<(), CoreError> {
        let id = crate::turn_flow::queued_id(id)?;
        self.chats
            .deliver_with(chat_id(chat)?, id, text, Vec::new(), None, timing.into())
            .await?;
        Ok(())
    }

    /// The same for one this device kept, whose chat runs here now. Its
    /// files go through the rules for attachments again.
    pub(crate) async fn deliver_kept_here(
        &self,
        message: &aitvaras_store::turns::Outgoing,
        timing: SendTiming,
    ) -> Result<(), CoreError> {
        let attachments = self.chats.attachments().clone();
        let (id, files) = (message.id, message.attachments.clone());
        let staged = crate::remote::attachments::on_disk(move || {
            let mut staged = Vec::new();
            for file in files {
                let copy = attachments
                    .outgoing(id, file)
                    .and_then(|path| attachments.stage_kept(&path));
                match copy {
                    Ok(file) => staged.push(file.id),
                    Err(error) => {
                        for id in staged {
                            let _ = attachments.discard(id);
                        }
                        return Err(CoreError::Storage {
                            message: error.to_string(),
                        });
                    }
                }
            }
            Ok(staged)
        })
        .await?;
        let sent = self
            .chats
            .deliver_with(
                message.chat,
                id,
                &message.text,
                staged.clone(),
                None,
                timing.into(),
            )
            .await;
        // Taken over by the turn, or not wanted any more.
        self.chats.discard_attachments(staged).await;
        sent?;
        Ok(())
    }

    /// Sends a message with attachments staged for it
    /// ([`Core::stage_attachment`]). The text may be empty when there are
    /// attachments. Busy chats keep both the text and files in their queue.
    pub async fn send_message_with(
        &self,
        chat: &str,
        text: &str,
        attachments: &[String],
    ) -> Result<(), CoreError> {
        self.send_message_at(chat, text, attachments, SendTiming::AfterTurn)
            .await
    }

    /// [`Core::send_message_with`], with the user's choice of what it does
    /// while a turn runs.
    pub async fn send_message_at(
        &self,
        chat: &str,
        text: &str,
        attachments: &[String],
        timing: SendTiming,
    ) -> Result<(), CoreError> {
        self.chats
            .send_with(
                chat_id(chat)?,
                text,
                attachment_ids(attachments)?,
                timing.into(),
            )
            .await?;
        Ok(())
    }

    /// A file a chat on this device names (in a tool row or an answer),
    /// for Quick Look: the full path of an existing file inside the chat's
    /// folder, or `None`. Relative paths count from that folder.
    pub async fn chat_file(&self, chat: &str, path: &str) -> Result<Option<String>, CoreError> {
        let Some(folder) = self.chats.folder_of(chat_id(chat)?).await? else {
            return Ok(None);
        };
        let path = path.to_owned();
        tokio::task::spawn_blocking(move || {
            let folder = folder.canonicalize().ok()?;
            crate::markdown::resolve_file(&path, &folder)
        })
        .await
        .map_err(|error| CoreError::from(Caught::from(error)))
    }

    /// Opens a referenced original. A mirror only fetches from its verified owner.
    pub async fn open_attachment(
        &self,
        chat: &str,
        seq: u64,
        id: &str,
        mirror: bool,
    ) -> Result<String, CoreError> {
        let chat = chat_id(chat)?;
        let id = uuid::Uuid::parse_str(id).map_err(|_| CoreError::not_found("attachment"))?;
        if mirror {
            let client = &self.mesh_link()?.client;
            crate::remote::attachments::open_mirror(self, client, chat, seq, id).await
        } else {
            crate::remote::attachments::open_local(self, chat, seq, id).await
        }
    }

    /// Copies a file for the message being written (dropped, picked or
    /// pasted from Finder). Too large or unreadable files are refused
    /// here, with the limit in the message. `path` is the staged copy, for
    /// the composer's thumbnail.
    pub async fn stage_attachment(&self, path: &str) -> Result<AttachmentView, CoreError> {
        let staged = self.chats.stage_attachment(PathBuf::from(path)).await?;
        Ok(self.staged_view(&staged))
    }

    /// [`Core::stage_attachment`] for data without a file, such as a
    /// screenshot pasted from the clipboard. HEIC is refused: the app
    /// converts it to PNG first.
    pub async fn stage_attachment_data(
        &self,
        name: &str,
        data: Vec<u8>,
    ) -> Result<AttachmentView, CoreError> {
        let staged = self
            .chats
            .stage_attachment_data(name.to_owned(), data)
            .await?;
        Ok(self.staged_view(&staged))
    }

    /// Removes a staged attachment the user took off the message. Staged
    /// attachments of a message never sent are also removed at startup.
    pub async fn discard_attachment(&self, id: &str) -> Result<(), CoreError> {
        let id = attachment_ids(&[id.to_owned()])?[0];
        Ok(self.chats.discard_attachment(id).await?)
    }

    /// Every message not sent yet on this device (chat.md, "Drafts"): one
    /// per chat, wherever it runs, and one per project for a new chat.
    pub async fn drafts(&self) -> Result<Vec<ChatDraft>, CoreError> {
        let drafts = self.chats.drafts().await?;
        Ok(drafts
            .into_iter()
            .map(|draft| ChatDraft {
                place: draft.place.into(),
                text: draft.text,
                attachments: draft
                    .attachments
                    .iter()
                    .map(|staged| self.staged_view(staged))
                    .collect(),
                pick: draft.pick.and_then(|pick| serde_json::from_str(&pick).ok()),
            })
            .collect())
    }

    /// Keeps the text and the staged attachments (their IDs) of a message
    /// not sent yet; an empty one is removed. Stays on this device. Nothing
    /// is kept for a chat or project that was deleted. `pick` is for a chat
    /// not started yet.
    pub async fn save_draft(
        &self,
        place: DraftPlace,
        text: String,
        attachments: Vec<String>,
        pick: Option<DraftPick>,
    ) -> Result<(), CoreError> {
        let place = match place {
            DraftPlace::Chat { id } => drafts::Place::Chat(chat_id(&id)?),
            DraftPlace::NewSubchat { parent } => drafts::Place::NewSubchat(chat_id(&parent)?),
            DraftPlace::NewChat { project: None } => drafts::Place::NewChat(ProjectId::GENERAL),
            DraftPlace::NewChat { project: Some(id) } => {
                drafts::Place::NewChat(id.parse().map_err(|_| CoreError::not_found("project"))?)
            }
        };
        let attachments = attachment_ids(&attachments)?;
        let pick = pick.and_then(|pick| serde_json::to_string(&pick).ok());
        Ok(self
            .chats
            .save_draft(place, text, attachments, pick)
            .await?)
    }

    pub(crate) fn staged_view(&self, staged: &aitvaras_agents::AttachmentRef) -> AttachmentView {
        let path = self.chats.attachments().staged_file(staged);
        AttachmentView::new(staged, path)
    }

    /// Sets the chat's mode. It counts from the agent's next call, and new
    /// chats in the chat's project start in it.
    pub async fn set_chat_mode(&self, chat: &str, mode: ChatMode) -> Result<(), CoreError> {
        Ok(self.chats.set_mode(chat_id(chat)?, mode.into()).await?)
    }

    /// Full access in the chat for the usual time, or (`open`) until the
    /// user turns it off. Only for the user: no agent and no proposal gets
    /// here (D14).
    pub async fn set_full_access(&self, chat: &str, open: bool) -> Result<(), CoreError> {
        Ok(self.chats.set_full_access(chat_id(chat)?, open).await?)
    }

    /// End Full access: the chat goes back to the mode it had before Full access.
    pub async fn end_full_access(&self, chat: &str) -> Result<(), CoreError> {
        Ok(self.chats.end_full_access(chat_id(chat)?).await?)
    }

    /// Whether this device still has to show what can go wrong with a local
    /// model (local-models.md, "Warnings"). It only informs: nothing waits.
    pub async fn local_model_warning_unread(&self) -> Result<bool, CoreError> {
        self.read_blocking(aitvaras_store::model_servers::warning_unread)
            .await
    }

    /// Got It: it never shows again on this device.
    pub async fn local_model_warning_read(&self) -> Result<(), CoreError> {
        Ok(self
            .store
            .write(aitvaras_store::model_servers::warning_read)
            .await?)
    }

    /// The user lets a local model's agent leave the sandbox in this Full
    /// access, or brings it back. Only for the user, like
    /// [`Core::set_full_access`]; refused during a turn.
    pub async fn set_leaves_sandbox(&self, chat: &str, leaves: bool) -> Result<(), CoreError> {
        let chat = chat_id(chat)?;
        Ok(self.chats.set_leaves_sandbox(chat, leaves).await?)
    }

    /// Add an Hour: Full access in the chat lasts an hour longer.
    pub async fn add_full_access_hour(&self, chat: &str) -> Result<(), CoreError> {
        self.chats.add_full_access_hour(chat_id(chat)?).await?;
        Ok(())
    }

    /// Changes a chat's model and effort from its next turn on (#282).
    /// Refused for a model the CLI doesn't offer on this device.
    pub async fn set_chat_model(
        &self,
        chat: &str,
        model: &str,
        effort: &str,
    ) -> Result<(), CoreError> {
        Ok(self.chats.set_model(chat_id(chat)?, model, effort).await?)
    }

    /// The chat stays on its model's version: the newer one its CLI names
    /// is no longer offered there (#637).
    pub async fn keep_chat_model(&self, chat: &str) -> Result<(), CoreError> {
        Ok(self.chats.keep_model(chat_id(chat)?).await?)
    }

    /// `agent`'s CLI on this device: its version and the list last read.
    pub(crate) async fn offered_here(
        &self,
        kind: aitvaras_agents::AgentKind,
    ) -> Result<crate::remote::models::Offered, CoreError> {
        let store = self.store.clone();
        let name = aitvaras_chat::agent_name(kind);
        let stored = tokio::task::spawn_blocking(move || {
            store.read(|conn| {
                Ok((
                    crate::accounts::main_models(conn, name)?,
                    crate::accounts::cli_version(conn, name)?,
                ))
            })
        })
        .await
        .map_err(|error| CoreError::from(Caught::from(error)))??;
        let (stored, version) = stored;
        let numbers = |version: &str| aitvaras_agents::models::version_numbers(version);
        let needs = version
            .as_deref()
            .and_then(|version| aitvaras_agents::probe::too_old(kind, version));
        Ok(crate::remote::models::Offered {
            version: stored
                .as_ref()
                .and_then(|stored| stored.list_version())
                .and_then(numbers),
            in_use: version.as_deref().and_then(numbers),
            needs: needs.as_deref().and_then(numbers),
            models: stored
                .and_then(|stored| serde_json::from_str(&stored.models).ok())
                .unwrap_or_default(),
        })
    }

    /// Why this device can't offer a model another of the user's devices
    /// has, one sentence per model: "Mac needs a Claude Code update for
    /// Opus 6" (#637). Empty when nothing says so.
    pub async fn model_update_notes(&self, agent: ChatAgent) -> Result<Vec<String>, CoreError> {
        let kind = agent.kind();
        let Some(mesh) = self.link.get() else {
            return Ok(Vec::new());
        };
        let here = self.offered_here(kind).await?;
        let others: Vec<_> = mesh
            .client
            .paired()
            .iter()
            .map(|device| mesh.client.offered(device, kind))
            .collect();
        let name = mesh.joiner.own_name().await;
        Ok(crate::remote::models::update_notes(
            &name,
            aitvaras_chat::agent_title(kind),
            &here,
            &others,
        ))
    }

    /// What to tell the user in a chat with `agent` on this device when its
    /// CLI is outdated (#637).
    pub async fn outdated_agent(
        &self,
        agent: ChatAgent,
    ) -> Result<Option<OutdatedAgent>, CoreError> {
        let kind = agent.kind();
        let here = self.offered_here(kind).await?;
        let (name, others) = match self.link.get() {
            Some(mesh) => (
                mesh.joiner.own_name().await,
                mesh.client
                    .paired()
                    .iter()
                    .map(|device| mesh.client.offered(device, kind))
                    .collect(),
            ),
            None => ("this device".to_owned(), Vec::new()),
        };
        self.outdated(THIS_DEVICE.to_owned(), &name, agent, &here, &others)
            .await
    }

    /// Hides that for good for this version of the CLI. One that is too old
    /// to work keeps its card.
    pub async fn hide_outdated_agent(
        &self,
        agent: ChatAgent,
        version: String,
    ) -> Result<(), CoreError> {
        self.hide_outdated(THIS_DEVICE.to_owned(), agent, version)
            .await
    }

    async fn outdated(
        &self,
        device: String,
        name: &str,
        agent: ChatAgent,
        here: &crate::remote::models::Offered,
        others: &[crate::remote::models::Offered],
    ) -> Result<Option<OutdatedAgent>, CoreError> {
        let Some(card) = crate::outdated::card(name, agent, here, others) else {
            return Ok(None);
        };
        if card.stays {
            return Ok(Some(card));
        }
        let (store, version) = (self.store.clone(), card.version.clone());
        let cli = aitvaras_chat::agent_name(agent.kind());
        let seen = tokio::task::spawn_blocking(move || {
            store
                .read(|conn| aitvaras_store::agent_models::limit_seen(conn, &device, cli, &version))
        })
        .await
        .map_err(|error| CoreError::from(Caught::from(error)))??;
        Ok((!seen).then_some(card))
    }

    async fn hide_outdated(
        &self,
        device: String,
        agent: ChatAgent,
        version: String,
    ) -> Result<(), CoreError> {
        let cli = aitvaras_chat::agent_name(agent.kind());
        Ok(self
            .store
            .write(move |ctx| {
                aitvaras_store::agent_models::set_limit_seen(ctx, &device, cli, &version)
            })
            .await?)
    }

    /// Switches the chat to another agent from its next turn (#282): the
    /// turn carries a catch-up handover of what that agent hasn't seen.
    /// The same agent only changes the model.
    pub async fn set_chat_agent(
        &self,
        chat: &str,
        agent: impl Into<AgentPick>,
        model: &str,
        effort: &str,
    ) -> Result<(), CoreError> {
        Ok(self
            .chats
            .set_agent(chat_id(chat)?, agent.into().backend()?, model, effort)
            .await?)
    }

    /// The account that stands for an agent where only that is named
    /// (`accounts::main`); `None` when all of its accounts were removed.
    pub(crate) async fn main_backend(
        &self,
        kind: aitvaras_agents::AgentKind,
    ) -> Result<Option<aitvaras_chat::Backend>, CoreError> {
        let store = self.store.clone();
        let name = aitvaras_chat::agent_name(kind);
        let account = tokio::task::spawn_blocking(move || {
            store.read(|conn| aitvaras_store::accounts::main(conn, name))
        })
        .await
        .map_err(|error| CoreError::from(Caught::from(error)))??;
        Ok(account.and_then(|account| aitvaras_chat::Backend::parse(&account)))
    }

    /// The models `agent`'s main account offers on this device, as last
    /// read; empty before the first read or when the CLI lists none (#282).
    pub async fn agent_models(&self, agent: ChatAgent) -> Result<Vec<ChatModel>, CoreError> {
        let Some(backend) = self.main_backend(agent.kind()).await? else {
            return Ok(Vec::new());
        };
        Ok(self
            .chats
            .agent_models(backend)
            .await?
            .into_iter()
            .map(ChatModel::from)
            .collect())
    }

    /// Reads `agent`'s list again when its CLI changed since the last read,
    /// and returns it.
    pub async fn refresh_agent_models(
        &self,
        agent: ChatAgent,
    ) -> Result<Vec<ChatModel>, CoreError> {
        let Some(backend) = self.main_backend(agent.kind()).await? else {
            return Ok(Vec::new());
        };
        Ok(self
            .chats
            .refresh_models(backend, false)
            .await?
            .into_iter()
            .map(ChatModel::from)
            .collect())
    }

    /// A message from another device. Its chip asks for another model once
    /// it knows this one is gone (#282); a message it sent without knowing,
    /// or from a version without the chip, runs on the CLI's default.
    pub(crate) async fn send_from_device(
        &self,
        chat: &str,
        text: &str,
        timing: SendTiming,
    ) -> Result<(), CoreError> {
        self.chats.replace_retired_model(chat_id(chat)?).await?;
        self.send_message_at(chat, text, &[], timing).await
    }

    /// Stops the running turn and pauses automation until Resume or Send.
    pub async fn stop_chat(&self, chat: &str) -> Result<(), CoreError> {
        let chat = chat_id(chat)?;
        if let Some(link) = self.link.get() {
            link.mover.stopping(chat);
        }
        Ok(self.chats.stop(chat).await?)
    }

    pub async fn answer_plan(
        &self,
        chat: &str,
        request: &str,
        approve: bool,
        feedback: Option<String>,
    ) -> Result<(), CoreError> {
        self.answer_plan_on(chat, request, approve, feedback, None)
            .await
    }

    /// `on` names the other device the user answered on.
    pub(crate) async fn answer_plan_on(
        &self,
        chat: &str,
        request: &str,
        approve: bool,
        feedback: Option<String>,
        on: Option<String>,
    ) -> Result<(), CoreError> {
        let feedback = feedback
            .map(|f| f.trim().to_owned())
            .filter(|f| !f.is_empty());
        Ok(self
            .chats
            .answer_plan_on(chat_id(chat)?, request, approve, feedback, on)
            .await?)
    }

    /// Answers the agent's questions: the chosen labels (or typed text)
    /// per question ID.
    pub async fn answer_questions(
        &self,
        chat: &str,
        request: &str,
        answers: Vec<QuestionAnswer>,
    ) -> Result<(), CoreError> {
        self.answer_questions_on(chat, request, answers, None).await
    }

    pub(crate) async fn answer_questions_on(
        &self,
        chat: &str,
        request: &str,
        answers: Vec<QuestionAnswer>,
        on: Option<String>,
    ) -> Result<(), CoreError> {
        let answers: BTreeMap<String, Vec<String>> = answers
            .into_iter()
            .map(|answer| (answer.question, answer.values))
            .collect();
        Ok(self
            .chats
            .answer_questions_on(chat_id(chat)?, request, answers, on)
            .await?)
    }

    /// The user looked at the chat.
    pub async fn mark_chat_seen(&self, chat: &str) -> Result<(), CoreError> {
        Ok(self.chats.mark_seen(chat_id(chat)?).await?)
    }

    /// Sets (or with `None` removes) the folder a project's agents work in
    /// on this device. It must be an existing folder.
    pub async fn set_project_folder(
        &self,
        project: &str,
        folder: Option<String>,
    ) -> Result<(), CoreError> {
        let project = project_id(project)?;
        self.chats.set_folder(project, folder).await?;
        self.keeper.set_up(project, None).await
    }

    /// Ends every agent process and every command of the user's. Call it when the app quits; turns that
    /// were running show as stopped at the next start.
    pub async fn shutdown(&self) {
        tokio::join!(self.chats.shutdown(), self.commands.shutdown());
        if let Some(servers) = self.servers.get() {
            servers.shutdown().await;
        }
        // Other devices then see this one leave at once instead of
        // after their connections time out.
        if let Some(mesh) = self.link.get() {
            mesh.network.close().await;
        }
        if let Some(gateway) = &self.gateway {
            gateway.stop();
        }
    }

    pub async fn create_project(&self, name: &str) -> Result<ProjectRow, CoreError> {
        let name = project_name(name)?;
        let project = self
            .store
            .write(move |ctx| ctx.create_project(&name))
            .await?;
        Ok(ProjectRow::from(&project))
    }

    /// Creates a project with its folder and instructions in one write.
    /// Everything is checked first; when it fails, there is no project.
    pub async fn create_project_with(&self, new: NewProject) -> Result<ProjectRow, CoreError> {
        let name = project_name(&new.name)?;
        let instructions = project_instructions(&new.instructions)?;
        let created_on = match (&new.folder, new.device) {
            (NewProjectFolder::Elsewhere, Some(device)) => {
                Some(self.known_device(&device)?.to_hex())
            }
            (NewProjectFolder::Elsewhere, None) => None,
            _ => self.device_id(),
        };
        let on = created_on.clone();
        let (folder, made) = match new.folder {
            NewProjectFolder::Elsewhere => (None, false),
            NewProjectFolder::Existing { path } => {
                let is_dir = tokio::fs::metadata(&path)
                    .await
                    .is_ok_and(|meta| meta.is_dir());
                if !std::path::Path::new(&path).is_absolute() || !is_dir {
                    return Err(CoreError::Invalid {
                        message: "Choose an existing folder.".into(),
                    });
                }
                (Some(path), false)
            }
            NewProjectFolder::Default => {
                let path = self.default_project_folder(&name).await?;
                let existed = tokio::fs::metadata(&path).await.is_ok();
                tokio::fs::create_dir_all(&path)
                    .await
                    .map_err(|error| CoreError::Invalid {
                        message: format!("Can't create {path}: {error}"),
                    })?;
                (Some(path), !existed)
            }
        };
        let stored = folder.clone();
        let created = self
            .store
            .write(move |ctx| {
                let project = ctx.create_project(&name)?;
                if !instructions.is_empty() {
                    ctx.set_project_instructions(project.id, &instructions)?;
                }
                if let Some(folder) = &stored {
                    aitvaras_store::chats::set_folder(ctx, project.id, Some(folder))?;
                }
                if let Some(device) = &on {
                    ctx.set_project_created_on(project.id, device)?;
                }
                Ok(project)
            })
            .await;
        match created {
            Ok(project) => Ok(ProjectRow {
                folder,
                created_on,
                ..ProjectRow::from(&project)
            }),
            Err(error) => {
                if let (true, Some(folder)) = (made, folder) {
                    // Only an empty folder goes.
                    let _ = tokio::fs::remove_dir(folder).await;
                }
                Err(error.into())
            }
        }
    }

    /// The folder [`NewProjectFolder::Default`] would use for `name`.
    pub async fn default_project_folder(&self, name: &str) -> Result<String, CoreError> {
        let name = project_name(name)?;
        let store = self.store.clone();
        let used = tokio::task::spawn_blocking(move || store.read(aitvaras_store::chats::folders))
            .await
            .map_err(|error| CoreError::from(Caught::from(error)))??;
        // A project that doesn't exist yet: every used folder is another's.
        let fresh = aitvaras_model::ProjectId(uuid::Uuid::from_u128(u128::MAX));
        folders::free_default_folder(&self.home, &name, fresh, &used)
            .map(|path| path.to_string_lossy().into_owned())
            .ok_or_else(|| CoreError::Invalid {
                message: "No free folder name is left.".into(),
            })
    }

    /// Lets chats of `project` read the files of `reads`, or no longer: the
    /// project page's "Linked projects". Every device follows.
    pub async fn set_project_link(
        &self,
        project: &str,
        reads: &str,
        linked: bool,
        requested_by: Option<&DeviceId>,
    ) -> Result<(), CoreError> {
        let (project, reads) = (project_id(project)?, project_id(reads)?);
        let input = serde_json::json!({"project": project, "reads": reads, "linked": linked});
        self.user_call(crate::links::LINK_TOOL, input, Some(project), requested_by)
            .await
    }

    /// Renames a project on every device. Its folders keep their names.
    pub async fn rename_project(&self, project: &str, name: &str) -> Result<(), CoreError> {
        let project = project_id(project)?;
        let name = project_name(name)?;
        self.store
            .write(move |ctx| ctx.rename_project(project, &name))
            .await?;
        Ok(())
    }

    /// Puts a project in the place of another, on every device. In General's
    /// place means right after it.
    pub async fn move_project(&self, project: &str, target: &str) -> Result<(), CoreError> {
        let (project, target) = (project_id(project)?, project_id(target)?);
        self.store
            .write(move |ctx| ctx.move_project(project, target))
            .await?;
        Ok(())
    }

    /// Sets the project's icon on every device; `None` lets Aitvaras pick.
    pub async fn set_project_glyph(
        &self,
        project: &str,
        glyph: Option<&str>,
    ) -> Result<(), CoreError> {
        let project = project_id(project)?;
        let glyph = match glyph {
            None => "",
            Some(name) => {
                aitvaras_tools::glyphs::known(name).ok_or_else(|| CoreError::Invalid {
                    message: "That icon isn't in the set.".into(),
                })?
            }
        };
        self.store
            .write(move |ctx| ctx.set_project_glyph(project, glyph))
            .await?;
        Ok(())
    }

    /// Sets what every agent in the project is told, from the next turn.
    pub async fn set_project_instructions(
        &self,
        project: &str,
        instructions: &str,
    ) -> Result<(), CoreError> {
        let project = project_id(project)?;
        let instructions = project_instructions(instructions)?;
        self.store
            .write(move |ctx| ctx.set_project_instructions(project, &instructions))
            .await?;
        Ok(())
    }

    /// Sets where the project's files live (D22). Replicated, so every
    /// device sees it; a one-device project names a device this one knows.
    pub async fn set_project_storage(
        &self,
        project: &str,
        storage: ProjectStorage,
    ) -> Result<(), CoreError> {
        let project = project_id(project)?;
        if let ProjectStorage::OneDevice { device } = &storage {
            self.known_device(device)?;
        }
        let storage: aitvaras_model::StorageMode = storage.into();
        let git = storage == aitvaras_model::StorageMode::Git;
        // Said here: the device it is to live on may have every file from
        // this one, until something else is said.
        let to = match &storage {
            aitvaras_model::StorageMode::OneDevice { device }
                if Some(device) != self.device_id().as_ref() =>
            {
                Some(device.clone())
            }
            _ => None,
        };
        self.store
            .write(move |ctx| {
                ctx.set_project_storage(project, &storage)?;
                aitvaras_store::project_code::give_files(ctx, project, to.as_deref())
            })
            .await?;
        if git {
            self.keeper.became_git(project).await?;
        }
        Ok(())
    }

    /// Sets which device the project's new chats preselect.
    pub async fn set_project_runs_on(
        &self,
        project: &str,
        runs_on: NewChatsRunOn,
    ) -> Result<(), CoreError> {
        let project = project_id(project)?;
        if let NewChatsRunOn::Device { device } = &runs_on {
            self.known_device(device)?;
        }
        let runs_on: aitvaras_model::RunsOn = runs_on.into();
        self.store
            .write(move |ctx| ctx.set_project_runs_on(project, &runs_on))
            .await?;
        Ok(())
    }

    /// The devices as an agent may see them, for the gateway's
    /// `aitvaras_devices` tool.
    pub fn device_directory(self: &Arc<Self>) -> Arc<dyn aitvaras_tools::devices::DeviceDirectory> {
        Arc::new(DeviceFacts(Arc::downgrade(self)))
    }

    /// This device's mesh ID (hex), once the mesh is attached.
    pub fn device_id(&self) -> Option<String> {
        self.link.get().map(|l| l.network.local_id().to_hex())
    }

    pub(crate) fn runtime(&self) -> &Handle {
        &self.runtime
    }

    pub(crate) fn paired_devices(&self) -> Vec<DeviceId> {
        self.link.get().map_or_else(Vec::new, |l| l.client.paired())
    }

    pub(crate) fn online_devices(&self) -> Vec<DeviceId> {
        let Some(link) = self.link.get() else {
            return Vec::new();
        };
        link.client
            .devices()
            .borrow()
            .iter()
            .filter(|row| row.link == crate::DeviceLink::Online)
            .filter_map(|row| DeviceId::from_hex(&row.id))
            .collect()
    }

    /// Whether `device` can be one of the user's: before the mesh is there,
    /// nobody knows.
    pub(crate) fn may_exist(&self, device: &str) -> bool {
        self.link.get().is_none() || self.known_device(device).is_ok()
    }

    pub(crate) async fn act_on(
        &self,
        device: DeviceId,
        action: crate::remote::wire::Action,
    ) -> Result<crate::remote::wire::Reply, CoreError> {
        self.mesh_link()?.client.act(device, action).await
    }

    /// `device` is this device or a paired one.
    pub(crate) fn known_device(&self, device: &str) -> Result<DeviceId, CoreError> {
        let id = DeviceId::from_hex(device).ok_or_else(|| CoreError::not_found("device"))?;
        let mesh = self.mesh_link()?;
        if mesh.network.local_id() == id || mesh.client.paired().contains(&id) {
            Ok(id)
        } else {
            Err(CoreError::not_found("device"))
        }
    }

    pub async fn approve_pair(&self, card: &str) -> Result<(), CoreError> {
        self.approve_pair_on(card, None).await
    }

    pub(crate) async fn approve_pair_on(
        &self,
        card: &str,
        on: Option<String>,
    ) -> Result<(), CoreError> {
        Ok(self
            .engine
            .approve_on(card_id(card)?, ApprovalScope::Pair, on)
            .await?)
    }

    /// The answers on a card for servers (D42), by their names on it: which
    /// the chat may only look at and which it may change, and whether that
    /// holds for the project's chats. `approve` is "only look" at all.
    pub async fn approve_servers(
        &self,
        card: &str,
        look: Vec<String>,
        change: Vec<String>,
        always: bool,
    ) -> Result<(), CoreError> {
        self.approve_servers_on(card, look, change, always, None)
            .await
    }

    pub(crate) async fn approve_servers_on(
        &self,
        card: &str,
        look: Vec<String>,
        change: Vec<String>,
        always: bool,
        on: Option<String>,
    ) -> Result<(), CoreError> {
        let id = card_id(card)?;
        let asked = self
            .read_blocking(move |conn| aitvaras_store::approvals::get(conn, id))
            .await?
            .ok_or_else(|| CoreError::not_found("card"))?;
        let scope = aitvaras_chat::servers::answer_scope(
            &asked.tool,
            &asked.detail,
            &look,
            &change,
            always,
        )
        .ok_or_else(|| CoreError::Invalid {
            message: "Choose what this chat may do on these servers.".into(),
        })?;
        Ok(self.engine.approve_on(id, scope, on).await?)
    }

    /// The user ends the chat's work on one of their servers: its connection
    /// closes and what runs there through it stops.
    pub async fn end_server(&self, chat: &str, server: &str) -> Result<(), CoreError> {
        let chat = chat_id(chat)?;
        if let Some(servers) = self.servers.get() {
            return Ok(servers.end(chat, server).await?);
        }
        let (me, server) = (self.store.device_hex(), server.to_owned());
        self.store
            .write(move |ctx| aitvaras_store::servers::end(ctx, &me, chat, &server))
            .await?;
        Ok(())
    }

    /// "Allow once" (`for_project` false) or "Always allow in this project".
    pub async fn approve(&self, card: &str, for_project: bool) -> Result<(), CoreError> {
        self.approve_on(card, for_project, None).await
    }

    /// `on` names the other device the user answered on.
    pub(crate) async fn approve_on(
        &self,
        card: &str,
        for_project: bool,
        on: Option<String>,
    ) -> Result<(), CoreError> {
        let scope = if for_project {
            ApprovalScope::Project
        } else {
            ApprovalScope::Once
        };
        Ok(self.engine.approve_on(card_id(card)?, scope, on).await?)
    }

    pub async fn deny(&self, card: &str, reason: Option<String>) -> Result<(), CoreError> {
        self.deny_on(card, reason, None).await
    }

    pub(crate) async fn deny_on(
        &self,
        card: &str,
        reason: Option<String>,
        on: Option<String>,
    ) -> Result<(), CoreError> {
        let reason = reason
            .map(|r| r.trim().to_owned())
            .filter(|r| !r.is_empty());
        Ok(self.engine.deny_on(card_id(card)?, reason, on).await?)
    }

    /// What a command does, in one sentence of the agent's small model
    /// (D30); `None` where explanations are off for that agent. It only
    /// informs: nothing here decides by it.
    pub async fn explain(
        &self,
        target: &crate::ExplainTarget,
    ) -> Result<Option<String>, CoreError> {
        use aitvaras_chat::Explains;
        let what = match target {
            crate::ExplainTarget::Card { card } => Explains::Card(card_id(card)?),
            crate::ExplainTarget::Row { chat, seq } => Explains::Row {
                chat: chat_id(chat)?,
                seq: *seq,
            },
            crate::ExplainTarget::Activity { seq } => Explains::Activity(*seq),
        };
        Ok(self.chats.explain(what, LOCAL_ONLY).await?)
    }

    /// Asks for the user's OK to update this device's app from `running`
    /// to `offered` (D32), then has `installer` install exactly that
    /// version. `Ok(false)` when the user says no. `keychain_asks`: the
    /// card says macOS will ask for the Keychain item once afterwards.
    pub async fn update_app(
        &self,
        app: String,
        running: String,
        offered: String,
        keychain_asks: bool,
        installer: Arc<dyn crate::AppInstaller>,
        on_approval: impl FnOnce(String, String) + Send + 'static,
    ) -> Result<bool, CoreError> {
        crate::app_update::update_app(
            &self.engine,
            self.store.ids().as_ref(),
            app,
            running,
            offered,
            crate::app_update::Install::App {
                installer,
                keychain_asks,
            },
            move |card, summary| on_approval(card.to_string(), summary),
        )
        .await
    }

    /// The same for the Android app: once approved, `offered` is downloaded
    /// from `releases` into `folder` and checked, and only then `installer`
    /// gets it.
    #[allow(clippy::too_many_arguments)]
    pub async fn update_android_app(
        &self,
        app: String,
        running: String,
        offered: String,
        releases: crate::AppReleases,
        folder: PathBuf,
        installer: Arc<dyn crate::PackageInstaller>,
        on_approval: impl FnOnce(String, String) + Send + 'static,
    ) -> Result<bool, CoreError> {
        crate::app_update::update_app(
            &self.engine,
            self.store.ids().as_ref(),
            app,
            running,
            offered,
            crate::app_update::Install::Android {
                releases,
                folder,
                installer,
            },
            move |card, summary| on_approval(card.to_string(), summary),
        )
        .await
    }

    /// Has the app install `offered` without a card, where the user turned
    /// "Update on its own" on (D32).
    pub async fn update_app_on_its_own(
        &self,
        app: String,
        running: String,
        offered: String,
        installer: Arc<dyn crate::AppInstaller>,
    ) -> Result<bool, CoreError> {
        crate::app_update::update_app_on_its_own(
            &self.engine,
            self.store.ids().as_ref(),
            app,
            running,
            offered,
            installer,
        )
        .await
    }

    /// Requests a one-time local approval and waits for the outcome.
    pub async fn clear_activity(
        &self,
        days: u32,
        on_approval: impl FnOnce(String, String) + Send + 'static,
    ) -> Result<Option<u64>, CoreError> {
        Ok(self
            .engine
            .clear_activity(days, move |card, summary| {
                on_approval(card.to_string(), summary);
            })
            .await?)
    }

    /// Searches the activity log; at most `limit` hits, newest first.
    pub async fn search_activity(
        &self,
        query: String,
        limit: u32,
    ) -> Result<ActivitySearch, CoreError> {
        let store = self.store.clone();
        let limit = limit.min(MAX_SEARCH_HITS);
        let hits = tokio::task::spawn_blocking(move || {
            store.read(|conn| activity::search(conn, &query, limit))
        })
        .await
        .map_err(|error| CoreError::from(Caught::from(error)))??;
        Ok(hits.into())
    }

    /// Starts a demo tool call in the background and returns its
    /// invocation ID. A `WriteNote` waits on its card until it's answered.
    pub fn run_demo(
        &self,
        action: DemoAction,
        project: Option<String>,
    ) -> Result<String, CoreError> {
        let project = project.as_deref().map(project_id).transpose()?;
        let id = InvocationId::new(self.store.ids().as_ref());
        let n = self.demo_count.fetch_add(1, Ordering::Relaxed) + 1;
        let call = demo_call(action, project, n);
        let engine = self.engine.clone();
        self.runtime
            .spawn(async move { engine.invoke(id, call).await });
        Ok(id.to_string())
    }

    /// Adds `entries` logged demo calls, for trying long lists. Calls run
    /// concurrently so the store commits them in large groups.
    pub async fn seed_demo(&self, entries: u32) -> Result<(), CoreError> {
        const CHUNK: u32 = 512;
        let mut done = 0;
        while done < entries {
            let size = CHUNK.min(entries - done);
            let start = self
                .demo_count
                .fetch_add(u64::from(size), Ordering::Relaxed);
            let mut calls = tokio::task::JoinSet::new();
            for n in start + 1..=start + u64::from(size) {
                let engine = self.engine.clone();
                let id = InvocationId::new(self.store.ids().as_ref());
                let call = demo_call(DemoAction::Tidy, None, n);
                calls.spawn(async move { engine.invoke(id, call).await });
            }
            while let Some(result) = calls.join_next().await {
                result.map_err(|_| CoreError::Storage {
                    message: "seeding was cancelled".into(),
                })??;
            }
            done += size;
        }
        Ok(())
    }

    /// Counters for the performance budgets.
    pub fn metrics(&self) -> MetricsSnapshot {
        self.metrics.snapshot()
    }
}

/// What may be attached to a chat: nothing an agent on this device couldn't
/// read itself, wherever `env` moves its credentials (D31).
fn attachment_guard(
    home: &std::path::Path,
    state_dir: Option<&std::path::Path>,
    workspace: &std::path::Path,
    env: &[(String, String)],
) -> aitvaras_agents::sandbox::Host {
    let mut deny = aitvaras_agents::sandbox::moved_credentials(env);
    deny.extend(state_dir.map(std::path::Path::to_path_buf));
    aitvaras_agents::sandbox::Host {
        home: Some(home.to_path_buf()),
        deny,
        read: vec![workspace.to_path_buf()],
        ..Default::default()
    }
}

fn demo_call(action: DemoAction, project: Option<ProjectId>, n: u64) -> ToolCall {
    ToolCall {
        tool: action.tool().to_owned(),
        input: action.input(n),
        project,
        provenance: Provenance {
            trigger: Trigger::User,
            ..Provenance::default()
        },
        chat_mode: false,
        mode: Mode::Auto,
    }
}

/// The local-only switch (D4). There is none yet: whoever builds it puts its
/// value here, and nothing that asks for it needs another change.
const LOCAL_ONLY: bool = false;

fn card_id(id: &str) -> Result<CardId, CoreError> {
    id.parse()
        .map_err(|_| CoreError::not_found("approval card"))
}

/// What the activity log says about a call that another device made.
pub(crate) fn asked_by(device: &DeviceId) -> String {
    let id: String = device.to_hex().chars().take(12).collect();
    format!("request from device {id}")
}

pub(crate) fn chat_id(id: &str) -> Result<ChatId, CoreError> {
    id.parse().map_err(|_| CoreError::not_found("chat"))
}

/// Staged attachments' IDs. One that isn't an ID was never staged.
fn attachment_ids(ids: &[String]) -> Result<Vec<uuid::Uuid>, CoreError> {
    ids.iter()
        .map(|id| {
            id.parse().map_err(|_| CoreError::Invalid {
                message: "that attachment is gone; attach the file again".into(),
            })
        })
        .collect()
}

fn mcp_server_id(id: &str) -> Result<uuid::Uuid, CoreError> {
    id.parse().map_err(|_| CoreError::not_found("MCP server"))
}

/// One question's answer.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct QuestionAnswer {
    pub question: String,
    pub values: Vec<String>,
}

impl From<ChatError> for CoreError {
    fn from(error: ChatError) -> Self {
        match error {
            ChatError::NotFound(what) => CoreError::not_found(what),
            ChatError::Busy => CoreError::Invalid {
                message: "The agent is still working. Stop it or wait until it's done.".into(),
            },
            ChatError::Moving => CoreError::Invalid {
                message: "This chat is moving to another device.".into(),
            },
            ChatError::NotStopped => CoreError::AlreadyDecided {
                message: "This turn was already continued, or a newer one ran.".into(),
            },
            ChatError::Invalid(message) => CoreError::Invalid { message },
            ChatError::GitState(message) => CoreError::GitStateChanged { message },
            ChatError::Store(error) => error.into(),
        }
    }
}

pub(crate) fn project_id(id: &str) -> Result<ProjectId, CoreError> {
    id.parse().map_err(|_| CoreError::not_found("project"))
}

fn memory_id(id: &str) -> Result<uuid::Uuid, CoreError> {
    id.parse().map_err(|_| CoreError::not_found("memory"))
}

fn scope_input(scope: &MemoryScopeInput) -> Result<ProjectId, CoreError> {
    match scope {
        MemoryScopeInput::General => Ok(ProjectId::GENERAL),
        MemoryScopeInput::Project { project_id: id } => project_id(id),
    }
}

/// Refuses a project that doesn't exist or was deleted: its memories would
/// go to the trash at the next cleanup.
fn live_scope(
    conn: &rusqlite::Connection,
    scope: ProjectId,
) -> Result<(), aitvaras_store::StoreError> {
    if scope == ProjectId::GENERAL || aitvaras_store::ops::get_project(conn, scope)?.is_some() {
        Ok(())
    } else {
        Err(aitvaras_store::StoreError::NotFound("project"))
    }
}

/// The chat service's view of this device (agents.md, "Where the agent
/// runs").
struct DeviceFacts(std::sync::Weak<Core>);

#[async_trait::async_trait]
impl aitvaras_chat::TurnContext for DeviceFacts {
    async fn code(&self, project: ProjectId) -> aitvaras_chat::CodeHere {
        match self.0.upgrade() {
            Some(core) => core.code().here(project).await,
            None => aitvaras_chat::CodeHere::Yes,
        }
    }

    async fn siblings(&self, project: ProjectId, chat: ChatId) -> Vec<aitvaras_chat::Sibling> {
        let Some(core) = self.0.upgrade() else {
            return Vec::new();
        };
        core.siblings(project, chat, std::time::Duration::from_millis(300))
            .await
            .unwrap_or_default()
    }

    fn device(&self) -> Option<String> {
        self.0.upgrade()?.device_id()
    }

    fn facts(&self, folder: &std::path::Path) -> Option<String> {
        let core = self.0.upgrade()?;
        let link = core.link.get();
        let name = link
            .and_then(|l| l.name.get())
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| "this device".to_owned());
        let others: Vec<String> = link
            .map(|l| {
                l.client
                    .devices()
                    .borrow()
                    .iter()
                    .map(|row| {
                        let state = if row.link == crate::DeviceLink::Online {
                            "online"
                        } else {
                            "offline"
                        };
                        format!("{} ({state})", row.name)
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(facts_line(&name, folder, &others))
    }
}

impl aitvaras_tools::devices::DeviceDirectory for DeviceFacts {
    fn devices(&self) -> Vec<aitvaras_tools::devices::DeviceInfo> {
        use aitvaras_tools::devices::{DeviceInfo, ModelInfo};
        let Some(core) = self.0.upgrade() else {
            return Vec::new();
        };
        let models = |agents: Vec<String>| -> Vec<ModelInfo> {
            agents
                .into_iter()
                .map(|name| ModelInfo { name, cloud: true })
                .collect()
        };
        let capabilities = |models: &[ModelInfo]| -> Vec<String> {
            if models.is_empty() {
                Vec::new()
            } else {
                vec!["chats".to_owned()]
            }
        };
        let link = core.link.get();
        let name = link
            .and_then(|l| l.name.get())
            .unwrap_or_else(|| "This device".to_owned());
        // Read now: one installed or removed since the start counts (#565).
        let mine = models(link.map(|l| l.info.agents()).unwrap_or_default());
        let mut devices = vec![DeviceInfo {
            name,
            this_device: true,
            online: true,
            os: Some(aitvaras_peer::protocol::os_name().to_owned()),
            capabilities: capabilities(&mine),
            models: mine,
        }];
        if let Some(link) = link {
            for row in link.client.devices().borrow().iter() {
                let Some(id) = DeviceId::from_hex(&row.id) else {
                    continue;
                };
                let (os, agents) = link.client.report(&id);
                let theirs = models(agents);
                devices.push(DeviceInfo {
                    name: row.name.clone(),
                    this_device: false,
                    online: row.link == crate::DeviceLink::Online,
                    os,
                    capabilities: capabilities(&theirs),
                    models: theirs,
                });
            }
        }
        devices
    }

    /// The agent CLIs are all cloud agents, so the gateway lists them.
    fn local_only(&self) -> bool {
        LOCAL_ONLY
    }
}

/// "You run on Server (Linux, aarch64) in `/srv/app`; devices: Mac
/// (online)." Names come from the devices themselves, so they're quoted as
/// data; no address, port or key ever appears.
pub(crate) fn facts_line(name: &str, folder: &std::path::Path, others: &[String]) -> String {
    let os = aitvaras_peer::protocol::os_name();
    let clean = |text: &str| -> String {
        text.chars()
            .filter(|c| !c.is_control())
            .take(64)
            .collect::<String>()
    };
    let mut line = format!(
        "[Aitvaras] You run on {} ({os}, {}) in `{}`",
        clean(name),
        std::env::consts::ARCH,
        folder.display()
    );
    if others.is_empty() {
        line.push('.');
    } else {
        let list: Vec<String> = others.iter().map(|o| clean(o)).collect();
        line.push_str(&format!("; other devices: {}.", list.join(", ")));
    }
    line
}

/// Another paired device's screens and actions, as [`Core::on`] gives
/// them. The same listeners as for this device's screens (D6).
#[derive(Clone)]
pub struct RemoteDevice {
    core: std::sync::Weak<Core>,
    pub(crate) client: Arc<RemoteClient>,
    device: DeviceId,
    pub(crate) runtime: Handle,
}

impl fmt::Debug for RemoteDevice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteDevice")
            .field("device", &self.device)
            .finish()
    }
}

/// What a login request answered: the login and its approval card.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct LoginRequest {
    pub login: String,
    pub card: String,
}

pub(crate) fn unexpected() -> CoreError {
    CoreError::Unreachable {
        message: "The other device gave an unexpected answer.".into(),
    }
}

impl RemoteDevice {
    pub(crate) fn device(&self) -> DeviceId {
        self.device
    }

    pub(crate) fn local(&self) -> Result<Arc<Core>, CoreError> {
        self.core
            .upgrade()
            .ok_or_else(|| CoreError::not_found("device"))
    }

    pub fn id(&self) -> String {
        self.device.to_hex()
    }

    pub(crate) fn plain<P, L>(
        &self,
        spec: ScreenSpec,
        listener: Arc<L>,
        call: fn(&L, Vec<P>),
    ) -> Subscription
    where
        P: serde::de::DeserializeOwned + Send + 'static,
        L: ?Sized + Send + Sync + 'static,
    {
        let _guard = self.runtime.enter();
        self.client
            .subscribe(self.device, spec, None, move |patches| {
                call(&listener, patches)
            })
    }

    pub fn subscribe_projects(&self, listener: Arc<dyn ProjectsListener>) -> Subscription {
        self.plain::<ProjectsPatch, _>(ScreenSpec::Projects, listener, |l, p| l.on_patches(p))
    }

    pub fn subscribe_chats(&self, listener: Arc<dyn ChatsListener>) -> Subscription {
        // The other device's text (D19): what it offers to switch to is
        // checked like its model lists.
        self.plain::<ChatsPatch, _>(ScreenSpec::Chats, listener, |l, p| {
            l.on_patches(p.into_iter().map(ChatsPatch::received).collect());
        })
    }

    /// The device's subchats of `parent` (#595).
    pub fn subscribe_subchats(
        &self,
        parent: &str,
        listener: Arc<dyn crate::SubchatsListener>,
    ) -> Subscription {
        let parent = parent.to_owned();
        self.plain::<crate::SubchatsPatch, _>(ScreenSpec::Subchats { parent }, listener, |l, p| {
            l.on_patches(p)
        })
    }

    /// The device's chats with a card the user can answer.
    pub fn subscribe_waiting(&self, listener: Arc<dyn crate::SubchatsListener>) -> Subscription {
        self.plain::<crate::SubchatsPatch, _>(ScreenSpec::Waiting, listener, |l, p| l.on_patches(p))
    }

    pub fn subscribe_approvals(&self, listener: Arc<dyn ApprovalsListener>) -> Subscription {
        self.plain::<ApprovalsPatch, _>(ScreenSpec::Approvals, listener, |l, p| l.on_patches(p))
    }

    /// The device's own settings, for its page in Settings (#232).
    pub fn subscribe_settings(
        &self,
        listener: Arc<dyn crate::settings::SettingsListener>,
    ) -> Subscription {
        self.plain::<crate::settings::SettingsPatch, _>(ScreenSpec::Settings, listener, |l, p| {
            l.on_patches(p)
        })
    }

    /// Changes one of the device's own settings, or with `value_json`
    /// `None` resets it. Offline, it fails at once with the reason.
    pub async fn set_setting(
        &self,
        setting: &str,
        value_json: Option<String>,
    ) -> Result<(), CoreError> {
        self.done(Action::SetSetting {
            setting: setting.to_owned(),
            value_json,
        })
        .await
    }

    /// Decisions are sent directly to the owning device and never queued.
    pub async fn decide_proposal(
        &self,
        id: String,
        revision: u32,
        approve: bool,
        credentials: Vec<crate::proposals::ProposalCredential>,
    ) -> Result<(), CoreError> {
        self.done(Action::DecideProposal {
            id,
            revision,
            approve,
            credentials,
        })
        .await
    }

    pub async fn review_proposal_server(
        &self,
        proposal: String,
        server: String,
        picks: Option<Vec<crate::proposals::ProposalToolChoice>>,
    ) -> Result<(), CoreError> {
        self.done(Action::ReviewProposalServer {
            proposal,
            server,
            picks,
        })
        .await
    }

    /// Sent directly like a decision's credentials, never queued.
    pub async fn enter_server_key(
        &self,
        proposal: String,
        server: String,
        keys: Vec<crate::proposals::ProposalCredential>,
    ) -> Result<(), CoreError> {
        self.done(Action::EnterServerKey {
            proposal,
            server,
            keys,
        })
        .await
    }

    pub async fn decline_proposal_server(
        &self,
        proposal: String,
        server: String,
    ) -> Result<(), CoreError> {
        self.done(Action::DeclineProposalServer { proposal, server })
            .await
    }

    pub async fn allow_proposal_again(&self, id: String, revision: u32) -> Result<(), CoreError> {
        self.done(Action::AllowProposalAgain { id, revision }).await
    }

    /// The device's own page: status, agent CLIs, sign-ins.
    pub fn subscribe_device(&self, listener: Arc<dyn DeviceListener>) -> Subscription {
        let _guard = self.runtime.enter();
        let (client, device) = (Arc::downgrade(&self.client), self.device);
        self.client.subscribe(
            self.device,
            ScreenSpec::Device { gitlab: true },
            None,
            move |mut patches: Vec<DevicePatch>| {
                for DevicePatch::Reset { details } in &mut patches {
                    details.name_programs();
                }
                // Before the app sees them: it may start the next sign-in on
                // the same port at once.
                if let (Some(client), Some(DevicePatch::Reset { details })) =
                    (client.upgrade(), patches.last())
                {
                    client.stop_ended_relays(device, &details.logins);
                    client.remember_programs(device, details);
                    client.tell_asks(device, details);
                }
                listener.on_patches(patches);
            },
        )
    }

    pub fn subscribe_transcript(
        &self,
        chat: &str,
        window: WindowRequest,
        listener: Arc<dyn TranscriptListener>,
    ) -> WindowSubscription {
        let (sender, request) = watch::channel(window);
        let spec = ScreenSpec::Transcript {
            conversations: true,
            commands: true,
            handed: true,
            pictures: true,
            chat: chat.to_owned(),
            window,
        };
        let _guard = self.runtime.enter();
        // A chat ID this device can't read gets the owner's answer alone.
        let Ok(id) = chat_id(chat) else {
            let subscription = self.client.subscribe::<TranscriptPatch, _>(
                self.device,
                spec,
                Some(request),
                move |patches| listener.on_patches(patches),
            );
            return WindowSubscription::new(subscription, sender);
        };
        // The owner's transcript, with this device's kept messages in its
        // queue (remote/outbox.rs).
        let merge = KeptMerge::new(self.client.clone(), self.device, id);
        let (client, device) = (self.client.clone(), self.device);
        let task = tokio::spawn(async move {
            let owner = {
                let merge = merge.clone();
                let listener = listener.clone();
                run_subscription::<TranscriptPatch, _>(
                    client,
                    device,
                    spec,
                    Some(request),
                    move |patches| {
                        merge.owner_batch(patches, |p| listener.on_patches(p));
                    },
                )
            };
            let kept = merge.follow(|p| listener.on_patches(p));
            tokio::join!(owner, kept);
        });
        WindowSubscription::new(Subscription::from_task(task), sender)
    }

    pub(crate) async fn act(&self, action: Action) -> Result<Reply, CoreError> {
        let client = self.client.clone();
        let device = self.device;
        self.runtime
            .spawn(async move { client.act(device, action).await })
            .await
            .map_err(|error| CoreError::from(Caught::from(error)))?
    }

    pub(crate) async fn done(&self, action: Action) -> Result<(), CoreError> {
        match self.act(action).await? {
            Reply::Done => Ok(()),
            _ => Err(unexpected()),
        }
    }

    pub async fn start_chat(
        &self,
        project: &str,
        agent: ChatAgent,
        text: &str,
    ) -> Result<String, CoreError> {
        match self
            .act(Action::StartChat {
                project: project.to_owned(),
                agent,
                text: text.to_owned(),
                attempt: None,
            })
            .await?
        {
            Reply::Created { id } => Ok(id),
            _ => Err(unexpected()),
        }
    }

    pub async fn start_chat_in_mode(
        &self,
        project: &str,
        agent: ChatAgent,
        text: &str,
        mode: ChatMode,
    ) -> Result<String, CoreError> {
        match self
            .act(Action::StartChatInMode {
                project: project.to_owned(),
                agent,
                text: text.to_owned(),
                mode,
                attempt: None,
            })
            .await?
        {
            Reply::Created { id } => Ok(id),
            _ => Err(unexpected()),
        }
    }

    /// Starts a chat there with a model and effort from its list
    /// ([`Self::agent_models`]); `None` takes that device's own choice
    /// (#282). The device checks them against its own list. `worktree` and
    /// the files staged here (`attachments`) as in [`Core::start_chat_with`].
    #[allow(clippy::too_many_arguments)]
    pub async fn start_chat_with(
        &self,
        project: &str,
        agent: impl Into<AgentPick>,
        text: &str,
        mode: Option<ChatMode>,
        worktree: bool,
        attachments: &[String],
        model: Option<String>,
        effort: Option<String>,
    ) -> Result<String, CoreError> {
        let AgentPick { agent, account } = agent.into();
        if worktree || !attachments.is_empty() {
            let ids = attachment_ids(attachments)?;
            let core = self
                .core
                .upgrade()
                .ok_or_else(|| CoreError::not_found("device"))?;
            let client = self.client.clone();
            let device = self.device;
            let chat = crate::remote::attachments::NewChat {
                project: project.to_owned(),
                agent: AgentPick::new(agent, account),
                text: text.to_owned(),
                mode,
                model,
                effort,
                worktree,
                parent: None,
            };
            return self
                .runtime
                .spawn(async move { client.start_with_options(&core, device, chat, ids).await })
                .await
                .map_err(|_| unexpected())?;
        }
        let action = if model.is_none() && effort.is_none() && account.is_none() {
            // What an older device understands.
            match mode {
                Some(mode) => Action::StartChatInMode {
                    project: project.to_owned(),
                    agent,
                    text: text.to_owned(),
                    mode,
                    attempt: None,
                },
                None => Action::StartChat {
                    project: project.to_owned(),
                    agent,
                    text: text.to_owned(),
                    attempt: None,
                },
            }
        } else {
            Action::StartChatWithModel {
                project: project.to_owned(),
                agent,
                text: text.to_owned(),
                mode,
                model,
                effort,
                account,
                attempt: None,
            }
        };
        match self.act(action).await? {
            Reply::Created { id } => Ok(id),
            _ => Err(unexpected()),
        }
    }

    /// The models `agent` offers on that device, from its last status
    /// report, checked here; empty before one arrived or when its CLI
    /// listed none (#282).
    pub fn agent_models(&self, agent: ChatAgent) -> Vec<ChatModel> {
        self.client
            .agent_models(&self.device, agent.kind())
            .into_iter()
            .map(ChatModel::from)
            .collect()
    }

    /// Why that device can't offer a model another of the user's devices
    /// has ([`Core::model_update_notes`]), from its last status report.
    pub async fn model_update_notes(&self, agent: ChatAgent) -> Result<Vec<String>, CoreError> {
        let kind = agent.kind();
        let Some(core) = self.core.upgrade() else {
            return Ok(Vec::new());
        };
        let here = self.client.offered(&self.device, kind);
        let mut others = vec![core.offered_here(kind).await?];
        others.extend(
            self.client
                .paired()
                .iter()
                .filter(|device| **device != self.device)
                .map(|device| self.client.offered(device, kind)),
        );
        Ok(crate::remote::models::update_notes(
            &core.device_name(&self.device),
            aitvaras_chat::agent_title(kind),
            &here,
            &others,
        ))
    }

    /// What to tell the user in a chat with `agent` there when that device's
    /// CLI is outdated ([`Core::outdated_agent`]).
    pub async fn outdated_agent(
        &self,
        agent: ChatAgent,
    ) -> Result<Option<OutdatedAgent>, CoreError> {
        let kind = agent.kind();
        let Some(core) = self.core.upgrade() else {
            return Ok(None);
        };
        let here = self.client.offered(&self.device, kind);
        let mut others = vec![core.offered_here(kind).await?];
        others.extend(
            self.client
                .paired()
                .iter()
                .filter(|device| **device != self.device)
                .map(|device| self.client.offered(device, kind)),
        );
        let name = core.device_name(&self.device);
        core.outdated(self.device.to_hex(), &name, agent, &here, &others)
            .await
    }

    /// Hides it here ([`Core::hide_outdated_agent`]); nothing is sent there.
    pub async fn hide_outdated_agent(
        &self,
        agent: ChatAgent,
        version: String,
    ) -> Result<(), CoreError> {
        match self.core.upgrade() {
            Some(core) => {
                core.hide_outdated(self.device.to_hex(), agent, version)
                    .await
            }
            None => Ok(()),
        }
    }

    /// [`Core::listed_servers`] of a chat there: its project's folder is
    /// there, and so are the servers' commands.
    pub async fn listed_servers(&self, chat: &str) -> Result<Vec<String>, CoreError> {
        let chat = chat.to_owned();
        let asked = Action::ListedServers { chat };
        match self.act(asked).await? {
            Reply::ListedServers { names } => Ok(names),
            _ => Err(unexpected()),
        }
    }

    /// [`Core::answer_listed_servers`] there. The cards come with the chat.
    pub async fn answer_listed_servers(&self, chat: &str, review: bool) -> Result<(), CoreError> {
        let chat = chat.to_owned();
        self.done(Action::AnswerListedServers { chat, review })
            .await
    }

    /// Keeps a chat there on its model's version ([`Core::keep_chat_model`]).
    pub async fn keep_chat_model(&self, chat: &str) -> Result<(), CoreError> {
        self.done(Action::KeepChatModel {
            chat: chat.to_owned(),
        })
        .await
    }

    /// Changes a chat's model and effort there from its next turn; refused
    /// for one that device's CLI doesn't offer.
    pub async fn set_chat_model(
        &self,
        chat: &str,
        model: &str,
        effort: &str,
    ) -> Result<(), CoreError> {
        self.done(Action::SetChatModel {
            chat: chat.to_owned(),
            model: model.to_owned(),
            effort: effort.to_owned(),
        })
        .await
    }

    /// Switches a chat there to another agent from its next turn (#282).
    pub async fn set_chat_agent(
        &self,
        chat: &str,
        agent: impl Into<AgentPick>,
        model: &str,
        effort: &str,
    ) -> Result<(), CoreError> {
        let AgentPick { agent, account } = agent.into();
        self.done(Action::SetChatAgent {
            account,
            chat: chat.to_owned(),
            agent,
            model: model.to_owned(),
            effort: effort.to_owned(),
        })
        .await
    }

    pub async fn set_chat_mode(&self, chat: &str, mode: ChatMode) -> Result<(), CoreError> {
        self.done(Action::SetChatMode {
            chat: chat.to_owned(),
            mode,
        })
        .await
    }

    pub async fn set_full_access(&self, chat: &str, open: bool) -> Result<(), CoreError> {
        self.done(Action::SetFullAccess {
            chat: chat.to_owned(),
            open,
        })
        .await
    }

    pub async fn set_leaves_sandbox(&self, chat: &str, leaves: bool) -> Result<(), CoreError> {
        self.done(Action::SetLeavesSandbox {
            chat: chat.to_owned(),
            leaves,
        })
        .await
    }

    pub async fn end_full_access(&self, chat: &str) -> Result<(), CoreError> {
        self.done(Action::EndFullAccess {
            chat: chat.to_owned(),
        })
        .await
    }

    pub async fn add_full_access_hour(&self, chat: &str) -> Result<(), CoreError> {
        self.done(Action::AddFullAccessHour {
            chat: chat.to_owned(),
        })
        .await
    }

    pub async fn rename_chat(&self, chat: &str, title: &str) -> Result<(), CoreError> {
        self.done(Action::RenameChat {
            chat: chat.to_owned(),
            title: title.to_owned(),
        })
        .await
    }

    pub async fn set_chat_glyph(&self, chat: &str, glyph: &str) -> Result<(), CoreError> {
        self.done(Action::SetChatGlyph {
            chat: chat.to_owned(),
            glyph: glyph.to_owned(),
        })
        .await
    }

    pub async fn set_chat_archived(&self, chat: &str, archived: bool) -> Result<(), CoreError> {
        self.done(Action::SetChatArchived {
            chat: chat.to_owned(),
            archived,
        })
        .await
    }

    /// Sends a message, or keeps it here while the device is offline
    /// ("Queued, delivers when ‹device› is online").
    pub async fn send_message(&self, chat: &str, text: &str) -> Result<(), CoreError> {
        self.send_message_at(chat, text, &[], SendTiming::AfterTurn)
            .await
    }

    async fn send_text(&self, chat: &str, text: &str, timing: SendTiming) -> Result<(), CoreError> {
        let chat = chat_id(chat)?;
        let client = self.client.clone();
        let device = self.device;
        let text = text.to_owned();
        self.runtime
            .spawn(async move { client.send_or_keep(device, chat, &text, timing).await })
            .await
            .map_err(|error| CoreError::from(Caught::from(error)))?
    }

    pub async fn send_message_with(
        &self,
        chat: &str,
        text: &str,
        attachments: &[String],
    ) -> Result<(), CoreError> {
        self.send_message_at(chat, text, attachments, SendTiming::AfterTurn)
            .await
    }

    /// [`RemoteDevice::send_message_with`], with the user's choice of what
    /// it does while a turn runs.
    pub async fn send_message_at(
        &self,
        chat: &str,
        text: &str,
        attachments: &[String],
        timing: SendTiming,
    ) -> Result<(), CoreError> {
        if attachments.is_empty() {
            return self.send_text(chat, text, timing).await;
        }
        let chat = chat_id(chat)?;
        let ids = attachment_ids(attachments)?;
        let core = self
            .core
            .upgrade()
            .ok_or_else(|| CoreError::not_found("device"))?;
        let client = self.client.clone();
        let device = self.device;
        let text = text.to_owned();
        self.runtime
            .spawn(async move {
                client
                    .send_with_attachments(&core, device, chat, text, ids, timing)
                    .await
            })
            .await
            .map_err(|_| unexpected())?
    }

    pub async fn open_attachment(
        &self,
        chat: &str,
        seq: u64,
        id: &str,
    ) -> Result<String, CoreError> {
        let chat = chat_id(chat)?;
        let id = uuid::Uuid::parse_str(id).map_err(|_| CoreError::not_found("attachment"))?;
        let core = self
            .core
            .upgrade()
            .ok_or_else(|| CoreError::not_found("device"))?;
        let client = self.client.clone();
        let device = self.device;
        self.runtime
            .spawn(async move {
                crate::remote::attachments::open_remote(
                    &client,
                    core.chats().attachments(),
                    device,
                    chat,
                    seq,
                    id,
                    None,
                )
                .await
            })
            .await
            .map_err(|_| unexpected())?
    }

    pub async fn stop_chat(&self, chat: &str) -> Result<(), CoreError> {
        self.done(Action::StopChat {
            chat: chat.to_owned(),
        })
        .await
    }

    /// Stops the chat there and all of its subchats. Returns the devices it
    /// couldn't reach.
    pub async fn stop_all(&self, chat: &str) -> Result<Vec<String>, CoreError> {
        let chat = chat.to_owned();
        match self.act(Action::StopAll { chat }).await? {
            Reply::Stopped { unreachable } => Ok(unreachable),
            _ => Err(unexpected()),
        }
    }

    /// "New subchat" under a chat on that device.
    #[allow(clippy::too_many_arguments)]
    pub async fn start_subchat(
        &self,
        parent: &str,
        project: &str,
        agent: impl Into<AgentPick>,
        text: &str,
        mode: Option<ChatMode>,
        worktree: bool,
        attachments: &[String],
        model: Option<String>,
        effort: Option<String>,
    ) -> Result<String, CoreError> {
        let ids = attachment_ids(attachments)?;
        let core = self
            .core
            .upgrade()
            .ok_or_else(|| CoreError::not_found("device"))?;
        let (client, device) = (self.client.clone(), self.device);
        let chat = crate::remote::attachments::NewChat {
            project: project.to_owned(),
            agent: agent.into(),
            text: text.to_owned(),
            mode,
            model,
            effort,
            worktree,
            parent: Some(parent.to_owned()),
        };
        self.runtime
            .spawn(async move { client.start_with_options(&core, device, chat, ids).await })
            .await
            .map_err(|_| unexpected())?
    }

    pub async fn decide_worker(
        &self,
        creator: &str,
        id: &str,
        edit: Option<workers::WorkerEdit>,
    ) -> Result<(), CoreError> {
        self.done(Action::DecideWorker {
            creator: creator.into(),
            id: id.into(),
            edit,
        })
        .await
    }
    pub async fn cancel_message(&self, chat: &str, message: &str) -> Result<(), CoreError> {
        self.done(Action::CancelMessage {
            chat: chat.into(),
            message: message.into(),
        })
        .await
    }

    /// One action on the chat's turn flow, on the device that owns it.
    pub async fn turn_action(
        &self,
        chat: &str,
        action: crate::turn_flow::TurnAction,
    ) -> Result<(), CoreError> {
        if let Ok(id) = chat_id(chat) {
            let client = self.client.clone();
            let device = self.device;
            let probe = action.clone();
            let kept = self
                .runtime
                .spawn(async move { client.kept_action(device, id, &probe).await })
                .await
                .map_err(|error| CoreError::from(Caught::from(error)))?;
            if let Some(result) = kept {
                return result;
            }
        }
        self.done(Action::Turn {
            chat: chat.to_owned(),
            action,
        })
        .await
    }

    pub async fn answer_plan(
        &self,
        chat: &str,
        request: &str,
        approve: bool,
        feedback: Option<String>,
    ) -> Result<(), CoreError> {
        self.done(Action::AnswerPlan {
            chat: chat.to_owned(),
            request: request.to_owned(),
            approve,
            feedback,
        })
        .await
    }

    pub async fn answer_questions(
        &self,
        chat: &str,
        request: &str,
        answers: Vec<QuestionAnswer>,
    ) -> Result<(), CoreError> {
        self.done(Action::AnswerQuestions {
            chat: chat.to_owned(),
            request: request.to_owned(),
            answers,
        })
        .await
    }

    pub async fn mark_chat_seen(&self, chat: &str) -> Result<(), CoreError> {
        self.done(Action::MarkChatSeen {
            chat: chat.to_owned(),
        })
        .await
    }

    pub async fn approve_pair(&self, card: &str) -> Result<(), CoreError> {
        self.done(Action::ApprovePair {
            card: card.to_owned(),
        })
        .await
    }

    pub async fn approve_servers(
        &self,
        card: &str,
        look: Vec<String>,
        change: Vec<String>,
        always: bool,
    ) -> Result<(), CoreError> {
        self.done(Action::ApproveServers {
            card: card.to_owned(),
            look,
            change,
            always,
        })
        .await
    }

    pub async fn end_server(&self, chat: &str, server: &str) -> Result<(), CoreError> {
        self.done(Action::EndServer {
            chat: chat.to_owned(),
            server: server.to_owned(),
        })
        .await
    }

    pub async fn approve(&self, card: &str, for_project: bool) -> Result<(), CoreError> {
        self.done(Action::Approve {
            card: card.to_owned(),
            for_project,
        })
        .await
    }

    pub async fn deny(&self, card: &str, reason: Option<String>) -> Result<(), CoreError> {
        self.done(Action::Deny {
            card: card.to_owned(),
            reason,
        })
        .await
    }

    pub async fn set_project_folder(
        &self,
        project: &str,
        folder: Option<String>,
    ) -> Result<(), CoreError> {
        let on = folder.is_some();
        if !on {
            // First: it holds whatever that device answers.
            self.put_on(project, false).await?;
        }
        self.done(Action::SetProjectFolder {
            project: project.to_owned(),
            folder,
        })
        .await?;
        if on {
            self.put_on(project, true).await?;
        }
        Ok(())
    }

    /// The user gave the project a folder there (or took it away) from this
    /// device, so that one may get its code from the others.
    async fn put_on(&self, project: &str, on: bool) -> Result<(), CoreError> {
        match self.core.upgrade() {
            Some(core) => {
                core.code()
                    .put_on(project_id(project)?, self.device, on)
                    .await
            }
            None => Ok(()),
        }
    }

    /// Gets the project's code into its folder there, or tries again.
    pub async fn set_up_project(&self, project: &str) -> Result<(), CoreError> {
        // Asked for from here: if the project is to live there, it may have
        // every file of it from this device.
        if let Some(core) = self.core.upgrade() {
            let (id, device) = (project_id(project)?, self.device.to_hex());
            core.store()
                .write(move |ctx| {
                    let its = aitvaras_model::StorageMode::OneDevice {
                        device: device.clone(),
                    };
                    if aitvaras_store::ops::project_is_live(ctx.conn(), id)?
                        && aitvaras_store::ops::project_settings(ctx.conn(), id)?.storage == its
                    {
                        aitvaras_store::project_code::give_files(ctx, id, Some(&device))?;
                    }
                    Ok(())
                })
                .await?;
        }
        self.done(Action::SetUpProject {
            project: project.to_owned(),
            asked: true,
        })
        .await?;
        // Trying again means that it's to be there: a word that arrived too
        // late to count is said anew.
        self.put_on(project, true).await
    }

    /// Has that device explain a command of its own ([`Core::explain`]).
    pub async fn explain(
        &self,
        target: &crate::ExplainTarget,
    ) -> Result<Option<String>, CoreError> {
        let target = target.clone();
        match self.act(Action::Explain { target }).await? {
            Reply::Explained { text } => Ok(text),
            _ => Err(unexpected()),
        }
    }

    pub async fn list_folder(
        &self,
        path: Option<String>,
        hidden: bool,
    ) -> Result<FolderListing, CoreError> {
        match self.act(Action::ListFolder { path, hidden }).await? {
            Reply::Folder { listing } => Ok(listing),
            _ => Err(unexpected()),
        }
    }

    /// What moving one of that device's chats to `to` would do.
    pub async fn preview_move(
        &self,
        chat: &str,
        to: &str,
        folder: Option<String>,
    ) -> Result<crate::moves::MovePreview, CoreError> {
        let action = Action::PreviewMove {
            chat: chat.to_owned(),
            to: to.to_owned(),
            folder,
        };
        match self.act(action).await? {
            Reply::Preview { preview } => Ok(preview),
            _ => Err(unexpected()),
        }
    }

    /// Moves one of that device's chats to `to` (which may be this device).
    pub async fn move_chat(
        &self,
        chat: &str,
        to: &str,
        options: crate::moves::MoveOptions,
    ) -> Result<crate::moves::MoveStarted, CoreError> {
        let action = Action::MoveChat {
            chat: chat.to_owned(),
            to: to.to_owned(),
            options,
        };
        match self.act(action).await? {
            Reply::Moved { started } => Ok(started),
            _ => Err(unexpected()),
        }
    }

    pub async fn lift_restriction(&self, chat: &str) -> Result<(), CoreError> {
        self.done(Action::LiftRestriction {
            chat: chat.to_owned(),
        })
        .await
    }

    /// Asks the device to delete one of its chats; returns the approval
    /// card that now waits there.
    pub async fn delete_chat(&self, chat: &str) -> Result<String, CoreError> {
        match self
            .act(Action::DeleteChat {
                chat: chat.to_owned(),
                confirmed: None,
            })
            .await?
        {
            Reply::Created { id } => Ok(id),
            _ => Err(unexpected()),
        }
    }

    /// Deletes one of that device's chats; the user answered the dialog that
    /// asked ([`Core::delete_chat_confirmed`]). A device that only knows
    /// cards gets the same answer on the one it made.
    pub async fn delete_chat_confirmed(&self, chat: &str, stop: bool) -> Result<(), CoreError> {
        let action = Action::DeleteChat {
            chat: chat.to_owned(),
            confirmed: Some(crate::remote::wire::Confirmed { stop }),
        };
        match self.act(action).await? {
            Reply::Done => Ok(()),
            Reply::Created { id } => self.approve(&id, false).await,
            _ => Err(unexpected()),
        }
    }

    pub async fn create_project_folder(&self, project: &str) -> Result<(), CoreError> {
        self.done(Action::CreateProjectFolder {
            project: project.to_owned(),
        })
        .await?;
        self.put_on(project, true).await
    }

    /// That device's own copies of the agent CLIs ([`Core::agent_copies`]).
    pub async fn agent_copies(&self, look: bool) -> Result<Vec<AgentCopy>, CoreError> {
        match self.act(Action::AgentCopies { look }).await? {
            Reply::AgentCopies { copies } => Ok(copies),
            _ => Err(unexpected()),
        }
    }

    /// Asks the device to update `agent`'s own copy, or to go back; an
    /// approval card waits there. Answers with the card.
    pub async fn update_agent(&self, agent: ChatAgent, to: UpdateTo) -> Result<String, CoreError> {
        match self.act(Action::UpdateAgent { agent, to }).await? {
            Reply::Created { id } => Ok(id),
            _ => Err(unexpected()),
        }
    }

    /// Asks the device to sign `cli` in; an approval card waits there.
    pub async fn start_login(
        &self,
        cli: SignInCli,
        account: Option<String>,
    ) -> Result<LoginRequest, CoreError> {
        match self.act(Action::StartLogin { cli, account }).await? {
            Reply::LoginRequested { login, card } => Ok(LoginRequest { login, card }),
            _ => Err(unexpected()),
        }
    }

    /// Lets `device` use that one, or no longer ([`Core::set_device_access`]).
    pub async fn set_access(&self, device: &str, allowed: bool) -> Result<(), CoreError> {
        self.change_access(device, allowed, None).await
    }

    /// Asks the user, on the devices that can say yes, to let this one use
    /// that one.
    pub async fn ask_access(&self) -> Result<(), CoreError> {
        self.done(Action::AskAccess).await
    }

    /// [`Core::change_access`] there.
    pub async fn change_access(
        &self,
        device: &str,
        allowed: bool,
        asked_ms: Option<u64>,
    ) -> Result<(), CoreError> {
        self.done(Action::SetAccess {
            device: device.to_owned(),
            allowed,
            asked_ms,
        })
        .await?;
        // What waited for the yes goes out now, not at the next check.
        self.client.check_soon();
        Ok(())
    }

    /// Adds an account of `agent` there ([`Core::add_agent`]).
    pub async fn add_agent(&self, agent: ChatAgent, name: &str) -> Result<(), CoreError> {
        self.done(Action::AddAgent {
            agent,
            name: name.to_owned(),
        })
        .await
    }

    pub async fn rename_agent(&self, account: &str, name: &str) -> Result<(), CoreError> {
        self.done(Action::RenameAgent {
            account: account.to_owned(),
            name: name.to_owned(),
        })
        .await
    }

    pub async fn remove_agent(&self, account: &str) -> Result<(), CoreError> {
        self.done(Action::RemoveAgent {
            account: account.to_owned(),
        })
        .await
    }

    /// Changes that device's model servers. Its list comes with its page
    /// ([`DeviceDetails::model_servers`]).
    pub async fn add_model_server(&self, name: &str, address: &str) -> Result<(), CoreError> {
        self.done(Action::AddModelServer {
            name: name.to_owned(),
            address: address.to_owned(),
        })
        .await
    }

    pub async fn remove_model_server(&self, server: &str) -> Result<(), CoreError> {
        self.done(Action::RemoveModelServer {
            server: server.to_owned(),
        })
        .await
    }

    /// Only for the user's own tap ([`Core::confirm_model_server`]).
    pub async fn confirm_model_server(&self, server: &str, shown: &str) -> Result<(), CoreError> {
        self.done(Action::ConfirmModelServer {
            server: server.to_owned(),
            shown: shown.to_owned(),
        })
        .await
    }

    pub async fn unconfirm_model_server(&self, server: &str) -> Result<(), CoreError> {
        self.done(Action::UnconfirmModelServer {
            server: server.to_owned(),
        })
        .await
    }

    /// Sets that device's search service up; the key goes into its secret
    /// store.
    pub async fn set_web_search(&self, input: crate::WebSearchInput) -> Result<(), CoreError> {
        self.done(Action::SetWebSearch { input }).await
    }

    /// Gives that device the first key of a web server. Sent directly like a
    /// card's credentials, never queued.
    pub async fn add_mcp_key(&self, server: String, value: String) -> Result<(), CoreError> {
        self.done(Action::AddMcpKey {
            secret: crate::proposals::ProposalCredential {
                server,
                field: String::new(),
                value,
            },
        })
        .await
    }

    /// Replaces the value of one of an MCP server's secrets on that device.
    /// Sent directly like a card's credentials, never queued.
    pub async fn replace_mcp_secret(
        &self,
        server: String,
        setting: String,
        value: String,
    ) -> Result<(), CoreError> {
        self.done(Action::ReplaceMcpSecret {
            secret: crate::proposals::ProposalCredential {
                server,
                field: setting,
                value,
            },
        })
        .await
    }

    pub async fn remove_web_search(&self) -> Result<(), CoreError> {
        self.done(Action::RemoveWebSearch).await
    }

    /// Listens on this device's `localhost:<port>` for the login's browser
    /// callback and relays it. Fails when the port is taken (the card then
    /// offers the code instead).
    pub async fn relay_login(&self, login: &str, port: u16) -> Result<(), CoreError> {
        let client = self.client.clone();
        let device = self.device;
        let login = login.to_owned();
        self.runtime
            .spawn(async move { client.relay_login(device, login, port).await })
            .await
            .map_err(|error| CoreError::from(Caught::from(error)))?
    }

    pub async fn paste_login_code(&self, login: &str, code: &str) -> Result<(), CoreError> {
        self.done(Action::PasteLoginCode {
            login: login.to_owned(),
            code: code.to_owned(),
        })
        .await
    }

    pub async fn retry_sign_in_check(&self) -> Result<(), CoreError> {
        self.done(Action::RetrySignInCheck).await
    }

    pub async fn cancel_login(&self, login: &str) -> Result<(), CoreError> {
        self.done(Action::CancelLogin {
            login: login.to_owned(),
        })
        .await?;
        // Not before: a cancel that didn't get there leaves the sign-in open.
        self.client.stop_relay(self.device, login).await;
        Ok(())
    }
}

/// Every key this device trusts now or saved as paired, by mesh ID (hex).
fn trusted_ids(network: &dyn crate::remote::Network, client: &RemoteClient) -> Vec<String> {
    let mut ids: Vec<String> = network
        .pinned()
        .into_iter()
        .chain(client.paired())
        .map(|id| id.to_hex())
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

/// The port the user chose, else the one from `file`, whichever is free,
/// else a random one, on every network.
fn kept_port(file: &std::path::Path, chosen: Option<u16>) -> std::net::SocketAddr {
    let any = |port: u16| std::net::SocketAddr::from(([0u16; 8], port));
    let kept = std::fs::read_to_string(file)
        .ok()
        .and_then(|text| text.trim().parse().ok());
    chosen
        .into_iter()
        .chain(kept)
        .find(|port| aitvaras_mesh::is_port_free(any(*port)))
        .map_or_else(|| any(0), any)
}

/// Trusts every device this one accepts, whichever device paired it (D9),
/// and no other, and reaches it at the addresses it recorded, then at
/// those it was paired at. The client syncs with each from then on.
fn trust_paired(
    store: &aitvaras_store::Store,
    network: &dyn crate::remote::Network,
    client: &RemoteClient,
) -> Result<(), CoreError> {
    let me = network.local_id();
    let known = store.read(|conn| {
        let mut out = Vec::new();
        // A key the user removed here while this device didn't belong
        // stays forgotten here while it doesn't, until it pairs here again.
        let forgotten = if belongs(conn, &me.to_hex())? {
            Vec::new()
        } else {
            accepted::forgotten(conn)?
        };
        for device in accepted::group(conn)? {
            if forgotten.contains(&device.mesh_id) {
                continue;
            }
            let addrs = devices::addresses(conn, &device.mesh_id)?;
            if let Some(id) = DeviceId::from_hex(&device.mesh_id).filter(|id| *id != me) {
                let has_screen = device.role.map(|role| role == DeviceRole::Screen);
                out.push((id, (device.name, has_screen), addrs));
            }
        }
        Ok(out)
    })?;
    let mut result = Ok(());
    for id in network.pinned() {
        if !known.iter().any(|(known, ..)| *known == id) {
            network.revoke(&id);
        }
    }
    for id in client.paired() {
        if !known.iter().any(|(known, ..)| *known == id) {
            result = result.and(client.remove_device(&id));
        }
    }
    let saved = client.peers().addrs;
    for (id, (name, has_screen), mut addrs) in known {
        network.pin(id);
        // Removed here, maybe just now: the list will say so too.
        if !network.pinned().contains(&id) {
            continue;
        }
        for addr in saved.get(&id.to_hex()).into_iter().flatten() {
            if !addrs.contains(addr) {
                addrs.push(*addr);
            }
        }
        network.set_addrs(id, addrs);
        result = result.and(client.learn_device(id, &name, has_screen).map(drop));
    }
    result
}

/// Records that `peer` was removed, `by` this device if the user did it
/// here, and the explicit unpair for ready Move recovery.
fn record_removal(
    ctx: &mut aitvaras_store::WriteCtx<'_>,
    peer: &str,
    by: Option<&str>,
) -> Result<(), aitvaras_store::StoreError> {
    if devices::standing(ctx.conn(), peer)? != devices::Standing::Removed {
        if let Some(by) = by {
            ctx.record_removed_by(peer, by)?;
        }
        ctx.record_removed(peer)?;
    }
    crate::remote::join::stop_waiting_for(ctx, peer)?;
    aitvaras_store::moves::request_recovery(ctx, peer)
}

/// Whether this device belongs to the user's devices: it accepts another
/// one, and neither its log nor another device said it was removed. Only
/// such a device removes others.
fn belongs(conn: &rusqlite::Connection, me: &str) -> Result<bool, aitvaras_store::StoreError> {
    Ok(accepted::is_grouped(conn, me)?
        && accepted::removed_by(conn)?.is_none()
        && devices::standing(conn, me)? != devices::Standing::Removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Attack: a signed-in connection to a server outlives Aitvaras, or stays
    /// after a crash (D42).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn connections_to_servers_end_with_the_core() {
        let dir = tempfile::tempdir().expect("dir");
        let left = dir.path().join("ssh/0a1b2c3d.keys");
        std::fs::create_dir(dir.path().join("ssh")).expect("folder");
        std::fs::write(&left, "").expect("leftover");
        let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
        config.home = Some(dir.path().to_path_buf());
        config.gateway_helper = Some(Helper {
            program: "/nonexistent/aitvaras-mcp".into(),
            args: vec![],
        });
        let core = Core::open(config, aitvaras_testkit::RecordingNotifier::new())
            .await
            .expect("core");
        let servers = core.servers.get().expect("the tools").clone();
        // Waits for the cleaning that opening began.
        servers.start().await;
        assert!(!left.exists());
        assert!(!servers.is_shut_down());
        core.shutdown().await;
        assert!(servers.is_shut_down());
    }

    #[test]
    fn moved_credentials_cant_be_attached() {
        let at = |path: &str| std::path::PathBuf::from(path);
        let env = [("CARGO_HOME".to_owned(), "/opt/cargo".to_owned())];
        let guard =
            super::attachment_guard(&at("/home/user"), Some(&at("/state")), &at("/w"), &env);
        for path in ["/opt/cargo/credentials.toml", "/state"] {
            assert!(guard.deny.contains(&at(path)), "{path}");
        }
    }

    /// Other devices remember where this one listens, so the port stays;
    /// one that's taken or garbage is replaced.
    #[test]
    fn the_port_stays_unless_it_is_taken() {
        let dir = tempfile::tempdir().expect("dir");
        let file = dir.path().join("port");
        assert_eq!(kept_port(&file, None).port(), 0, "any, the first time");
        let taken = std::net::UdpSocket::bind("[::]:0").expect("bind");
        let port = taken.local_addr().expect("addr").port();
        std::fs::write(&file, format!("{port}\n")).expect("write");
        assert_eq!(kept_port(&file, None).port(), 0, "taken");
        drop(taken);
        assert_eq!(kept_port(&file, None).port(), port);
        let taken = std::net::UdpSocket::bind(("0.0.0.0", port)).expect("bind");
        assert_eq!(kept_port(&file, None).port(), 0, "taken for IPv4 only");
        assert_eq!(kept_port(&file, Some(port)).port(), 0, "the chosen one too");
        drop(taken);
        std::fs::write(&file, "70000").expect("write");
        assert_eq!(kept_port(&file, None).port(), 0, "garbage");
    }
}
