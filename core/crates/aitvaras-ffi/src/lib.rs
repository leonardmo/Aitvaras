//! The core as native apps call it (D5, D10).
//!
//! A thin layer: [`AitvarasCore`] owns a Tokio runtime and the view-model
//! [`Core`]; every method forwards to it. The screen types, listeners and
//! errors are the view models' own (UniFFI derives behind their `ffi`
//! feature), so Swift and Kotlin see exactly the types the Rust tests use.
//!
//! Threads: listener calls arrive on core threads, never the app's main
//! thread; apps hop to their UI thread themselves. Async methods run on the
//! core's runtime, so the app's executor only waits for them.

mod waiting;

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use aitvaras_contain::{Caught, caught, caught_now, lock};
use aitvaras_model::{Notification, NotificationKind, Notifier};
use aitvaras_peer::{PeerHost, StatusReport};
use aitvaras_viewmodels::{
    AccessRow, ActivityListener, ActivitySearch, AgentCopy, AgentPick, AgentSource, AgentsListener,
    AppDatabase, AppInstaller, AppReleases, ApprovalsListener, AttachmentView, ChangesView,
    ChatAgent, ChatDraft, ChatMatches, ChatMode, ChatModel, ChatSearch, ChatsListener, CliRow,
    Core, CoreConfig, CoreError, DemoAction, DeviceKeyStore, DeviceListener, DeviceSecrets,
    DevicesListener, DraftPick, DraftPlace, ExplainTarget, FolderListing, GatewayHelper,
    GroupListener, HandoverChoice, LoginRequest, McpServerInput, McpServersListener,
    McpSignInsListener, MemoryChangeRow, MemoryEditInput, MemoryFilter, MemoryListener,
    MemorySubscription, MetricsSnapshot, MirrorsListener, MoveOptions, MovePreview, MoveStarted,
    NetworkView, NewChatsRunOn, NewMemoryInput, NewProject, OpenError, OutdatedAgent,
    PackageInstaller, PairingOffer, ProjectFiles, ProjectMirrors, ProjectRow, ProjectStorage,
    ProjectsListener, PullRequestDraft, QuestionAnswer, RemoteDevice, ReturnedMessage, SendTiming,
    SignInCli, Subscription, TranscriptListener, TurnAction, UpdateTo, UsageListener,
    WindowRequest, WindowSubscription, WorktreeRemovalResult,
};
use tokio::runtime::Runtime;
// Held across `close`, so a second close waits for the first.
use tokio::sync::Mutex;

pub use waiting::CardDesk;

/// Runs `future` on the core's runtime. A panic in it ends this call with an
/// error, and nothing else.
async fn run<T: Send + 'static>(
    runtime: &CoreRuntime,
    future: impl Future<Output = Result<T, CoreError>> + Send + 'static,
) -> Result<T, CoreError> {
    match runtime.spawn(caught(future)).await {
        Ok(result) => result?,
        // The core closed.
        Err(ended) => Err(Caught::from(ended).into()),
    }
}

/// A start that panics is one that failed: what it had opened is closed on
/// the way out, so the next try finds it free.
fn opened<T>(open: impl FnOnce() -> Result<T, OpenError>) -> Result<T, OpenError> {
    caught_now(open).map_err(CoreError::from)?
}

/// A call that answers at once, on the app's thread. Without this a panic
/// would cross into Swift, which ends the app (#576).
fn called<T>(call: impl FnOnce() -> Result<T, CoreError>) -> Result<T, CoreError> {
    caught_now(call)?
}

/// The core's runtime. Shut down without waiting when the last owner goes:
/// the app may drop the core on its main thread (which must not block) or
/// a subscription on a core thread (where a blocking shutdown panics).
#[derive(Debug)]
struct CoreRuntime(Option<Runtime>);

impl std::ops::Deref for CoreRuntime {
    type Target = Runtime;

    #[allow(clippy::expect_used)]
    fn deref(&self) -> &Runtime {
        // Only `drop` takes it out.
        self.0.as_ref().expect("runtime present until drop")
    }
}

impl Drop for CoreRuntime {
    fn drop(&mut self) {
        if let Some(runtime) = self.0.take() {
            runtime.shutdown_background();
        }
    }
}

uniffi::setup_scaffolding!();

/// Presents the local approval card for a retention request.
#[uniffi::export(with_foreign)]
pub trait ActivityClearListener: Send + Sync {
    fn confirm(&self, card_id: String, summary: String);
}

/// Presents the local approval card for updating this device's app.
#[uniffi::export(with_foreign)]
pub trait AppUpdateListener: Send + Sync {
    fn confirm(&self, card_id: String, summary: String);
}

/// Presents the local approval card for permanently deleting a memory.
#[uniffi::export(with_foreign)]
pub trait MemoryEraseListener: Send + Sync {
    fn confirm(&self, card_id: String, summary: String);
}

/// Presents the local policy card for deleting a project.
#[uniffi::export(with_foreign)]
pub trait ProjectDeletionListener: Send + Sync {
    fn confirm(&self, card_id: String, project_name: String, memory_count: u32);
}

/// How the app opens the core.
#[derive(Clone, Debug, uniffi::Record)]
pub struct CoreOptions {
    /// The database file. Its directory must exist.
    pub db_path: String,
    /// Shortest gap between two batches to one screen, in milliseconds.
    /// 8 (one frame at 120 Hz) when `None`.
    pub frame_ms: Option<u32>,
    /// Whether chats may start the installed agent CLIs. Off for isolated
    /// profiles and tests: chats then say that agents are turned off.
    pub agents_enabled: bool,
    /// The speech engine's program, on Android with the app's native
    /// libraries. Next to the app's own executable when `None`.
    #[uniffi(default = None)]
    pub speech_engine: Option<String>,
}

/// A notification the core asks the app to post.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct NotificationRequest {
    /// Stable per subject: posting the same ID again replaces it.
    pub id: String,
    pub title: String,
    pub body: String,
    /// Whether it needs the user (an approval card) or is only news.
    pub needs_you: bool,
    /// The chat it's about. Don't post it while the user looks at it.
    pub chat: Option<String>,
    pub silent: bool,
}

/// The app's notification capability (D5): the core decides what to post,
/// the app knows how.
#[uniffi::export(with_foreign)]
pub trait NotificationSink: Send + Sync {
    fn post(&self, notification: NotificationRequest);
}

struct SinkNotifier(Arc<dyn NotificationSink>);

impl fmt::Debug for SinkNotifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SinkNotifier")
    }
}

impl Notifier for SinkNotifier {
    fn notify(&self, notification: Notification) {
        self.0.post(NotificationRequest {
            id: notification.id,
            title: notification.title,
            body: notification.body,
            needs_you: notification.kind == NotificationKind::NeedsYou,
            chat: notification.chat.map(|chat| chat.to_string()),
            silent: notification.silent,
        });
    }
}

/// One per app process.
#[derive(uniffi::Object)]
pub struct AitvarasCore {
    core: Arc<Core>,
    runtime: Arc<CoreRuntime>,
    /// Keeps other copies of the app out until `shutdown`.
    database: std::sync::Mutex<Option<AppDatabase>>,
}

/// Whether opening this database migrates it first, which can take a while.
/// Reads the file; call it off the main thread.
#[uniffi::export]
pub fn database_needs_update(db_path: String) -> bool {
    caught_now(|| AppDatabase::needs_update(std::path::Path::new(&db_path))).unwrap_or(false)
}

impl fmt::Debug for AitvarasCore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AitvarasCore")
    }
}

impl AitvarasCore {
    fn open_core(
        options: CoreOptions,
        notifications: Arc<dyn NotificationSink>,
    ) -> Result<Arc<Self>, OpenError> {
        let database = AppDatabase::prepare(std::path::Path::new(&options.db_path))?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("aitvaras-core")
            .enable_all()
            .build()
            .map_err(|error| OpenError::Failed {
                message: format!("could not start the core: {error}"),
            })?;
        let mut config = CoreConfig::new(options.db_path);
        if let Some(ms) = options.frame_ms {
            config.frame = Duration::from_millis(u64::from(ms));
        }
        config.agents = if options.agents_enabled {
            AgentSource::Installed
        } else {
            AgentSource::Disabled
        };
        // Local models need Pi, so without it there is nothing to find.
        if options.agents_enabled && aitvaras_viewmodels::ships_pi() {
            config.ollama = Some(aitvaras_viewmodels::OLLAMA_ADDRESS.to_owned());
        }
        config.gateway_helper = Some(bundled_helper());
        config.speech_engine = Some(match options.speech_engine {
            Some(program) => program.into(),
            None => beside_the_app("aitvaras-dictate"),
        });
        // MCP secrets live in the app's own store, next to the device key
        // (one Keychain item on the Mac), from when it connects devices.
        config.device_secrets = Some(Arc::new(DeviceSecrets::new()));
        let core = runtime.block_on(Core::open(config, Arc::new(SinkNotifier(notifications))))?;
        Ok(Arc::new(AitvarasCore {
            core,
            runtime: Arc::new(CoreRuntime(Some(runtime))),
            database: std::sync::Mutex::new(Some(database)),
        }))
    }

    /// Runs `future` on the core's runtime and waits for it from whatever
    /// executor the app uses.
    async fn run<T: Send + 'static>(
        &self,
        future: impl Future<Output = Result<T, CoreError>> + Send + 'static,
    ) -> Result<T, CoreError> {
        run(&self.runtime, future).await
    }
}

/// The MCP gateway's helper, which the app ships next to its own
/// executable.
fn bundled_helper() -> GatewayHelper {
    GatewayHelper {
        program: beside_the_app("aitvaras-mcp"),
        args: Vec::new(),
    }
}

fn beside_the_app(name: &str) -> std::path::PathBuf {
    std::env::current_exe()
        .unwrap_or_default()
        .with_file_name(name)
}

#[uniffi::export]
impl AitvarasCore {
    /// Opens the core. Blocks while the database is backed up, migrated and
    /// opened; call it off the main thread.
    #[uniffi::constructor]
    pub fn open(
        options: CoreOptions,
        notifications: Arc<dyn NotificationSink>,
    ) -> Result<Arc<Self>, OpenError> {
        // First: every app comes through here, and none has Rust's `main`.
        aitvaras_sandbox::spawn::ignore_broken_pipes();
        aitvaras_contain::install(|line| {
            use std::io::Write;
            let _ = writeln!(std::io::stderr(), "{line}");
        });
        opened(|| Self::open_core(options, notifications))
    }

    pub fn subscribe_projects(
        &self,
        listener: Arc<dyn ProjectsListener>,
    ) -> Arc<ScreenSubscription> {
        ScreenSubscription::start(&self.runtime, || self.core.subscribe_projects(listener))
    }

    /// Settings → MCP servers.
    pub fn subscribe_mcp_servers(
        &self,
        listener: Arc<dyn McpServersListener>,
    ) -> Arc<ScreenSubscription> {
        ScreenSubscription::start(&self.runtime, || self.core.subscribe_mcp_servers(listener))
    }

    /// Settings (#232): every setting with its value; with a project, that
    /// project's own too.
    pub fn subscribe_settings(
        &self,
        project_id: Option<String>,
        listener: Arc<dyn aitvaras_viewmodels::settings::SettingsListener>,
    ) -> Result<Arc<ScreenSubscription>, CoreError> {
        let _guard = self.runtime.enter();
        let subscription = called(|| {
            self.core
                .subscribe_settings(project_id.as_deref(), listener)
        })?;
        Ok(ScreenSubscription::start(&self.runtime, || subscription))
    }

    /// Settings → Permissions: every "Always allow", per project.
    pub fn subscribe_permissions(
        &self,
        listener: Arc<dyn aitvaras_viewmodels::permissions::PermissionsListener>,
    ) -> Arc<ScreenSubscription> {
        ScreenSubscription::start(&self.runtime, || self.core.subscribe_permissions(listener))
    }

    /// Lets chats on Pi run one exact command in the project's folder on this
    /// device. The error says why a command can't be on the list.
    pub async fn allow_command(
        &self,
        project_id: String,
        command: String,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.allow_command(&project_id, &command).await })
            .await
    }

    /// Removes one "Always allow" (a row's id); the tool asks again.
    pub async fn remove_grant(&self, grant_id: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.remove_grant(&grant_id).await })
            .await
    }

    /// Settings and pages matching `query`.
    pub fn search_settings(
        &self,
        query: String,
    ) -> Vec<aitvaras_viewmodels::settings::SettingsSearchHit> {
        caught_now(|| self.core.search_settings(&query)).unwrap_or_default()
    }

    /// The subchats of a chat on this device, wherever that is (#595).
    pub fn subscribe_subchats(
        &self,
        parent_id: String,
        listener: Arc<dyn aitvaras_viewmodels::SubchatsListener>,
    ) -> Result<Arc<ScreenSubscription>, CoreError> {
        let _guard = self.runtime.enter();
        let subscription = called(|| self.core.subscribe_subchats(&parent_id, listener))?;
        Ok(ScreenSubscription::start(&self.runtime, || subscription))
    }

    /// Starts a command an agent suggested, after the user's click (D39).
    /// Only for chats on this device.
    pub async fn run_command(
        &self,
        click: aitvaras_viewmodels::RunCommand,
    ) -> Result<aitvaras_viewmodels::CommandStart, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.run_command(click).await }).await
    }

    /// The commands the user runs on this device.
    pub fn subscribe_commands(
        &self,
        listener: Arc<dyn aitvaras_viewmodels::CommandsListener>,
    ) -> Arc<ScreenSubscription> {
        ScreenSubscription::start(&self.runtime, || self.core.subscribe_commands(listener))
    }

    /// One command's output.
    pub fn subscribe_command_output(
        &self,
        run_id: String,
        listener: Arc<dyn aitvaras_viewmodels::TerminalListener>,
    ) -> Result<Arc<ScreenSubscription>, CoreError> {
        let _guard = self.runtime.enter();
        let subscription = called(|| self.core.subscribe_command_output(&run_id, listener))?;
        Ok(ScreenSubscription::start(&self.runtime, || subscription))
    }

    /// Types into a running command, in the order of the calls. It goes
    /// nowhere else.
    pub fn type_into_command(
        &self,
        run_id: String,
        input: aitvaras_viewmodels::TerminalInput,
    ) -> Result<(), CoreError> {
        called(|| self.core.type_into_command(&run_id, input))
    }

    /// The terminal's new size in characters.
    pub fn resize_command(&self, run_id: String, columns: u16, rows: u16) -> Result<(), CoreError> {
        called(|| self.core.resize_command(&run_id, columns, rows))
    }

    pub async fn stop_command(
        &self,
        run_id: String,
    ) -> Result<aitvaras_viewmodels::CommandStop, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.stop_command(&run_id).await })
            .await
    }

    /// Forgets a command that ended: its panel closed.
    pub fn forget_command(&self, run_id: String) -> Result<(), CoreError> {
        called(|| self.core.forget_command(&run_id))
    }

    /// Sends a command's output to its chat. Only the user's click does.
    pub async fn send_command_output(&self, run_id: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.send_command_output(&run_id).await })
            .await
    }

    /// This device's chats with a card for the user, for [`CardDesk`].
    pub fn subscribe_waiting(
        &self,
        listener: Arc<dyn aitvaras_viewmodels::SubchatsListener>,
    ) -> Arc<ScreenSubscription> {
        ScreenSubscription::start(&self.runtime, || self.core.subscribe_waiting(listener))
    }

    /// The user did something in the app while it was in front (D41). Cheap;
    /// a call every few seconds is enough.
    pub fn user_is_here(&self) {
        let _ = caught_now(|| self.core.user_is_here());
    }

    /// The app isn't in front any more, or the screen went dark.
    pub fn user_left(&self) {
        let _ = caught_now(|| self.core.user_left());
    }

    /// Returns once this device should notify about a chat on the device
    /// `owner` (D41): at once, or when the user leaves the device where they
    /// are active, or after two minutes. Cancel it once the matter is
    /// settled. False when the core closed.
    pub async fn time_to_notify(&self, owner: Option<String>) -> bool {
        let when = self.core.time_to_notify(owner);
        // The set stops the asking when the app cancels this.
        let mut task = tokio::task::JoinSet::new();
        {
            let _guard = self.runtime.enter();
            task.spawn(when);
        }
        match task.join_next().await {
            Some(Ok(now)) => now,
            Some(Err(ended)) => !ended.is_cancelled(),
            None => true,
        }
    }

    /// "New subchat": a chat under `parent_id` on this device.
    #[allow(clippy::too_many_arguments)]
    #[uniffi::method(default(account = None))]
    pub async fn start_subchat(
        &self,
        parent_id: String,
        project_id: String,
        agent: ChatAgent,
        text: String,
        mode: Option<ChatMode>,
        worktree: bool,
        attachments: Vec<String>,
        model: Option<String>,
        effort: Option<String>,
        account: Option<String>,
    ) -> Result<String, CoreError> {
        let core = self.core.clone();
        self.run(async move {
            core.start_subchat(
                &parent_id,
                &project_id,
                AgentPick::new(agent, account),
                &text,
                mode,
                worktree,
                &attachments,
                model,
                effort,
            )
            .await
        })
        .await
    }

    /// Stops the chat and all of its subchats. Returns the names of the
    /// devices it couldn't reach.
    pub async fn stop_all(&self, chat_id: String) -> Result<Vec<String>, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.stop_all(&chat_id).await }).await
    }

    pub fn subscribe_approvals(
        &self,
        listener: Arc<dyn ApprovalsListener>,
    ) -> Arc<ScreenSubscription> {
        ScreenSubscription::start(&self.runtime, || self.core.subscribe_approvals(listener))
    }

    /// Whether this device is needed now: a chat or command runs here, or
    /// another device has one of its chats open. For an app whose system
    /// slows it down in the background (macOS).
    pub fn subscribe_work(
        &self,
        listener: Arc<dyn aitvaras_viewmodels::WorkListener>,
    ) -> Arc<ScreenSubscription> {
        ScreenSubscription::start(&self.runtime, || self.core.subscribe_work(listener))
    }

    /// This device's usage limits.
    pub fn subscribe_usage(&self, listener: Arc<dyn UsageListener>) -> Arc<ScreenSubscription> {
        ScreenSubscription::start(&self.runtime, || self.core.subscribe_usage(listener))
    }

    pub fn subscribe_activity(
        &self,
        window: WindowRequest,
        listener: Arc<dyn ActivityListener>,
    ) -> Arc<WindowScreenSubscription> {
        WindowScreenSubscription::start(&self.runtime, || {
            self.core.subscribe_activity(window, listener)
        })
    }

    /// Every chat, newest activity first.
    pub fn subscribe_chats(&self, listener: Arc<dyn ChatsListener>) -> Arc<ScreenSubscription> {
        ScreenSubscription::start(&self.runtime, || self.core.subscribe_chats(listener))
    }

    /// One chat's transcript as a window.
    pub fn subscribe_transcript(
        &self,
        chat_id: String,
        window: WindowRequest,
        listener: Arc<dyn TranscriptListener>,
    ) -> Result<Arc<WindowScreenSubscription>, CoreError> {
        let _guard = self.runtime.enter();
        let subscription = called(|| self.core.subscribe_transcript(&chat_id, window, listener))?;
        Ok(WindowScreenSubscription::start(&self.runtime, || {
            subscription
        }))
    }

    /// Creates a chat with its first message; returns the chat's ID.
    pub async fn start_chat(
        &self,
        project_id: String,
        agent: ChatAgent,
        text: String,
    ) -> Result<String, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.start_chat(&project_id, agent, &text).await })
            .await
    }

    pub async fn start_chat_in_mode(
        &self,
        project_id: String,
        agent: ChatAgent,
        text: String,
        mode: ChatMode,
    ) -> Result<String, CoreError> {
        let client = self.core.clone();
        self.run(async move {
            client
                .start_chat_in_mode(&project_id, agent, &text, mode)
                .await
        })
        .await
    }

    pub async fn rename_chat(&self, chat_id: String, title: String) -> Result<(), CoreError> {
        let client = self.core.clone();
        self.run(async move { client.rename_chat(&chat_id, &title).await })
            .await
    }

    pub async fn set_chat_glyph(&self, chat_id: String, glyph: String) -> Result<(), CoreError> {
        let client = self.core.clone();
        self.run(async move { client.set_chat_glyph(&chat_id, &glyph).await })
            .await
    }

    pub async fn set_chat_archived(
        &self,
        chat_id: String,
        archived: bool,
    ) -> Result<(), CoreError> {
        let client = self.core.clone();
        self.run(async move { client.set_chat_archived(&chat_id, archived).await })
            .await
    }

    pub async fn send_message(&self, chat_id: String, text: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.send_message(&chat_id, &text).await })
            .await
    }

    /// Sends a message with staged attachments; the text may be empty
    /// when there are some. `timing` says what it does while a turn runs.
    pub async fn send_message_with(
        &self,
        chat_id: String,
        text: String,
        attachments: Vec<String>,
        timing: SendTiming,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move {
            core.send_message_at(&chat_id, &text, &attachments, timing)
                .await
        })
        .await
    }

    /// An existing file inside the chat's folder that the chat names, for
    /// Quick Look; `None` for anything else.
    pub async fn chat_file(
        &self,
        chat_id: String,
        path: String,
    ) -> Result<Option<String>, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.chat_file(&chat_id, &path).await })
            .await
    }

    pub async fn open_attachment(
        &self,
        chat_id: String,
        seq: u64,
        attachment_id: String,
        mirror: bool,
    ) -> Result<String, CoreError> {
        let core = self.core.clone();
        self.run(async move {
            core.open_attachment(&chat_id, seq, &attachment_id, mirror)
                .await
        })
        .await
    }

    /// Stages a copy of a file for the message being written. Refused,
    /// with the limit in the message, when it can't go.
    pub async fn stage_attachment(&self, path: String) -> Result<AttachmentView, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.stage_attachment(&path).await })
            .await
    }

    /// Stages data without a file, such as a pasted screenshot. Convert
    /// HEIC to PNG first.
    pub async fn stage_attachment_data(
        &self,
        name: String,
        data: Vec<u8>,
    ) -> Result<AttachmentView, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.stage_attachment_data(&name, data).await })
            .await
    }

    /// Removes a staged attachment the user took off the message.
    pub async fn discard_attachment(&self, id: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.discard_attachment(&id).await })
            .await
    }

    /// Every message not sent yet on this device: one per chat, wherever it
    /// runs, and one per project for a new chat.
    pub async fn drafts(&self) -> Result<Vec<ChatDraft>, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.drafts().await }).await
    }

    /// Keeps the text and the staged attachments (their IDs) of a message
    /// not sent yet; an empty one is removed. Stays on this device.
    pub async fn save_draft(
        &self,
        place: DraftPlace,
        text: String,
        attachments: Vec<String>,
        pick: Option<DraftPick>,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.save_draft(place, text, attachments, pick).await })
            .await
    }

    /// Starts a chat, in a worktree of its own when `worktree` is set (git
    /// projects only), with staged attachments. `mode` `None` takes the
    /// project's.
    #[allow(clippy::too_many_arguments)]
    #[uniffi::method(default(account = None))]
    pub async fn start_chat_with(
        &self,
        project_id: String,
        agent: ChatAgent,
        text: String,
        mode: Option<ChatMode>,
        worktree: bool,
        attachments: Vec<String>,
        model: Option<String>,
        effort: Option<String>,
        account: Option<String>,
    ) -> Result<String, CoreError> {
        let core = self.core.clone();
        self.run(async move {
            core.start_chat_with(
                &project_id,
                AgentPick::new(agent, account),
                &text,
                mode,
                worktree,
                &attachments,
                model,
                effort,
            )
            .await
        })
        .await
    }

    /// The composer's default for "Work in a worktree".
    pub async fn suggests_worktree(&self, project_id: String) -> Result<bool, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.suggests_worktree(&project_id).await })
            .await
    }

    /// The Changes view of a chat. Ask again when a turn ends.
    pub async fn chat_changes(&self, chat_id: String) -> Result<ChangesView, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.chat_changes(&chat_id).await })
            .await
    }

    pub async fn chat_diff(&self, chat_id: String, path: String) -> Result<String, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.chat_diff(&chat_id, &path).await })
            .await
    }

    /// Commits (all changes when `paths` is empty). Returns the commit.
    pub async fn commit_changes(
        &self,
        chat_id: String,
        message: String,
        paths: Vec<String>,
    ) -> Result<String, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.commit_changes(&chat_id, &message, paths).await })
            .await
    }

    /// Discards after the card; returns once it was answered.
    pub async fn discard_changes(
        &self,
        chat_id: String,
        paths: Vec<String>,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.discard_changes(&chat_id, paths).await })
            .await
    }

    /// Pushes after the card; returns once it was answered.
    pub async fn push_chat_branch(&self, chat_id: String) -> Result<String, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.push_chat_branch(&chat_id).await })
            .await
    }

    pub async fn pull_request_preview(
        &self,
        chat_id: String,
    ) -> Result<PullRequestDraft, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.pull_request_preview(&chat_id).await })
            .await
    }

    /// Opens the request after its card. Returns its URL.
    pub async fn open_pull_request(
        &self,
        chat_id: String,
        request: PullRequestDraft,
    ) -> Result<String, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.open_pull_request(&chat_id, request).await })
            .await
    }

    pub async fn accept_git_state(&self, chat_id: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.accept_git_state(&chat_id).await })
            .await
    }

    pub async fn recreate_worktree(&self, chat_id: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.recreate_worktree(&chat_id).await })
            .await
    }

    pub async fn remove_chat_worktree(
        &self,
        chat_id: String,
        confirmed: bool,
    ) -> Result<WorktreeRemovalResult, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.remove_chat_worktree(&chat_id, confirmed).await })
            .await
    }

    /// How much room the packages take that agents' builds downloaded in
    /// this project, on this device, in bytes.
    pub async fn project_cache_size(&self, project_id: String) -> Result<u64, CoreError> {
        let core = Arc::clone(&self.core);
        self.run(async move { core.project_cache_size(&project_id).await })
            .await
    }

    /// Deletes them. Refused while an agent works in the project.
    pub async fn clear_project_caches(&self, project_id: String) -> Result<(), CoreError> {
        let core = Arc::clone(&self.core);
        self.run(async move { core.clear_project_caches(&project_id).await })
            .await
    }

    pub async fn unowned_worktrees(&self, project_id: String) -> Result<Vec<String>, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.unowned_worktrees(&project_id).await })
            .await
    }

    pub async fn set_project_worktree_root(
        &self,
        project_id: String,
        folder: Option<String>,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.set_project_worktree_root(&project_id, folder).await })
            .await
    }

    /// Sets the chat's mode (Ask, Auto, Full access); it counts from the
    /// agent's next call, and new chats in its project start in it.
    pub async fn set_chat_mode(&self, chat_id: String, mode: ChatMode) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.set_chat_mode(&chat_id, mode).await })
            .await
    }

    /// Full access in the chat for the usual time, or (`open`) until the
    /// user turns it off.
    pub async fn set_full_access(&self, chat_id: String, open: bool) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.set_full_access(&chat_id, open).await })
            .await
    }

    /// End Now: the chat goes back to the mode it had before Full access.
    pub async fn end_full_access(&self, chat_id: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.end_full_access(&chat_id).await })
            .await
    }

    /// Whether this device still has to show the first warning on local
    /// models. Nothing waits for it.
    pub async fn local_model_warning_unread(&self) -> Result<bool, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.local_model_warning_unread().await })
            .await
    }

    /// Got It.
    pub async fn local_model_warning_read(&self) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.local_model_warning_read().await })
            .await
    }

    /// The user lets a local model's agent leave the sandbox in this Full
    /// access (`ChatSummary.may_leave_sandbox`), or brings it back.
    pub async fn set_leaves_sandbox(&self, chat_id: String, leaves: bool) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.set_leaves_sandbox(&chat_id, leaves).await })
            .await
    }

    /// The user lets cloud models read the chat again, after the app's
    /// warning (`ChatSummary.restricted`). Refused during a turn.
    pub async fn lift_restriction(&self, chat_id: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.lift_restriction(&chat_id).await })
            .await
    }

    /// Add an Hour: Full access in the chat lasts an hour longer.
    pub async fn add_full_access_hour(&self, chat_id: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.add_full_access_hour(&chat_id).await })
            .await
    }

    /// Sets the chat's model and effort; they apply from the next turn
    /// (#282).
    pub async fn set_chat_model(
        &self,
        chat_id: String,
        model: String,
        effort: String,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.set_chat_model(&chat_id, &model, &effort).await })
            .await
    }

    /// Answers the over-budget handover card (#282); Cancel returns the
    /// waiting message for the editor.
    pub async fn answer_handover(
        &self,
        chat_id: String,
        choice: HandoverChoice,
    ) -> Result<Option<ReturnedMessage>, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.answer_handover(&chat_id, choice).await })
            .await
    }

    /// Switches the chat to another agent from its next turn, with a
    /// catch-up handover (#282).
    #[uniffi::method(default(account = None))]
    pub async fn set_chat_agent(
        &self,
        chat_id: String,
        agent: ChatAgent,
        model: String,
        effort: String,
        account: Option<String>,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move {
            core.set_chat_agent(&chat_id, AgentPick::new(agent, account), &model, &effort)
                .await
        })
        .await
    }

    /// The other devices and whether they may use this one (D35).
    pub async fn device_access(&self) -> Result<Vec<AccessRow>, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.device_access().await }).await
    }

    /// Where this device answers its others ("Reachable on", "Port"), once
    /// it connects to them.
    pub async fn network(&self) -> Result<Option<NetworkView>, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.network().await }).await
    }

    /// Installs `offered` without a card, where the user turned "Update on
    /// its own" on. Whether installing started.
    pub async fn update_app_on_its_own(
        &self,
        app: String,
        running: String,
        offered: String,
        installer: Arc<dyn AppInstaller>,
    ) -> Result<bool, CoreError> {
        let core = self.core.clone();
        self.run(async move {
            core.update_app_on_its_own(app, running, offered, installer)
                .await
        })
        .await
    }

    /// Lets `device` use this one, or no longer. Ask for the system's user
    /// check first.
    pub async fn set_device_access(&self, device: String, allowed: bool) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.set_device_access(&device, allowed, None).await })
            .await
    }

    /// Answers the request `device` made at `asked_ms` to use this one.
    /// Ask for the system's user check before a yes.
    pub async fn answer_device_access(
        &self,
        device: String,
        allowed: bool,
        asked_ms: u64,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move {
            core.change_access(&device, allowed, Some(asked_ms), None)
                .await
        })
        .await
    }

    /// This device's agents, their accounts and its own sign-ins.
    pub fn subscribe_agents(&self, listener: Arc<dyn AgentsListener>) -> Arc<ScreenSubscription> {
        ScreenSubscription::start(&self.runtime, || self.core.subscribe_agents(listener))
    }

    /// Adds an account of `agent` on this device.
    pub async fn add_agent(&self, agent: ChatAgent, name: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.add_agent(agent, &name, None).await })
            .await
    }

    pub async fn rename_agent(&self, account: String, name: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.rename_agent(&account, &name, None).await })
            .await
    }

    /// Takes an account out of use and signs it out.
    pub async fn remove_agent(&self, account: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.remove_agent(&account, None).await })
            .await
    }

    /// This device's own copies of the agent CLIs (D37); empty where it
    /// keeps none. With `look`, their source is asked for its newest
    /// versions first, at most once a day.
    pub async fn agent_copies(&self, look: bool) -> Result<Vec<AgentCopy>, CoreError> {
        let core = self.core.clone();
        self.run(async move { Ok(core.agent_copies(look).await) })
            .await
    }

    /// Updates a CLI's own copy on this device, or goes back to the
    /// version before. Answers once it has started; `agent_copies` says
    /// how it goes on.
    pub async fn update_agent(&self, agent: ChatAgent, to: UpdateTo) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.update_agent(agent, to).await })
            .await
    }

    /// Signs an account of this device in; returns the sign-in's id. Its
    /// link shows in [`Self::subscribe_agents`].
    pub async fn start_login(
        &self,
        cli: SignInCli,
        account: Option<String>,
    ) -> Result<String, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.start_login(cli, account).await })
            .await
    }

    pub async fn paste_login_code(&self, login: String, code: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.paste_login_code(&login, &code).await })
            .await
    }

    /// Asks the agents' CLIs again after a check that couldn't tell.
    pub fn retry_sign_in_check(&self) {
        let _ = caught_now(|| self.core.retry_sign_in_check());
    }

    pub async fn cancel_login(&self, login: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.cancel_login(&login).await })
            .await
    }

    /// The models an agent offers on this device, as last read.
    pub async fn agent_models(&self, agent: ChatAgent) -> Result<Vec<ChatModel>, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.agent_models(agent).await })
            .await
    }

    /// Why this device can't offer a model another of the user's devices
    /// has, one sentence per model (#637).
    pub async fn model_update_notes(&self, agent: ChatAgent) -> Result<Vec<String>, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.model_update_notes(agent).await })
            .await
    }

    /// What to tell the user in a chat with `agent` on this device when its CLI is
    /// outdated (#637).
    pub async fn outdated_agent(
        &self,
        agent: ChatAgent,
    ) -> Result<Option<OutdatedAgent>, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.outdated_agent(agent).await })
            .await
    }

    /// Hides that on this device for this version of the CLI.
    pub async fn hide_outdated_agent(
        &self,
        agent: ChatAgent,
        version: String,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.hide_outdated_agent(agent, version).await })
            .await
    }

    /// Keeps the chat on its model's version: the newer one is no longer
    /// offered there (#637).
    pub async fn keep_chat_model(&self, chat_id: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.keep_chat_model(&chat_id).await })
            .await
    }

    /// Whether each CLI on this device is installed and signed in: what a
    /// paired device is shown for it.
    pub async fn sign_in_states(&self) -> Result<Vec<CliRow>, CoreError> {
        let core = self.core.clone();
        self.run(async move { Ok(core.sign_in_states().await) })
            .await
    }

    /// Reads an agent's list again when its CLI changed, and returns it.
    pub async fn refresh_agent_models(
        &self,
        agent: ChatAgent,
    ) -> Result<Vec<ChatModel>, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.refresh_agent_models(agent).await })
            .await
    }

    /// Stops the running turn.
    pub async fn decide_worker(
        &self,
        creator: String,
        id: String,
        edit: Option<aitvaras_viewmodels::WorkerEdit>,
    ) -> Result<(), CoreError> {
        let target = self.core.clone();
        self.run(async move { target.decide_worker(&creator, &id, edit).await })
            .await
    }

    pub async fn cancel_message(&self, chat_id: String, message: String) -> Result<(), CoreError> {
        let target = self.core.clone();
        self.run(async move { target.cancel_message(&chat_id, &message).await })
            .await
    }

    pub async fn stop_chat(&self, chat_id: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.stop_chat(&chat_id).await })
            .await
    }

    /// Queue, Continue, Retry and the usage-limit options (chat.md).
    pub async fn turn_action(&self, chat_id: String, action: TurnAction) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.turn_action(&chat_id, action).await })
            .await
    }

    pub async fn answer_plan(
        &self,
        chat_id: String,
        request: String,
        approve: bool,
        feedback: Option<String>,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move {
            core.answer_plan(&chat_id, &request, approve, feedback)
                .await
        })
        .await
    }

    pub async fn answer_questions(
        &self,
        chat_id: String,
        request: String,
        answers: Vec<QuestionAnswer>,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.answer_questions(&chat_id, &request, answers).await })
            .await
    }

    /// The user looked at the chat.
    pub async fn mark_chat_seen(&self, chat_id: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.mark_chat_seen(&chat_id).await })
            .await
    }

    /// Sets how the project's files reach other devices (replicated).
    pub async fn set_project_storage(
        &self,
        project_id: String,
        storage: ProjectStorage,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.set_project_storage(&project_id, storage).await })
            .await
    }

    /// Other devices' chats mirrored here, read-only.
    pub fn subscribe_mirrors(&self, listener: Arc<dyn MirrorsListener>) -> Arc<ScreenSubscription> {
        ScreenSubscription::start(&self.runtime, || self.core.subscribe_mirrors(listener))
    }

    /// The transcript of a mirrored chat as a window.
    pub fn subscribe_mirror_transcript(
        &self,
        chat_id: String,
        window: WindowRequest,
        listener: Arc<dyn TranscriptListener>,
    ) -> Result<Arc<WindowScreenSubscription>, CoreError> {
        let _guard = self.runtime.enter();
        let subscription = called(|| {
            self.core
                .subscribe_mirror_transcript(&chat_id, window, listener)
        })?;
        Ok(WindowScreenSubscription::start(&self.runtime, || {
            subscription
        }))
    }

    /// Deletes a chat of this device. Only for the user's answer in the
    /// dialog that asks (D46); `stop`: it said that the chat works and is
    /// stopped first.
    pub async fn delete_chat(&self, chat_id: String, stop: bool) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.delete_chat_confirmed(&chat_id, stop).await })
            .await
    }

    /// Continues a mirrored chat whose device is offline in a new chat
    /// here; returns the new chat's ID.
    pub async fn continue_from_mirror(&self, chat_id: String) -> Result<String, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.continue_from_mirror(&chat_id).await })
            .await
    }

    /// Pulls mirrors from paired devices now.
    pub async fn pull_mirrors(&self) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.pull_mirrors().await }).await
    }

    /// Sets which devices keep mirrors of the project's chats (replicated).
    pub async fn set_project_mirrors(
        &self,
        project_id: String,
        mirrors: ProjectMirrors,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.set_project_mirrors(&project_id, mirrors).await })
            .await
    }

    /// Sets which device the project's new chats run on (replicated).
    pub async fn set_project_runs_on(
        &self,
        project_id: String,
        runs_on: NewChatsRunOn,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.set_project_runs_on(&project_id, runs_on).await })
            .await
    }

    /// What moving a chat of this device to `device` would do.
    pub async fn preview_move(
        &self,
        chat_id: String,
        device: String,
        folder: Option<String>,
    ) -> Result<MovePreview, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.preview_move(&chat_id, &device, folder).await })
            .await
    }

    /// Moves a chat of this device to `device`.
    pub async fn move_chat(
        &self,
        chat_id: String,
        device: String,
        options: MoveOptions,
    ) -> Result<MoveStarted, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.move_chat(&chat_id, &device, options).await })
            .await
    }

    /// Sets or removes the folder a project's agents work in on this device.
    pub async fn set_project_folder(
        &self,
        project_id: String,
        folder: Option<String>,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.set_project_folder(&project_id, folder).await })
            .await
    }

    /// Gets a git project's code into its folder here, or tries again. The
    /// project's row says how it goes ([`ProjectRow::setup`]).
    pub async fn set_up_project(&self, project_id: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.set_up_project(&project_id).await })
            .await
    }

    /// Ends every agent process and lets another copy of the app open the
    /// database. Call it when the app quits; don't use the core after it.
    pub async fn shutdown(&self) {
        let core = self.core.clone();
        let _ = self
            .run(async move {
                core.shutdown().await;
                Ok(())
            })
            .await;
        *lock(&self.database) = None;
    }

    pub async fn create_project(&self, name: String) -> Result<ProjectRow, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.create_project(&name).await })
            .await
    }

    /// Creates a project with its folder and instructions, all or nothing.
    pub async fn create_project_with(&self, project: NewProject) -> Result<ProjectRow, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.create_project_with(project).await })
            .await
    }

    /// The folder a new project of this name gets by default.
    pub async fn default_project_folder(&self, name: String) -> Result<String, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.default_project_folder(&name).await })
            .await
    }

    pub async fn rename_project(&self, project_id: String, name: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.rename_project(&project_id, &name).await })
            .await
    }

    /// Lets chats of a project read the files of `reads`, or no longer.
    pub async fn set_project_link(
        &self,
        project_id: String,
        reads: String,
        linked: bool,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move {
            core.set_project_link(&project_id, &reads, linked, None)
                .await
        })
        .await
    }

    /// Puts a project in the place of another, on every device. In General's
    /// place means right after it.
    pub async fn move_project(&self, project_id: String, target: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.move_project(&project_id, &target).await })
            .await
    }

    /// Sets the project's icon on every device; `None` lets Aitvaras pick.
    pub async fn set_project_glyph(
        &self,
        project_id: String,
        glyph: Option<String>,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.set_project_glyph(&project_id, glyph.as_deref()).await })
            .await
    }

    /// Sets what every agent in the project is told (replicated).
    pub async fn set_project_instructions(
        &self,
        project_id: String,
        instructions: String,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move {
            core.set_project_instructions(&project_id, &instructions)
                .await
        })
        .await
    }

    pub async fn delete_project(
        &self,
        project_id: String,
        listener: Arc<dyn ProjectDeletionListener>,
    ) -> Result<bool, CoreError> {
        let core = self.core.clone();
        self.run(async move {
            core.delete_project(&project_id, move |card, name, count| {
                listener.confirm(card, name, count)
            })
            .await
        })
        .await
    }

    /// Adds a server; returns its ID. Secret setting values go into the
    /// secret store from the app, never through here.
    pub async fn add_mcp_server(&self, input: McpServerInput) -> Result<String, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.add_mcp_server(input).await })
            .await
    }

    /// The model servers the user runs, on this device, with their models.
    pub fn subscribe_model_servers(
        &self,
        listener: Arc<dyn aitvaras_viewmodels::ModelServersListener>,
    ) -> Arc<ScreenSubscription> {
        ScreenSubscription::start(&self.runtime, || {
            self.core.subscribe_model_servers(listener)
        })
    }

    /// Adds a model server by its address; its host and port stand in for an
    /// empty name.
    pub async fn add_model_server(&self, name: String, address: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.add_model_server(&name, &address, None).await })
            .await
    }

    pub async fn remove_model_server(&self, server_id: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.remove_model_server(&server_id, None).await })
            .await
    }

    /// The user says that this server is their own machine and passes
    /// nothing on, so its models count as local. Only for the user's own
    /// tap, with the row's `confirmable` as it was shown.
    pub async fn confirm_model_server(
        &self,
        server_id: String,
        shown: String,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.confirm_model_server(&server_id, &shown, None).await })
            .await
    }

    /// Takes the user's word for a server back.
    pub async fn unconfirm_model_server(&self, server_id: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.unconfirm_model_server(&server_id, None).await })
            .await
    }

    /// The search service chats on local models use on this device.
    pub fn subscribe_web_search(
        &self,
        listener: Arc<dyn aitvaras_viewmodels::WebSearchListener>,
    ) -> Arc<ScreenSubscription> {
        ScreenSubscription::start(&self.runtime, || self.core.subscribe_web_search(listener))
    }

    /// Searches once with what the user entered and keeps it if that
    /// worked; the key only in the secret store.
    pub async fn set_web_search(
        &self,
        input: aitvaras_viewmodels::WebSearchInput,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.set_web_search(input, None).await })
            .await
    }

    pub async fn remove_web_search(&self) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.remove_web_search(None).await })
            .await
    }

    /// The browser sign-ins to MCP servers on this device.
    pub fn subscribe_dictation(
        &self,
        listener: Arc<dyn aitvaras_viewmodels::DictationListener>,
    ) -> Arc<ScreenSubscription> {
        ScreenSubscription::start(&self.runtime, || self.core.subscribe_dictation(listener))
    }

    /// Starts the speech model's download, or goes on with it. The user has
    /// seen its size and confirmed.
    pub async fn download_speech_model(&self) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.download_speech_model().await })
            .await
    }

    pub async fn pause_speech_model(&self) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.pause_speech_model().await })
            .await
    }

    pub async fn remove_speech_model(&self) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.remove_speech_model().await })
            .await
    }

    /// Starts a recording for the message at `place`; its ID.
    pub async fn begin_dictation(&self, place: DraftPlace) -> Result<String, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.begin_dictation(place).await })
            .await
    }

    /// Adds sound: 16-bit little-endian samples, one channel, 16,000 a
    /// second. False once the longest recording is reached. Writes to a
    /// file; call it off the main thread.
    pub fn append_dictation(&self, id: String, sound: Vec<u8>) -> Result<bool, CoreError> {
        called(|| self.core.append_dictation(&id, &sound))
    }

    /// The user stopped speaking; with `send` the text is to be sent.
    pub async fn finish_dictation(&self, id: String, send: bool) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.finish_dictation(&id, send) })
            .await
    }

    /// Something else took the microphone; what was said is kept.
    pub async fn interrupt_dictation(&self, id: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.interrupt_dictation(&id) }).await
    }

    pub async fn retry_dictation(&self, id: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.retry_dictation(&id) }).await
    }

    /// Deletes a recording: the user doesn't want it, or its text is where
    /// it belongs.
    pub async fn discard_dictation(&self, id: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.discard_dictation(&id) }).await
    }

    pub fn subscribe_mcp_sign_ins(
        &self,
        listener: Arc<dyn McpSignInsListener>,
    ) -> Arc<ScreenSubscription> {
        ScreenSubscription::start(&self.runtime, || self.core.subscribe_mcp_sign_ins(listener))
    }

    /// Starts a browser sign-in for the user's tap. The page's host and
    /// address arrive through `subscribe_mcp_sign_ins`; open it only on
    /// another tap.
    pub async fn sign_in_to_mcp_server(&self, server_id: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.sign_in_to_mcp_server(&server_id).await })
            .await
    }

    pub fn cancel_mcp_sign_in(&self, server_id: String) -> Result<(), CoreError> {
        called(|| self.core.cancel_mcp_sign_in(&server_id))
    }

    pub async fn sign_out_of_mcp_server(&self, server_id: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.sign_out_of_mcp_server(&server_id).await })
            .await
    }

    pub async fn delete_mcp_server(&self, server_id: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.delete_mcp_server(&server_id).await })
            .await
    }

    /// The Memory page (D20). Its filters change with `set_filter`.
    pub fn subscribe_memories(
        &self,
        filter: MemoryFilter,
        listener: Arc<dyn MemoryListener>,
    ) -> Arc<MemoryScreenSubscription> {
        let _guard = self.runtime.enter();
        let subscription = caught_now(|| self.core.subscribe_memories(filter, listener));
        Arc::new(MemoryScreenSubscription {
            inner: Mutex::new(subscription.ok()),
            runtime: self.runtime.clone(),
        })
    }

    /// One memory's history, newest first.
    pub async fn memory_history(
        &self,
        memory_id: String,
    ) -> Result<Vec<MemoryChangeRow>, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.memory_history(&memory_id).await })
            .await
    }

    /// Adds a memory the user wrote; returns its ID.
    pub async fn add_memory(&self, input: NewMemoryInput) -> Result<String, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.add_memory(input).await }).await
    }

    /// Changes the fields that are set in `input`.
    pub async fn edit_memory(
        &self,
        memory_id: String,
        input: MemoryEditInput,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.edit_memory(&memory_id, input).await })
            .await
    }

    pub async fn trash_memory(&self, memory_id: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.trash_memory(&memory_id).await })
            .await
    }

    /// Brings a trashed or archived memory back into use.
    pub async fn restore_memory(&self, memory_id: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.restore_memory(&memory_id).await })
            .await
    }

    /// "Delete Now": erases the memory on every device. Can't be undone.
    pub async fn erase_memory(
        &self,
        memory_id: String,
        listener: Arc<dyn MemoryEraseListener>,
    ) -> Result<bool, CoreError> {
        let core = self.core.clone();
        self.run(async move {
            core.erase_memory(&memory_id, move |card, summary| {
                listener.confirm(card, summary)
            })
            .await
        })
        .await
    }

    /// Takes back a change while it is the memory's latest.
    pub async fn undo_memory_change(
        &self,
        memory_id: String,
        change_id: String,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.undo_memory_change(&memory_id, &change_id).await })
            .await
    }

    /// How many memories deleting this project moves to the trash.
    pub async fn memories_in_project(&self, project_id: String) -> Result<u32, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.memories_in_project(&project_id).await })
            .await
    }

    /// Switches a server on or off in one project.
    pub async fn set_mcp_server_on(
        &self,
        server_id: String,
        project_id: String,
        on: bool,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.set_mcp_server_on(&server_id, &project_id, on).await })
            .await
    }

    /// Changes a setting, or with `value_json` `None` resets it. It passes
    /// the policy and is in the activity log.
    pub async fn set_setting(
        &self,
        setting_id: String,
        project_id: Option<String>,
        value_json: Option<String>,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move {
            core.set_setting(
                &setting_id,
                project_id.as_deref(),
                value_json.as_deref(),
                None,
            )
            .await
        })
        .await
    }

    /// What a new chat in the project starts with.
    pub async fn new_chat_defaults(
        &self,
        project_id: String,
    ) -> Result<aitvaras_viewmodels::settings::NewChatDefaultsView, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.new_chat_defaults(&project_id).await })
            .await
    }

    /// The user chose `value` for a chat in the project (agent, model, effort
    /// or mode) that runs on another device; new chats here start with it.
    /// An empty mode forgets a Full access remembered there.
    pub async fn remember_chat_choice(
        &self,
        project_id: String,
        setting_id: String,
        value: String,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move {
            core.remember_chat_choice(&project_id, &setting_id, &value)
                .await
        })
        .await
    }

    pub async fn allow_proposal_again(&self, id: String, revision: u32) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.allow_proposal_again(&id, revision, None).await })
            .await
    }

    /// The user declines a server they approved, before it is connected.
    pub async fn decline_proposal_server(
        &self,
        proposal: String,
        server: String,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.decline_proposal_server(&proposal, &server).await })
            .await
    }

    pub async fn enter_server_key(
        &self,
        proposal: String,
        server: String,
        keys: Vec<aitvaras_viewmodels::proposals::ProposalCredential>,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.enter_server_key(&proposal, &server, keys).await })
            .await
    }

    /// The servers the chat's project lists in its `.mcp.json`, while the
    /// user hasn't answered the offer to look at them.
    pub async fn listed_servers(&self, chat: String) -> Result<Vec<String>, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.listed_servers(&chat).await })
            .await
    }

    /// Review gives each its own card in the chat; how many there are.
    pub async fn answer_listed_servers(
        &self,
        chat: String,
        review: bool,
    ) -> Result<u32, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.answer_listed_servers(&chat, review).await })
            .await
    }

    /// Settings: tries a server, and starts its browser sign-in if it
    /// wants one.
    pub async fn connect_mcp_server(
        &self,
        server_id: String,
    ) -> Result<aitvaras_viewmodels::McpConnection, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.connect_mcp_server(&server_id).await })
            .await
    }

    pub async fn set_mcp_server_key(
        &self,
        server_id: String,
        key: String,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.set_mcp_server_key(&server_id, key).await })
            .await
    }

    pub async fn review_proposal_server(
        &self,
        proposal: String,
        server: String,
        picks: Option<Vec<aitvaras_viewmodels::proposals::ProposalToolChoice>>,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.review_proposal_server(&proposal, &server, picks).await })
            .await
    }

    /// Decides an in-chat configuration card from the native UI.
    pub async fn decide_proposal(
        &self,
        id: String,
        revision: u32,
        approve: bool,
        credentials: Vec<aitvaras_viewmodels::proposals::ProposalCredential>,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move {
            core.decide_proposal(&id, revision, approve, credentials)
                .await
        })
        .await
    }

    /// "Allow once" (`for_project` false) or "Always allow in this project".
    pub async fn approve_pair(&self, card_id: String) -> Result<(), CoreError> {
        let target = self.core.clone();
        self.run(async move { target.approve_pair(&card_id).await })
            .await
    }

    /// The answers on a card for servers, by their names on it: which it may
    /// only look at, which it may change, and whether that holds for the
    /// project. `approve` is "Only look" at all.
    pub async fn approve_servers(
        &self,
        card_id: String,
        look: Vec<String>,
        change: Vec<String>,
        always: bool,
    ) -> Result<(), CoreError> {
        let target = self.core.clone();
        self.run(async move { target.approve_servers(&card_id, look, change, always).await })
            .await
    }

    /// This device's login key for the agents' SSH sign-ins (D48) is in its
    /// secure hardware, by its public point (65 bytes). Call it once after
    /// the start; without it the key is a new one in memory each time.
    pub fn set_login_key(
        &self,
        point: Vec<u8>,
        key: Arc<dyn aitvaras_viewmodels::HardwareKey>,
    ) -> Result<(), CoreError> {
        caught_now(|| self.core.set_login_key(&point, key))?
    }

    /// Settings → Agent keys.
    pub fn subscribe_agent_keys(
        &self,
        listener: Arc<dyn aitvaras_viewmodels::AgentKeysListener>,
    ) -> Arc<ScreenSubscription> {
        ScreenSubscription::start(&self.runtime, || self.core.subscribe_agent_keys(listener))
    }

    /// This device has an approval key in its secure hardware, by its public
    /// point; `None` turns it off.
    pub async fn set_approval_key(&self, point: Option<Vec<u8>>) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.set_approval_key(point).await })
            .await
    }

    /// What this device's approval key signs, after the user's check, so that
    /// `device` may approve, too.
    pub fn approval_key_confirmation(&self, device: String, key: String) -> Vec<u8> {
        self.core.approval_key_confirmation(&device, &key)
    }

    pub async fn confirm_approval_key(
        &self,
        device: String,
        key: String,
        signature: Vec<u8>,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.confirm_approval_key(&device, &key, &signature).await })
            .await
    }

    /// Prepares the approval a card asks for (`KeyNeedView.ask`), here, on
    /// whatever device the chat runs.
    pub async fn prepare_approval(
        &self,
        ask: String,
        only_command: bool,
    ) -> Result<Arc<AgentKeyApproval>, CoreError> {
        let core = self.core.clone();
        self.run(async move {
            let prepared = core.prepare_approval(&ask, only_command)?;
            Ok(Arc::new(AgentKeyApproval {
                words: prepared.words(),
                place: prepared.place(),
                to_sign: prepared.to_sign()?,
                prepared: Mutex::new(Some(prepared)),
            }))
        })
        .await
    }

    /// Adds a server as `look_up_agent_server` found it (`FoundServer.entry`).
    pub async fn add_agent_server(&self, entry: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.add_agent_server(&entry).await })
            .await
    }

    pub async fn remove_agent_server(&self, server: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.remove_agent_server(&server).await })
            .await
    }

    /// Whose key agents use there. The first time only after a test passed.
    pub async fn set_agent_key_use(
        &self,
        server: String,
        agents_key: bool,
        seconds: Option<u64>,
        notify: bool,
    ) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move {
            core.set_agent_key_use(&server, agents_key, seconds, notify)
                .await
        })
        .await
    }

    /// A server this device knows by that name in its SSH settings.
    pub async fn look_up_agent_server(
        &self,
        name: String,
    ) -> Result<aitvaras_viewmodels::FoundServer, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.look_up_agent_server(&name).await })
            .await
    }

    /// What `prepare_approval` takes (only this command) for one test sign-in
    /// from the device that runs the chats.
    pub async fn ask_agent_key_test(&self, server: String) -> Result<String, CoreError> {
        let target = self.core.clone();
        self.run(async move { target.ask_agent_key_test(&server) })
            .await
    }

    /// Signs in there once with the agents' key. An error says what is wrong.
    pub async fn test_agent_key(&self, ask: String, approval: String) -> Result<(), CoreError> {
        let target = self.core.clone();
        self.run(async move { target.test_agent_key(&ask, &approval).await })
            .await
    }

    /// [`Self::approve_servers`] where the card needs the agents' key
    /// (`ServerAskView.approvals`), with one approval for each such server.
    pub async fn approve_servers_with_keys(
        &self,
        card_id: String,
        look: Vec<String>,
        change: Vec<String>,
        always: bool,
        approvals: Vec<String>,
    ) -> Result<(), CoreError> {
        let target = self.core.clone();
        self.run(async move {
            target
                .approve_servers_with_keys(&card_id, look, change, always, approvals)
                .await
        })
        .await
    }

    /// The yes to a card for one command there, with its approval.
    pub async fn approve_with_key(
        &self,
        card_id: String,
        approval: String,
    ) -> Result<(), CoreError> {
        let target = self.core.clone();
        self.run(async move { target.approve_with_key(&card_id, approval).await })
            .await
    }

    /// Ends a chat's work on one of the user's servers (`ChatSummary.servers`).
    pub async fn end_server(&self, chat_id: String, server: String) -> Result<(), CoreError> {
        let target = self.core.clone();
        self.run(async move { target.end_server(&chat_id, &server).await })
            .await
    }

    pub async fn approve(&self, card_id: String, for_project: bool) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.approve(&card_id, for_project).await })
            .await
    }

    /// What a command on this device does, in one sentence from a small model of
    /// its chat's agent (D30). `None`: the user has that off. Information
    /// only; an error just leaves the command without one.
    pub async fn explain(&self, target: ExplainTarget) -> Result<Option<String>, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.explain(&target).await }).await
    }

    pub async fn deny(&self, card_id: String, reason: Option<String>) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.deny(&card_id, reason).await })
            .await
    }

    /// Requests a local approval and waits for the retention result.
    pub async fn clear_activity(
        &self,
        days: u32,
        listener: Arc<dyn ActivityClearListener>,
    ) -> Result<Option<u64>, CoreError> {
        let core = self.core.clone();
        self.run(async move {
            core.clear_activity(days, move |card, summary| listener.confirm(card, summary))
                .await
        })
        .await
    }

    /// The Update button (D32): a card for `running` → `offered`, then
    /// `installer` installs that version. `false` when the user says no.
    /// `keychain_asks`: this build has no Apple team, so the card says
    /// macOS will ask once for its Keychain item after the update.
    pub async fn update_app(
        &self,
        app: String,
        running: String,
        offered: String,
        keychain_asks: bool,
        installer: Arc<dyn AppInstaller>,
        listener: Arc<dyn AppUpdateListener>,
    ) -> Result<bool, CoreError> {
        let core = self.core.clone();
        self.run(async move {
            core.update_app(
                app,
                running,
                offered,
                keychain_asks,
                installer,
                move |card, summary| {
                    listener.confirm(card, summary);
                },
            )
            .await
        })
        .await
    }

    /// The newest signed release of the Android app, if it is newer than
    /// `running`. `key` is the update key built into the app.
    pub async fn check_android_release(
        &self,
        running: String,
        key: String,
        test_feed: Option<String>,
    ) -> Result<Option<String>, CoreError> {
        self.run(async move { AppReleases::new(&key, test_feed)?.check(&running).await })
            .await
    }

    /// The Update button on Android (D32): a card for `running` → `offered`,
    /// then that version is downloaded into `folder`, checked, and given to
    /// `installer`. `false` when the user says no.
    #[allow(clippy::too_many_arguments)]
    pub async fn update_android_app(
        &self,
        app: String,
        running: String,
        offered: String,
        key: String,
        test_feed: Option<String>,
        folder: String,
        installer: Arc<dyn PackageInstaller>,
        listener: Arc<dyn AppUpdateListener>,
    ) -> Result<bool, CoreError> {
        let core = self.core.clone();
        self.run(async move {
            let releases = AppReleases::new(&key, test_feed)?;
            core.update_android_app(
                app,
                running,
                offered,
                releases,
                folder.into(),
                installer,
                move |card, summary| listener.confirm(card, summary),
            )
            .await
        })
        .await
    }

    pub async fn search_chats(&self, request: ChatSearch) -> Result<Vec<ChatMatches>, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.search_chats(request).await })
            .await
    }

    pub async fn search_activity(
        &self,
        query: String,
        limit: u32,
    ) -> Result<ActivitySearch, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.search_activity(query, limit).await })
            .await
    }

    /// Starts a demo tool call; returns its invocation ID.
    pub fn run_demo(
        &self,
        action: DemoAction,
        project_id: Option<String>,
    ) -> Result<String, CoreError> {
        let _guard = self.runtime.enter();
        called(|| self.core.run_demo(action, project_id))
    }

    /// Adds `entries` logged demo calls, for trying long lists.
    pub async fn seed_demo(&self, entries: u32) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.seed_demo(entries).await }).await
    }

    pub fn metrics(&self) -> MetricsSnapshot {
        self.core.metrics()
    }

    // MARK: Other devices (#146)

    /// Connects to paired devices: the device key from the app's secret
    /// store (`keys`), paired devices from `peers_path`. Returns this
    /// device's id. Once per core.
    pub async fn connect_devices(
        &self,
        keys: Arc<dyn DeviceKeyStore>,
        peers_path: String,
        device_name: String,
        app_version: String,
    ) -> Result<String, CoreError> {
        let core = self.core.clone();
        let info: Arc<dyn PeerHost> = Arc::new(AppInfo {
            name: device_name,
            version: app_version,
        });
        let usable = can_be_used(std::env::consts::OS);
        self.run(async move {
            core.connect_devices(keys, peers_path.into(), info, usable)
                .await
        })
        .await
    }

    /// The app went off the screen for a while (`true`) or is back on it.
    /// While it's away, only what can become a notification reaches this
    /// device, with as few packets as possible.
    pub fn set_resting(&self, resting: bool) {
        let _ = caught_now(|| self.core.set_resting(resting));
    }

    /// Finds out now which devices are there and what changed on them: after
    /// a sleep or a change of network. Takes about 12 s at most.
    pub async fn look_for_devices(&self) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move {
            core.look_for_devices().await;
            Ok(())
        })
        .await
    }

    /// This device's id, once it connects to others. Pairing changes it
    /// when this device was removed and comes back.
    pub fn device_id(&self) -> Option<String> {
        caught_now(|| self.core.device_id()).ok().flatten()
    }

    /// Pairs with the device that showed `link`; returns its id.
    pub async fn pair(&self, link: String) -> Result<String, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.pair(&link).await }).await
    }

    /// Opens a pairing window for ten minutes and one use, and returns the
    /// link to show. Call it after the system's user check, like `pair`.
    pub async fn open_pairing(&self) -> Result<PairingOffer, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.open_pairing().await }).await
    }

    /// The link this device shows stops working.
    pub fn close_pairing(&self) {
        let _ = caught_now(|| self.core.close_pairing());
    }

    /// The user's OK for a waiting device, as the group screen showed it.
    /// Call it only after the system's user check (Touch ID or password).
    /// Whether the device is in now.
    pub async fn approve_device(
        &self,
        device: String,
        has_screen: bool,
    ) -> Result<bool, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.approve_device(&device, has_screen).await })
            .await
    }

    /// Whether this device belongs to the user's others or waits, and which
    /// devices wait for the user's OK.
    pub fn subscribe_group(&self, listener: Arc<dyn GroupListener>) -> Arc<ScreenSubscription> {
        ScreenSubscription::start(&self.runtime, || self.core.subscribe_group(listener))
    }

    /// Removes a device, or one that waits, from all the user's devices.
    pub async fn unpair(&self, device: String) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.unpair(&device).await }).await
    }

    /// Stop Waiting: forgets the devices this one paired with, here only,
    /// and stops waiting for the user's OK. Refused unless it waits.
    pub async fn stop_waiting(&self) -> Result<(), CoreError> {
        let core = self.core.clone();
        self.run(async move { core.stop_waiting().await }).await
    }

    /// The paired devices and how they're reached.
    pub fn subscribe_devices(&self, listener: Arc<dyn DevicesListener>) -> Arc<ScreenSubscription> {
        ScreenSubscription::start(&self.runtime, || self.core.subscribe_devices(listener))
    }

    /// Another device's screens and actions.
    pub fn device(&self, device: String) -> Result<Arc<RemoteCore>, CoreError> {
        Ok(Arc::new(RemoteCore {
            remote: called(|| self.core.on(&device))?,
            runtime: self.runtime.clone(),
        }))
    }

    /// This device's folders (the folder picker for a local project).
    pub async fn list_folder(
        &self,
        path: Option<String>,
        hidden: bool,
    ) -> Result<FolderListing, CoreError> {
        let core = self.core.clone();
        self.run(async move { core.list_folder(path, hidden).await })
            .await
    }
}

/// A phone uses other devices and can't be used itself (D35).
fn can_be_used(os: &str) -> bool {
    !matches!(os, "android" | "ios")
}

/// What this app tells paired devices about itself.
#[derive(Debug)]
struct AppInfo {
    name: String,
    version: String,
}

impl PeerHost for AppInfo {
    fn app_version(&self) -> String {
        self.version.clone()
    }
    fn status(&self) -> StatusReport {
        StatusReport {
            name: self.name.clone(),
            app_version: self.version.clone(),
            ..StatusReport::default()
        }
    }
}

/// A paired device's screens and actions, the same listeners as this
/// device's (D6).
#[derive(Debug, uniffi::Object)]
pub struct RemoteCore {
    remote: RemoteDevice,
    runtime: Arc<CoreRuntime>,
}

impl RemoteCore {
    async fn run<T: Send + 'static>(
        &self,
        future: impl Future<Output = Result<T, CoreError>> + Send + 'static,
    ) -> Result<T, CoreError> {
        run(&self.runtime, future).await
    }
}

#[uniffi::export]
impl RemoteCore {
    pub fn id(&self) -> String {
        self.remote.id()
    }

    pub fn subscribe_projects(
        &self,
        listener: Arc<dyn ProjectsListener>,
    ) -> Arc<ScreenSubscription> {
        ScreenSubscription::start(&self.runtime, || self.remote.subscribe_projects(listener))
    }

    pub fn subscribe_chats(&self, listener: Arc<dyn ChatsListener>) -> Arc<ScreenSubscription> {
        ScreenSubscription::start(&self.runtime, || self.remote.subscribe_chats(listener))
    }

    /// The device's subchats of a chat, wherever that is (#595).
    pub fn subscribe_subchats(
        &self,
        parent_id: String,
        listener: Arc<dyn aitvaras_viewmodels::SubchatsListener>,
    ) -> Arc<ScreenSubscription> {
        ScreenSubscription::start(&self.runtime, || {
            self.remote.subscribe_subchats(&parent_id, listener)
        })
    }

    /// The device's chats with a card for the user, for [`CardDesk`].
    pub fn subscribe_waiting(
        &self,
        listener: Arc<dyn aitvaras_viewmodels::SubchatsListener>,
    ) -> Arc<ScreenSubscription> {
        ScreenSubscription::start(&self.runtime, || self.remote.subscribe_waiting(listener))
    }

    /// "New subchat": a chat under `parent_id` on that device.
    #[allow(clippy::too_many_arguments)]
    #[uniffi::method(default(account = None))]
    pub async fn start_subchat(
        &self,
        parent_id: String,
        project_id: String,
        agent: ChatAgent,
        text: String,
        mode: Option<ChatMode>,
        worktree: bool,
        attachments: Vec<String>,
        model: Option<String>,
        effort: Option<String>,
        account: Option<String>,
    ) -> Result<String, CoreError> {
        let core = self.remote.clone();
        self.run(async move {
            core.start_subchat(
                &parent_id,
                &project_id,
                AgentPick::new(agent, account),
                &text,
                mode,
                worktree,
                &attachments,
                model,
                effort,
            )
            .await
        })
        .await
    }

    /// Stops the chat and all of its subchats. Returns the names of the
    /// devices it couldn't reach.
    pub async fn stop_all(&self, chat_id: String) -> Result<Vec<String>, CoreError> {
        let core = self.remote.clone();
        self.run(async move { core.stop_all(&chat_id).await }).await
    }

    pub fn subscribe_approvals(
        &self,
        listener: Arc<dyn ApprovalsListener>,
    ) -> Arc<ScreenSubscription> {
        ScreenSubscription::start(&self.runtime, || self.remote.subscribe_approvals(listener))
    }

    /// The device's own page: status, agent CLIs, sign-ins.
    pub fn subscribe_device(&self, listener: Arc<dyn DeviceListener>) -> Arc<ScreenSubscription> {
        ScreenSubscription::start(&self.runtime, || self.remote.subscribe_device(listener))
    }

    /// The device's own settings, for its page in Settings (#232).
    pub fn subscribe_settings(
        &self,
        listener: Arc<dyn aitvaras_viewmodels::settings::SettingsListener>,
    ) -> Arc<ScreenSubscription> {
        ScreenSubscription::start(&self.runtime, || self.remote.subscribe_settings(listener))
    }

    /// Changes one of the device's own settings through its policy, or with
    /// `value_json` `None` resets it.
    pub async fn set_setting(
        &self,
        setting_id: String,
        value_json: Option<String>,
    ) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.set_setting(&setting_id, value_json).await })
            .await
    }

    pub fn subscribe_transcript(
        &self,
        chat_id: String,
        window: WindowRequest,
        listener: Arc<dyn TranscriptListener>,
    ) -> Arc<WindowScreenSubscription> {
        WindowScreenSubscription::start(&self.runtime, || {
            self.remote.subscribe_transcript(&chat_id, window, listener)
        })
    }

    pub async fn start_chat(
        &self,
        project_id: String,
        agent: ChatAgent,
        text: String,
    ) -> Result<String, CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.start_chat(&project_id, agent, &text).await })
            .await
    }

    pub async fn start_chat_in_mode(
        &self,
        project_id: String,
        agent: ChatAgent,
        text: String,
        mode: ChatMode,
    ) -> Result<String, CoreError> {
        let client = self.remote.clone();
        self.run(async move {
            client
                .start_chat_in_mode(&project_id, agent, &text, mode)
                .await
        })
        .await
    }

    /// Starts a chat there with a model and effort from
    /// [`Self::agent_models`]; `None` takes that device's own choice.
    /// `worktree` and the files staged here (`attachments`) need a device
    /// that knows them; an older one refuses.
    #[allow(clippy::too_many_arguments)]
    #[uniffi::method(default(account = None, worktree = false, attachments = []))]
    pub async fn start_chat_with(
        &self,
        project_id: String,
        agent: ChatAgent,
        text: String,
        mode: Option<ChatMode>,
        model: Option<String>,
        effort: Option<String>,
        account: Option<String>,
        worktree: bool,
        attachments: Vec<String>,
    ) -> Result<String, CoreError> {
        let client = self.remote.clone();
        self.run(async move {
            client
                .start_chat_with(
                    &project_id,
                    AgentPick::new(agent, account),
                    &text,
                    mode,
                    worktree,
                    &attachments,
                    model,
                    effort,
                )
                .await
        })
        .await
    }

    /// The models an agent offers on that device, from its last status
    /// report (#282).
    pub fn agent_models(&self, agent: ChatAgent) -> Vec<ChatModel> {
        caught_now(|| self.remote.agent_models(agent)).unwrap_or_default()
    }

    /// Why that device can't offer a model another of the user's devices
    /// has, one sentence per model (#637).
    pub async fn model_update_notes(&self, agent: ChatAgent) -> Result<Vec<String>, CoreError> {
        let client = self.remote.clone();
        self.run(async move { client.model_update_notes(agent).await })
            .await
    }

    /// What to tell the user in a chat with `agent` there when its CLI is
    /// outdated (#637).
    pub async fn outdated_agent(
        &self,
        agent: ChatAgent,
    ) -> Result<Option<OutdatedAgent>, CoreError> {
        let core = self.remote.clone();
        self.run(async move { core.outdated_agent(agent).await })
            .await
    }

    /// Hides that on this device for this version of the CLI.
    pub async fn hide_outdated_agent(
        &self,
        agent: ChatAgent,
        version: String,
    ) -> Result<(), CoreError> {
        let core = self.remote.clone();
        self.run(async move { core.hide_outdated_agent(agent, version).await })
            .await
    }

    /// Keeps a chat there on its model's version (#637).
    pub async fn keep_chat_model(&self, chat_id: String) -> Result<(), CoreError> {
        let client = self.remote.clone();
        self.run(async move { client.keep_chat_model(&chat_id).await })
            .await
    }

    /// Sets a chat's model and effort there, from its next turn.
    pub async fn set_chat_model(
        &self,
        chat_id: String,
        model: String,
        effort: String,
    ) -> Result<(), CoreError> {
        let client = self.remote.clone();
        self.run(async move { client.set_chat_model(&chat_id, &model, &effort).await })
            .await
    }

    /// Switches a chat there to another agent from its next turn (#282).
    #[uniffi::method(default(account = None))]
    pub async fn set_chat_agent(
        &self,
        chat_id: String,
        agent: ChatAgent,
        model: String,
        effort: String,
        account: Option<String>,
    ) -> Result<(), CoreError> {
        let client = self.remote.clone();
        self.run(async move {
            client
                .set_chat_agent(&chat_id, AgentPick::new(agent, account), &model, &effort)
                .await
        })
        .await
    }

    pub async fn set_chat_mode(&self, chat_id: String, mode: ChatMode) -> Result<(), CoreError> {
        let client = self.remote.clone();
        self.run(async move { client.set_chat_mode(&chat_id, mode).await })
            .await
    }

    /// Full access there, for the usual time or until the user turns it off.
    pub async fn set_full_access(&self, chat_id: String, open: bool) -> Result<(), CoreError> {
        let client = self.remote.clone();
        self.run(async move { client.set_full_access(&chat_id, open).await })
            .await
    }

    /// End Now, on the device that runs the chat.
    pub async fn end_full_access(&self, chat_id: String) -> Result<(), CoreError> {
        let client = self.remote.clone();
        self.run(async move { client.end_full_access(&chat_id).await })
            .await
    }

    /// Out of the sandbox or back, on the device that runs the chat.
    pub async fn set_leaves_sandbox(&self, chat_id: String, leaves: bool) -> Result<(), CoreError> {
        let client = self.remote.clone();
        self.run(async move { client.set_leaves_sandbox(&chat_id, leaves).await })
            .await
    }

    /// Lets cloud models read the chat again, on the device that runs it.
    pub async fn lift_restriction(&self, chat_id: String) -> Result<(), CoreError> {
        let client = self.remote.clone();
        self.run(async move { client.lift_restriction(&chat_id).await })
            .await
    }

    /// Add an Hour, on the device that runs the chat.
    pub async fn add_full_access_hour(&self, chat_id: String) -> Result<(), CoreError> {
        let client = self.remote.clone();
        self.run(async move { client.add_full_access_hour(&chat_id).await })
            .await
    }

    pub async fn rename_chat(&self, chat_id: String, title: String) -> Result<(), CoreError> {
        let client = self.remote.clone();
        self.run(async move { client.rename_chat(&chat_id, &title).await })
            .await
    }

    pub async fn set_chat_glyph(&self, chat_id: String, glyph: String) -> Result<(), CoreError> {
        let client = self.remote.clone();
        self.run(async move { client.set_chat_glyph(&chat_id, &glyph).await })
            .await
    }

    pub async fn set_chat_archived(
        &self,
        chat_id: String,
        archived: bool,
    ) -> Result<(), CoreError> {
        let client = self.remote.clone();
        self.run(async move { client.set_chat_archived(&chat_id, archived).await })
            .await
    }

    pub async fn send_message(&self, chat_id: String, text: String) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.send_message(&chat_id, &text).await })
            .await
    }

    pub async fn send_message_with(
        &self,
        chat_id: String,
        text: String,
        attachments: Vec<String>,
        timing: SendTiming,
    ) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move {
            r.send_message_at(&chat_id, &text, &attachments, timing)
                .await
        })
        .await
    }

    pub async fn open_attachment(
        &self,
        chat_id: String,
        seq: u64,
        attachment_id: String,
    ) -> Result<String, CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.open_attachment(&chat_id, seq, &attachment_id).await })
            .await
    }

    pub async fn decide_worker(
        &self,
        creator: String,
        id: String,
        edit: Option<aitvaras_viewmodels::WorkerEdit>,
    ) -> Result<(), CoreError> {
        let target = self.remote.clone();
        self.run(async move { target.decide_worker(&creator, &id, edit).await })
            .await
    }

    pub async fn cancel_message(&self, chat_id: String, message: String) -> Result<(), CoreError> {
        let target = self.remote.clone();
        self.run(async move { target.cancel_message(&chat_id, &message).await })
            .await
    }

    pub async fn stop_chat(&self, chat_id: String) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.stop_chat(&chat_id).await }).await
    }

    /// Queue, Continue, Retry and the usage-limit options, on that device.
    pub async fn turn_action(&self, chat_id: String, action: TurnAction) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.turn_action(&chat_id, action).await })
            .await
    }

    pub async fn answer_plan(
        &self,
        chat_id: String,
        request: String,
        approve: bool,
        feedback: Option<String>,
    ) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.answer_plan(&chat_id, &request, approve, feedback).await })
            .await
    }

    pub async fn answer_questions(
        &self,
        chat_id: String,
        request: String,
        answers: Vec<QuestionAnswer>,
    ) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.answer_questions(&chat_id, &request, answers).await })
            .await
    }

    pub async fn mark_chat_seen(&self, chat_id: String) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.mark_chat_seen(&chat_id).await })
            .await
    }

    pub async fn allow_proposal_again(&self, id: String, revision: u32) -> Result<(), CoreError> {
        let core = self.remote.clone();
        self.run(async move { core.allow_proposal_again(id, revision).await })
            .await
    }

    /// The user declines a server they approved, before it is connected.
    pub async fn decline_proposal_server(
        &self,
        proposal: String,
        server: String,
    ) -> Result<(), CoreError> {
        let core = self.remote.clone();
        self.run(async move { core.decline_proposal_server(proposal, server).await })
            .await
    }

    pub async fn enter_server_key(
        &self,
        proposal: String,
        server: String,
        keys: Vec<aitvaras_viewmodels::proposals::ProposalCredential>,
    ) -> Result<(), CoreError> {
        let core = self.remote.clone();
        self.run(async move { core.enter_server_key(proposal, server, keys).await })
            .await
    }

    pub async fn review_proposal_server(
        &self,
        proposal: String,
        server: String,
        picks: Option<Vec<aitvaras_viewmodels::proposals::ProposalToolChoice>>,
    ) -> Result<(), CoreError> {
        let core = self.remote.clone();
        self.run(async move { core.review_proposal_server(proposal, server, picks).await })
            .await
    }

    pub async fn decide_proposal(
        &self,
        id: String,
        revision: u32,
        approve: bool,
        credentials: Vec<aitvaras_viewmodels::proposals::ProposalCredential>,
    ) -> Result<(), CoreError> {
        let remote = self.remote.clone();
        self.run(async move {
            remote
                .decide_proposal(id, revision, approve, credentials)
                .await
        })
        .await
    }

    pub async fn approve_pair(&self, card_id: String) -> Result<(), CoreError> {
        let target = self.remote.clone();
        self.run(async move { target.approve_pair(&card_id).await })
            .await
    }

    /// The answers on a card for servers, by their names on it: which it may
    /// only look at, which it may change, and whether that holds for the
    /// project. `approve` is "Only look" at all.
    pub async fn approve_servers(
        &self,
        card_id: String,
        look: Vec<String>,
        change: Vec<String>,
        always: bool,
    ) -> Result<(), CoreError> {
        let target = self.remote.clone();
        self.run(async move { target.approve_servers(&card_id, look, change, always).await })
            .await
    }

    /// A server that device knows by that name. `here` is this device's core.
    pub async fn look_up_agent_server(
        &self,
        here: Arc<AitvarasCore>,
        name: String,
    ) -> Result<aitvaras_viewmodels::FoundServer, CoreError> {
        let (target, here) = (self.remote.clone(), here.core.clone());
        self.run(async move { target.look_up_agent_server(&here, &name).await })
            .await
    }

    /// What `prepare_approval` takes (only this command) for one test sign-in
    /// from the device that runs the chats.
    pub async fn ask_agent_key_test(&self, server: String) -> Result<String, CoreError> {
        let target = self.remote.clone();
        self.run(async move { target.ask_agent_key_test(&server).await })
            .await
    }

    /// Signs in there once with the agents' key. An error says what is wrong.
    pub async fn test_agent_key(&self, ask: String, approval: String) -> Result<(), CoreError> {
        let target = self.remote.clone();
        self.run(async move { target.test_agent_key(&ask, &approval).await })
            .await
    }

    /// [`Self::approve_servers`] where the card needs the agents' key
    /// (`ServerAskView.approvals`), with one approval for each such server.
    pub async fn approve_servers_with_keys(
        &self,
        card_id: String,
        look: Vec<String>,
        change: Vec<String>,
        always: bool,
        approvals: Vec<String>,
    ) -> Result<(), CoreError> {
        let target = self.remote.clone();
        self.run(async move {
            target
                .approve_servers_with_keys(&card_id, look, change, always, approvals)
                .await
        })
        .await
    }

    /// The yes to a card for one command there, with its approval.
    pub async fn approve_with_key(
        &self,
        card_id: String,
        approval: String,
    ) -> Result<(), CoreError> {
        let target = self.remote.clone();
        self.run(async move { target.approve_with_key(&card_id, approval).await })
            .await
    }

    /// Ends a chat's work on one of the user's servers (`ChatSummary.servers`).
    pub async fn end_server(&self, chat_id: String, server: String) -> Result<(), CoreError> {
        let target = self.remote.clone();
        self.run(async move { target.end_server(&chat_id, &server).await })
            .await
    }

    pub async fn approve(&self, card_id: String, for_project: bool) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.approve(&card_id, for_project).await })
            .await
    }

    /// Runs a command an agent suggested in a chat there, on that device,
    /// after the user's click (D43).
    pub async fn run_command(
        &self,
        click: aitvaras_viewmodels::RunCommand,
    ) -> Result<aitvaras_viewmodels::CommandStart, CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.run_command(click).await }).await
    }

    /// The commands the user runs on that device.
    pub fn subscribe_commands(
        &self,
        listener: Arc<dyn aitvaras_viewmodels::CommandsListener>,
    ) -> Arc<ScreenSubscription> {
        ScreenSubscription::start(&self.runtime, || self.remote.subscribe_commands(listener))
    }

    /// One command's output, at least its end.
    pub fn subscribe_command_output(
        &self,
        run_id: String,
        listener: Arc<dyn aitvaras_viewmodels::TerminalListener>,
    ) -> Result<Arc<ScreenSubscription>, CoreError> {
        let _guard = self.runtime.enter();
        let subscription = called(|| self.remote.subscribe_command_output(&run_id, listener))?;
        Ok(ScreenSubscription::start(&self.runtime, || subscription))
    }

    /// Types into a command there, in the order of the calls. An error is
    /// about what was typed before, too: it may not have arrived.
    pub fn type_into_command(
        &self,
        run_id: String,
        input: aitvaras_viewmodels::TerminalInput,
    ) -> Result<(), CoreError> {
        called(|| self.remote.type_into_command(&run_id, input))
    }

    /// The terminal's new size in characters.
    pub fn resize_command(&self, run_id: String, columns: u16, rows: u16) -> Result<(), CoreError> {
        called(|| self.remote.resize_command(&run_id, columns, rows))
    }

    /// Also when that device can't be reached: then it gets the Stop later.
    pub async fn stop_command(
        &self,
        run_id: String,
    ) -> Result<aitvaras_viewmodels::CommandStop, CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.stop_command(&run_id).await }).await
    }

    /// Forgets a command that ended: its panel closed.
    pub fn forget_command(&self, run_id: String) -> Result<(), CoreError> {
        called(|| self.remote.forget_command(&run_id))
    }

    /// Sends a command's output to its chat there. Only the user's click
    /// does.
    pub async fn send_command_output(&self, run_id: String) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.send_command_output(&run_id).await })
            .await
    }

    /// What a command there does, in one sentence from a small model of
    /// its chat's agent (D30). `None`: the user has that off. Information
    /// only; an error just leaves the command without one.
    pub async fn explain(&self, target: ExplainTarget) -> Result<Option<String>, CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.explain(&target).await }).await
    }

    pub async fn deny(&self, card_id: String, reason: Option<String>) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.deny(&card_id, reason).await })
            .await
    }

    /// What moving one of that device's chats to `device` would do.
    pub async fn preview_move(
        &self,
        chat_id: String,
        device: String,
        folder: Option<String>,
    ) -> Result<MovePreview, CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.preview_move(&chat_id, &device, folder).await })
            .await
    }

    /// Deletes one of that device's chats, as on this one.
    pub async fn delete_chat(&self, chat_id: String, stop: bool) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.delete_chat_confirmed(&chat_id, stop).await })
            .await
    }

    /// Moves one of that device's chats to `device`.
    pub async fn move_chat(
        &self,
        chat_id: String,
        device: String,
        options: MoveOptions,
    ) -> Result<MoveStarted, CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.move_chat(&chat_id, &device, options).await })
            .await
    }

    /// Sets the project's folder on that device.
    pub async fn set_project_folder(
        &self,
        project_id: String,
        folder: Option<String>,
    ) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.set_project_folder(&project_id, folder).await })
            .await
    }

    /// That device's own activity log, windowed like this device's.
    pub fn subscribe_activity(
        &self,
        window: WindowRequest,
        listener: Arc<dyn ActivityListener>,
    ) -> Arc<WindowScreenSubscription> {
        WindowScreenSubscription::start(&self.runtime, || {
            self.remote.subscribe_activity(window, listener)
        })
    }

    /// Searches that device's activity log.
    pub async fn search_activity(
        &self,
        query: String,
        limit: u32,
    ) -> Result<ActivitySearch, CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.search_activity(query, limit).await })
            .await
    }

    /// How much room the packages take there that agents' builds downloaded
    /// in this project, in bytes.
    pub async fn project_cache_size(&self, project_id: String) -> Result<u64, CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.project_cache_size(&project_id).await })
            .await
    }

    /// Deletes them. Refused while an agent works in the project there.
    pub async fn clear_project_caches(&self, project_id: String) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.clear_project_caches(&project_id).await })
            .await
    }

    /// Lets chats on Pi run one exact command in the project's folder there.
    pub async fn allow_command(
        &self,
        project_id: String,
        command: String,
    ) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.allow_command(&project_id, &command).await })
            .await
    }

    /// One folder of the project's files there; `path` is relative to the
    /// project's folder, empty for the folder itself.
    pub async fn list_project_files(
        &self,
        project_id: String,
        path: String,
        hidden: bool,
    ) -> Result<ProjectFiles, CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.list_project_files(&project_id, &path, hidden).await })
            .await
    }

    /// Gets a read-only copy of one of the project's files there, to show
    /// it. Returns where the copy is on this device.
    pub async fn open_project_file(
        &self,
        project_id: String,
        path: String,
    ) -> Result<String, CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.open_project_file(&project_id, &path).await })
            .await
    }

    /// Brings a picture of a chat there to this device (`ImageSource`'s
    /// `Elsewhere`). Returns where it is here. `asked`: the user tapped it.
    pub async fn open_picture(
        &self,
        chat_id: String,
        seq: u64,
        reference: String,
        version: String,
        asked: bool,
    ) -> Result<String, CoreError> {
        let r = self.remote.clone();
        self.run(async move {
            r.open_picture(&chat_id, seq, &reference, &version, asked)
                .await
        })
        .await
    }

    /// Lists that device's folders (the folder picker).
    pub async fn list_folder(
        &self,
        path: Option<String>,
        hidden: bool,
    ) -> Result<FolderListing, CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.list_folder(path, hidden).await })
            .await
    }

    /// Creates `~/Aitvaras/Projects/<name>` there and uses it.
    pub async fn create_project_folder(&self, project_id: String) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.create_project_folder(&project_id).await })
            .await
    }

    /// Gets a git project's code into its folder there, or tries again.
    pub async fn set_up_project(&self, project_id: String) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.set_up_project(&project_id).await })
            .await
    }

    /// Lets `device` use that device, or no longer (D35). Ask for the
    /// system's user check first.
    pub async fn set_access(&self, device: String, allowed: bool) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.set_access(&device, allowed).await })
            .await
    }

    /// Asks the user, on their devices that can say yes, to let this one
    /// use that one.
    pub async fn ask_access(&self) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.ask_access().await }).await
    }

    /// Answers the request `device` made at `asked_ms` to use that one. Ask
    /// for the system's user check before a yes.
    pub async fn answer_access(
        &self,
        device: String,
        allowed: bool,
        asked_ms: u64,
    ) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.change_access(&device, allowed, Some(asked_ms)).await })
            .await
    }

    /// Adds an account of `agent` on that device.
    pub async fn add_agent(&self, agent: ChatAgent, name: String) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.add_agent(agent, &name).await })
            .await
    }

    pub async fn rename_agent(&self, account: String, name: String) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.rename_agent(&account, &name).await })
            .await
    }

    pub async fn remove_agent(&self, account: String) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.remove_agent(&account).await })
            .await
    }

    /// Adds a model server on that device; its list comes with the device's
    /// page.
    pub async fn add_model_server(&self, name: String, address: String) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.add_model_server(&name, &address).await })
            .await
    }

    pub async fn remove_model_server(&self, server_id: String) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.remove_model_server(&server_id).await })
            .await
    }

    /// Only for the user's own tap, with the row's `confirmable` as it was
    /// shown.
    pub async fn confirm_model_server(
        &self,
        server_id: String,
        shown: String,
    ) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.confirm_model_server(&server_id, &shown).await })
            .await
    }

    pub async fn unconfirm_model_server(&self, server_id: String) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.unconfirm_model_server(&server_id).await })
            .await
    }

    /// Sets that device's search service up, after one search with it there.
    pub async fn set_web_search(
        &self,
        input: aitvaras_viewmodels::WebSearchInput,
    ) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.set_web_search(input).await }).await
    }

    pub async fn remove_web_search(&self) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.remove_web_search().await }).await
    }

    /// That device's own copies of the agent CLIs.
    pub async fn agent_copies(&self, look: bool) -> Result<Vec<AgentCopy>, CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.agent_copies(look).await }).await
    }

    /// Asks that device to update a CLI's own copy, or to go back; its
    /// approval card waits there. Answers with the card's id.
    pub async fn update_agent(&self, agent: ChatAgent, to: UpdateTo) -> Result<String, CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.update_agent(agent, to).await })
            .await
    }

    /// Asks that device to sign `cli` in; its approval card waits there.
    #[uniffi::method(default(account = None))]
    pub async fn start_login(
        &self,
        cli: SignInCli,
        account: Option<String>,
    ) -> Result<LoginRequest, CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.start_login(cli, account).await })
            .await
    }

    /// Listens on this device's `localhost:<port>` for the login's browser
    /// callback and relays it. Fails when the port is taken.
    pub async fn relay_login(&self, login: String, port: u16) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.relay_login(&login, port).await })
            .await
    }

    pub async fn paste_login_code(&self, login: String, code: String) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.paste_login_code(&login, &code).await })
            .await
    }

    /// Asks that device's CLIs again after a check that couldn't tell.
    pub async fn retry_sign_in_check(&self) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.retry_sign_in_check().await }).await
    }

    pub async fn cancel_login(&self, login: String) -> Result<(), CoreError> {
        let r = self.remote.clone();
        self.run(async move { r.cancel_login(&login).await }).await
    }
}

/// An approval of the agents' key before the user's check. Each is signed once.
#[derive(Debug, uniffi::Object)]
pub struct AgentKeyApproval {
    words: String,
    place: String,
    to_sign: Vec<u8>,
    prepared: Mutex<Option<aitvaras_viewmodels::PreparedApproval>>,
}

#[uniffi::export]
impl AgentKeyApproval {
    /// What the system's check says, from this device's own list of servers:
    /// "Let agents use “home” for 8 hours".
    pub fn words(&self) -> String {
        self.words.clone()
    }

    /// Who and where, from the same list.
    pub fn place(&self) -> String {
        self.place.clone()
    }

    /// What the approval key signs, with SHA-256 inside the hardware.
    pub fn to_sign(&self) -> Vec<u8> {
        self.to_sign.clone()
    }

    /// The approval, with that signature (DER).
    pub fn finish(&self, signature: Vec<u8>) -> Result<String, CoreError> {
        let prepared = self
            .prepared
            .try_lock()
            .ok()
            .and_then(|mut prepared| prepared.take())
            .ok_or_else(|| CoreError::Invalid {
                message: "This approval was used already.".into(),
            })?;
        caught_now(|| prepared.finish(&signature))?
    }
}

/// A live subscription to the projects or approvals screen. Dropping it
/// stops updates; `close` also waits until no listener call can follow.
#[derive(Debug, uniffi::Object)]
pub struct ScreenSubscription {
    inner: Mutex<Option<Subscription>>,
    runtime: Arc<CoreRuntime>,
}

impl ScreenSubscription {
    /// A screen that can't even start stays empty; the app goes on.
    fn start(runtime: &Arc<CoreRuntime>, start: impl FnOnce() -> Subscription) -> Arc<Self> {
        let _guard = runtime.enter();
        Arc::new(ScreenSubscription {
            inner: Mutex::new(caught_now(start).ok()),
            runtime: runtime.clone(),
        })
    }
}

#[uniffi::export]
impl ScreenSubscription {
    /// Stops it. When this returns, the listener won't be called again.
    /// Closing twice is fine.
    pub async fn close(&self) {
        let mut inner = self.inner.lock().await;
        if let Some(subscription) = inner.take() {
            let _ = self.runtime.spawn(subscription.close()).await;
        }
    }
}

/// The Memory page's subscription; its filters can change.
#[derive(Debug, uniffi::Object)]
pub struct MemoryScreenSubscription {
    inner: Mutex<Option<MemorySubscription>>,
    runtime: Arc<CoreRuntime>,
}

#[uniffi::export]
impl MemoryScreenSubscription {
    /// Shows other memories: answered with patches; never blocks.
    pub fn set_filter(&self, filter: MemoryFilter) {
        // Only `close` holds the lock for long; a filter set while it
        // closes is moot.
        if let Ok(inner) = self.inner.try_lock()
            && let Some(subscription) = inner.as_ref()
        {
            subscription.set_filter(filter);
        }
    }

    /// Stops it. When this returns, the listener won't be called again.
    pub async fn close(&self) {
        let mut inner = self.inner.lock().await;
        if let Some(subscription) = inner.take() {
            let _ = self.runtime.spawn(subscription.close()).await;
        }
    }
}

/// A windowed screen's subscription (the activity log, a transcript); its
/// window can move.
#[derive(Debug, uniffi::Object)]
pub struct WindowScreenSubscription {
    inner: Mutex<Option<WindowSubscription>>,
    runtime: Arc<CoreRuntime>,
}

impl WindowScreenSubscription {
    /// A screen that can't even start stays empty; the app goes on.
    fn start(runtime: &Arc<CoreRuntime>, start: impl FnOnce() -> WindowSubscription) -> Arc<Self> {
        let _guard = runtime.enter();
        Arc::new(WindowScreenSubscription {
            inner: Mutex::new(caught_now(start).ok()),
            runtime: runtime.clone(),
        })
    }
}

#[uniffi::export]
impl WindowScreenSubscription {
    /// Follow the end (`Tail`) or show the rows around one entry
    /// (`Around`). Answered with patches; never blocks.
    pub fn set_window(&self, window: WindowRequest) {
        // Only `close` holds the lock for long; a window set while it
        // closes is moot.
        if let Ok(inner) = self.inner.try_lock()
            && let Some(subscription) = inner.as_ref()
        {
            subscription.set_window(window);
        }
    }

    /// Stops it. When this returns, the listener won't be called again.
    pub async fn close(&self) {
        let mut inner = self.inner.lock().await;
        if let Some(subscription) = inner.take() {
            let _ = self.runtime.spawn(subscription.close()).await;
        }
    }
}

/// Parses Markdown into blocks the way answers are parsed (chat.md,
/// "Readable answers"). No pictures are resolved: those need a chat.
#[uniffi::export]
pub fn parse_markdown(text: String) -> aitvaras_viewmodels::markdown::Markdown {
    aitvaras_viewmodels::markdown::Markdown::parse(&text)
}

/// What a folded parent shows instead of its own status: a subchat that is
/// more urgent, or nothing (shell-and-sidebar.md, "Subchats").
#[uniffi::export]
pub fn folded_status(
    parent: aitvaras_viewmodels::ChatSignal,
    subchats: Vec<aitvaras_viewmodels::SubchatSignal>,
) -> Option<aitvaras_viewmodels::ProjectStatus> {
    caught_now(|| aitvaras_viewmodels::project_status::folded_status(parent, &subchats))
        .ok()
        .flatten()
}

/// What a folded project shows at its icon: the most urgent status of its
/// chats, or nothing (shell-and-sidebar.md, "Sidebar, top to bottom").
#[uniffi::export]
pub fn project_status(
    chats: Vec<aitvaras_viewmodels::ChatSignal>,
) -> Option<aitvaras_viewmodels::ProjectStatus> {
    caught_now(|| aitvaras_viewmodels::project_status::project_status(&chats))
        .ok()
        .flatten()
}

/// The streaming patches a transcript sends for a growing text (chat.md,
/// "Streaming answers"), for the apps' tests and previews.
#[derive(uniffi::Object, Debug, Default)]
pub struct MarkdownStream(std::sync::Mutex<aitvaras_viewmodels::streaming::StreamFeed>);

#[uniffi::export]
impl MarkdownStream {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::default()
    }

    /// The change for `text`, the whole text so far.
    pub fn update(&self, text: String) -> aitvaras_viewmodels::StreamChange {
        caught_now(|| lock(&self.0).update(&text)).unwrap_or(aitvaras_viewmodels::StreamChange::End)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_that_panics_fails_and_leaves_the_data_free() {
        let dir = tempfile::tempdir().expect("dir");
        let db = dir.path().join("core.sqlite");
        let failed = opened(|| -> Result<(), OpenError> {
            let _database = AppDatabase::prepare(&db)?;
            panic!("quoted chat text")
        });
        let Err(OpenError::Failed { message }) = failed else {
            panic!("{failed:?}");
        };
        assert!(!message.contains("quoted"), "{message}");
        AppDatabase::prepare(&db).expect("free again");
    }

    #[test]
    fn a_mac_can_be_used_and_a_phone_cant() {
        assert!(can_be_used("macos"));
        assert!(!can_be_used("android"));
        assert!(!can_be_used("ios"));
    }
}
