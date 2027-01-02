//! Serving this device's screens and actions to paired devices (D6, D29).
//!
//! A subscription from another device is an ordinary local subscription
//! whose listener forwards each batch over the mesh, in order, one at a
//! time. A device that falls behind gets `Ended` and subscribes again;
//! one that can't be reached loses its subscriptions. Actions run exactly
//! as they do for this device's own app: side effects pass this device's
//! policy (D14), and the authenticated sender is the only identity used.

use aitvaras_contain::{lock, supervised};
use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use aitvaras_mesh::{DeviceId, Mesh};
use aitvaras_model::ChatId;
use aitvaras_peer::{PeerClient, PeerHost};
use aitvaras_store::{Change, Store, StoreError, approvals, chats, mirrors, moves, turns};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::sync::{Notify, broadcast, mpsc, watch};
use tokio::task::JoinHandle;

use crate::access::AccessAsk;
use crate::accounts::{AgentPick, BundledPi};
use crate::approvals::{ApprovalsListener, ApprovalsPatch, ExplainTarget};
use crate::chats::{ChatMode, ChatState, ChatSummary, ChatsListener, ChatsPatch};
use crate::core::Core;
use crate::error::CoreError;
use crate::logins::Logins;
use crate::projects::{ProjectsListener, ProjectsPatch};
use crate::remote::attachments::NewChat;
use crate::remote::devices::{DeviceDetails, DevicePatch};
use crate::remote::wire::{Action, AppMessage, OfferedAttachment, Reply, ScreenSpec};
use crate::subscription::{Subscription, WindowSubscription};
use crate::transcript::{TranscriptListener, TranscriptPatch};
use crate::usage;

/// Subscriptions one device may hold here at once.
pub const MAX_SUBSCRIPTIONS: usize = 64;
/// Batches queued for one subscription before it is ended.
const QUEUE: usize = 128;
/// How long one batch may take to reach the subscriber.
const SEND_DEADLINE: Duration = Duration::from_secs(10);
/// The same for a device that rests, which has to wake up first.
const SEND_RESTING: Duration = Duration::from_secs(60);
/// How long an open chat counts after its device last asked for it. That one
/// asks every 15 s (`KEEP_EVERY` in `client.rs`).
const WATCHED_WITHIN: Duration = Duration::from_secs(60);
/// Changes held back for a device that rests, at most.
const HELD: usize = 512;
/// How often the Device screen re-checks the CLIs while someone watches.
const DEVICE_REFRESH: Duration = Duration::from_secs(60);

enum Handle {
    /// What forwards it holds all there is.
    None,
    Plain(#[allow(dead_code)] Subscription),
    Window(WindowSubscription),
    /// This device's page, and what tells it that its viewer's permission
    /// was withdrawn.
    Page(JoinHandle<()>, Arc<Withdrawn>),
}

/// Ends what a page asks for its viewer once that one may no longer use
/// this device.
#[derive(Default)]
struct Withdrawn {
    /// Stops the round that runs.
    told: Notify,
    /// Held while the page's model servers are asked. Once it's free after
    /// `told`, nothing more is sent.
    round: Arc<tokio::sync::Mutex<()>>,
}

struct Hosted {
    generation: u64,
    handle: Handle,
    forward: JoinHandle<()>,
    watched: Option<Watched>,
}

/// A chat of this device that another one has open. Its app may be napping,
/// so it is told when one opens and when it is gone
/// ([`Core::subscribe_work`]).
struct Watched {
    told: tokio::sync::watch::Sender<()>,
    /// When the other device last said that it still shows it: one that went
    /// away without a word doesn't count for long.
    seen: tokio::time::Instant,
}

impl Watched {
    fn new(core: &Core, screen: &ScreenSpec) -> Option<Self> {
        matches!(screen, ScreenSpec::Transcript { .. }).then(|| Watched {
            told: core.served().clone(),
            seen: tokio::time::Instant::now(),
        })
    }

    fn counts(&self) -> bool {
        self.seen.elapsed() < WATCHED_WITHIN
    }

    fn still(&mut self) {
        let counted = self.counts();
        self.seen = tokio::time::Instant::now();
        if !counted {
            self.told.send_replace(());
        }
    }
}

impl Drop for Watched {
    fn drop(&mut self) {
        self.told.send_replace(());
    }
}

/// `from` still shows `subs`. Which of them aren't held here.
fn checked_in(
    held: &mut HashMap<(DeviceId, u64), Hosted>,
    from: DeviceId,
    subs: Vec<u64>,
) -> Vec<u64> {
    subs.into_iter()
        .filter(|sub| match held.get_mut(&(from, *sub)) {
            Some(hosted) => {
                if let Some(watched) = &mut hosted.watched {
                    watched.still();
                }
                false
            }
            None => true,
        })
        .collect()
}

impl Drop for Hosted {
    fn drop(&mut self) {
        self.forward.abort();
        if let Handle::Page(task, _) = &self.handle {
            task.abort();
        }
    }
}

/// Answers other devices' screen subscriptions and actions.
pub struct ScreenHost {
    core: Weak<Core>,
    mesh: Arc<dyn Mesh>,
    info: Arc<dyn PeerHost>,
    logins: Arc<Logins>,
    subs: Mutex<HashMap<(DeviceId, u64), Hosted>>,
    generation: AtomicU64,
    notifier: Mutex<Option<JoinHandle<()>>>,
    /// The starts under way that carry an attempt.
    starting: Mutex<HashMap<ChatId, Weak<tokio::sync::Mutex<()>>>>,
    /// What other devices started in the Changes view.
    git: super::changes::GitJobs,
    /// And what they clear of the activity log.
    clears: super::activity::ClearJobs,
}

impl std::fmt::Debug for ScreenHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScreenHost").finish_non_exhaustive()
    }
}

/// Forwards a screen's batches to the forwarding task.
struct Forward {
    conversations: bool,
    /// As [`ScreenSpec::Transcript::handed`].
    handed: bool,
    /// The requests the device could answer (D35), as last sent on. `None`
    /// before the first page.
    asks: Mutex<Option<Vec<(String, u64)>>>,
    tx: mpsc::Sender<Batch>,
    overflow: Arc<AtomicBool>,
    /// The list as it was last sent on, for [`Forward::is_news`].
    told: Mutex<Vec<Told>>,
}

/// What a chat's row says that can be news: its state, and whether it's
/// unseen.
type Told = (String, (ChatState, bool));

/// One screen update on its way to another device.
struct Batch {
    patches: serde_json::Value,
    /// Worth waking a device that rests.
    news: bool,
}

impl Forward {
    fn push<P: Serialize>(&self, patches: Vec<P>) {
        self.push_as(patches, true);
    }

    /// Whether a chat now waits, runs, ended or was seen, or is new or
    /// gone. A new time, title or place in the list isn't news.
    fn is_news(&self, patches: &[ChatsPatch]) -> bool {
        let row = |chat: &ChatSummary| (chat.id.clone(), (chat.state, chat.unseen));
        let mut told = self.told.lock().unwrap_or_else(|e| e.into_inner());
        let before: HashMap<_, _> = told.iter().cloned().collect();
        let mut news = false;
        for patch in patches {
            match patch {
                ChatsPatch::Reset { chats } => {
                    news = true;
                    *told = chats.iter().map(row).collect();
                }
                ChatsPatch::Insert { index, chat } => {
                    let at = (*index as usize).min(told.len());
                    told.insert(at, row(chat));
                }
                ChatsPatch::Update { index, chat } => match told.get_mut(*index as usize) {
                    Some(old) => *old = row(chat),
                    None => news = true,
                },
                ChatsPatch::Remove { index } if (*index as usize) < told.len() => {
                    told.remove(*index as usize);
                }
                ChatsPatch::Remove { .. } => news = true,
            }
        }
        // A chat that only moved was taken out and put in again.
        news || before != told.iter().cloned().collect::<HashMap<_, _>>()
    }

    /// The device's page. Only who asks to use this device is news: the
    /// rest changes all the time. The first page always is, since a request
    /// the device still shows may have ended before it connected again.
    fn push_page(&self, details: DeviceDetails) {
        let asks: Vec<_> = details
            .access
            .iter()
            .filter(|row| row.can_allow)
            .filter_map(|row| match row.ask {
                Some(AccessAsk::Waits { asked_ms }) => Some((row.device.clone(), asked_ms)),
                _ => None,
            })
            .collect();
        let mut told = self.asks.lock().unwrap_or_else(|e| e.into_inner());
        let news = told.as_ref() != Some(&asks);
        *told = Some(asks);
        self.push_as(vec![DevicePatch::Reset { details }], news);
    }

    fn push_as<P: Serialize>(&self, patches: Vec<P>, news: bool) {
        let Ok(patches) = serde_json::to_value(patches) else {
            self.overflow.store(true, Ordering::Relaxed);
            return;
        };
        if self.tx.try_send(Batch { patches, news }).is_err() {
            self.overflow.store(true, Ordering::Relaxed);
        }
    }
}

impl super::activity::Parts for Forward {
    fn part(&self, part: super::activity::LogPart) {
        self.push(vec![part]);
    }
}

impl ProjectsListener for Forward {
    fn on_patches(&self, patches: Vec<ProjectsPatch>) {
        self.push(patches);
    }
}
impl ChatsListener for Forward {
    fn on_patches(&self, patches: Vec<ChatsPatch>) {
        let news = self.is_news(&patches);
        self.push_as(patches, news);
    }
}
impl ApprovalsListener for Forward {
    fn on_patches(&self, patches: Vec<ApprovalsPatch>) {
        self.push(patches);
    }
}
impl crate::SubchatsListener for Forward {
    fn on_patches(&self, patches: Vec<crate::SubchatsPatch>) {
        self.push(patches);
    }
}

/// What waits, for a device's screen. How many cards a chat has is news: a
/// phone that rests shows the number on its icon. What they say isn't.
struct ForwardWaiting {
    to: Arc<Forward>,
    /// The chats and their cards as last sent on.
    told: Mutex<Vec<(String, usize)>>,
}

impl crate::SubchatsListener for ForwardWaiting {
    fn on_patches(&self, patches: Vec<crate::SubchatsPatch>) {
        use crate::SubchatsPatch;
        let row = |chat: &crate::SubchatRow| (chat.chat.id.clone(), crate::waiting::cards(chat));
        let mut told = self.told.lock().unwrap_or_else(|e| e.into_inner());
        let before: HashMap<_, _> = told.iter().cloned().collect();
        let mut news = false;
        for patch in &patches {
            match patch {
                SubchatsPatch::Reset { subchats } => {
                    news = true;
                    *told = subchats.iter().map(row).collect();
                }
                SubchatsPatch::Insert { index, subchat } => {
                    let at = (*index as usize).min(told.len());
                    told.insert(at, row(subchat));
                }
                SubchatsPatch::Update { index, subchat } => match told.get_mut(*index as usize) {
                    Some(old) => *old = row(subchat),
                    None => news = true,
                },
                SubchatsPatch::Remove { index } if (*index as usize) < told.len() => {
                    told.remove(*index as usize);
                }
                SubchatsPatch::Remove { .. } => news = true,
            }
        }
        news |= before != told.iter().cloned().collect::<HashMap<_, _>>();
        drop(told);
        self.to.push_as(patches, news);
    }
}
impl crate::device_files::FilesListener for Forward {
    fn on_patches(&self, patches: Vec<crate::device_files::FilesPatch>) {
        self.push(patches);
    }
}
impl crate::settings::SettingsListener for Forward {
    fn on_patches(&self, patches: Vec<crate::settings::SettingsPatch>) {
        self.push(patches);
    }
}
impl TranscriptListener for Forward {
    fn on_patches(&self, mut patches: Vec<TranscriptPatch>) {
        use crate::transcript::{MarkerTone, TranscriptItem};
        if !(self.conversations && self.handed) {
            for patch in &mut patches {
                let rows = match patch {
                    TranscriptPatch::Reset { rows, .. }
                    | TranscriptPatch::Append { rows }
                    | TranscriptPatch::Update { rows }
                    | TranscriptPatch::Prepend { rows } => rows,
                    _ => continue,
                };
                for row in rows {
                    match &row.item {
                        TranscriptItem::Conversation { summary, .. } if !self.conversations => {
                            row.item = TranscriptItem::Marker {
                                text: summary.clone(),
                                tone: MarkerTone::Info,
                            };
                        }
                        // As it was before there was a row for it.
                        TranscriptItem::Handed {
                            text, instructions, ..
                        } if !self.handed => {
                            row.item = TranscriptItem::User {
                                text: if text.is_empty() {
                                    instructions.clone()
                                } else {
                                    format!("[Aitvaras] {instructions}\n\n{text}")
                                },
                                accepted: true,
                                attachments: Vec::new(),
                                into_turn: false,
                            };
                        }
                        _ => {}
                    }
                }
            }
        }
        self.push(patches);
    }
}

fn unreachable_core() -> String {
    "this device is shutting down".to_owned()
}

fn stopped() -> CoreError {
    CoreError::Unreachable {
        message: unreachable_core(),
    }
}

fn new_chat(project: String, agent: AgentPick, text: String, mode: Option<ChatMode>) -> NewChat {
    NewChat {
        project,
        agent,
        text,
        mode,
        model: None,
        effort: None,
        worktree: false,
        parent: None,
    }
}

async fn start(
    core: &Arc<Core>,
    mesh: Arc<dyn Mesh>,
    from: DeviceId,
    id: Option<ChatId>,
    chat: NewChat,
    files: Option<(uuid::Uuid, Vec<OfferedAttachment>)>,
) -> Result<String, CoreError> {
    match files {
        Some(files) => super::attachments::receive_start(core, mesh, from, id, chat, files).await,
        None => core.start_new_chat(id, chat, &[]).await,
    }
}

/// What became of the chat an attempt names.
enum Repeated {
    /// There was none yet.
    No,
    /// It's here and has the message.
    Started,
    /// It has the message, on another device by now.
    Moved,
    /// It was deleted, or its first message couldn't be sent and it stays
    /// as it is. Its ID is never used for another chat.
    Spent,
}

fn repeated(conn: &rusqlite::Connection, id: ChatId) -> Result<Repeated, StoreError> {
    if let Some(chat) = chats::get(conn, id)? {
        let sent = chat.rows > 0 || !turns::queue(conn, id)?.is_empty();
        return Ok(if sent {
            Repeated::Started
        } else {
            Repeated::Spent
        });
    }
    Ok(if mirrors::is_deleted(conn, id)? {
        Repeated::Spent
    } else if moves::moved_to(conn, id)?.is_some() {
        Repeated::Moved
    } else {
        Repeated::No
    })
}

/// The ID of the chat that `attempt` of `from` starts on `owner`. It holds
/// across restarts, and no device can name another one's chat with it.
fn started_as(from: DeviceId, owner: DeviceId, attempt: uuid::Uuid) -> ChatId {
    let mut hash = Sha256::new();
    hash.update(b"aitvaras start chat 1");
    hash.update(from.to_hex());
    hash.update(owner.to_hex());
    hash.update(attempt.as_bytes());
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&hash.finalize()[..16]);
    ChatId(uuid::Builder::from_random_bytes(bytes).into_uuid())
}

impl ScreenHost {
    pub(crate) fn new(
        core: &Arc<Core>,
        mesh: Arc<dyn Mesh>,
        info: Arc<dyn PeerHost>,
        logins: Arc<Logins>,
    ) -> Arc<Self> {
        let host = Arc::new(ScreenHost {
            core: Arc::downgrade(core),
            mesh,
            info,
            logins,
            subs: Mutex::new(HashMap::new()),
            generation: AtomicU64::new(0),
            notifier: Mutex::new(None),
            starting: Mutex::default(),
            git: super::changes::GitJobs::new(super::changes::LOOK_AGAIN),
            clears: super::activity::ClearJobs::new(super::activity::LOOK_AGAIN),
        });
        let task = tokio::spawn(supervised({
            let (host, store) = (Arc::downgrade(&host), core.store().clone());
            move || notify_ops(host.clone(), store.subscribe())
        }));
        {
            let mut slot = lock(&host.notifier);
            *slot = Some(task);
        }
        host
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<(DeviceId, u64), Hosted>> {
        self.subs.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// How many subscriptions `device` holds here.
    pub fn subscriptions(&self, device: &DeviceId) -> usize {
        self.lock().keys().filter(|(d, _)| d == device).count()
    }

    /// Whether another device has a chat of this one open.
    pub(crate) fn is_watched(&self) -> bool {
        self.lock()
            .values()
            .filter_map(|held| held.watched.as_ref())
            .any(Watched::counts)
    }

    /// Drops every subscription of `device` (unpaired, or gone).
    pub fn forget(&self, device: &DeviceId) {
        self.lock().retain(|(d, _), _| d != device);
    }

    /// Drops what `device` may no longer see: all but this device's page,
    /// which says so at once. Called once the permission is gone from the
    /// store; when it returns, nothing more is asked for the device.
    pub(crate) async fn forget_use(&self, device: &DeviceId) {
        let mut pages = Vec::new();
        self.lock().retain(|(d, _), held| match &held.handle {
            _ if d != device => true,
            Handle::Page(_, withdrawn) => {
                pages.push(withdrawn.clone());
                true
            }
            _ => false,
        });
        for page in &pages {
            page.told.notify_waiters();
        }
        for page in &pages {
            drop(page.round.lock().await);
        }
    }

    /// Drops every subscription: this device has a new key.
    pub(crate) fn forget_all(&self) {
        self.lock().clear();
    }

    fn remove(&self, key: (DeviceId, u64), generation: u64) {
        let mut subs = self.lock();
        if subs.get(&key).is_some_and(|h| h.generation == generation) {
            subs.remove(&key);
        }
    }

    pub(crate) async fn handle(
        self: &Arc<Self>,
        from: DeviceId,
        message: AppMessage,
    ) -> Result<Reply, String> {
        match message {
            AppMessage::Subscribe { sub, screen } => {
                let core = self.core.upgrade().ok_or_else(unreachable_core)?;
                if let Err(error) = super::commands::may_see(&core, from, &screen).await {
                    return Ok(failed(error));
                }
                Ok(self.subscribe(from, sub, screen))
            }
            AppMessage::SetWindow { sub, window } => {
                let subs = self.lock();
                match subs.get(&(from, sub)).map(|h| &h.handle) {
                    Some(Handle::Window(w)) => {
                        w.set_window(window);
                        Ok(Reply::Done)
                    }
                    _ => Ok(failed(CoreError::not_found("subscription"))),
                }
            }
            AppMessage::Unsubscribe { sub } => {
                self.lock().remove(&(from, sub));
                Ok(Reply::Done)
            }
            AppMessage::Keep { subs } => {
                let unknown = checked_in(&mut self.lock(), from, subs);
                Ok(Reply::Kept { unknown })
            }
            AppMessage::Action { action } => Ok(match self.act(from, action).await {
                Ok(reply) => reply,
                Err(error) => failed(error),
            }),
            AppMessage::ChatAttachment { request } if !request.mirror => {
                let core = self.core.upgrade().ok_or_else(unreachable_core)?;
                Ok(
                    match super::attachments::serve_chat(&core, from, request).await {
                        Ok(reply) => reply,
                        Err(error) => failed(error),
                    },
                )
            }
            _ => Err("not a host message".into()),
        }
    }

    fn subscribe(self: &Arc<Self>, from: DeviceId, sub: u64, screen: ScreenSpec) -> Reply {
        let Some(core) = self.core.upgrade() else {
            return failed(CoreError::Unreachable {
                message: unreachable_core(),
            });
        };
        {
            // At the limit, the device's oldest screen makes room: an
            // Unsubscribe lost while it slept or relaunched must never lock
            // it out. A device that still holds it gets Ended and starts over.
            let mut subs = self.lock();
            let held = subs.keys().filter(|(d, _)| *d == from).count();
            if held >= MAX_SUBSCRIPTIONS && !subs.contains_key(&(from, sub)) {
                let oldest = subs
                    .iter()
                    .filter(|((d, _), _)| *d == from)
                    .min_by_key(|(_, h)| h.generation)
                    .map(|(key, _)| *key);
                if let Some(key) = oldest {
                    subs.remove(&key);
                    let mesh = self.mesh.clone();
                    tokio::spawn(async move {
                        let _ = send(&mesh, from, &AppMessage::Ended { sub: key.1 }).await;
                    });
                }
            }
        }
        let watched = Watched::new(&core, &screen);
        // These pace themselves by the messages that arrived.
        match &screen {
            ScreenSpec::Commands => {
                let list = core.commands().clone();
                let list = super::commands::forward_list(self.mesh.clone(), from, sub, list);
                self.hold_paced(from, sub, list);
                return Reply::Done;
            }
            ScreenSpec::CommandOutput { run } => {
                let output = crate::core::commands::run_id(run)
                    .ok()
                    .and_then(|run| core.commands().screen(run));
                let Some(output) = output else {
                    return failed(CoreError::not_found("command"));
                };
                let output = super::commands::forward_output(self.mesh.clone(), from, sub, output);
                self.hold_paced(from, sub, output);
                return Reply::Done;
            }
            _ => {}
        }
        let (tx, rx) = mpsc::channel(QUEUE);
        let overflow = Arc::new(AtomicBool::new(false));
        let forward = Arc::new(Forward {
            handed: matches!(&screen, ScreenSpec::Transcript { handed: true, .. }),
            conversations: matches!(
                &screen,
                ScreenSpec::Transcript {
                    conversations: true,
                    ..
                }
            ),
            tx,
            overflow: overflow.clone(),
            asks: Mutex::default(),
            told: Mutex::default(),
        });
        // A page asks nothing before it's in the list, where a permission
        // that is withdrawn finds it.
        let mut opening = None;
        let handle = match screen {
            ScreenSpec::Projects => Handle::Plain(core.subscribe_projects(forward)),
            ScreenSpec::Chats => Handle::Plain(core.subscribe_chats(forward)),
            ScreenSpec::Approvals => Handle::Plain(core.subscribe_approvals(forward)),
            // Handled above.
            ScreenSpec::Commands | ScreenSpec::CommandOutput { .. } => Handle::None,
            ScreenSpec::Transcript {
                chat,
                window,
                commands,
                pictures,
                ..
            } => {
                match core.subscribe_served_transcript(&chat, (commands, pictures), window, forward)
                {
                    Ok(w) => Handle::Window(w),
                    Err(error) => return failed(error),
                }
            }
            ScreenSpec::Waiting => {
                let told = Mutex::default();
                Handle::Plain(
                    core.subscribe_waiting(Arc::new(ForwardWaiting { to: forward, told })),
                )
            }
            ScreenSpec::Subchats { parent } => match core.subscribe_subchats(&parent, forward) {
                Ok(screen) => Handle::Plain(screen),
                Err(error) => return failed(error),
            },
            ScreenSpec::Files => Handle::Plain(core.subscribe_files(forward)),
            ScreenSpec::Settings => Handle::Plain(core.subscribe_device_settings(forward)),
            ScreenSpec::Activity { window } => Handle::Window(
                core.subscribe_activity(window, Arc::new(super::activity::ForwardLog(forward))),
            ),
            ScreenSpec::Device { gitlab } => {
                let withdrawn = Arc::new(Withdrawn::default());
                opening = withdrawn.round.clone().try_lock_owned().ok();
                let told = withdrawn.clone();
                let page = tokio::spawn(supervised({
                    let (logins, store) = (self.logins.clone(), core.store().clone());
                    let (core, info) = (Arc::downgrade(&core), self.info.clone());
                    let (me, resting) = (self.mesh.local_id().to_hex(), self.mesh.resting());
                    move || {
                        device_screen(
                            core.clone(),
                            info.clone(),
                            logins.clone(),
                            store.clone(),
                            me.clone(),
                            (from, resting.clone(), told.clone(), gitlab),
                            forward.clone(),
                        )
                    }
                }));
                Handle::Page(page, withdrawn)
            }
        };
        let generation = self.generation.fetch_add(1, Ordering::Relaxed);
        let task = tokio::spawn(forward_batches(
            Arc::downgrade(self),
            self.mesh.clone(),
            from,
            sub,
            generation,
            rx,
            overflow,
        ));
        self.lock().insert(
            (from, sub),
            Hosted {
                generation,
                handle,
                forward: task,
                watched,
            },
        );
        core.served().send_replace(());
        drop(opening);
        Reply::Done
    }

    /// Holds a screen that forwards itself, until it ends.
    fn hold_paced(
        self: &Arc<Self>,
        from: DeviceId,
        sub: u64,
        screen: impl Future<Output = ()> + Send + 'static,
    ) {
        let generation = self.generation.fetch_add(1, Ordering::Relaxed);
        let host = Arc::downgrade(self);
        // Held before it runs, so its end finds it.
        let mut subs = self.lock();
        let forward = tokio::spawn(async move {
            screen.await;
            if let Some(host) = host.upgrade() {
                host.remove((from, sub), generation);
            }
        });
        subs.insert(
            (from, sub),
            Hosted {
                generation,
                handle: Handle::None,
                forward,
                watched: None,
            },
        );
    }

    /// Starts a chat for `from`. The same `attempt` again gets the chat it
    /// already started: its first answer was lost (#461).
    async fn start_chat(
        &self,
        core: Arc<Core>,
        from: DeviceId,
        attempt: Option<uuid::Uuid>,
        chat: NewChat,
        files: Option<(uuid::Uuid, Vec<OfferedAttachment>)>,
    ) -> Result<Reply, CoreError> {
        let mesh = self.mesh.clone();
        let Some(attempt) = attempt else {
            let id = start(&core, mesh, from, None, chat, files).await?;
            return Ok(Reply::Created { id });
        };
        let me = self.mesh.local_id();
        let id = started_as(from, me, attempt);
        // The same attempt's starts run one after the other.
        let turn = {
            let mut starting = self.starting.lock().unwrap_or_else(|e| e.into_inner());
            starting.retain(|_, turn| turn.strong_count() > 0);
            let turn = starting.get(&id).and_then(Weak::upgrade);
            let turn = turn.unwrap_or_default();
            starting.insert(id, Arc::downgrade(&turn));
            turn
        }
        .lock_owned()
        .await;
        super::attachments::still_allowed(core.store(), from).await?;
        // To its end, also when the caller gives up: a later try then finds
        // the chat, not half of one.
        tokio::spawn(async move {
            let _turn = turn;
            let store = core.store().clone();
            let find = move || {
                store.read(|conn| {
                    let mut id = id;
                    loop {
                        match repeated(conn, id)? {
                            // Found again by the next repeat.
                            Repeated::Spent => id = started_as(from, me, id.0),
                            other => return Ok((id, other)),
                        }
                    }
                })
            };
            let (id, found) = tokio::task::spawn_blocking(find)
                .await
                .map_err(|_| stopped())??;
            match found {
                Repeated::Started => return Ok(Reply::Created { id: id.to_string() }),
                // Its ID leads nowhere here.
                Repeated::Moved => {
                    return Err(CoreError::Invalid {
                        message: "This message already started a chat, which has moved to \
                                  another device since."
                            .into(),
                    });
                }
                Repeated::No | Repeated::Spent => {}
            }
            let id = start(&core, mesh, from, Some(id), chat, files).await?;
            Ok(Reply::Created { id })
        })
        .await
        .map_err(|_| stopped())?
    }

    async fn act(&self, from: DeviceId, action: Action) -> Result<Reply, CoreError> {
        let core = self.core.upgrade().ok_or_else(|| CoreError::Unreachable {
            message: unreachable_core(),
        })?;
        Ok(match action {
            Action::StartChat {
                project,
                agent,
                text,
                attempt,
            } => {
                let chat = new_chat(project, AgentPick::new(agent, None), text, None);
                self.start_chat(core, from, attempt, chat, None).await?
            }
            Action::StartChatInMode {
                project,
                agent,
                text,
                mode,
                attempt,
            } => {
                let chat = new_chat(project, AgentPick::new(agent, None), text, Some(mode));
                self.start_chat(core, from, attempt, chat, None).await?
            }
            Action::StartChatWithModel {
                project,
                agent,
                text,
                mode,
                model,
                effort,
                account,
                attempt,
            } => {
                let chat = NewChat {
                    model,
                    effort,
                    ..new_chat(project, AgentPick::new(agent, account), text, mode)
                };
                self.start_chat(core, from, attempt, chat, None).await?
            }
            Action::StartChatWithOptions {
                project,
                agent,
                text,
                mode,
                model,
                effort,
                account,
                worktree,
                transfer,
                attachments,
                parent,
                attempt,
            } => {
                let chat = NewChat {
                    model,
                    effort,
                    worktree,
                    parent,
                    ..new_chat(project, AgentPick::new(agent, account), text, mode)
                };
                let files = Some((transfer, attachments));
                self.start_chat(core, from, attempt, chat, files).await?
            }
            Action::SetChatModel {
                chat,
                model,
                effort,
            } => {
                core.set_chat_model(&chat, &model, &effort).await?;
                Reply::Done
            }
            Action::KeepChatModel { chat } => {
                core.keep_chat_model(&chat).await?;
                Reply::Done
            }
            Action::SetChatAgent {
                chat,
                agent,
                model,
                effort,
                account,
            } => {
                core.set_chat_agent(&chat, AgentPick::new(agent, account), &model, &effort)
                    .await?;
                Reply::Done
            }
            Action::Command { action } => super::commands::act(&core, from, action).await?,
            Action::SetChatMode { chat, mode } => {
                core.set_chat_mode(&chat, mode).await?;
                Reply::Done
            }
            Action::SetFullAccess { chat, open } => {
                core.set_full_access(&chat, open).await?;
                Reply::Done
            }
            Action::EndFullAccess { chat } => {
                core.end_full_access(&chat).await?;
                Reply::Done
            }
            Action::SetLeavesSandbox { chat, leaves } => {
                core.set_leaves_sandbox(&chat, leaves).await?;
                Reply::Done
            }
            Action::AddFullAccessHour { chat } => {
                core.add_full_access_hour(&chat).await?;
                Reply::Done
            }
            Action::RenameChat { chat, title } => {
                core.rename_chat(&chat, &title).await?;
                Reply::Done
            }
            Action::SetChatGlyph { chat, glyph } => {
                core.set_chat_glyph(&chat, &glyph).await?;
                Reply::Done
            }
            Action::SetChatArchived { chat, archived } => {
                core.set_chat_archived(&chat, archived).await?;
                Reply::Done
            }
            Action::SendMessage { chat, text, timing } => {
                core.send_from_device(&chat, &text, timing).await?;
                Reply::Done
            }
            Action::SendMessageWithAttachments {
                live_send,
                chat,
                text,
                transfer,
                attachments,
                timing,
            } => {
                super::attachments::receive_send(
                    &core,
                    self.mesh.clone(),
                    from,
                    super::attachments::IncomingSend {
                        chat,
                        text,
                        transfer,
                        attachments,
                        live_send,
                        timing,
                    },
                )
                .await?;
                Reply::Done
            }
            Action::CancelMessage { chat, message } => {
                core.cancel_message_for(&chat, &message, Some(&from))
                    .await?;
                Reply::Done
            }
            Action::StopChat { chat } => {
                core.stop_chat(&chat).await?;
                Reply::Done
            }
            Action::DeliverQueued {
                chat,
                id,
                text,
                timing,
            } => {
                core.deliver_message(&chat, &id, &text, timing).await?;
                Reply::Done
            }
            Action::Turn { chat, action } => {
                core.turn_action(&chat, action).await?;
                Reply::Done
            }
            Action::AnswerPlan {
                chat,
                request,
                approve,
                feedback,
            } => {
                let on = Some(core.device_name(&from));
                core.answer_plan_on(&chat, &request, approve, feedback, on)
                    .await?;
                Reply::Done
            }
            Action::AnswerQuestions {
                chat,
                request,
                answers,
            } => {
                let on = Some(core.device_name(&from));
                core.answer_questions_on(&chat, &request, answers, on)
                    .await?;
                Reply::Done
            }
            Action::MarkChatSeen { chat } => {
                core.mark_chat_seen(&chat).await?;
                Reply::Done
            }
            Action::Explain { target } => {
                // An entry of the log is only for who may read the log.
                if matches!(target, ExplainTarget::Activity { .. }) {
                    super::commands::needs_screen(&core, from).await?;
                }
                Reply::Explained {
                    text: core.explain(&target).await?,
                }
            }
            Action::ApprovePair { card } => {
                let on = Some(core.device_name(&from));
                core.approve_pair_on(&card, on).await?;
                Reply::Done
            }
            Action::ApproveServers {
                card,
                look,
                change,
                always,
            } => {
                let on = Some(core.device_name(&from));
                core.approve_servers_on(&card, look, change, always, on)
                    .await?;
                Reply::Done
            }
            Action::EndServer { chat, server } => {
                core.end_server(&chat, &server).await?;
                Reply::Done
            }
            Action::Approve { card, for_project } => {
                let on = Some(core.device_name(&from));
                core.approve_on(&card, for_project, on).await?;
                Reply::Done
            }
            Action::Deny { card, reason } => {
                let on = Some(core.device_name(&from));
                core.deny_on(&card, reason, on).await?;
                Reply::Done
            }
            Action::AllowProposalAgain { id, revision } => {
                core.allow_proposal_again(&id, revision, Some(&from))
                    .await?;
                Reply::Done
            }
            Action::ReviewProposalServer {
                proposal,
                server,
                picks,
            } => {
                core.review_proposal_server(&proposal, &server, picks)
                    .await?;
                Reply::Done
            }
            Action::EnterServerKey {
                proposal,
                server,
                keys,
            } => {
                core.enter_server_key_for(&proposal, &server, keys, Some(&from))
                    .await?;
                Reply::Done
            }
            Action::AddMcpKey { secret } => {
                let (server, key) = (secret.server, secret.value);
                core.set_mcp_server_key_for(&server, key, Some(&from))
                    .await?;
                Reply::Done
            }
            Action::ReplaceMcpSecret { secret } => {
                let crate::proposals::ProposalCredential {
                    server,
                    field,
                    value,
                } = secret;
                core.replace_mcp_secret_for(&server, &field, value, Some(&from))
                    .await?;
                Reply::Done
            }
            Action::DeclineProposalServer { proposal, server } => {
                core.decline_proposal_server_for(&proposal, &server, Some(&from))
                    .await?;
                Reply::Done
            }
            Action::StopAll { chat } => Reply::Stopped {
                unreachable: core.stop_all(&chat).await?,
            },
            Action::DecideWorker { creator, id, edit } => {
                core.worker_decision(&creator, &id, edit, Some(from))
                    .await?;
                Reply::Done
            }
            Action::DecideProposal {
                id,
                revision,
                approve,
                credentials,
            } => {
                core.decide_proposal_for(&id, revision, approve, credentials, Some(&from))
                    .await?;
                Reply::Done
            }
            Action::SetSetting {
                setting,
                value_json,
            } => {
                core.set_device_setting_for(&setting, value_json.as_deref(), &from)
                    .await?;
                Reply::Done
            }
            Action::SetProjectFolder { project, folder } => {
                core.set_project_folder_for(&project, folder, &from).await?;
                Reply::Done
            }
            Action::SetUpProject { project, asked } => {
                if asked {
                    core.set_up_project_for(&project, Some(&from)).await?;
                } else {
                    core.project_became_git(&project, &from).await?;
                }
                Reply::Done
            }
            Action::ShareProject {
                project,
                device,
                put,
                now,
            } => {
                core.share_project(&project, &device, put, now).await?;
                Reply::Done
            }
            Action::ListProjectFiles {
                project,
                path,
                hidden,
            } => Reply::ProjectFiles {
                files: core.list_project_files(&project, path, hidden).await?,
            },
            Action::OpenProjectFile { project, path } => {
                core.share_project_file(&project, path, from).await?
            }
            Action::OpenPicture {
                chat,
                seq,
                reference,
            } => core.share_picture(&chat, seq, reference, from).await?,
            Action::ProjectFileChunk { lease, offset } => {
                core.project_file_chunk(lease, offset, from).await?
            }
            Action::ListFolder { path, hidden } => Reply::Folder {
                listing: core.list_folder(path, hidden).await?,
            },
            Action::Changes { action } => Reply::Changes {
                reply: super::changes::act(&self.git, &core, from, action).await?,
            },
            Action::ListedServers { chat } => {
                super::commands::needs_screen(&core, from).await?;
                Reply::ListedServers {
                    names: core.listed_servers(&chat).await?,
                }
            }
            Action::AnswerListedServers { chat, review } => {
                super::commands::needs_screen(&core, from).await?;
                core.answer_listed_servers_for(&chat, review, Some(&from))
                    .await?;
                Reply::Done
            }
            Action::ProjectCacheSize { project } => {
                super::commands::needs_screen(&core, from).await?;
                Reply::CacheSize {
                    bytes: core.project_cache_size(&project).await?,
                }
            }
            Action::ClearProjectCaches { project } => {
                super::commands::needs_screen(&core, from).await?;
                core.clear_project_caches_for(&project, Some(&from)).await?;
                Reply::Done
            }
            Action::AllowCommand { project, command } => {
                super::commands::needs_screen(&core, from).await?;
                core.allow_command_for(&project, &command, Some(&from))
                    .await?;
                Reply::Done
            }
            Action::ClearLog { action } => Reply::LogCleared {
                state: super::activity::clear(&self.clears, &core, from, action).await?,
            },
            Action::SearchActivity { query, limit } => {
                super::commands::needs_screen(&core, from).await?;
                Reply::ActivityHits {
                    search: super::activity::search(&core, query, limit).await?,
                }
            }
            Action::CreateProjectFolder { project } => {
                core.create_project_folder(&project, &from).await?;
                Reply::Done
            }
            Action::StartLogin { cli, account } => {
                let request = core.ask_login(from.to_hex(), cli, account).await?;
                Reply::LoginRequested {
                    login: request.login,
                    card: request.card,
                }
            }
            Action::AgentCopies { look } => Reply::AgentCopies {
                copies: core.agent_copies(look).await,
            },
            Action::UpdateAgent { agent, to } => Reply::Created {
                id: core.ask_update(from.to_hex(), agent, to).await?,
            },
            Action::AddAgent { agent, name } => {
                core.add_agent(agent, &name, Some(&from)).await?;
                Reply::Done
            }
            Action::RenameAgent { account, name } => {
                core.rename_agent(&account, &name, Some(&from)).await?;
                Reply::Done
            }
            Action::SetAccess {
                device,
                allowed,
                asked_ms,
            } => {
                core.change_access(&device, allowed, asked_ms, Some(&from))
                    .await?;
                Reply::Done
            }
            // Only ever for the device that sent it.
            Action::AskAccess => {
                core.ask_access(&from).await?;
                Reply::Done
            }
            Action::RemoveAgent { account } => {
                core.remove_agent(&account, Some(&from)).await?;
                Reply::Done
            }
            Action::AddModelServer { name, address } => {
                core.add_model_server(&name, &address, Some(&from)).await?;
                Reply::Done
            }
            Action::RemoveModelServer { server } => {
                core.remove_model_server(&server, Some(&from)).await?;
                Reply::Done
            }
            Action::ConfirmModelServer { server, shown } => {
                core.confirm_model_server(&server, &shown, Some(&from))
                    .await?;
                Reply::Done
            }
            Action::UnconfirmModelServer { server } => {
                core.unconfirm_model_server(&server, Some(&from)).await?;
                Reply::Done
            }
            Action::SetWebSearch { input } => {
                core.set_web_search(input, Some(&from)).await?;
                Reply::Done
            }
            Action::RemoveWebSearch => {
                core.remove_web_search(Some(&from)).await?;
                Reply::Done
            }
            Action::PreviewMove { chat, to, folder } => Reply::Preview {
                preview: core.preview_move(&chat, &to, folder).await?,
            },
            Action::LiftRestriction { chat } => {
                core.lift_restriction_for(&chat, Some(&from)).await?;
                Reply::Done
            }
            Action::DeleteFile { device, id } => {
                core.delete_file_for(&device, &id, Some(from)).await?;
                Reply::Done
            }
            Action::RetryFile { id } => {
                core.retry_file(&id).await?;
                Reply::Done
            }
            Action::DeleteChat {
                chat,
                confirmed: Some(answer),
            } => {
                core.delete_chat_confirmed_for(&chat, answer.stop, from)
                    .await?;
                Reply::Done
            }
            Action::DeleteChat { chat, .. } => Reply::Created {
                id: core.delete_chat_for(&chat, from).await?,
            },
            Action::MoveChat { chat, to, options } => Reply::Moved {
                started: core.move_chat_for(&chat, &to, options, from).await?,
            },
            Action::LoginCallback { login, target } => {
                self.logins
                    .callback(&login, &from.to_hex(), &target)
                    .await?;
                Reply::Done
            }
            Action::PasteLoginCode { login, code } => {
                self.logins.paste(&login, &from.to_hex(), &code).await?;
                Reply::Done
            }
            Action::RetrySignInCheck => {
                core.retry_sign_in_check();
                Reply::Done
            }
            Action::CancelLogin { login } => {
                self.logins.cancel(&login, &from.to_hex()).await?;
                // Its card, if it still waits, goes too: cards never time
                // out (D14), and approving it later would run nothing.
                if let Ok(invocation) = login.parse::<aitvaras_model::InvocationId>() {
                    let store = core.store().clone();
                    let card = tokio::task::spawn_blocking(move || {
                        store.read(|conn| approvals::by_invocation(conn, invocation))
                    })
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .flatten();
                    if let Some(card) = card {
                        let reason = Some("The sign-in was cancelled.".to_owned());
                        // Already answered is fine: there's nothing to clean up.
                        let _ = core.deny(&card.id.to_string(), reason).await;
                    }
                }
                Reply::Done
            }
        })
    }

    fn devices_with_subscriptions(&self) -> BTreeSet<DeviceId> {
        self.lock().keys().map(|(d, _)| *d).collect()
    }
}

impl Drop for ScreenHost {
    fn drop(&mut self) {
        if let Some(task) = lock(&self.notifier).take() {
            task.abort();
        }
    }
}

fn failed(error: CoreError) -> Reply {
    Reply::Failed { error }
}

pub(crate) async fn send(
    mesh: &Arc<dyn Mesh>,
    to: DeviceId,
    message: &AppMessage,
) -> Result<(), ()> {
    let body = serde_json::to_value(message).map_err(|_| ())?;
    let deadline = if mesh.resting().borrow().contains(&to) {
        SEND_RESTING
    } else {
        SEND_DEADLINE
    };
    PeerClient::new(mesh.clone(), to, deadline)
        .app(body)
        .await
        .map(|_| ())
        .map_err(|_| ())
}

/// Holds back what isn't news while `to` rests, and adds what comes
/// meanwhile: it goes out with the next news, or when the device is in use
/// again. `None` when the screen closed.
async fn until_news(
    first: Batch,
    rx: &mut mpsc::Receiver<Batch>,
    resting: &mut watch::Receiver<BTreeSet<DeviceId>>,
    to: &DeviceId,
) -> Option<serde_json::Value> {
    let Batch {
        mut patches,
        mut news,
    } = first;
    while !news && patches.as_array().is_some_and(|all| all.len() < HELD) {
        tokio::select! {
            // Checked first: a device in use waits for nothing.
            biased;
            _ = resting.wait_for(|devices| !devices.contains(to)) => break,
            more = rx.recv() => {
                let more = more?;
                news = more.news;
                if let (Some(all), serde_json::Value::Array(more)) =
                    (patches.as_array_mut(), more.patches)
                {
                    // It says everything anew.
                    if more.first().is_some_and(|patch| patch["type"] == "reset") {
                        all.clear();
                    }
                    all.extend(more);
                }
            }
        }
    }
    Some(patches)
}

async fn forward_batches(
    host: Weak<ScreenHost>,
    mesh: Arc<dyn Mesh>,
    to: DeviceId,
    sub: u64,
    generation: u64,
    mut rx: mpsc::Receiver<Batch>,
    overflow: Arc<AtomicBool>,
) {
    let mut seq = 0u64;
    let mut resting = mesh.resting();
    while let Some(first) = rx.recv().await {
        let Some(patches) = until_news(first, &mut rx, &mut resting, &to).await else {
            break;
        };
        if overflow.load(Ordering::Relaxed) {
            let _ = send(&mesh, to, &AppMessage::Ended { sub }).await;
            break;
        }
        seq += 1;
        if send(&mesh, to, &AppMessage::Batch { sub, seq, patches })
            .await
            .is_err()
        {
            break;
        }
    }
    if let Some(host) = host.upgrade() {
        host.remove((to, sub), generation);
    }
}

/// One device's view of this device's page: its own sign-ins only.
async fn device_screen(
    here: Weak<Core>,
    info: Arc<dyn PeerHost>,
    logins: Arc<Logins>,
    store: Store,
    me: String,
    (viewer, resting, withdrawn, gitlab): (
        DeviceId,
        watch::Receiver<BTreeSet<DeviceId>>,
        Arc<Withdrawn>,
        bool,
    ),
    forward: Arc<Forward>,
) {
    // Nobody looks at the page while the device rests.
    let in_use = move |mut resting: watch::Receiver<BTreeSet<DeviceId>>| async move {
        let _ = resting.wait_for(|devices| !devices.contains(&viewer)).await;
    };
    let viewer = viewer.to_hex();
    let mut changed = logins.watch();
    let mut stored = store.subscribe();
    let mut copies = here.upgrade().and_then(|core| core.copies_changed());
    // Stops with the screen: the screen's task is aborted when it closes,
    // which drops this guard.
    let _refresh = AbortOnDrop(tokio::spawn({
        let (logins, resting) = (logins.clone(), resting.clone());
        async move {
            loop {
                in_use(resting.clone()).await;
                logins.refresh(false).await;
                tokio::time::sleep(DEVICE_REFRESH).await;
            }
        }
    }));
    let Some(servers) = here.upgrade().map(|core| core.model_servers().clone()) else {
        return;
    };
    let mut answers = servers.watch();
    let ask_again = Arc::new(Notify::new());
    let _asking = AbortOnDrop(tokio::spawn({
        let (servers, again) = (servers.clone(), ask_again.clone());
        let (store, viewer) = (store.clone(), viewer.clone());
        async move {
            loop {
                in_use(resting.clone()).await;
                // Both before the permission is read, so none is missed.
                let round = withdrawn.round.lock().await;
                let told = withdrawn.told.notified();
                // Nothing goes out for a device that would see none of it.
                let may_use = store.clone();
                let who = viewer.clone();
                let may_use = tokio::task::spawn_blocking(move || {
                    may_use.read(|conn| aitvaras_store::access::may_use(conn, &who))
                })
                .await;
                if matches!(may_use, Ok(Ok(true))) {
                    // Nor does the rest of a round once it's one of those.
                    tokio::select! {
                        _ = servers.refresh(true) => {}
                        () = told => {}
                    }
                }
                drop(round);
                tokio::select! {
                    () = tokio::time::sleep(DEVICE_REFRESH) => {}
                    () = again.notified() => {}
                }
            }
        }
    }));
    let mut listed = store.subscribe();
    let mut last: Option<DeviceDetails> = None;
    let mut could_use = true;
    loop {
        answers.mark_unchanged();
        let (mut report, usage, accounts, may_use, access, cards) = {
            let (info, store, logins) = (info.clone(), store.clone(), logins.clone());
            let (me, viewer) = (me.clone(), viewer.clone());
            tokio::task::spawn_blocking(move || {
                (
                    info.status(),
                    store.read(usage::load).unwrap_or_default(),
                    store
                        .read(|conn| crate::accounts::load(conn, &logins))
                        .unwrap_or_default(),
                    store
                        .read(|conn| aitvaras_store::access::may_use(conn, &viewer))
                        .unwrap_or(false),
                    store
                        .read(|conn| crate::access::rows(conn, &me, Some(&viewer), store.now_ms()))
                        .unwrap_or_default(),
                    store.read(crate::programs::waiting).unwrap_or_default(),
                )
            })
            .await
            .unwrap_or_default()
        };
        let mut details = if may_use {
            DeviceDetails::new(
                &report,
                logins.clis(),
                logins.rows_for(&viewer),
                usage,
                accounts,
            )
        } else {
            report.tools.clear();
            DeviceDetails::new(&report, Vec::new(), Vec::new(), Vec::new(), Vec::new())
        };
        details.may_use = may_use;
        if may_use && !could_use {
            // Let in just now: its servers weren't asked before.
            ask_again.notify_one();
        }
        could_use = may_use;
        details.pi = may_use.then(BundledPi::here);
        details.access = access;
        let own = match here.upgrade() {
            Some(core) if may_use => core.agent_copies(false).await,
            _ => Vec::new(),
        };
        // None at all for a device that may not use this one.
        details.programs = Some(match may_use {
            true => crate::programs::rows(&details.accounts, &details.clis, &own, &cards),
            false => Vec::new(),
        });
        if may_use && let Some(core) = here.upgrade() {
            details.network = core.network().await.unwrap_or_default();
            details.web_search = core.web_search().await.ok();
            let servers = servers.list().await.unwrap_or_default();
            details.model_servers = servers.into_iter().map(crate::model_servers::row).collect();
        }
        details.for_viewer(gitlab);
        if last.as_ref() != Some(&details) {
            forward.push_page(details.clone());
            last = Some(details);
        }
        tokio::select! {
            r = changed.changed() => if r.is_err() { break },
            () = usage_changed(&mut stored) => {}
            () = crate::updates::changed(&mut copies) => {}
            r = answers.changed() => if r.is_err() { break },
            () = crate::core::model_servers_changed(&mut listed) => ask_again.notify_one(),
            () = tokio::time::sleep(DEVICE_REFRESH) => {}
        }
    }
}

/// Resolves when the device's agents or accounts changed.
pub(crate) async fn agents_changed(changes: &mut broadcast::Receiver<Change>) {
    loop {
        match changes.recv().await {
            Ok(Change::Agents) | Err(broadcast::error::RecvError::Lagged(_)) => return,
            Ok(_) => {}
            Err(broadcast::error::RecvError::Closed) => std::future::pending().await,
        }
    }
}

/// As [`agents_changed`], for the page: the card for an update stands at
/// its CLI. Not for the model lists, which every card would read again.
pub(crate) async fn agents_or_cards_changed(changes: &mut broadcast::Receiver<Change>) {
    loop {
        match changes.recv().await {
            Ok(Change::Agents | Change::Approvals)
            | Err(broadcast::error::RecvError::Lagged(_)) => return,
            Ok(_) => {}
            Err(broadcast::error::RecvError::Closed) => std::future::pending().await,
        }
    }
}

async fn usage_changed(changes: &mut broadcast::Receiver<Change>) {
    loop {
        match changes.recv().await {
            Ok(
                Change::Usage
                | Change::Agents
                | Change::Approvals
                | Change::Devices
                | Change::Settings
                | Change::WebSearch,
            )
            | Err(broadcast::error::RecvError::Lagged(_)) => {
                return;
            }
            Ok(_) => {}
            Err(broadcast::error::RecvError::Closed) => std::future::pending().await,
        }
    }
}

struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Tells devices with screens open here when replicated data changed, so
/// they sync without polling.
async fn notify_ops(host: Weak<ScreenHost>, mut changes: broadcast::Receiver<Change>) {
    loop {
        match changes.recv().await {
            Ok(Change::Projects | Change::Grants | Change::McpServers)
            | Err(broadcast::error::RecvError::Lagged(_)) => {}
            Ok(_) => continue,
            Err(broadcast::error::RecvError::Closed) => return,
        }
        // Coalesce a burst of writes into one hint.
        tokio::time::sleep(Duration::from_millis(200)).await;
        while changes.try_recv().is_ok() {}
        let Some(host) = host.upgrade() else { return };
        let mut devices = host.devices_with_subscriptions();
        let mesh = host.mesh.clone();
        drop(host);
        // It syncs by itself once it's in use again.
        devices.retain(|device| !mesh.resting().borrow().contains(device));
        for device in devices {
            let _ = send(&mesh, device, &AppMessage::OpsChanged).await;
        }
    }
}

#[cfg(test)]
mod conversation_tests {
    use super::*;
    use crate::{TranscriptItem, TranscriptRow};
    #[test]
    fn conversation_legacy_subscribers_can_decode_the_batch() {
        let (tx, mut rx) = mpsc::channel(1);
        let forward = Forward {
            conversations: false,
            handed: false,
            tx,
            overflow: Arc::new(AtomicBool::new(false)),
            asks: Mutex::default(),
            told: Mutex::default(),
        };
        let row = TranscriptRow {
            seq: 1,
            grouped: false,
            details: false,
            activity: None,
            item: TranscriptItem::Conversation {
                id: "example".into(),
                summary: "Delivered".into(),
                detail: "Body".into(),
                cancellable: false,
                subchat: None,
            },
        };
        let task = TranscriptRow {
            seq: 2,
            item: TranscriptItem::Handed {
                summary: "Task from".into(),
                from: Some("Release".into()),
                chat: Some("c".into()),
                line: "Check it".into(),
                text: "Check it".into(),
                instructions: "You are a subchat.".into(),
                edited: false,
            },
            ..row.clone()
        };
        let go_on = TranscriptRow {
            seq: 3,
            item: TranscriptItem::Handed {
                summary: "Continued".into(),
                from: None,
                chat: None,
                line: String::new(),
                text: String::new(),
                instructions: aitvaras_model::handed::CONTINUE.into(),
                edited: false,
            },
            ..row.clone()
        };
        let rows = vec![row, task, go_on];
        TranscriptListener::on_patches(&forward, vec![TranscriptPatch::Append { rows }]);
        let batch = rx.try_recv().expect("batch");
        assert_eq!(batch.patches[0]["rows"][0]["item"]["type"], "marker");
        let shown = |at: usize| batch.patches[0]["rows"][at]["item"].clone();
        assert_eq!(shown(1)["type"], "user");
        assert_eq!(
            shown(1)["text"],
            "[Aitvaras] You are a subchat.\n\nCheck it"
        );
        assert_eq!(shown(2)["type"], "user");
        assert_eq!(shown(2)["text"], aitvaras_model::handed::CONTINUE);
    }

    /// A resting device is woken by a request it can answer and by its end,
    /// not by the rest of the page.
    #[test]
    fn only_a_request_to_answer_is_news_of_a_page() {
        let (tx, mut rx) = mpsc::channel(8);
        let forward = Forward {
            conversations: true,
            handed: true,
            tx,
            overflow: Arc::default(),
            asks: Mutex::default(),
            told: Mutex::default(),
        };
        let report = aitvaras_peer::protocol::StatusReport::default();
        let page = |ask: Option<u64>, can_allow: bool| {
            let mut details =
                DeviceDetails::new(&report, Vec::new(), Vec::new(), Vec::new(), Vec::new());
            details.access = vec![crate::AccessRow {
                device: "ab".into(),
                name: "Laptop".into(),
                allowed: false,
                can_allow,
                code: String::new(),
                same_name: false,
                allow_on: Vec::new(),
                allow_there: false,
                ask: ask.map(|asked_ms| AccessAsk::Waits { asked_ms }),
            }];
            details
        };
        let mut news = |details| {
            forward.push_page(details);
            rx.try_recv().unwrap().news
        };
        assert!(news(page(None, true)), "the first page");
        assert!(!news(page(None, true)), "nobody asks");
        assert!(!news(page(Some(1), false)), "not for this device");
        assert!(news(page(Some(1), true)));
        assert!(!news(page(Some(1), true)), "said already");
        assert!(news(page(Some(2), true)), "asked anew");
        assert!(news(page(None, true)), "it ended");
    }

    /// #585: a device that went away without closing its chat doesn't hold
    /// this one for long, and counts again once it is back.
    #[tokio::test(start_paused = true)]
    async fn an_open_chat_counts_only_while_its_device_asks() {
        let told = tokio::sync::watch::Sender::new(());
        let mut news = told.subscribe();
        let mut open = Watched {
            told: told.clone(),
            seen: tokio::time::Instant::now(),
        };
        for _ in 0..10 {
            tokio::time::advance(Duration::from_secs(15)).await;
            assert!(open.counts());
            open.still();
        }
        assert!(!news.has_changed().unwrap());
        tokio::time::advance(WATCHED_WITHIN).await;
        assert!(!open.counts());
        open.still();
        assert!(open.counts() && news.has_changed().unwrap());
        news.mark_unchanged();
        drop(open);
        assert!(news.has_changed().unwrap());
    }

    /// What the other device's check-ins do: each keeps an open chat counting,
    /// and only for the device that asks.
    #[tokio::test(start_paused = true)]
    async fn checking_in_keeps_an_open_chat_counting() {
        let to = DeviceId::from_hex(&"ab".repeat(32)).unwrap();
        let other = DeviceId::from_hex(&"cd".repeat(32)).unwrap();
        let open = Hosted {
            generation: 0,
            handle: Handle::None,
            forward: tokio::spawn(std::future::pending()),
            watched: Some(Watched {
                told: tokio::sync::watch::Sender::new(()),
                seen: tokio::time::Instant::now(),
            }),
        };
        let mut held = HashMap::from([((to, 7), open)]);
        for _ in 0..10 {
            tokio::time::advance(Duration::from_secs(15)).await;
            assert_eq!(checked_in(&mut held, to, vec![7, 8]), [8]);
            assert!(held[&(to, 7)].watched.as_ref().unwrap().counts());
        }
        tokio::time::advance(WATCHED_WITHIN).await;
        assert_eq!(checked_in(&mut held, other, vec![7]), [7]);
        assert!(!held[&(to, 7)].watched.as_ref().unwrap().counts());
    }

    /// A page from before a permission was withdrawn is never sent after it:
    /// the newest one replaces what was held back.
    #[tokio::test]
    async fn a_resting_device_gets_only_the_newest_page() {
        let to = DeviceId::from_hex(&"ab".repeat(32)).unwrap();
        let page = |may_use: bool| Batch {
            patches: serde_json::json!([{"type": "reset", "details": {"mayUse": may_use}}]),
            news: false,
        };
        let (rests, mut resting) = watch::channel(BTreeSet::from([to]));
        let (tx, mut rx) = mpsc::channel(8);
        tx.try_send(page(true)).ok().unwrap();
        tx.try_send(page(false)).ok().unwrap();
        let wake = async {
            // Once both were taken in.
            while tx.capacity() < tx.max_capacity() {
                tokio::task::yield_now().await;
            }
            rests.send_replace(BTreeSet::new());
        };
        let (sent, ()) = tokio::join!(until_news(page(true), &mut rx, &mut resting, &to), wake);
        assert_eq!(sent, Some(page(false).patches));
    }
}
