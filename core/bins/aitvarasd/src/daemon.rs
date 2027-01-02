//! The service: the core without a UI (chats, policy, sign-ins, the
//! screens paired apps subscribe to), the mesh listener, the local control
//! socket and the update check. Logs go to stderr, which systemd puts in the
//! journal; they name devices, versions and outcomes, never message or
//! chat content.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use aitvaras_contain::caught;
use aitvaras_mesh::{DeviceId, DeviceIdentity, FileSecretStore, MeshError, QuicConfig, QuicMesh};
use aitvaras_model::NoNotifier;
use aitvaras_peer::{PeerHost, StatusReport};
use aitvaras_store::backup::{MigrateError, MigrationOutcome, migrate_with_backup};
use aitvaras_store::{SCHEMA_VERSION, StoreError};
use aitvaras_viewmodels::{Core, CoreConfig, DeviceRole, GatewayHelper, GroupState, MeshSetup};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::sync::mpsc;

use crate::install;
use crate::probe;
use crate::state::{Lock, Peers, StateDir};
use crate::update::{self, Feed, UpdateKey};
use crate::updater::{AddPiTool, RESTART_EXIT_CODE, Restart, UpdateTool, Updater};

/// First update check after start, then every [`CHECK_EVERY`].
const FIRST_CHECK: Duration = Duration::from_secs(60);
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// How often an update that waits for the chats to finish looks again.
const IDLE_EVERY: Duration = Duration::from_secs(15);
/// How often pins are compared with the saved file.
const SAVE_PEERS_EVERY: Duration = Duration::from_secs(1);
/// After a migration that failed.
pub const MIGRATE_AGAIN: Duration = Duration::from_secs(60 * 60);
/// After the control socket couldn't take a connection.
const ACCEPT_AGAIN: Duration = Duration::from_secs(1);

#[derive(Debug, Clone)]
pub struct Options {
    pub state_dir: PathBuf,
    /// Overrides the saved port for this run.
    pub port: Option<u16>,
    /// Listens only on this address ("Reachable on", D9); all networks
    /// when unset.
    pub listen: Option<std::net::IpAddr>,
    pub exe: PathBuf,
    pub key: Option<UpdateKey>,
    pub feed: Feed,
    /// How long it waits after a migration that failed.
    pub migrate_again: Duration,
    /// Run the background update check (off in tests).
    pub check_updates: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum DaemonError {
    #[error("state directory: {0}")]
    State(#[from] std::io::Error),
    #[error("database: {0}")]
    Store(#[from] StoreError),
    #[error("database: {0}")]
    Migrate(#[from] MigrateError),
    #[error("mesh: {0}")]
    Mesh(#[from] MeshError),
    #[error("core: {0}")]
    Core(String),
    #[error("aitvarasd is already running for this state directory")]
    AlreadyRunning,
}

/// Exit code that keeps systemd from starting the server again
/// (`RestartPreventExitStatus` in the unit): a person has to look first.
pub const NEEDS_A_PERSON_EXIT_CODE: u8 = 78;

impl DaemonError {
    /// systemd tries again after every other failure: it may pass, as with a
    /// full disk, or a newer version may fix it.
    pub fn code(&self) -> u8 {
        match self {
            // Another try would start from a half-updated database.
            DaemonError::Migrate(MigrateError::NotRestored { .. }) => NEEDS_A_PERSON_EXIT_CODE,
            _ => 1,
        }
    }
}

/// How the service ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Stopped,
    /// A new binary is in place; systemd starts it.
    Restart,
}

impl Exit {
    pub fn code(self) -> u8 {
        match self {
            Exit::Stopped => 0,
            Exit::Restart => RESTART_EXIT_CODE,
        }
    }
}

#[derive(Debug)]
struct Host {
    updater: Arc<Updater>,
}

impl PeerHost for Host {
    fn app_version(&self) -> String {
        crate::VERSION.to_owned()
    }

    fn status(&self) -> StatusReport {
        StatusReport {
            name: host_name(),
            app_version: self.app_version(),
            schema_version: SCHEMA_VERSION,
            tools: probe::probe_here(),
            update: self.updater.status(),
            ..StatusReport::default()
        }
    }
}

pub async fn run(options: Options, root: &std::path::Path) -> Result<Exit, DaemonError> {
    let state = StateDir::open(&options.state_dir)?;
    // Before anything else: a second instance must not clean update files,
    // close cards or migrate under the running one. Released on exit.
    let Some(lock) = Lock::take(&state.lock_file())? else {
        return Err(DaemonError::AlreadyRunning);
    };
    let removed = update::clean_leftovers(&options.exe);
    if removed > 0 {
        tracing::warn!(files = removed, "removed files of an interrupted update");
    }

    match migrate_with_backup(&state.database(), &state.backups()) {
        Ok(MigrationOutcome::UpToDate) => {}
        Ok(MigrationOutcome::Migrated { from, to, backup }) => {
            tracing::info!(from, to, backup = %backup.display(), "database migrated after a backup");
        }
        Err(e) => {
            match &e {
                MigrateError::Newer { .. } => {
                    tracing::error!(error = %e, "the database is from a newer aitvarasd; left untouched");
                }
                MigrateError::Unreadable(_) | MigrateError::Backup { .. } => {
                    tracing::error!(error = %e, "the database was not migrated; nothing was changed");
                }
                MigrateError::Restored { .. } => {
                    tracing::error!(error = %e, "migration failed; the database was restored from its backup");
                }
                MigrateError::NotRestored { backup, .. } => {
                    tracing::error!(error = %e, backup = %backup.display(), "migration failed and the database could not be restored");
                }
            }
            if let MigrateError::Restored {
                earlier: Some(earlier),
                ..
            }
            | MigrateError::NotRestored {
                earlier: Some(earlier),
                ..
            } = &e
            {
                tracing::error!(
                    backup = %earlier.display(),
                    "an earlier try couldn't restore the database; if changes are missing, they may \
                     be in this older backup, which is kept as well"
                );
            }
            // Each try copies the whole database, and the same version hardly
            // ever gets further.
            if matches!(
                e,
                MigrateError::Backup { .. }
                    | MigrateError::Restored { .. }
                    | MigrateError::NotRestored { .. }
            ) {
                let wait = async {
                    if matches!(e, MigrateError::NotRestored { .. }) {
                        let db = state.database();
                        tracing::error!(
                            database = %db.display(),
                            "ending in an hour and staying off. To get the data back, now or later: move \
                             the database and the files next to it that end in -wal, -shm and -journal \
                             away, copy the backup to the database's place, then restart aitvarasd"
                        );
                    } else {
                        tracing::error!("ending in an hour; restart aitvarasd to try again now");
                    }
                    tokio::time::sleep(options.migrate_again).await;
                };
                tokio::select! {
                    // First, so that it listens before the log says so.
                    biased;
                    () = shutdown_signal() => return Ok(Exit::Stopped),
                    () = wait => {}
                }
            }
            return Err(e.into());
        }
    }
    let kind = install::detect(&options.exe, root);
    let (restart_tx, mut restart_rx) = mpsc::channel(1);
    let updater = Updater::new(
        kind,
        options.key.clone(),
        options.feed.clone(),
        options.exe.clone(),
        restart_tx,
    );
    // The same core as the apps, without a UI (D5): chats, policy, logins.
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut config = CoreConfig::new(state.database());
    config.workspace = home.as_ref().map(|h| h.join("Aitvaras").join("Projects"));
    config.home = home;
    let secrets = Arc::new(FileSecretStore::new(state.secrets()));
    config.mcp_secrets = Some(Arc::new(aitvaras_viewmodels::proposals::StoredMcpSecrets(
        secrets.clone(),
    )));
    // This binary is the helper too, so an update replaces both at once.
    config.gateway_helper = Some(GatewayHelper {
        program: options.exe.clone(),
        args: vec!["mcp".into()],
    });
    // Local models need Pi, so without it there is nothing to find.
    if aitvaras_viewmodels::ships_pi() {
        config.ollama = Some(aitvaras_viewmodels::OLLAMA_ADDRESS.to_owned());
    }
    let core = Core::open(config, Arc::new(NoNotifier))
        .await
        .map_err(|e| DaemonError::Core(e.to_string()))?;
    let update_tool = UpdateTool::new(updater.clone());
    core.register_tool(update_tool.clone());

    let identity = core
        .device_identity(secrets, &state.peers_file())
        .await
        .map_err(|e| DaemonError::Core(e.to_string()))?;
    let me = identity.id();
    let peers = state.load_peers();
    let trust = peers.trust();
    let saved_port = state.saved_port();
    let chosen_port = core
        .chosen_port()
        .map_err(|e| DaemonError::Core(e.to_string()))?
        .filter(|port| options.port.is_none() && is_free(options.listen, *port));
    let port = options.port.or(chosen_port).or(saved_port).unwrap_or(0);
    let (mesh, inbox) = start_mesh(
        identity,
        trust,
        options.listen,
        port,
        options.port.is_some(),
    )
    .await?;
    let bound = mesh.local_addr()?;
    if options.port.is_none() && chosen_port.is_none() && saved_port != Some(bound.port()) {
        state.save_port(bound.port())?;
    }
    for (id, addrs) in &peers.addrs {
        if let Some(id) = DeviceId::from_hex(id) {
            mesh.set_peer_addrs(id, addrs.clone());
        }
    }
    tracing::info!(
        version = crate::VERSION,
        device = %me,
        port = bound.port(),
        paired = peers.pinned.len(),
        install = ?kind,
        "aitvarasd started"
    );
    for tool in probe::probe_here() {
        match (&tool.found, &tool.install) {
            (true, _) => tracing::info!(cli = %tool.name, "found"),
            (false, Some(cmd)) => {
                tracing::warn!(cli = %tool.name, install = %cmd, docs = %tool.docs, "missing");
            }
            (false, None) => tracing::warn!(cli = %tool.name, docs = %tool.docs, "missing"),
        }
    }
    let host = Arc::new(Host {
        updater: updater.clone(),
    });
    core.attach_mesh(MeshSetup {
        network: Arc::new(mesh.clone()),
        inbox,
        peers_file: state.peers_file(),
        info: host.clone(),
        // No screen here: it can start a pairing and remove devices, never
        // approve one (D9).
        role: DeviceRole::Server,
        serve_screens: true,
    })
    .map_err(|e| DaemonError::Core(e.to_string()))?;
    if peers.pinned.is_empty() {
        // First start (features/devices-and-sync.md): a window right away.
        tracing::info!("no device paired yet; later windows: `aitvarasd pair`");
        if let Err(e) = open_pairing(&mesh, &core, false).await {
            tracing::warn!(error = %e, "can't open a pairing window");
        }
    }
    let control = start_control(&state, mesh.clone(), host.clone(), core.clone()).await?;

    let mut save_tick = tokio::time::interval(SAVE_PEERS_EVERY);
    let mut check_at = tokio::time::Instant::now() + FIRST_CHECK;
    let looking = Arc::new(tokio::sync::Mutex::new(()));
    let mut when_idle: Option<tokio::time::Interval> = None;
    let can_check = options.check_updates && options.key.is_some();
    // Made once: a listener made anew each pass would miss a signal that
    // arrives while a pass is busy saving.
    let shutdown = shutdown_signal();
    tokio::pin!(shutdown);
    let exit = loop {
        tokio::select! {
            _ = save_tick.tick() => {
                // An error inside is in the log; the next tick tries again.
                let _ = caught(save_peers(&state, &mesh, &core)).await;
            }
            _ = tokio::time::sleep_until(check_at), if can_check => {
                check_at = tokio::time::Instant::now() + CHECK_EVERY;
                let (updater, core) = (updater.clone(), core.clone());
                let tool = update_tool.clone();
                let looking = looking.clone();
                tokio::spawn(async move {
                    // One may still wait for the chats to finish.
                    if let Ok(_one) = looking.try_lock() {
                        look_for_update(&updater, &core, tool).await;
                    }
                });
            }
            Some(restart) = restart_rx.recv() => match restart {
                Restart::Now => break Exit::Restart,
                Restart::WhenIdle => when_idle = Some(tokio::time::interval(IDLE_EVERY)),
            },
            () = tick(&mut when_idle) => {
                // Unreadable: a later look decides.
                if core.idle().unwrap_or(false) {
                    break Exit::Restart;
                }
            }
            _ = &mut shutdown => break Exit::Stopped,
        }
    };
    save_peers(&state, &mesh, &core).await;
    control.abort();
    let _ = std::fs::remove_file(state.control_socket());
    // Let replies in flight (the update's card answer) reach the device
    // before the core's shutdown closes the mesh.
    tokio::time::sleep(Duration::from_millis(200)).await;
    core.shutdown().await;
    mesh.close().await;
    // Again, for a device that was let in or removed since.
    save_peers(&state, &mesh, &core).await;
    tracing::info!(?exit, "aitvarasd stopped");
    drop(lock);
    Ok(exit)
}

/// One round of the background check, as the user set it for this device
/// (D32): nothing, a look at the signed feed, or also the install. The new
/// version starts once no chat is working.
pub async fn look_for_update(updater: &Arc<Updater>, core: &Core, tool: Arc<UpdateTool>) {
    let wishes = match core.update_wishes() {
        Ok(wishes) => wishes,
        Err(e) => {
            tracing::warn!(error = %e, "can't read the update settings");
            return;
        }
    };
    if !wishes.check {
        return;
    }
    let found = match updater.check().await {
        Ok(Some(release)) => release,
        Ok(None) => {
            tracing::debug!("up to date");
            // A newer release would bring its own Pi, and need the room.
            // While a chat works, it waits for the next check.
            if wishes.automatic && updater.wants_pi() && core.idle().unwrap_or(false) {
                match core
                    .update_on_its_own(AddPiTool::new(updater.clone()))
                    .await
                {
                    Ok(added) => {
                        tracing::info!(added, "the Pi this version ships with was missing")
                    }
                    Err(e) => tracing::warn!(error = %e, "Pi is missing and couldn't be added"),
                }
            }
            return;
        }
        Err(e) => {
            tracing::warn!(error = %e, "update check failed");
            return;
        }
    };
    tracing::info!(version = %found.version, "update available");
    // A package or container is updated outside Aitvaras: its page says how.
    if !wishes.automatic || !updater.installs_itself() {
        return;
    }
    // Installed only while no chat works, and the restart follows at once:
    // chats never run with the new version's helper beside the old one.
    while !core.idle().unwrap_or(false) {
        tokio::time::sleep(IDLE_EVERY).await;
    }
    if let Err(e) = core.update_on_its_own(tool).await {
        tracing::warn!(error = %e, "the update didn't install");
    }
}

/// The next tick, or never while there's nothing to wait for.
async fn tick(interval: &mut Option<tokio::time::Interval>) {
    match interval {
        Some(interval) => {
            interval.tick().await;
        }
        None => std::future::pending().await,
    }
}

/// Whether the service can listen on `port`: one that's taken must not keep
/// it from starting.
fn is_free(listen: Option<std::net::IpAddr>, port: u16) -> bool {
    let free = |ip| aitvaras_mesh::is_port_free(SocketAddr::new(ip, port));
    match listen {
        Some(ip) => free(ip),
        None => free([0u16; 8].into()) || free([0u8; 4].into()),
    }
}

async fn start_mesh(
    identity: DeviceIdentity,
    trust: aitvaras_mesh::TrustStore,
    listen: Option<std::net::IpAddr>,
    port: u16,
    fixed_port: bool,
) -> Result<(QuicMesh, mpsc::Receiver<aitvaras_mesh::Incoming>), MeshError> {
    // Every network by default (D9); IPv4 only where IPv6 is off.
    let v6 = SocketAddr::from(([0u16; 8], port));
    let bind = if let Some(ip) = listen {
        SocketAddr::new(ip, port)
    } else if aitvaras_mesh::is_port_free(v6) {
        v6
    } else {
        SocketAddr::from(([0u8; 4], port))
    };
    // Bind now, but let attach_mesh restore waiting and removed keys
    // before the first handshake. A refusal ends a device's wait.
    let config = QuicConfig {
        fixed_port,
        ..QuicConfig::on_demand(bind)
    };
    QuicMesh::start(identity, trust, config).await
}

/// Saves the paired devices when the file holds other ones. The core writes
/// the file too, so it's the file that is compared: an outdated write that
/// landed last is put right. During a change of keys, which empties the file
/// before the old pairings are gone from memory (D11), nothing is saved.
async fn save_peers(state: &StateDir, mesh: &QuicMesh, core: &Core) {
    let Ok(_settled) = tokio::time::timeout(SAVE_PEERS_EVERY, core.pairing_settled()).await else {
        return;
    };
    let on_file = state.load_peers();
    let current = Peers::from_trust(mesh.trust(), on_file.addrs.clone());
    if current.pinned == on_file.pinned {
        return;
    }
    match state.save_peers(&current) {
        Ok(()) if current.pinned.len() > on_file.pinned.len() => {
            tracing::info!(paired = current.pinned.len(), "device paired");
        }
        Ok(()) => {}
        Err(e) => tracing::error!(error = %e, "can't save paired devices"),
    }
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = term.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

/// A request on the control socket (one JSON line), from `aitvarasd pair`
/// and friends run by the same Linux user.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "camelCase")]
pub enum Control {
    Pair {
        /// Give this device a new key first, even if it wasn't removed.
        #[serde(default)]
        new_key: bool,
    },
    Status,
    Unpair {
        device: String,
    },
    /// "May use this device" (D35), said by the user at this one.
    Allow {
        device: String,
    },
    /// The files the user's devices sent here, and those that wait here (D51).
    Files,
    DeleteFile {
        id: String,
    },
    /// Stop waiting for the user's OK, on this device only.
    StopWaiting,
    /// The agents set up here and their accounts.
    Accounts,
    /// Signs an account in. The connection stays open: prompts one way,
    /// pasted codes the other ([`crate::accounts`]).
    Login {
        agent: aitvaras_viewmodels::ChatAgent,
        which: crate::accounts::Which,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "camelCase")]
pub enum ControlReply {
    Pairing {
        link: String,
        seconds: u64,
        /// This device has a new key: it needs the user's OK again.
        #[serde(default)]
        new_key: bool,
    },
    Status {
        device: String,
        port: u16,
        paired: Vec<String>,
        /// Devices that wait for the user's OK on one with a screen.
        #[serde(default)]
        waiting: Vec<WaitingHere>,
        /// Names of the devices where the user has to let this one in.
        #[serde(default)]
        waits_for: Vec<String>,
        report: Box<StatusReport>,
    },
    Unpaired,
    Allowed,
    Files {
        files: Vec<aitvaras_viewmodels::device_files::FileHere>,
    },
    FileDeleted,
    StoppedWaiting,
    Accounts {
        accounts: Vec<crate::accounts::AccountHere>,
    },
    Login {
        prompt: crate::accounts::Prompt,
    },
    /// The pasted code wasn't taken; the sign-in goes on.
    NotTaken {
        message: String,
    },
    SignedIn {
        account: String,
    },
    Error {
        message: String,
    },
}

/// A device that waits, as `aitvarasd status` shows it.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitingHere {
    pub id: String,
    pub name: String,
    /// The code the device and the approval show.
    pub code: String,
}

/// The socket is in the 0700 state directory and itself 0600, so only the
/// service's own user reaches it.
async fn start_control(
    state: &StateDir,
    mesh: QuicMesh,
    host: Arc<Host>,
    core: Arc<Core>,
) -> Result<tokio::task::JoinHandle<()>, DaemonError> {
    let path = state.control_socket();
    let _ = std::fs::remove_file(&path);
    let listener = tokio::net::UnixListener::bind(&path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(tokio::spawn(async move {
        loop {
            let stream = match listener.accept().await {
                Ok((stream, _)) => stream,
                Err(e) => {
                    // It may pass, as with too many open files.
                    tracing::warn!(error = %e, "can't answer the command line now");
                    tokio::time::sleep(ACCEPT_AGAIN).await;
                    continue;
                }
            };
            let mesh = mesh.clone();
            let host = host.clone();
            let core = core.clone();
            tokio::spawn(async move {
                let (read, mut write) = stream.into_split();
                let mut line = String::new();
                let mut reader = BufReader::new(read.take(4096));
                if reader.read_line(&mut line).await.is_err() {
                    return;
                }
                let reply = match serde_json::from_str::<Control>(&line) {
                    Ok(Control::Login { agent, which }) => {
                        let login = crate::accounts::serve(&core, agent, which, reader, &mut write);
                        let Err(error) = caught(login).await else {
                            return;
                        };
                        ControlReply::Error {
                            message: error.to_string(),
                        }
                    }
                    Ok(command) => contained(control(command, &mesh, &host, &core)).await,
                    Err(_) => ControlReply::Error {
                        message: "unknown command".into(),
                    },
                };
                crate::accounts::send(&mut write, &reply).await;
            });
        }
    }))
}

/// The answer, or one that says that something went wrong inside.
async fn contained(answer: impl Future<Output = ControlReply>) -> ControlReply {
    caught(answer)
        .await
        .unwrap_or_else(|error| ControlReply::Error {
            message: error.to_string(),
        })
}

async fn control(command: Control, mesh: &QuicMesh, host: &Host, core: &Core) -> ControlReply {
    match command {
        Control::Pair { new_key } => match open_pairing(mesh, core, new_key).await {
            Ok((link, new_key)) => ControlReply::Pairing {
                link,
                seconds: aitvaras_mesh::PAIRING_WINDOW.as_secs(),
                new_key,
            },
            Err(message) => ControlReply::Error { message },
        },
        Control::Status => ControlReply::Status {
            device: mesh_id(mesh),
            port: mesh.local_addr().map(|a| a.port()).unwrap_or(0),
            paired: {
                let mut p: Vec<String> =
                    mesh.trust().pinned().iter().map(DeviceId::to_hex).collect();
                p.sort();
                p
            },
            waiting: core
                .waiting_devices()
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|w| WaitingHere {
                    id: w.id,
                    name: w.name,
                    code: w.code,
                })
                .collect(),
            waits_for: match core.group_state().await {
                Ok(GroupState::Waiting { on, .. }) => on,
                _ => Vec::new(),
            },
            report: Box::new(host.status()),
        },
        Control::Unpair { device } => match DeviceId::from_hex(&device) {
            Some(id) if mesh.trust().is_pinned(&id) || waits(core, &id).await => {
                if let Err(error) = core.unpair(&device).await {
                    return ControlReply::Error {
                        message: error.to_string(),
                    };
                }
                tracing::info!(device = %id, "device unpaired");
                ControlReply::Unpaired
            }
            _ => ControlReply::Error {
                message: "no paired device with that id".into(),
            },
        },
        Control::Allow { device } => match core.set_device_access(&device, true, None).await {
            Ok(()) => ControlReply::Allowed,
            Err(error) => ControlReply::Error {
                message: error.to_string(),
            },
        },
        Control::Files => match core.list_files().await {
            Ok(files) => ControlReply::Files { files },
            Err(error) => ControlReply::Error {
                message: error.to_string(),
            },
        },
        Control::DeleteFile { id } => match core.delete_file_here(&id).await {
            Ok(()) => ControlReply::FileDeleted,
            Err(error) => ControlReply::Error {
                message: error.to_string(),
            },
        },
        Control::Accounts => crate::accounts::list(core).await,
        // Answered where the connection is.
        Control::Login { .. } => ControlReply::Error {
            message: "unknown command".into(),
        },
        Control::StopWaiting => match core.stop_waiting().await {
            Ok(()) => {
                tracing::info!("stopped waiting for an OK");
                ControlReply::StoppedWaiting
            }
            Err(error) => ControlReply::Error {
                message: error.to_string(),
            },
        },
    }
}

/// Whether the device waits here for the user's OK.
async fn waits(core: &Core, id: &DeviceId) -> bool {
    let id = id.to_hex();
    core.waiting_devices()
        .await
        .is_ok_and(|waiting| waiting.iter().any(|w| w.id == id))
}

/// Opens the pairing window (ten minutes, one use) and, as D9 says, prints
/// its link and QR code in the log. A removed device gets a new key first
/// (D11). Returns the link and whether the key is new.
async fn open_pairing(
    mesh: &QuicMesh,
    core: &Core,
    new_key: bool,
) -> Result<(String, bool), String> {
    let new_key = core
        .prepare_pairing(new_key)
        .await
        .map_err(|e| e.to_string())?;
    if new_key {
        tracing::info!(device = %mesh_id(mesh), "new device key; pair this device again from a device with a screen, and approve it on another one if you have more");
    }
    let addrs = mesh.reachable_addrs().map_err(|e| e.to_string())?;
    let link = mesh.open_pairing(addrs).encode();
    tracing::info!(link = %link, "pairing window open for ten minutes, one use");
    tracing::info!("\n{}", crate::qr::render(&link));
    Ok((link, new_key))
}

fn mesh_id(mesh: &QuicMesh) -> String {
    use aitvaras_mesh::Mesh;
    mesh.local_id().to_hex()
}

/// The machine's name for the Devices page; "Server" when it can't be read.
pub fn host_name() -> String {
    ["/proc/sys/kernel/hostname", "/etc/hostname"]
        .iter()
        .find_map(|path| {
            let name = std::fs::read_to_string(path).ok()?;
            let name = name.trim();
            (!name.is_empty()).then(|| name.chars().take(64).collect())
        })
        .unwrap_or_else(|| "Server".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The command line hears that it failed and where, never the text of
    /// the panic.
    #[tokio::test]
    async fn a_command_that_panics_is_answered() {
        let reply = contained(async { panic!("the name of an account") }).await;
        let ControlReply::Error { message } = reply else {
            panic!("no error");
        };
        assert!(message.starts_with("Something went wrong"), "{message}");
        assert!(!message.contains("account"), "{message}");
    }

    /// The units restart the server after every failure, except where a
    /// person has to look first.
    #[test]
    fn the_units_never_give_up_except_on_a_database_that_was_not_restored() {
        let broken = || StoreError::from(rusqlite::Error::InvalidQuery);
        let lost = DaemonError::Migrate(MigrateError::NotRestored {
            error: broken(),
            restore: std::io::Error::other("full"),
            backup: "backup".into(),
            earlier: None,
        });
        let restored = DaemonError::Migrate(MigrateError::Restored {
            error: broken(),
            backup: "backup".into(),
            earlier: None,
        });
        assert_eq!(lost.code(), NEEDS_A_PERSON_EXIT_CODE);
        assert_eq!(restored.code(), 1);
        for unit in [
            include_str!("../../../../deploy/systemd/aitvarasd.service"),
            include_str!("../../../../deploy/deb/aitvarasd.service"),
        ] {
            for line in [
                "StartLimitIntervalSec=0",
                "Restart=on-failure",
                &format!("RestartPreventExitStatus={NEEDS_A_PERSON_EXIT_CODE}"),
            ] {
                assert!(unit.lines().any(|l| l == line), "{line} is missing");
            }
        }
    }

    /// Nothing would reach the server over IPv4 there (#416).
    #[tokio::test]
    async fn a_port_held_for_ipv4_is_not_used() {
        let held = std::net::UdpSocket::bind(("0.0.0.0", 0)).expect("bind");
        let port = held.local_addr().expect("addr").port();
        let start = async || {
            let identity = DeviceIdentity::generate().expect("key");
            start_mesh(identity, aitvaras_mesh::TrustStore::new(), None, port, true).await
        };
        assert!(!is_free(None, port));
        assert!(start().await.is_err());
        drop(held);
        assert!(is_free(None, port));
        let (mesh, _inbox) = start().await.expect("free now");
        mesh.close().await;
    }

    /// An early handshake would tell a waiting device it was turned down
    /// before the core could restore its key from the database.
    #[tokio::test]
    async fn a_restarting_server_does_not_answer_before_trust_is_restored() {
        let identity = DeviceIdentity::generate().expect("key");
        let (mesh, _inbox) = start_mesh(
            identity,
            aitvaras_mesh::TrustStore::new(),
            Some(std::net::Ipv4Addr::LOCALHOST.into()),
            0,
            false,
        )
        .await
        .expect("mesh");
        assert!(!mesh.is_listening());
        mesh.close().await;
    }

    /// During a change of keys the file is emptied before the old pairings
    /// leave memory (D11). A save in between would put them back on file
    /// under the new key, so none runs while the pairing lock is held.
    #[tokio::test(flavor = "multi_thread")]
    async fn no_save_while_a_change_of_keys_holds_the_pairing_lock() {
        let dir = tempfile::tempdir().expect("dir");
        let state = StateDir::open(dir.path()).expect("state");
        // No agent CLI and no real home: nothing outside the temp folder.
        let mut config = CoreConfig::new(state.database());
        config.agents = aitvaras_viewmodels::AgentSource::Disabled;
        config.home = Some(dir.path().join("home"));
        let core = Core::open(config, Arc::new(NoNotifier))
            .await
            .expect("core");
        let identity = DeviceIdentity::generate().expect("key");
        let (mesh, _inbox) = start_mesh(identity, aitvaras_mesh::TrustStore::new(), None, 0, false)
            .await
            .expect("mesh");
        let other = DeviceIdentity::generate().expect("key").id();
        mesh.trust().pin(other);
        let held = core.pairing_settled().await;
        save_peers(&state, &mesh, &core).await;
        assert!(
            state.load_peers().pinned.is_empty(),
            "saved during a change of keys"
        );
        drop(held);
        save_peers(&state, &mesh, &core).await;
        assert_eq!(state.load_peers().pinned, vec![other.to_hex()]);
        mesh.close().await;
        core.shutdown().await;
    }
}
