//! Runs llama.cpp's server: one model at a time, in the sandbox, at a port
//! on loopback and with a key that both change with every start.
//!
//! Its router mode isn't used: that starts a further process per model at a
//! port of its own, so the sandbox would have to let it connect to every
//! program on this device.

use std::collections::VecDeque;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, PoisonError, Weak};
use std::time::Duration;

use aitvaras_sandbox::spawn::{Child, ChildOutput, ChildStdin, Command, spawn};
use aitvaras_sandbox::{Network, Policy, wrap};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::sync::{Mutex, OwnedMutexGuard, OwnedRwLockReadGuard, RwLock, watch};
use tokio::time::Instant;

use super::download::{DownloadError, Downloader, Remote};
use super::library::{Library, LibraryError, blocking, create_private};
use super::pin::{EngineFile, EngineRelease, ModelFile, Sha256Hex};
use super::system::System;
use super::unpack::unpack;

/// A model of 20 GB takes a while from a slow disk.
const LOADING: Duration = Duration::from_secs(600);
/// A model nobody asked for this long gives its memory back.
const IDLE: Duration = Duration::from_secs(15 * 60);
/// This many crashes within [`CRASH_WINDOW`], and it isn't started again.
const MAX_CRASHES: usize = 3;
const CRASH_WINDOW: Duration = Duration::from_secs(600);
/// Lines of its messages kept for the user to read, and their length.
const KEPT_LINES: usize = 12;
const KEPT_CHARS: usize = 300;

/// Starts the engine and ends it when this process is gone, however that
/// happened: the script's input is a pipe from here, which closes then. The
/// engine alone would run on, with all its memory. What the shell itself
/// says about that is dropped, or it would hide the engine's last words.
const WATCHED: &str = r#"exec 3<&0 4>&2 2>/dev/null
"$0" "$@" 3<&- </dev/null 2>&4 4>&- &
engine=$!
{ cat <&3 >/dev/null; kill -9 "$engine"; } 4>&- &
exec 3<&- 4>&-
wait "$engine""#;

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("Aitvaras has no engine for this device.")]
    NotHere,
    #[error("The engine isn't installed.")]
    NotInstalled,
    /// Never started then.
    #[error("The installed engine isn't the file Aitvaras knows. Install it again.")]
    WrongFile,
    #[error("This model isn't on this device.")]
    NoModel,
    #[error("The model is in use.")]
    InUse,
    #[error("The engine stopped while it loaded the model: {0}")]
    Stopped(String),
    #[error("The engine was stopped.")]
    Ended,
    #[error("The engine didn't get ready in time.")]
    Slow,
    #[error("The engine crashed several times. Last message: {0}")]
    KeepsCrashing(String),
    /// It answers without its key, or to other devices.
    #[error("The engine doesn't keep others out, so it was stopped.")]
    Open,
    #[error(transparent)]
    Library(#[from] LibraryError),
    #[error(transparent)]
    Download(#[from] DownloadError),
    #[error("The engine can't be started: {0}")]
    Start(String),
}

impl From<io::Error> for EngineError {
    fn from(error: io::Error) -> Self {
        EngineError::Start(error.to_string())
    }
}

/// Whether the engine is on this device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineState {
    /// There is none for this device.
    NotHere,
    NotInstalled,
    /// One that came with an older Aitvaras, which is never started.
    Outdated,
    Installed,
}

#[derive(Clone, Copy, Debug)]
struct Limits {
    loading: Duration,
    idle: Duration,
}

struct Running {
    child: Child,
    /// Open as long as this process lives ([`WATCHED`]).
    _alive: Option<ChildStdin>,
    model: ModelFile,
    address: SocketAddr,
    key: Arc<str>,
    /// Read by each lease; stopping it takes the write side.
    used: Arc<RwLock<()>>,
    last_used: Arc<StdMutex<Instant>>,
    said: Arc<StdMutex<VecDeque<String>>>,
}

impl std::fmt::Debug for Running {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Running")
            .field("model", &self.model.id)
            .field("address", &self.address)
            .finish_non_exhaustive()
    }
}

/// The running engine for one request. It keeps its model until this is
/// dropped.
pub struct Lease {
    pub address: SocketAddr,
    /// Goes to the engine as `Authorization: Bearer …` and nowhere else.
    pub key: Arc<str>,
    pub model: ModelFile,
    last_used: Arc<StdMutex<Instant>>,
    _used: OwnedRwLockReadGuard<()>,
}

impl std::fmt::Debug for Lease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lease")
            .field("model", &self.model.id)
            .field("address", &self.address)
            .finish_non_exhaustive()
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        *lock(&self.last_used) = Instant::now();
    }
}

#[derive(Debug)]
struct Crash {
    at: Instant,
    model: String,
    why: String,
}

#[derive(Debug)]
pub struct Engine {
    /// `archives` has the downloaded release, `run` what is unpacked from it.
    folder: PathBuf,
    /// Never readable for the engine, except its own folder and model.
    private: Vec<PathBuf>,
    release: Option<EngineRelease>,
    downloader: Downloader,
    system: Arc<dyn System>,
    library: Arc<Library>,
    /// Held only for moments, never while a request or a start is waited
    /// for, so that the user can always stop it.
    running: Mutex<Option<Running>>,
    /// Who holds it may start the engine or change its model. A start's
    /// work on the disk holds it to its end, also when the start is given up.
    turn: Arc<Mutex<()>>,
    /// Nothing is started meanwhile, however often it is asked for.
    removing: AtomicBool,
    /// The model a start is for, from the moment it waits.
    wanted: StdMutex<Option<Arc<str>>>,
    /// Counts the stops. A start that began before one gives up.
    stops: watch::Sender<u64>,
    installing: Mutex<()>,
    crashes: StdMutex<Vec<Crash>>,
    limits: Limits,
}

fn lock<T>(mutex: &StdMutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Engine {
    /// `private` are the folders the engine must not read, such as the
    /// user's home and Aitvaras's state.
    pub fn new(
        folder: PathBuf,
        private: Vec<PathBuf>,
        release: Option<EngineRelease>,
        downloader: Downloader,
        system: Arc<dyn System>,
        library: Arc<Library>,
    ) -> Arc<Self> {
        Arc::new(Self {
            folder,
            private,
            release,
            downloader,
            system,
            library,
            running: Default::default(),
            turn: Default::default(),
            removing: Default::default(),
            wanted: Default::default(),
            stops: watch::Sender::new(0),
            installing: Default::default(),
            crashes: Default::default(),
            limits: Limits {
                loading: LOADING,
                idle: IDLE,
            },
        })
    }

    #[cfg(feature = "testing")]
    #[must_use]
    pub fn with_limits(self: Arc<Self>, loading: Duration, idle: Duration) -> Arc<Self> {
        let mut engine = Arc::into_inner(self).expect("not shared yet");
        engine.limits = Limits { loading, idle };
        Arc::new(engine)
    }

    pub fn library(&self) -> &Arc<Library> {
        &self.library
    }

    fn pinned(&self) -> Result<(&EngineRelease, &EngineFile), EngineError> {
        let release = self.release.as_ref().ok_or(EngineError::NotHere)?;
        Ok((release, release.file().ok_or(EngineError::NotHere)?))
    }

    fn archives(&self) -> PathBuf {
        self.folder.join("archives")
    }

    /// Bytes to download, for the user to see before.
    pub fn download_size(&self) -> Option<u64> {
        self.pinned().ok().map(|(_, file)| file.size)
    }

    pub async fn state(&self) -> Result<EngineState, EngineError> {
        let Ok((_, file)) = self.pinned() else {
            return Ok(EngineState::NotHere);
        };
        let (folder, name) = (self.archives(), file.name.clone());
        Ok(blocking(move || {
            if folder.join(name).is_file() {
                return EngineState::Installed;
            }
            // Not one whose download never ended.
            let older = std::fs::read_dir(folder).is_ok_and(|entries| {
                entries
                    .flatten()
                    .any(|entry| !entry.file_name().to_string_lossy().ends_with(".part"))
            });
            if older {
                EngineState::Outdated
            } else {
                EngineState::NotInstalled
            }
        })
        .await?)
    }

    /// Downloads the pinned release and checks it. Also the update to a newer
    /// one: a model that runs goes on until the next start.
    pub async fn install(
        &self,
        done: &watch::Sender<u64>,
        stop: watch::Receiver<bool>,
    ) -> Result<(), EngineError> {
        let (release, file) = self.pinned()?;
        let _one = self.installing.lock().await;
        let folder = self.archives();
        let to = folder.join(&file.name);
        let (at, wanted) = (to.clone(), file.sha256.clone());
        let there = blocking(move || {
            create_private(&folder)?;
            let right = at.is_file() && Sha256Hex::of_file(&at)? == wanted;
            if !right && at.exists() {
                std::fs::remove_file(&at)?;
            }
            Ok::<_, io::Error>(right)
        })
        .await??;
        if !there {
            let remote = Remote {
                url: self.downloader.engine_url(release, &file.name),
                size: file.size,
                sha256: file.sha256.clone(),
            };
            let system = self.system.as_ref();
            self.downloader
                .fetch(&remote, &to, system, done, stop)
                .await?;
        }
        let (folder, name) = (self.archives(), file.name.clone());
        blocking(move || {
            for entry in std::fs::read_dir(folder)?.flatten() {
                if entry.file_name() != name.as_str() {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
            Ok::<_, io::Error>(())
        })
        .await??;
        lock(&self.crashes).clear();
        Ok(())
    }

    /// Stops the engine and deletes it. The models stay.
    pub async fn remove(&self) -> Result<(), EngineError> {
        let _one = self.installing.lock().await;
        let _removing = Removing::new(&self.removing);
        self.stop().await;
        // What a start was doing on the disk has ended by then.
        let turn = self.turn.clone().lock_owned().await;
        let folder = self.folder.clone();
        blocking(move || {
            let _turn = turn;
            remove_folder(&folder)
        })
        .await??;
        Ok(())
    }

    /// Stops the engine at once, with the request it is answering or the
    /// model it is loading.
    pub async fn stop(&self) {
        let mut running = self.running.lock().await;
        self.stops.send_modify(|stops| *stops += 1);
        end(&mut running).await;
    }

    /// Deletes a model that no request is using or waiting for.
    pub async fn delete_model(&self, model: &ModelFile) -> Result<(), EngineError> {
        // Held to the end, so it isn't started meanwhile.
        let mut running = self.running.lock().await;
        if lock(&self.wanted).as_deref() == Some(&*model.id) {
            return Err(EngineError::InUse);
        }
        if let Some(now) = running
            .as_ref()
            .filter(|now| now.model.sha256 == model.sha256)
        {
            let used = now.used.clone();
            let _free = used.try_write().map_err(|_| EngineError::InUse)?;
            end(&mut running).await;
        }
        Ok(self.library.delete(&model.sha256).await?)
    }

    /// The user wants another try after [`EngineError::KeepsCrashing`].
    pub fn forget_crashes(&self) {
        lock(&self.crashes).clear();
    }

    /// The engine with the model `id`, for one request. Starts it if needed;
    /// a request to another model is waited for first.
    pub async fn lease(self: &Arc<Self>, id: &str) -> Result<Lease, EngineError> {
        let mut stops = self.stops.subscribe();
        let before = *stops.borrow_and_update();
        // Asked after the stops: a removal sets this first, then stops.
        if self.removing.load(Ordering::SeqCst) {
            return Err(EngineError::Ended);
        }
        let lease = async {
            let turn = self.turn.clone().lock_owned().await;
            self.lease_in_turn(id, before, turn).await
        };
        tokio::select! {
            biased;
            _ = stops.wait_for(|stops| *stops != before) => Err(EngineError::Ended),
            lease = lease => lease,
        }
    }

    /// Dropping it at any point leaves no start behind.
    async fn lease_in_turn(
        self: &Arc<Self>,
        id: &str,
        before: u64,
        turn: OwnedMutexGuard<()>,
    ) -> Result<Lease, EngineError> {
        let mut running = self.running.lock().await;
        if let Some(now) = running.as_mut()
            && let Some(status) = now.child.try_wait()?
        {
            self.crashed(&now.model.id, last_words(status, &now.said, false));
            end(&mut running).await;
        }
        if let Some(now) = running.as_ref()
            && now.model.id == id
        {
            return now.lease();
        }
        let _wanted = Wanted::new(&self.wanted, id);
        let other = running.as_ref().map(|now| now.used.clone());
        drop(running);

        let model = self.library.ready(id).await?.ok_or(EngineError::NoModel)?;
        self.library.fits(&model).await?;
        self.may_start(id)?;
        if let Some(used) = other {
            // Only who has the turn starts one, so this is still the same or
            // none. It stays unused, because leases need the turn too.
            let _free = used.write().await;
            end(&mut *self.running.lock().await).await;
        }
        let (started, _turn) = match self.start(model, turn).await {
            Ok(started) => started,
            Err(error) => {
                if let EngineError::Stopped(why) = &error {
                    self.crashed(id, why.clone());
                }
                return Err(error);
            }
        };
        let lease = started.lease()?;
        let mut running = self.running.lock().await;
        // Stops change this only with the lock.
        if *self.stops.borrow() != before {
            return Err(EngineError::Ended);
        }
        tokio::spawn(stop_when_idle(
            Arc::downgrade(self),
            started.used.clone(),
            started.last_used.clone(),
            self.limits.idle,
        ));
        *running = Some(started);
        Ok(lease)
    }

    fn crashed(&self, model: &str, why: String) {
        lock(&self.crashes).push(Crash {
            at: Instant::now(),
            model: model.to_owned(),
            why,
        });
    }

    fn may_start(&self, model: &str) -> Result<(), EngineError> {
        let mut crashes = lock(&self.crashes);
        crashes.retain(|crash| crash.at.elapsed() < CRASH_WINDOW);
        let own: Vec<&Crash> = crashes.iter().filter(|c| c.model == model).collect();
        match own.last() {
            Some(last) if own.len() >= MAX_CRASHES => {
                Err(EngineError::KeepsCrashing(last.why.clone()))
            }
            _ => Ok(()),
        }
    }

    async fn start(
        &self,
        model: ModelFile,
        turn: OwnedMutexGuard<()>,
    ) -> Result<(Running, OwnedMutexGuard<()>), EngineError> {
        let (release, file) = self.pinned()?;
        let archive = self.archives().join(&file.name);
        let (wanted, folder) = (file.sha256.clone(), format!("llama-{}", release.version));
        let run = self.folder.join("run");
        let key: Arc<str> = random::<32>()?.into();

        // Checked and unpacked for every start, so nothing that changed on
        // the disk since the download is ever run.
        let (program, temp, turn) = blocking(move || {
            if !archive.is_file() {
                return Err(EngineError::NotInstalled);
            }
            if Sha256Hex::of_file(&archive)? != wanted {
                return Err(EngineError::WrongFile);
            }
            remove_folder(&run)?;
            create_private(&run)?;
            let program = unpack(&archive, &folder, &run.join("engine"))?;
            let temp = run.join("temp");
            create_private(&temp)?;
            Ok((program, temp, turn))
        })
        .await??;

        let port = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
            .local_addr()?
            .port();
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));

        let command = self.command(&model, &program, &temp, port, &key)?;
        let mut child = spawn(&command)?;
        let said = Arc::new(StdMutex::new(VecDeque::new()));
        if let Some(out) = child.stdout.take() {
            tokio::spawn(discard(out));
        }
        if let Some(errors) = child.stderr.take() {
            tokio::spawn(keep_last(errors, said.clone()));
        }
        let mut running = Running {
            _alive: child.stdin.take(),
            child,
            model,
            address,
            key,
            used: Default::default(),
            last_used: Arc::new(StdMutex::new(Instant::now())),
            said,
        };
        let ready = tokio::select! {
            ready = tokio::time::timeout(self.limits.loading, answers(address, &running.key)) => {
                ready.unwrap_or(Err(EngineError::Slow))
            }
            status = running.child.wait() => {
                // Its last lines may still be on their way.
                tokio::time::sleep(Duration::from_millis(50)).await;
                Err(EngineError::Stopped(last_words(status?, &running.said, true)))
            }
        };
        match ready {
            Ok(()) => Ok((running, turn)),
            Err(error) => {
                let _ = running.child.kill().await;
                Err(error)
            }
        }
    }

    fn command(
        &self,
        model: &ModelFile,
        program: &Path,
        temp: &Path,
        port: u16,
        key: &str,
    ) -> Result<Command, EngineError> {
        let text = |path: &Path| path.to_string_lossy().into_owned();
        let mut policy = Policy::new();
        policy.network = Network::Serve { port };
        policy.gpu = true;
        for private in &self.private {
            policy.deny_read(private);
        }
        policy.deny_read(&self.folder);
        let engine = program.parent().unwrap_or(program);
        policy.read_dir(engine);
        policy.read_dir(self.library.folder());
        policy.write_dir(temp);
        let mut args = vec!["-c".to_owned(), WATCHED.to_owned(), text(program)];
        args.extend(arguments(model, &self.library.path(model), port));
        let (program, args) = wrap(&policy, Path::new("/bin/sh"), &args)
            .map_err(|error| EngineError::Start(error.to_string()))?;
        Ok(Command {
            program,
            args,
            cwd: temp.to_owned(),
            env: [
                ("PATH", "/usr/bin:/bin"),
                ("LANG", "C.UTF-8"),
                ("HOME", &text(temp)),
                ("TMPDIR", &text(temp)),
                ("LLAMA_CACHE", &text(temp)),
                ("LLAMA_API_KEY", key),
            ]
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .to_vec(),
            own: aitvaras_sandbox::spawn::Own::Group,
        })
    }
}

/// The engine's arguments. What it can do beyond answering (tools, MCP
/// servers, its web page, files, changing its settings) stays off.
fn arguments(model: &ModelFile, file: &Path, port: u16) -> Vec<String> {
    let (port, context) = (port.to_string(), model.context_tokens.to_string());
    [
        "--model",
        &file.to_string_lossy(),
        "--alias",
        &model.id,
        "--host",
        "127.0.0.1",
        "--port",
        &port,
        "--cors-origins",
        "localhost",
        "--offline",
        "--no-ui",
        "--no-agent",
        "--no-slots",
        "--ctx-size",
        &context,
        // One request at a time, with the whole context.
        "--parallel",
        "1",
        "--log-colors",
        "off",
        // Warnings and errors: never what was asked.
        "--log-verbosity",
        "2",
    ]
    .map(str::to_owned)
    .to_vec()
}

/// Set for as long as the engine is being removed.
struct Removing<'a>(&'a AtomicBool);

impl<'a> Removing<'a> {
    fn new(removing: &'a AtomicBool) -> Self {
        removing.store(true, Ordering::SeqCst);
        Self(removing)
    }
}

impl Drop for Removing<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Names the model a start is for as long as it is on its way.
struct Wanted<'a>(&'a StdMutex<Option<Arc<str>>>, Arc<str>);

impl<'a> Wanted<'a> {
    fn new(wanted: &'a StdMutex<Option<Arc<str>>>, id: &str) -> Self {
        let id: Arc<str> = id.into();
        *lock(wanted) = Some(id.clone());
        Self(wanted, id)
    }
}

impl Drop for Wanted<'_> {
    fn drop(&mut self) {
        // The next start may have named its own already.
        let mut wanted = lock(self.0);
        if wanted.as_ref().is_some_and(|id| Arc::ptr_eq(id, &self.1)) {
            *wanted = None;
        }
    }
}

impl Running {
    /// The caller has the engine's lock or has just started it.
    fn lease(&self) -> Result<Lease, EngineError> {
        let used = self.used.clone().try_read_owned();
        Ok(Lease {
            _used: used.map_err(|_| EngineError::InUse)?,
            address: self.address,
            key: self.key.clone(),
            model: self.model.clone(),
            last_used: self.last_used.clone(),
        })
    }
}

async fn end(running: &mut Option<Running>) {
    if let Some(mut now) = running.take() {
        let _ = now.child.kill().await;
    }
}

/// Gives the memory back once nobody has used this start for `idle`.
async fn stop_when_idle(
    engine: Weak<Engine>,
    used: Arc<RwLock<()>>,
    last_used: Arc<StdMutex<Instant>>,
    idle: Duration,
) {
    loop {
        let until = *lock(&last_used) + idle;
        tokio::time::sleep_until(until.max(Instant::now() + idle / 10)).await;
        let Some(engine) = engine.upgrade() else {
            return;
        };
        let mut running = engine.running.lock().await;
        // Another start has its own task.
        if !running
            .as_ref()
            .is_some_and(|now| Arc::ptr_eq(&now.used, &used))
        {
            return;
        }
        if used.try_write().is_ok() && lock(&last_used).elapsed() >= idle {
            end(&mut running).await;
            return;
        }
    }
}

/// Waits until the engine has its model, then makes sure that it keeps
/// others out: without the key, and at this device's other addresses.
async fn answers(address: SocketAddr, key: &str) -> Result<(), EngineError> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|error| EngineError::Start(error.to_string()))?;
    let health = format!("http://{address}/health");
    loop {
        let answer = client.get(&health).send().await;
        if answer.is_ok_and(|answer| answer.status().is_success()) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let props = format!("http://{address}/props");
    let status = async |request: reqwest::RequestBuilder| {
        request.send().await.map(|answer| answer.status().as_u16())
    };
    let without = status(client.get(&props)).await;
    let with = status(client.get(&props).bearer_auth(key)).await;
    if !matches!((without, with), (Ok(401 | 403), Ok(200))) {
        return Err(EngineError::Open);
    }
    let others = if_addrs::get_if_addrs()?;
    let others = others.iter().map(|card| card.ip()).filter(|ip| {
        let link_local = matches!(ip, IpAddr::V6(ip) if ip.is_unicast_link_local());
        !ip.is_loopback() && !link_local
    });
    let tries = others.map(|ip| {
        let try_it = tokio::net::TcpStream::connect((ip, address.port()));
        tokio::time::timeout(Duration::from_secs(1), try_it)
    });
    let reached = futures::future::join_all(tries).await;
    if reached.iter().any(|tried| matches!(tried, Ok(Ok(_)))) {
        return Err(EngineError::Open);
    }
    Ok(())
}

async fn discard(mut out: ChildOutput) {
    let mut buffer = [0u8; 4096];
    while out.read(&mut buffer).await.is_ok_and(|read| read > 0) {}
}

async fn keep_last(errors: ChildOutput, said: Arc<StdMutex<VecDeque<String>>>) {
    // Read in pieces, so that a line without an end doesn't fill the memory.
    let mut lines = BufReader::new(errors);
    loop {
        let mut line = Vec::new();
        let mut piece = (&mut lines).take(64 * 1024);
        match piece.read_until(b'\n', &mut line).await {
            Ok(read) if read > 0 => {}
            _ => return,
        }
        let line: String = String::from_utf8_lossy(&line)
            .chars()
            .filter(|c| !c.is_control())
            .take(KEPT_CHARS)
            .collect();
        if line.trim().is_empty() {
            continue;
        }
        let mut said = lock(&said);
        if said.len() == KEPT_LINES {
            said.pop_front();
        }
        said.push_back(line);
    }
}

fn random<const BYTES: usize>() -> Result<String, EngineError> {
    let mut random = [0u8; BYTES];
    getrandom::fill(&mut random).map_err(|error| EngineError::Start(error.to_string()))?;
    Ok(random.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Why it ended, in its own words where it had any. While it loads that is
/// the first error: the lines after it only say that nothing goes on. Later
/// it is the last line, since a request it refused is an error as well.
fn last_words(status: ExitStatus, said: &StdMutex<VecDeque<String>>, loading: bool) -> String {
    // The shell around it passes a signal on as 128 and its number.
    const KILLED: i32 = 128 + 9;
    if status.code() == Some(KILLED) {
        return "the system ended it, most likely because the memory was full".into();
    }
    let said = lock(said);
    let error = |line: &&String| loading && line.to_lowercase().contains("error");
    match said.iter().find(error).or(said.back()) {
        Some(line) => line.trim().to_owned(),
        None => status.to_string(),
    }
}

/// Blocks. An engine that was just killed may write a last file meanwhile.
fn remove_folder(folder: &Path) -> io::Result<()> {
    let mut tries = 0;
    loop {
        match std::fs::remove_dir_all(folder) {
            Err(error) if error.kind() == io::ErrorKind::DirectoryNotEmpty && tries < 5 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => return Ok(()),
        }
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::process::Stdio;

    /// What a crash of Aitvaras does: the pipe closes, nothing else happens.
    #[test]
    fn the_engine_ends_when_nobody_holds_its_pipe() {
        let mut shell = std::process::Command::new("/bin/sh")
            .args(["-c", WATCHED, "/bin/sleep", "60"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert!(shell.try_wait().unwrap().is_none());
        drop(shell.stdin.take());
        assert_eq!(shell.wait().unwrap().code(), Some(128 + 9));
    }

    #[test]
    fn its_exit_code_and_its_words_come_through() {
        let run = |script: &str| {
            let mut shell = std::process::Command::new("/bin/sh")
                .args(["-c", WATCHED, "/bin/sh", "-c", script])
                .stdin(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            // Held, as Aitvaras holds it, until it ended.
            let _pipe = shell.stdin.take();
            let code = shell.wait().unwrap().code();
            let mut said = String::new();
            let mut errors = shell.stderr.take().unwrap();
            io::Read::read_to_string(&mut errors, &mut said).unwrap();
            (code, said)
        };
        assert_eq!(run("echo no >&2; exit 7"), (Some(7), "no\n".to_owned()));
        let aborted = run("echo oh >&2; kill -ABRT $$");
        assert_eq!(aborted, (Some(128 + 6), "oh\n".to_owned()));
    }
}
