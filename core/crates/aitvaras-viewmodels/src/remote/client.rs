//! This device's side of other devices' screens: remote subscriptions,
//! actions, sync, the Devices list, and relaying a sign-in's browser
//! callback (agents.md, "Signing in from another device").
//!
//! A remote subscription looks exactly like a local one to the app (D6):
//! the same listener gets a `Reset`, then patches. When the other device
//! goes away or a batch goes missing, the subscription quietly subscribes
//! again and starts over with a fresh `Reset`.

use aitvaras_contain::{lock, supervised};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use aitvaras_mesh::{DeviceId, Mesh, MeshError};
use aitvaras_peer::{Compatibility, PROTOCOL, PeerClient, Peers, ProtocolError};
use aitvaras_store::{Change, Store, devices};
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{Notify, broadcast, mpsc, oneshot, watch};
use tokio::time::Instant;

use crate::activity::WindowRequest;
use crate::error::CoreError;
use crate::logins::{LOGIN_WINDOW, LoginRow};
use crate::remote::changes::ChangesAction;
use crate::remote::devices::{DeviceLink, DeviceRow, UNNAMED};
use crate::remote::wire::{Action, AppMessage, Reply, ScreenSpec};
use crate::subscription::Subscription;

/// What a device last said about itself in its status report, checked.
#[derive(Clone, Debug, Default)]
struct Report {
    os: Option<String>,
    /// The agent CLIs it found.
    agents: Vec<String>,
    /// Their versions and models, checked ([`super::models::received`]).
    claude: super::models::Offered,
    codex: super::models::Offered,
}

/// Deadline for a screen request or an action.
const CALL_DEADLINE: Duration = Duration::from_secs(10);
/// Time a remote Move or its preview gets beyond the Move's own timeout.
const MOVE_MARGIN: Duration = Duration::from_secs(5 * 60);
/// Deadline for relaying a sign-in callback: longer than the peer's own
/// wait for the CLI (20 s).
const CALLBACK_DEADLINE: Duration = Duration::from_secs(30);
/// Deadline for a look at a project's build caches, which can be many files.
const CACHES_DEADLINE: Duration = Duration::from_secs(120);
/// Deadline for a sync round with one device.
const SYNC_DEADLINE: Duration = Duration::from_secs(20);
/// How often a remote subscription checks it's still served.
const KEEP_EVERY: Duration = Duration::from_secs(15);
/// The slowest retry after a failed subscription.
const RETRY_MAX: Duration = Duration::from_secs(10);
/// Sync and status at least this often while nothing else asks.
const SYNC_EVERY: Duration = Duration::from_secs(60);
/// The same while this device rests (its app isn't on screen). Its timers
/// stand still while it sleeps, so these only save traffic in between.
const KEEP_RESTING: Duration = Duration::from_secs(60);
const RETRY_RESTING: Duration = Duration::from_secs(5 * 60);
const SYNC_RESTING: Duration = Duration::from_secs(15 * 60);
/// How long one look at every device may take ([`RemoteClient::look_now`]).
const LOOK_WITHIN: Duration = Duration::from_secs(8);
/// Batches waiting for the app before the subscription starts over.
const ROUTE_QUEUE: usize = 64;
/// Updates in a row that this version can't read before a subscription says
/// so and stops asking at once (#744).
const UNREAD_TRIES: u32 = 3;
/// How often it still asks then, while nothing else says it could differ.
/// The screens that notify the user, and one that could be read in part, ask
/// as often as for a device out of reach.
const UNREAD_AGAIN: Duration = Duration::from_secs(10 * 60);
/// How long an equal start counts as the same one after its answer stayed
/// out. Later, the same words are more likely a new wish.
const SAME_START_MS: u64 = 60 * 60 * 1000;

/// The answer to a batch for a subscription this device doesn't hold.
const NO_SUCH_SUBSCRIPTION: &str = "no such subscription";

enum Event {
    Batch {
        seq: u64,
        patches: serde_json::Value,
    },
    Ended,
}

struct Route {
    device: DeviceId,
    tx: mpsc::Sender<Event>,
}

/// How long a sign-in waits for its callback port to become free.
const PORT_PATIENCE: Duration = Duration::from_millis(500);

/// A listener for one sign-in's callback.
struct Relay {
    /// Dropped to end it; `None` once it was.
    stop: Option<oneshot::Sender<()>>,
    ended: tokio::task::JoinHandle<()>,
}

impl Relay {
    async fn end(self) {
        drop(self.stop);
        let _ = self.ended.await;
    }
}

/// The remote half of this device's core.
pub struct RemoteClient {
    pub(super) core: Weak<crate::Core>,
    pub(super) mesh: Arc<dyn Mesh>,
    pub(super) attachment_offers: super::attachments::Offers,
    store: Store,
    app_version: String,
    peers_file: PathBuf,
    peers: Mutex<Peers>,
    routes: Mutex<HashMap<u64, Route>>,
    /// Starts of chats whose answer never came: a hash of what was sent,
    /// with its attempt and when (ms).
    unanswered: Mutex<HashMap<[u8; 32], (uuid::Uuid, u64)>>,
    /// By device and sign-in.
    relays: Mutex<HashMap<(DeviceId, String), Relay>>,
    next_sub: AtomicU64,
    devices: watch::Sender<Vec<DeviceRow>>,
    /// What each device last said about itself: OS and agent CLIs found.
    reports: Mutex<HashMap<DeviceId, Report>>,
    pub(super) kick: Notify,
    /// Devices that answered that they don't accept this one (yet).
    refused_by: Mutex<std::collections::BTreeSet<DeviceId>>,
    /// Wakes whoever asks them again.
    pub(crate) ask_again: Notify,
    /// Whether this device rests: only what can turn into a notification
    /// or changes the number on its icon is watched then.
    rests: watch::Sender<bool>,
    /// The requests to use a device that the user heard of here, by that
    /// device and the asking one, with their time.
    told_asks: Mutex<HashMap<(DeviceId, String), u64>>,
    /// Counts up when every subscription should ask its device now.
    nudge: watch::Sender<u64>,
    /// Commands of other devices (D43).
    pub(super) away: Mutex<super::commands::Away>,
    /// The subscriptions whose updates this version can't read, with the
    /// chat of a transcript.
    unread: Mutex<HashMap<u64, (DeviceId, Option<String>)>>,
    /// The pictures that may come from each device at once.
    pictures: Mutex<HashMap<DeviceId, Arc<tokio::sync::Semaphore>>>,
    /// Files go to each device one after the other.
    pub(super) file_turns: Mutex<HashMap<DeviceId, Arc<tokio::sync::Mutex<()>>>>,
    /// Files somebody waits for, and whether they arrived.
    pub(crate) awaited_files: Mutex<HashMap<uuid::Uuid, bool>>,
}

impl std::fmt::Debug for RemoteClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteClient").finish_non_exhaustive()
    }
}

/// More would push out each other's leases there, and fill a slow connection.
const PICTURES_AT_ONCE: usize = 3;

impl RemoteClient {
    /// The turn of one picture from `device`; it ends when this is dropped.
    pub(crate) async fn picture_turn(
        &self,
        device: DeviceId,
    ) -> Option<tokio::sync::OwnedSemaphorePermit> {
        let turns = lock(&self.pictures)
            .entry(device)
            .or_insert_with(|| Arc::new(tokio::sync::Semaphore::new(PICTURES_AT_ONCE)))
            .clone();
        turns.acquire_owned().await.ok()
    }

    pub(crate) fn new(
        core: Weak<crate::Core>,
        mesh: Arc<dyn Mesh>,
        store: Store,
        app_version: String,
        peers_file: PathBuf,
    ) -> Arc<Self> {
        let peers = Peers::load(&peers_file);
        let rows = peers
            .devices()
            .iter()
            .map(|id| DeviceRow {
                id: id.to_hex(),
                name: UNNAMED.into(),
                has_screen: None,
                link: DeviceLink::Connecting,
                app_version: None,
                newer: false,
                syncs_through: None,
                may_use: None,
                agents_reported: 0,
                unread: false,
                unread_chats: Vec::new(),
            })
            .collect();
        Arc::new(RemoteClient {
            core,
            mesh,
            attachment_offers: Default::default(),
            store,
            app_version,
            peers_file,
            peers: Mutex::new(peers),
            routes: Mutex::new(HashMap::new()),
            unanswered: Mutex::default(),
            relays: Mutex::default(),
            next_sub: AtomicU64::new(1),
            devices: watch::channel(rows).0,
            reports: Mutex::new(HashMap::new()),
            kick: Notify::new(),
            refused_by: Mutex::default(),
            ask_again: Notify::new(),
            rests: watch::channel(false).0,
            nudge: watch::channel(0).0,
            told_asks: Mutex::default(),
            away: Mutex::default(),
            unread: Mutex::default(),
            pictures: Mutex::default(),
            file_turns: Mutex::default(),
            awaited_files: Mutex::default(),
        })
    }

    /// Tells the user, once each, which devices ask to use `used` and could
    /// be allowed here, as its page says.
    pub(crate) fn tell_asks(&self, used: DeviceId, details: &super::devices::DeviceDetails) {
        let mut waiting = HashMap::new();
        for row in &details.access {
            if let (true, Some(crate::AccessAsk::Waits { asked_ms })) = (row.can_allow, row.ask) {
                waiting.insert((used, row.device.clone()), (asked_ms, row));
            }
        }
        let new: Vec<_> = {
            let mut told = self.told_asks.lock().unwrap_or_else(|e| e.into_inner());
            told.retain(|key, _| key.0 != used || waiting.contains_key(key));
            waiting
                .into_iter()
                .filter(|(key, (at, _))| told.insert(key.clone(), *at) != Some(*at))
                .map(|(_, (_, row))| row)
                .collect()
        };
        let Some(core) = self.core.upgrade() else {
            return;
        };
        for row in new {
            core.notify(super::news::asks(&used.to_hex(), Some(&details.name), row));
        }
    }

    fn routes(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Route>> {
        self.routes.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn rests(&self) -> bool {
        *self.rests.borrow()
    }

    /// This device rests, or is in use again ([`Mesh::set_resting`]).
    /// False when nothing changed.
    pub(crate) fn set_resting(&self, resting: bool) -> bool {
        self.mesh.set_resting(resting);
        self.rests
            .send_if_modified(|now| std::mem::replace(now, resting) != resting)
    }

    /// Ends connections that died unnoticed and asks every device again,
    /// for after a sleep or a change of network.
    pub(crate) async fn wake_up(&self) {
        self.mesh.check_connections().await;
        self.nudge.send_modify(|n| *n = n.wrapping_add(1));
        self.kick.notify_one();
    }

    /// Like [`RemoteClient::wake_up`], and waits until every device has
    /// answered or had its chance: what the app does while the system lets
    /// it run for a moment.
    pub(crate) async fn look_now(self: &Arc<Self>) {
        self.wake_up().await;
        let mut looks = tokio::task::JoinSet::new();
        for device in self.paired() {
            let client = self.clone();
            looks.spawn(async move { client.check(device).await });
        }
        let all = async { while looks.join_next().await.is_some() {} };
        let _ = tokio::time::timeout(LOOK_WITHIN, all).await;
    }

    pub(crate) fn peers(&self) -> Peers {
        lock(&self.peers).clone()
    }

    pub(crate) fn devices(&self) -> watch::Receiver<Vec<DeviceRow>> {
        self.devices.subscribe()
    }

    /// What `device` last said about itself: its OS and the agent CLIs it
    /// has.
    pub(crate) fn report(&self, device: &DeviceId) -> (Option<String>, Vec<String>) {
        let report = self.last_report(device);
        (report.os, report.agents)
    }

    /// The models `kind`'s CLI offers on `device`, from its last status
    /// report; empty before one arrived or when it listed none (#282).
    pub(crate) fn agent_models(
        &self,
        device: &DeviceId,
        kind: aitvaras_agents::AgentKind,
    ) -> Vec<aitvaras_agents::ModelInfo> {
        self.offered(device, kind).models
    }

    /// `kind`'s CLI on `device`, from its last status report (#637).
    pub(crate) fn offered(
        &self,
        device: &DeviceId,
        kind: aitvaras_agents::AgentKind,
    ) -> super::models::Offered {
        let report = self.last_report(device);
        match kind {
            aitvaras_agents::AgentKind::Claude => report.claude,
            aitvaras_agents::AgentKind::Codex => report.codex,
            // No device reports local models yet (#511).
            aitvaras_agents::AgentKind::Pi => super::models::Offered::default(),
        }
    }

    fn last_report(&self, device: &DeviceId) -> Report {
        lock(&self.reports).get(device).cloned().unwrap_or_default()
    }

    /// Keeps what `device` said about itself, checked.
    /// Whether its CLIs' versions or models are others than before.
    pub(crate) fn remember_report(
        &self,
        device: DeviceId,
        report: &aitvaras_peer::StatusReport,
    ) -> bool {
        // Held until the end: its page tells the same entry what is too old.
        let mut reports = lock(&self.reports);
        let before = reports.remove(&device).unwrap_or_default();
        // What is in use now comes with the device's page.
        let offered = |kind, before: &super::models::Offered| super::models::Offered {
            version: super::models::received_version(&report.tools, kind),
            in_use: before.in_use.clone(),
            needs: before.needs.clone(),
            models: super::models::received(&report.tools, kind),
        };
        let agents = report
            .tools
            .iter()
            .filter(|tool| tool.found && super::models::is_agent(&tool.name))
            .take(16)
            .map(|tool| tool.name.chars().take(64).collect())
            .collect();
        let os = report.os.as_ref().map(|os| os.chars().take(32).collect());
        let report = Report {
            os,
            agents,
            claude: offered(aitvaras_agents::AgentKind::Claude, &before.claude),
            codex: offered(aitvaras_agents::AgentKind::Codex, &before.codex),
        };
        let changed = report.claude != before.claude || report.codex != before.codex;
        reports.insert(device, report);
        changed
    }

    /// What `device`'s page says of its CLIs' versions, which is there
    /// sooner than its next status report.
    pub(crate) fn remember_programs(&self, device: DeviceId, details: &crate::DeviceDetails) {
        let mut reports = lock(&self.reports);
        let report = reports.entry(device).or_default();
        for offered in [&mut report.claude, &mut report.codex] {
            (offered.in_use, offered.needs) = (None, None);
        }
        for program in details.programs.iter().flatten() {
            let offered = match program.agent {
                crate::ChatAgent::ClaudeCode => &mut report.claude,
                crate::ChatAgent::Codex => &mut report.codex,
                _ => continue,
            };
            let numbers = |text: Option<&str>| {
                aitvaras_agents::models::version_numbers(
                    text.filter(|text| text.len() <= super::models::MAX_VALUE)?,
                )
            };
            offered.needs = numbers(program.needs.as_deref());
            offered.in_use = numbers(program.version.as_deref());
        }
    }

    pub(crate) fn paired(&self) -> Vec<DeviceId> {
        self.peers().devices()
    }

    /// The devices that said they don't accept this one since the last
    /// call.
    pub(crate) fn take_refused(&self) -> Vec<DeviceId> {
        std::mem::take(&mut *lock(&self.refused_by))
            .into_iter()
            .collect()
    }

    /// Keeps where a device was reached when it paired, for once it's
    /// trusted ([`RemoteClient::learn_device`]).
    pub(crate) fn keep_addrs(&self, id: DeviceId, addrs: Vec<SocketAddr>) -> Result<(), CoreError> {
        let mut peers = self.peers.lock().unwrap_or_else(|e| e.into_inner());
        let hex = id.to_hex();
        peers.addrs.insert(hex, addrs);
        peers
            .save(&self.peers_file)
            .map_err(|e| CoreError::Storage {
                message: e.to_string(),
            })
    }

    /// Takes on a device this one accepts (D9), whichever paired it: this
    /// one syncs with it from now on. Addresses it was reached at stay.
    /// `name` is what it called itself when it was let in, until it says
    /// so itself. Whether it was new.
    pub(crate) fn learn_device(
        &self,
        id: DeviceId,
        name: &str,
        has_screen: Option<bool>,
    ) -> Result<bool, CoreError> {
        let hex = id.to_hex();
        let name = if name.is_empty() { UNNAMED } else { name }.to_owned();
        self.devices.send_if_modified(|rows| {
            let Some(row) = rows.iter_mut().find(|r| r.id == hex) else {
                return false;
            };
            let before = (row.name.clone(), row.has_screen);
            // While it's online it says its name itself.
            if row.name == UNNAMED || (name != UNNAMED && row.link != DeviceLink::Online) {
                row.name.clone_from(&name);
            }
            row.has_screen = has_screen.or(row.has_screen);
            before != (row.name.clone(), row.has_screen)
        });
        let mut peers = self.peers.lock().unwrap_or_else(|e| e.into_inner());
        if peers.pinned.contains(&hex) {
            return Ok(false);
        }
        peers.pinned.push(hex.clone());
        peers.pinned.sort();
        // The file can hold pairings this copy lacks (see remove_device).
        let mut saved = Peers::load(&self.peers_file);
        if !saved.pinned.contains(&hex) {
            saved.pinned.push(hex.clone());
            saved.pinned.sort();
        }
        let saved = saved.save(&self.peers_file);
        drop(peers);
        self.devices.send_modify(|rows| {
            if !rows.iter().any(|r| r.id == hex) {
                rows.push(DeviceRow {
                    id: hex.clone(),
                    name: name.clone(),
                    has_screen,
                    link: DeviceLink::Connecting,
                    app_version: None,
                    newer: false,
                    syncs_through: None,
                    may_use: None,
                    agents_reported: 0,
                    unread: false,
                    unread_chats: Vec::new(),
                });
            }
        });
        self.kick.notify_one();
        saved.map(|()| true).map_err(|e| CoreError::Storage {
            message: e.to_string(),
        })
    }

    pub(crate) fn remove_device(&self, id: &DeviceId) -> Result<(), CoreError> {
        let mut peers = self.peers.lock().unwrap_or_else(|e| e.into_inner());
        let hex = id.to_hex();
        peers.pinned.retain(|p| p != &hex);
        peers.addrs.remove(&hex);
        // The file can hold pairings this copy lacks: those of devices
        // that joined the server since it started.
        let mut saved = Peers::load(&self.peers_file);
        saved.pinned.retain(|p| p != &hex);
        saved.addrs.remove(&hex);
        saved
            .save(&self.peers_file)
            .map_err(|e| CoreError::Storage {
                message: e.to_string(),
            })?;
        drop(peers);
        self.stop_ended_relays(*id, &[]);
        self.devices
            .send_modify(|rows| rows.retain(|r| r.id != hex));
        let routes: Vec<u64> = self
            .routes()
            .iter()
            .filter(|(_, r)| r.device == *id)
            .map(|(s, _)| *s)
            .collect();
        for sub in routes {
            self.routes().remove(&sub);
        }
        Ok(())
    }

    /// Forgets every paired device: this one has a new key none of them
    /// knows, so each pairs again. Not a removal.
    pub(crate) fn forget_all(&self) -> Result<(), CoreError> {
        let mut peers = self.peers.lock().unwrap_or_else(|e| e.into_inner());
        *peers = Peers::default();
        let saved = peers.save(&self.peers_file);
        drop(peers);
        // Dropping them ends them.
        self.relays().clear();
        self.devices.send_modify(Vec::clear);
        self.routes().clear();
        {
            let mut reports = lock(&self.reports);
            reports.clear();
        }
        saved.map_err(|e| CoreError::Storage {
            message: e.to_string(),
        })
    }

    pub(crate) fn peers_file(&self) -> &std::path::Path {
        &self.peers_file
    }

    /// Whether the device runs a newer version than this one.
    fn set_newer(&self, device: &DeviceId, newer: bool) {
        let hex = device.to_hex();
        self.devices
            .send_if_modified(|rows| match rows.iter_mut().find(|r| r.id == hex) {
                Some(row) if row.newer != newer => {
                    row.newer = newer;
                    true
                }
                _ => false,
            });
    }

    /// Says on the device's row which of its screens can't be read here.
    fn set_unread(&self, key: u64, screen: Option<(DeviceId, Option<String>)>) {
        // Held until the rows say it, so they end with the last word.
        let mut unread = lock(&self.unread);
        let device = match screen {
            Some(screen) => {
                let device = screen.0;
                unread.insert(key, screen);
                device
            }
            None => match unread.remove(&key) {
                Some((device, _)) => device,
                None => return,
            },
        };
        let mut chats: Vec<String> = unread
            .values()
            .filter(|(of, _)| *of == device)
            .filter_map(|(_, chat)| chat.clone())
            .collect();
        chats.sort();
        chats.dedup();
        let any = unread.values().any(|(of, _)| *of == device);
        let hex = device.to_hex();
        self.devices
            .send_if_modified(|rows| match rows.iter_mut().find(|r| r.id == hex) {
                Some(row) if row.unread != any || row.unread_chats != chats => {
                    row.unread = any;
                    row.unread_chats.clone_from(&chats);
                    true
                }
                _ => false,
            });
    }

    /// Returns once `device` runs another version than now.
    async fn other_version(&self, device: DeviceId) {
        other_version(self.devices.subscribe(), &device.to_hex()).await
    }

    fn set_link(&self, device: &DeviceId, link: DeviceLink) {
        let hex = device.to_hex();
        let changed =
            self.devices
                .send_if_modified(|rows| match rows.iter_mut().find(|r| r.id == hex) {
                    Some(row) if row.link != link => {
                        row.link = link;
                        true
                    }
                    _ => false,
                });
        // Back online: messages kept for it go out now (outbox.rs).
        if changed && link == DeviceLink::Online {
            self.kick.notify_one();
        }
    }

    /// The device's link as last seen; None for a device not paired.
    pub(crate) fn link(&self, device: &DeviceId) -> Option<DeviceLink> {
        let hex = device.to_hex();
        self.devices
            .borrow()
            .iter()
            .find(|r| r.id == hex)
            .map(|r| r.link)
    }

    /// Checks every device again now, which also sends kept messages.
    pub(crate) fn check_soon(&self) {
        self.kick.notify_one();
    }

    /// Whether the device lets this one use it, as it last said (D35).
    pub(crate) fn allowed(&self, device: &DeviceId) -> Option<bool> {
        let hex = device.to_hex();
        self.devices
            .borrow()
            .iter()
            .find(|r| r.id == hex)
            .and_then(|r| r.may_use)
    }

    pub(crate) fn store(&self) -> &Store {
        &self.store
    }

    /// The device's name, for messages to the user.
    pub(crate) fn name(&self, device: &DeviceId) -> String {
        self.name_of(device)
    }

    fn name_of(&self, device: &DeviceId) -> String {
        let hex = device.to_hex();
        self.devices
            .borrow()
            .iter()
            .find(|r| r.id == hex)
            .map_or_else(|| "The other device".to_owned(), |r| r.name.clone())
    }

    fn unreachable(&self, device: &DeviceId, error: &ProtocolError) -> CoreError {
        let name = self.name_of(device);
        let message = match error {
            ProtocolError::UpdateNeeded(theirs) => {
                let newer = *theirs > PROTOCOL;
                self.set_newer(device, newer);
                self.set_link(device, DeviceLink::UpdateNeeded);
                if newer {
                    format!("{name} runs a newer version. Update this device first.")
                } else {
                    format!("{name} needs an update first.")
                }
            }
            ProtocolError::NotAccepted => {
                self.set_link(device, DeviceLink::Offline);
                {
                    let mut ids = lock(&self.refused_by);
                    ids.insert(*device);
                }
                self.ask_again.notify_one();
                format!("{name} is waiting for your OK to let this device in.")
            }
            ProtocolError::Mesh(MeshError::NotPaired(_) | MeshError::NotTrusted(_)) => {
                format!("{name} isn't paired with this device any more.")
            }
            ProtocolError::Mesh(_) => {
                self.set_link(device, DeviceLink::Offline);
                format!("{name} is offline.")
            }
            // It is of an older version that doesn't know what was asked. The
            // answer has a few words of the protocol before it.
            ProtocolError::Remote(said) if said.ends_with(super::UNKNOWN_MESSAGE) => {
                format!("{name} needs an update for this.")
            }
            other => format!("{name} didn't answer: {other}"),
        };
        CoreError::Unreachable { message }
    }

    pub(crate) async fn call(
        &self,
        device: DeviceId,
        message: &AppMessage,
    ) -> Result<Reply, CoreError> {
        if !self.paired().contains(&device) {
            return Err(CoreError::not_found("device"));
        }
        let body = serde_json::to_value(message).map_err(|e| CoreError::Invalid {
            message: e.to_string(),
        })?;
        let reply = PeerClient::new(self.mesh.clone(), device, deadline(message))
            .app(body)
            .await
            .map_err(|e| self.unreachable(&device, &e))?;
        self.set_link(&device, DeviceLink::Online);
        serde_json::from_value(reply).map_err(|_| CoreError::Unreachable {
            message: format!(
                "{} sent an answer this version can't read.",
                self.name_of(&device)
            ),
        })
    }

    /// Tells `device` to look here again: something about it changed.
    pub(crate) async fn hint(&self, device: DeviceId) {
        let _ = super::host::send(&self.mesh, device, &AppMessage::OpsChanged).await;
    }

    fn unanswered(&self) -> std::sync::MutexGuard<'_, HashMap<[u8; 32], (uuid::Uuid, u64)>> {
        self.unanswered.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Gives a new chat's start its attempt: the one of an equal start
    /// whose answer never came, else a new one. Returns it with the key to
    /// keep it under should this answer stay out too.
    fn name_attempt(
        &self,
        device: DeviceId,
        action: &mut Action,
    ) -> Option<([u8; 32], uuid::Uuid)> {
        action.attempt_mut()?;
        let mut same = action.clone();
        // Each call offers its files anew.
        if let Action::StartChatWithOptions { transfer, .. } = &mut same {
            *transfer = uuid::Uuid::nil();
        }
        let key = serde_json::to_vec(&(device.to_hex(), &same)).ok()?;
        let key: [u8; 32] = Sha256::digest(key).into();
        let mut unanswered = self.unanswered();
        // The wall clock: time asleep counts too.
        let now = self.store.now_ms();
        let within = |since: u64| now.checked_sub(since).is_some_and(|ms| ms < SAME_START_MS);
        unanswered.retain(|_, (_, since)| within(*since));
        // Taken out, so an equal start sent meanwhile is a chat of its own.
        let attempt = unanswered
            .remove(&key)
            .map_or_else(uuid::Uuid::new_v4, |(attempt, _)| attempt);
        *action.attempt_mut()? = Some(attempt);
        Some((key, attempt))
    }

    /// Runs an action on `device`.
    pub(crate) async fn act(
        &self,
        device: DeviceId,
        mut action: Action,
    ) -> Result<Reply, CoreError> {
        let start = self.name_attempt(device, &mut action);
        let answer = self.call(device, &AppMessage::Action { action }).await;
        if let (Some((key, attempt)), Err(_)) = (start, &answer) {
            let now = self.store.now_ms();
            self.unanswered().insert(key, (attempt, now));
        }
        match answer? {
            Reply::Failed { error } => Err(error),
            reply => Ok(reply),
        }
    }

    /// Handles a host's message to this device. `from` is authenticated;
    /// a batch for a subscription held with another device is refused.
    /// So is one for a subscription this device no longer holds (its
    /// Unsubscribe was lost): the error tells the host to drop it.
    pub(crate) fn receive(&self, from: DeviceId, message: AppMessage) -> Result<Reply, String> {
        match message {
            AppMessage::Batch { sub, seq, patches } => {
                if self.route(from, sub, Event::Batch { seq, patches }) {
                    Ok(Reply::Done)
                } else {
                    Err(NO_SUCH_SUBSCRIPTION.into())
                }
            }
            AppMessage::Ended { sub } => {
                self.route(from, sub, Event::Ended);
                Ok(Reply::Done)
            }
            AppMessage::OpsChanged => {
                self.kick.notify_one();
                Ok(Reply::Done)
            }
            _ => Err("this device doesn't serve screens".into()),
        }
    }

    /// Hands `event` to the subscription; false when this device holds no
    /// such subscription with `from`.
    fn route(&self, from: DeviceId, sub: u64, event: Event) -> bool {
        let mut routes = self.routes();
        let Some(route) = routes.get(&sub) else {
            return false;
        };
        if route.device != from {
            return false;
        }
        if route.tx.try_send(event).is_err() {
            // The app fell behind: start over with a fresh Reset.
            routes.remove(&sub);
        }
        true
    }

    /// Subscribes to a screen on `device`; `deliver` gets its batches.
    pub(crate) fn subscribe<P, F>(
        self: &Arc<Self>,
        device: DeviceId,
        spec: ScreenSpec,
        window: Option<watch::Receiver<WindowRequest>>,
        deliver: F,
    ) -> Subscription
    where
        P: DeserializeOwned + Send + 'static,
        F: Fn(Vec<P>) + Send + Sync + 'static,
    {
        let (client, deliver) = (self.clone(), Arc::new(deliver));
        let task = tokio::spawn(supervised(move || {
            let deliver = deliver.clone();
            run_subscription(
                client.clone(),
                device,
                spec.clone(),
                window.clone(),
                move |patches| deliver(patches),
            )
        }));
        Subscription::from_task(task)
    }

    /// Syncs with every paired device now and whenever something changes:
    /// a local change to replicated data, a hint from a host, a new pairing,
    /// and at least every minute. Also refreshes the Devices list.
    pub(crate) fn start_background(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let client = self.clone();
        tokio::spawn(supervised(move || {
            client.clone().background(client.store.subscribe())
        }))
    }

    async fn background(self: Arc<Self>, mut changes: broadcast::Receiver<Change>) {
        let (synced, changed) = watch::channel(());
        // Listens during a round too: one can wait long for a device, and a
        // streamed answer would fill the channel meanwhile.
        let listen = async {
            loop {
                match changes.recv().await {
                    Ok(change) if !change.is_synced() => {}
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {
                        synced.send_replace(());
                    }
                    Err(broadcast::error::RecvError::Closed) => return,
                }
            }
        };
        tokio::select! {
            () = listen => {}
            () = self.rounds(changed) => {}
        }
    }

    /// The rounds of [`RemoteClient::background`]; `changed` says that
    /// synced data did. Never returns.
    async fn rounds(self: &Arc<Self>, mut changed: watch::Receiver<()>) {
        // What each device was last told of the others.
        let mut told: HashMap<DeviceId, [u8; 32]> = HashMap::new();
        let mut resting = self.mesh.resting();
        loop {
            let store = self.store.clone();
            let now = tokio::task::spawn_blocking(move || store.read(devices::digest).ok()).await;
            let now = now.unwrap_or_default();
            self.settle_kept().await;
            for device in self.paired() {
                // A resting device syncs by itself, rarely and once it's in
                // use again. It's only asked after it connected, and when
                // something about the devices changed: one waits for the
                // user's yes, was let in or removed, or moved.
                if now.is_some()
                    && told.get(&device) == now.as_ref()
                    && self.link(&device) != Some(DeviceLink::Offline)
                    && self.mesh.resting().borrow().contains(&device)
                {
                    // A file is news for the user there (D51).
                    if self.has_files_for(device).await {
                        self.send_waiting_files(device);
                    }
                    continue;
                }
                match (self.check(device).await, now) {
                    (true, Some(now)) => told.insert(device, now),
                    _ => told.remove(&device),
                };
                if self.link(&device) == Some(DeviceLink::Online) {
                    self.deliver_kept(device).await;
                    self.send_waiting_files(device);
                }
            }
            let tick = tokio::time::sleep(if self.rests() {
                SYNC_RESTING
            } else {
                SYNC_EVERY
            });
            tokio::select! {
                () = tick => {}
                () = self.kick.notified() => {}
                // One whose connection ended rests no more; it's asked again
                // once it's back, since it may have been updated.
                Ok(()) = resting.changed() => {
                    let resting = resting.borrow_and_update();
                    told.retain(|device, _| resting.contains(device));
                }
                Ok(()) = changed.changed() => {
                    // A burst of writes makes one round.
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    changed.mark_unchanged();
                }
            }
        }
    }

    /// Versions, status (for the name) and a sync round with `device`.
    /// Whether it now has all this one could tell it.
    async fn check(&self, device: DeviceId) -> bool {
        let client = PeerClient::new(self.mesh.clone(), device, SYNC_DEADLINE);
        let compat = match client.hello_with_protocol(&self.app_version).await {
            Ok((version, compat, theirs)) => {
                let hex = device.to_hex();
                self.devices.send_modify(|rows| {
                    if let Some(row) = rows.iter_mut().find(|r| r.id == hex) {
                        row.app_version = Some(version.clone());
                        row.newer = compat == Compatibility::UpdateAvailable
                            || (compat == Compatibility::UpdateNeeded && theirs > PROTOCOL);
                    }
                });
                compat
            }
            Err(e) => {
                let _ = self.unreachable(&device, &e);
                return false;
            }
        };
        if compat == Compatibility::UpdateNeeded {
            self.set_link(&device, DeviceLink::UpdateNeeded);
            return true;
        }
        let report = client.status().await;
        if let Err(e @ ProtocolError::NotAccepted) = &report {
            let _ = self.unreachable(&device, e);
            return false;
        }
        if let Ok(report) = &report {
            let reported = self.remember_report(device, report);
            let (hex, may_use) = (device.to_hex(), report.may_use);
            self.devices
                .send_if_modified(|rows| match rows.iter_mut().find(|r| r.id == hex) {
                    Some(row) if row.may_use != may_use || reported => {
                        row.may_use = may_use;
                        row.agents_reported = row.agents_reported.wrapping_add(u32::from(reported));
                        true
                    }
                    _ => false,
                });
        }
        if let Ok(report) = report
            && !report.name.trim().is_empty()
        {
            let hex = device.to_hex();
            let name = aitvaras_store::accepted::clean_name(&report.name);
            self.devices.send_modify(|rows| {
                if let Some(row) = rows.iter_mut().find(|r| r.id == hex) {
                    row.name = name.clone();
                }
            });
        }
        match client.sync(&self.store).await {
            Ok(_) => {
                self.set_link(&device, DeviceLink::Online);
                true
            }
            Err(e) => {
                let _ = self.unreachable(&device, &e);
                false
            }
        }
    }

    fn relays(&self) -> std::sync::MutexGuard<'_, HashMap<(DeviceId, String), Relay>> {
        self.relays.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Relays the browser's callback for `login` on `device`: listens on
    /// this device's loopback at `port` until the sign-in is over there,
    /// takes the first request that carries a `state`, hands it over and
    /// closes. Other requests get a 404 and go nowhere.
    pub(crate) async fn relay_login(
        self: Arc<Self>,
        device: DeviceId,
        login: String,
        port: u16,
    ) -> Result<(), CoreError> {
        // Those that are over give their ports back before this one binds.
        let over: Vec<Relay> = self
            .relays()
            .extract_if(|key, relay| {
                relay.stop.is_none()
                    || relay.ended.is_finished()
                    || (key.0 == device && key.1 == login)
            })
            .map(|(_, relay)| relay)
            .collect();
        for relay in over {
            relay.end().await;
        }
        let busy = || CoreError::Invalid {
            message: format!(
                "Port {port} is taken on this device, so the browser can't hand the sign-in back \
                 here. Use the code below instead."
            ),
        };
        // A port just given back can stay taken for some milliseconds: a
        // program starting right then holds this one's sockets until it runs.
        let patience = Instant::now() + PORT_PATIENCE;
        let v4 = loop {
            match tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
                Ok(listener) => break listener,
                Err(error)
                    if error.kind() == std::io::ErrorKind::AddrInUse
                        && Instant::now() < patience =>
                {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Err(_) => return Err(busy()),
            }
        };
        // Browsers may try `localhost` as ::1 first.
        let v6 = tokio::net::TcpListener::bind(("::1", port)).await.ok();
        let (stop, mut stopped) = oneshot::channel::<()>();
        let (client, id) = (self.clone(), login.clone());
        let ended = tokio::spawn(async move {
            let deadline = Instant::now() + LOGIN_WINDOW;
            loop {
                let accepted = tokio::select! {
                    a = v4.accept() => a,
                    a = async {
                        match &v6 { Some(l) => l.accept().await, None => std::future::pending().await }
                    } => a,
                    _ = &mut stopped => return,
                    () = tokio::time::sleep_until(deadline) => return,
                };
                let Ok((stream, _)) = accepted else { continue };
                // A task of its own: the browser gets its answer also when
                // the sign-in ends, and the port goes, before it's written.
                let (client, id) = (client.clone(), id.clone());
                let answer =
                    tokio::spawn(async move { client.answer_callback(stream, device, &id).await });
                tokio::select! {
                    relayed = answer => if relayed.unwrap_or(false) { return },
                    _ = &mut stopped => return,
                }
            }
        });
        let relay = Relay {
            stop: Some(stop),
            ended,
        };
        self.relays().insert((device, login), relay);
        Ok(())
    }

    /// Ends the relay of a cancelled sign-in: it takes no callback afterwards.
    pub(crate) async fn stop_relay(&self, device: DeviceId, login: &str) {
        let relay = self.relays().remove(&(device, login.to_owned()));
        if let Some(relay) = relay {
            relay.end().await;
        }
    }

    /// Ends the relays of `device`'s sign-ins that are over according to
    /// `logins`, its current list.
    pub(crate) fn stop_ended_relays(&self, device: DeviceId, logins: &[LoginRow]) {
        for ((on, login), relay) in self.relays().iter_mut() {
            let open = logins
                .iter()
                .any(|row| row.id == *login && !row.stage.ended());
            if *on == device && !open {
                relay.stop = None;
            }
        }
    }

    /// One browser request; true when the sign-in was relayed.
    async fn answer_callback(
        &self,
        mut stream: tokio::net::TcpStream,
        device: DeviceId,
        login: &str,
    ) -> bool {
        let Some(target) = read_request_target(&mut stream).await else {
            respond(&mut stream, 404, "Not found").await;
            return false;
        };
        let action = Action::LoginCallback {
            login: login.to_owned(),
            target,
        };
        match self.act(device, action).await {
            Ok(_) => {
                respond(&mut stream, 200, "Signed in. You can close this tab.").await;
                true
            }
            Err(error) => {
                // The host decides; a refused callback doesn't end this
                // listener.
                respond(&mut stream, 400, &error.to_string()).await;
                false
            }
        }
    }
}

/// The request target of a browser's `GET`, if it carries a `state`.
async fn read_request_target(stream: &mut tokio::net::TcpStream) -> Option<String> {
    let mut head = Vec::with_capacity(1024);
    let mut buf = [0u8; 1024];
    let read = async {
        while !head.windows(2).any(|w| w == b"\r\n") && head.len() < 8192 {
            let n = stream.read(&mut buf).await.ok()?;
            if n == 0 {
                return None;
            }
            head.extend_from_slice(&buf[..n]);
        }
        Some(())
    };
    tokio::time::timeout(Duration::from_secs(5), read)
        .await
        .ok()??;
    parse_request_line(&head)
}

pub(crate) fn parse_request_line(head: &[u8]) -> Option<String> {
    let end = head.windows(2).position(|w| w == b"\r\n")?;
    let line = std::str::from_utf8(&head[..end]).ok()?;
    let mut parts = line.split(' ');
    let (method, target, version) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || method != "GET" || !version.starts_with("HTTP/1.") {
        return None;
    }
    if !target.starts_with('/') || target.len() > 8192 || !target.contains("state=") {
        return None;
    }
    Some(target.to_owned())
}

async fn respond(stream: &mut tokio::net::TcpStream, status: u16, text: &str) {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        _ => "Not Found",
    };
    let body = format!(
        "<!doctype html><meta charset=utf-8><title>Aitvaras</title>\
         <p style=\"font:16px system-ui;margin:3em\">{}</p>",
        html_escape(text)
    );
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

fn html_escape(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '<' => "&lt;".to_owned(),
            '>' => "&gt;".to_owned(),
            '&' => "&amp;".to_owned(),
            '"' => "&quot;".to_owned(),
            c => c.to_string(),
        })
        .collect()
}

/// Sends `Unsubscribe` when a remote subscription stops.
struct Unsubscribe {
    client: Arc<RemoteClient>,
    device: DeviceId,
    sub: u64,
}

impl Drop for Unsubscribe {
    fn drop(&mut self) {
        self.client.routes().remove(&self.sub);
        let client = self.client.clone();
        let (device, sub) = (self.device, self.sub);
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let _ = client.call(device, &AppMessage::Unsubscribe { sub }).await;
            });
        }
    }
}

async fn other_version(mut devices: watch::Receiver<Vec<DeviceRow>>, device: &str) {
    let of = |rows: &Vec<DeviceRow>| {
        let row = rows.iter().find(|row| row.id == device);
        row.and_then(|row| row.app_version.clone())
    };
    let now = of(&devices.borrow_and_update());
    let other = devices.wait_for(|rows| of(rows).is_some_and(|new| now.as_ref() != Some(&new)));
    if other.await.is_err() {
        std::future::pending().await
    }
}

/// Counts the updates of one subscription that this version can't read, and
/// says so on the device's row while they don't stop.
struct Unread {
    client: Arc<RemoteClient>,
    device: DeviceId,
    chat: Option<String>,
    key: u64,
    in_a_row: u32,
}

impl Unread {
    fn missed(&mut self) {
        self.in_a_row = self.in_a_row.saturating_add(1);
        if self.in_a_row == UNREAD_TRIES {
            let screen = (self.device, self.chat.clone());
            self.client.set_unread(self.key, Some(screen));
        }
    }

    /// Everything could be read for a while.
    fn reads(&mut self) {
        if std::mem::take(&mut self.in_a_row) >= UNREAD_TRIES {
            self.client.set_unread(self.key, None);
        }
    }

    fn gave_up(&self) -> bool {
        self.in_a_row >= UNREAD_TRIES
    }
}

impl Drop for Unread {
    fn drop(&mut self) {
        self.client.set_unread(self.key, None);
    }
}

pub(crate) async fn run_subscription<P, F>(
    client: Arc<RemoteClient>,
    device: DeviceId,
    spec: ScreenSpec,
    mut window: Option<watch::Receiver<WindowRequest>>,
    deliver: F,
) where
    P: DeserializeOwned + Send + 'static,
    F: Fn(Vec<P>) + Send + Sync + 'static,
{
    const RETRY_FIRST: Duration = Duration::from_millis(250);
    // Notifications come from chats, and from who asks to use the device,
    // which its page says. The number on the app's icon counts what waits,
    // also an approval of no chat. Everything else is only for the screen,
    // and starts over with a fresh Reset when it's back.
    let always = matches!(
        spec,
        ScreenSpec::Chats | ScreenSpec::Device { .. } | ScreenSpec::Waiting | ScreenSpec::Approvals
    );
    // Both senders live in `client`, which this task holds.
    let mut rests = client.rests.subscribe();
    let mut nudge = client.nudge.subscribe();
    let mut retry = RETRY_FIRST;
    let mut unread = Unread {
        client: client.clone(),
        device,
        chat: match &spec {
            ScreenSpec::Transcript { chat, .. } => Some(chat.clone()),
            _ => None,
        },
        key: client.next_sub.fetch_add(1, Ordering::Relaxed),
        in_a_row: 0,
    };
    // Whether the app shows any of it, from this try or an earlier one.
    let mut shown = false;
    loop {
        if !always && rests.wait_for(|rests| !rests).await.is_err() {
            return;
        }
        let sub = client.next_sub.fetch_add(1, Ordering::Relaxed);
        let (tx, mut rx) = mpsc::channel(ROUTE_QUEUE);
        client.routes().insert(sub, Route { device, tx });
        let guard = Unsubscribe {
            client: client.clone(),
            device,
            sub,
        };
        let mut screen = spec.clone();
        if let (
            ScreenSpec::Transcript { window: w, .. } | ScreenSpec::Activity { window: w },
            Some(current),
        ) = (&mut screen, &mut window)
        {
            *w = *current.borrow_and_update();
        }
        nudge.borrow_and_update();
        let subscribed = client
            .call(device, &AppMessage::Subscribe { sub, screen })
            .await;
        let mut missed = false;
        // Whether any of this try could be read.
        let mut delivered = false;
        if matches!(subscribed, Ok(Reply::Done)) {
            retry = RETRY_FIRST;
            let mut expected = 1u64;
            let mut keep_at = Instant::now() + KEEP_EVERY;
            loop {
                tokio::select! {
                    event = rx.recv() => match event {
                        Some(Event::Batch { seq, patches }) if seq == expected => {
                            expected += 1;
                            match serde_json::from_value::<Vec<P>>(patches) {
                                Ok(patches) => {
                                    deliver(patches);
                                    delivered = true;
                                    shown = true;
                                }
                                Err(_) => {
                                    missed = true;
                                    break;
                                }
                            }
                        }
                        _ => break,
                    },
                    changed = async {
                        match &mut window { Some(w) => w.changed().await, None => std::future::pending().await }
                    } => {
                        if changed.is_err() {
                            window = None;
                            continue;
                        }
                        let next = window.as_mut().map(|w| *w.borrow_and_update());
                        if let Some(next) = next {
                            match client.call(device, &AppMessage::SetWindow { sub, window: next }).await {
                                Ok(Reply::Done) => {}
                                _ => break,
                            }
                        }
                    }
                    _ = rests.changed() => {
                        if *rests.borrow_and_update() && !always {
                            break;
                        }
                    }
                    _ = nudge.changed() => keep_at = Instant::now(),
                    () = tokio::time::sleep_until(keep_at) => {
                        match client.call(device, &AppMessage::Keep { subs: vec![sub] }).await {
                            Ok(Reply::Kept { unknown }) if unknown.is_empty() => {
                                if delivered {
                                    unread.reads();
                                }
                            }
                            _ => break,
                        }
                        keep_at = Instant::now() + if client.rests() { KEEP_RESTING } else { KEEP_EVERY };
                    }
                }
            }
        }
        drop(guard);
        if missed {
            unread.missed();
            // The same would only come again: each try asks a little later,
            // and then only when something may be different.
            retry = RETRY_FIRST * 2u32.pow(unread.in_a_row.min(UNREAD_TRIES));
        }
        if missed && unread.gave_up() {
            // What notifies the user mustn't be late once it can be read,
            // and a chat that is there but for an update goes on.
            let again = match (always || shown, client.rests()) {
                (false, _) => UNREAD_AGAIN,
                (true, true) => RETRY_RESTING,
                (true, false) => RETRY_MAX,
            };
            tokio::select! {
                () = tokio::time::sleep(again) => {}
                () = client.other_version(device) => {}
                _ = nudge.changed() => {}
                // Other rows, maybe without the one that can't be read.
                changed = async {
                    match &mut window { Some(w) => w.changed().await, None => std::future::pending().await }
                } => if changed.is_err() {
                    window = None;
                },
            }
            retry = RETRY_FIRST;
            continue;
        }
        let slowest = if client.rests() {
            RETRY_RESTING
        } else {
            RETRY_MAX
        };
        tokio::select! {
            () = tokio::time::sleep(retry) => retry = (retry * 2).min(slowest),
            _ = nudge.changed() => retry = RETRY_FIRST,
        }
    }
}

/// How long this device waits for the answer to `message`.
fn deadline(message: &AppMessage) -> Duration {
    match message {
        // A relayed sign-in waits for the CLI's answer (up to 20 s there),
        // and can't be retried once used: never give up before the peer.
        AppMessage::Action {
            action: Action::LoginCallback { .. },
        } => CALLBACK_DEADLINE,
        // It waits there for the CLI's own sign-out, and says when that
        // failed.
        AppMessage::Action {
            action: Action::RemoveAgent { .. },
        } => crate::logins::SIGN_OUT_WITHIN + CALL_DEADLINE,
        // It searches there once before it keeps the service. Giving up
        // earlier would report a failure for one that is kept after all.
        AppMessage::Action {
            action: Action::SetWebSearch { .. },
        } => aitvaras_tools::search::SEARCH_WITHIN + CALL_DEADLINE,
        // It asks the server first whether it takes a key.
        AppMessage::Action {
            action: Action::AddMcpKey { .. },
        } => aitvaras_tools::ASK_WITHIN + CALL_DEADLINE,
        // It looks at every file, or deletes each.
        AppMessage::Action {
            action: Action::ProjectCacheSize { .. } | Action::ClearProjectCaches { .. },
        } => CACHES_DEADLINE,
        // It may have to stop the chat first.
        AppMessage::Action {
            action: Action::DeleteChat {
                confirmed: Some(_), ..
            },
        } => aitvaras_chat::STOPS_WITHIN + CALL_DEADLINE,
        // Git there may still be busy with a commit's or a push's hooks.
        AppMessage::Action {
            action:
                Action::Changes {
                    action:
                        ChangesAction::Show { .. }
                        | ChangesAction::Diff { .. }
                        | ChangesAction::PullRequest { .. },
                },
        } => super::changes::READ_DEADLINE,
        // A small model answers there, maybe after others.
        AppMessage::Action {
            action: Action::Explain { .. },
        } => aitvaras_chat::reviewer::explain::TIMEOUT + CALL_DEADLINE,
        // A Move answers once it's done or gave up: its check, packing
        // and offer, then up to its own timeout for the transfer. The
        // margin covers the steps before the timeout starts, so a Move
        // still under way there isn't reported as failed here.
        AppMessage::Action {
            action: Action::MoveChat { .. },
        } => crate::core::MOVE_TIMEOUT + MOVE_MARGIN,
        // The check is a round trip to the target, which fingerprints
        // its folder.
        AppMessage::Action {
            action: Action::PreviewMove { .. },
        } => MOVE_MARGIN,
        AppMessage::Action {
            action: Action::SendMessageWithAttachments { .. } | Action::StartChatWithOptions { .. },
        } => super::attachments::TRANSFER_TIMEOUT + CALL_DEADLINE,
        AppMessage::Action {
            action:
                Action::ReviewProposalServer { .. }
                | Action::EnterServerKey { .. }
                | Action::DeclineProposalServer { .. },
        } => Duration::from_secs(75),
        _ => CALL_DEADLINE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #744: an update of the other device is worth another try, and nothing
    /// else about it is.
    #[tokio::test]
    async fn only_another_version_of_that_device_ends_the_wait() {
        let row = |id: &str, version: Option<&str>, online: bool| DeviceRow {
            id: id.into(),
            app_version: version.map(Into::into),
            link: if online {
                DeviceLink::Online
            } else {
                DeviceLink::Offline
            },
            name: id.into(),
            has_screen: None,
            newer: false,
            syncs_through: None,
            may_use: None,
            agents_reported: 0,
            unread: false,
            unread_chats: Vec::new(),
        };
        let rows = watch::channel(vec![row("a", Some("1"), true), row("b", Some("1"), true)]).0;
        let mut waits = std::pin::pin!(other_version(rows.subscribe(), "a"));
        let mut still = async || {
            tokio::select! {
                biased;
                () = &mut waits => false,
                () = tokio::task::yield_now() => true,
            }
        };
        assert!(still().await);
        rows.send_replace(vec![row("a", Some("1"), false), row("b", Some("2"), true)]);
        assert!(still().await, "another device, or only its connection");
        rows.send_replace(vec![row("a", None, false)]);
        assert!(still().await, "not known now");
        rows.send_replace(vec![row("a", Some("2"), true)]);
        assert!(!still().await);
    }

    /// The CLI's sign-out there may use all its time, and its failure still
    /// has to arrive.
    #[test]
    fn removing_an_agent_outwaits_its_sign_out() {
        let remove = AppMessage::Action {
            action: Action::RemoveAgent {
                account: "claude".into(),
            },
        };
        assert!(deadline(&remove) > crate::logins::SIGN_OUT_WITHIN + Duration::from_secs(5));
    }

    /// A commit's or a push's hooks may run for long. Meanwhile the device
    /// is busy, not offline.
    #[test]
    fn reading_changes_outwaits_a_busy_repository() {
        let show = AppMessage::Action {
            action: Action::Changes {
                action: ChangesAction::Show { chat: "a".into() },
            },
        };
        let there = crate::remote::changes::READ_WITHIN;
        assert!(deadline(&show) > there + Duration::from_secs(5));
    }

    /// A slow service is kept there, so it mustn't be reported as failed
    /// here.
    #[test]
    fn setting_up_web_search_outwaits_its_trial() {
        let set = AppMessage::Action {
            action: Action::SetWebSearch {
                input: crate::WebSearchInput {
                    kind: crate::SearchServiceKind::Searxng,
                    address: "http://127.0.0.1:8888".into(),
                    key: String::new(),
                },
            },
        };
        let trial = aitvaras_tools::search::SEARCH_WITHIN;
        assert!(deadline(&set) > trial + Duration::from_secs(5));
    }

    #[test]
    fn only_a_get_with_a_state_is_relayed() {
        assert_eq!(
            parse_request_line(b"GET /callback?code=a&state=b HTTP/1.1\r\nHost: x\r\n\r\n"),
            Some("/callback?code=a&state=b".into())
        );
        for bad in [
            &b"POST /callback?state=b HTTP/1.1\r\n"[..],
            b"GET /favicon.ico HTTP/1.1\r\n",
            b"GET http://evil.example/?state=b HTTP/1.1\r\n",
            b"GET /a?state=b HTTP/1.1 extra\r\n",
            b"GET /a?state=b SMTP\r\n",
            b"GET /a?state=b HTTP/1.1",
        ] {
            assert_eq!(
                parse_request_line(bad),
                None,
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
    }

    #[test]
    fn page_text_is_escaped() {
        assert_eq!(
            html_escape("<a href=\"x\">&"),
            "&lt;a href=&quot;x&quot;&gt;&amp;"
        );
    }
}
