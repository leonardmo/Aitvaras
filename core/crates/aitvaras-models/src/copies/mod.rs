//! Aitvaras's own copies of the CLIs (#637, D37; agents.md, "Aitvaras's own
//! copies of the CLIs"): downloaded from the official source, checked,
//! tested, and only then used.
//!
//! One folder per version under `<folder>/<cli>/`, never replaced in place,
//! and `copies.json` next to them with the version in use and the one
//! before. Nothing here runs a CLI: the test of a new copy is the caller's
//! ([`Trial`]), which knows accounts, models and approvals.

pub mod code;
pub mod signature;
#[cfg(feature = "testing")]
pub mod testing;

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::sync::watch;

pub use code::{CodeCheck, SystemCodeCheck};
pub use signature::{BadSignature, ReleaseKey};

use crate::installed::download::Remote;
use crate::installed::{DownloadError, Downloader, Sha256Hex, System};

/// Anthropic's release folder for Claude Code.
pub const CLAUDE_RELEASES: &str = "https://downloads.claude.ai/claude-code-releases";

/// No program is larger. Today's is about a third of this.
const MAX_PROGRAM: u64 = 1_000_000_000;
const MAX_VERSION: usize = 64;
const MAX_MANIFEST: usize = 64 * 1024;
const MAX_SIGNATURE: usize = 16 * 1024;
/// How often the source is asked for its newest version by itself.
const LOOK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// How long a source that didn't answer is left alone, unless the user
/// asks.
const LOOK_AGAIN: Duration = Duration::from_secs(10 * 60);
const RECORD: &str = "copies.json";
/// A version's folder until it passed every check.
const STAGED: &str = ".new";

/// A CLI Aitvaras can keep a copy of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Cli {
    Claude,
    Codex,
}

impl Cli {
    pub const ALL: [Cli; 2] = [Cli::Claude, Cli::Codex];

    /// Its folder's and its program's name.
    pub fn name(self) -> &'static str {
        match self {
            Cli::Claude => "claude",
            Cli::Codex => "codex",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Cli::Claude => "Claude Code",
            Cli::Codex => "Codex",
        }
    }
}

/// A version as the sources write it: two to four numbers with dots.
/// Nothing else is one, so it is safe as a folder's name and in an address.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Version {
    text: String,
    numbers: Vec<u64>,
}

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let numbers: Vec<u64> = text
            .split('.')
            .map(|part| {
                (!part.is_empty() && part.len() <= 9 && part.bytes().all(|b| b.is_ascii_digit()))
                    .then(|| part.parse().ok())
                    .flatten()
            })
            .collect::<Option<_>>()?;
        (2..=4).contains(&numbers.len()).then(|| Self {
            text: text.to_owned(),
            numbers,
        })
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.numbers
            .cmp(&other.numbers)
            .then_with(|| self.text.cmp(&other.text))
    }
}

impl TryFrom<String> for Version {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Version::parse(&text).ok_or("not a version")
    }
}

impl From<Version> for String {
    fn from(version: Version) -> Self {
        version.text
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

/// Where an update is, or where it failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Step {
    /// Asking the source and downloading.
    Download,
    /// Is it genuine?
    Check,
    /// It starts and says its version.
    Starts,
    /// Every account of the CLI is signed in.
    SignedIn,
    /// It lists its models.
    Models,
    /// It still asks before it acts.
    Approval,
}

impl Step {
    /// "The update stopped while …".
    pub fn doing(self) -> &'static str {
        match self {
            Step::Download => "downloading",
            Step::Check => "checking that the download is genuine",
            Step::Starts => "starting the new version",
            Step::SignedIn => "checking that it is signed in",
            Step::Models => "listing its models",
            Step::Approval => "checking that it still asks before it acts",
        }
    }
}

/// A new copy's test failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrialFailed {
    pub step: Step,
    pub reason: String,
}

/// The test a copy passes before chats use it. Run by the layer that
/// knows accounts, models and approvals.
#[async_trait::async_trait]
pub trait Trial: Send + Sync {
    /// Before anything is downloaded: whether `version` is one this
    /// device would switch to at all, such as not older than the CLI the
    /// user installed. `Err` at [`Step::Starts`] says why not.
    async fn wanted(&self, _cli: Cli, _version: &Version) -> Result<(), TrialFailed> {
        Ok(())
    }

    /// Only [`Step::Starts`]: `program` runs and says it is `version`.
    async fn starts(&self, cli: Cli, program: &Path, version: &Version) -> Result<(), TrialFailed>;

    /// Every step, in order, each telling `step` when it begins.
    async fn all(
        &self,
        cli: Cli,
        program: &Path,
        version: &Version,
        step: &(dyn Fn(Step) + Send + Sync),
    ) -> Result<(), TrialFailed>;
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum UpdateError {
    /// Why this CLI has no own copy on this device.
    #[error("{0}")]
    NotOffered(String),
    #[error("{} is already the newest version.", .0)]
    NoNewer(Version),
    #[error("The source offers {offered}, which is older than {current}. Nothing was changed.")]
    Older { offered: Version, current: Version },
    #[error("The official source didn't answer as expected: {0}")]
    Source(String),
    #[error("The download isn't genuine ({0}), so it was deleted.")]
    NotGenuine(String),
    #[error(transparent)]
    Download(#[from] DownloadError),
    #[error("The new version failed its test while {}: {reason} Nothing was changed.", .step.doing())]
    Trial { step: Step, reason: String },
    #[error("There is no earlier version to go back to.")]
    NoPrevious,
    #[error("Another update of this CLI is running.")]
    Busy,
    #[error("The copy can't be saved: {0}")]
    Disk(String),
}

impl From<io::Error> for UpdateError {
    fn from(error: io::Error) -> Self {
        UpdateError::Disk(error.to_string())
    }
}

impl From<TrialFailed> for UpdateError {
    fn from(failed: TrialFailed) -> Self {
        UpdateError::Trial {
            step: failed.step,
            reason: failed.reason,
        }
    }
}

/// What `copies.json` holds.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Record {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    current: Option<Version>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous: Option<Version>,
}

/// One CLI's copies, for a settings page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CopyState {
    /// The own copy in use; `None`: the user's install, or no CLI.
    pub current: Option<Version>,
    /// What "Go back" would make the one in use.
    pub previous: Option<Version>,
    /// The source's newest version, as last asked.
    pub newest: Option<Version>,
    /// The running update's step.
    pub running: Option<Step>,
    /// Why the last update changed nothing, until the next one starts.
    pub failed: Option<String>,
    /// Why this device gets no own copy of it; then nothing else is set.
    pub not_offered: Option<String>,
}

#[derive(Debug, Default)]
struct Live {
    running: Option<Step>,
    failed: Option<String>,
    newest: Option<(Instant, Version)>,
    /// When the source was last asked and didn't answer.
    unanswered: Option<Instant>,
}

/// The copies of every CLI on this device.
pub struct Copies {
    folder: PathBuf,
    downloader: Downloader,
    system: Arc<dyn System>,
    releases: String,
    key: ReleaseKey,
    code: Arc<dyn CodeCheck>,
    platform: Option<&'static str>,
    /// Held by a CLI's update for as long as it runs, and for a moment by
    /// a prune, which never runs during an update.
    busy: [tokio::sync::Mutex<()>; 2],
    /// A CLI's update is running: a second one is refused.
    updating: [std::sync::atomic::AtomicBool; 2],
    live: Mutex<HashMap<Cli, Live>>,
    /// Running CLIs per version folder: such a folder is never deleted.
    used: Mutex<HashMap<PathBuf, usize>>,
    changed: watch::Sender<u64>,
}

impl std::fmt::Debug for Copies {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Copies")
            .field("folder", &self.folder)
            .finish_non_exhaustive()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The name Anthropic's manifest has for this build's platform.
pub fn this_platform() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("darwin-arm64"),
        ("linux", "x86_64") if cfg!(target_env = "musl") => Some("linux-x64-musl"),
        ("linux", "aarch64") if cfg!(target_env = "musl") => Some("linux-arm64-musl"),
        ("linux", "x86_64") => Some("linux-x64"),
        ("linux", "aarch64") => Some("linux-arm64"),
        _ => None,
    }
}

impl Copies {
    /// The copies in `folder`, from the official sources. `None` only if
    /// this build's release key isn't the documented one.
    pub fn new(folder: PathBuf, system: Arc<dyn System>) -> Option<Arc<Self>> {
        Some(Self::with(
            folder,
            Downloader::direct().ok()?,
            system,
            CLAUDE_RELEASES.to_owned(),
            ReleaseKey::anthropic()?,
            Arc::new(SystemCodeCheck),
        ))
    }

    /// As [`Copies::new`], with every outside part replaceable.
    pub fn with(
        folder: PathBuf,
        downloader: Downloader,
        system: Arc<dyn System>,
        releases: String,
        key: ReleaseKey,
        code: Arc<dyn CodeCheck>,
    ) -> Arc<Self> {
        Arc::new(Self {
            folder,
            downloader,
            system,
            releases,
            key,
            code,
            platform: this_platform(),
            busy: Default::default(),
            updating: Default::default(),
            live: Mutex::default(),
            used: Mutex::default(),
            changed: watch::channel(0).0,
        })
    }

    /// The folder every copy is in: readable and runnable for agents,
    /// never writable.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Changes whenever a state does.
    pub fn watch(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    fn tell(&self) {
        self.changed.send_modify(|count| *count += 1);
    }

    fn home(&self, cli: Cli) -> PathBuf {
        self.folder.join(cli.name())
    }

    fn program_in(&self, cli: Cli, version: &Version) -> PathBuf {
        self.home(cli).join(version.as_str()).join(cli.name())
    }

    /// Why `cli` has no own copy on this device.
    fn not_offered(&self, cli: Cli) -> Option<String> {
        match cli {
            // Its downloads can't be checked here yet (agents.md).
            Cli::Codex => Some("Update Codex on this device yourself.".to_owned()),
            Cli::Claude if self.platform.is_none() => {
                Some("Claude Code has no download for this kind of device.".to_owned())
            }
            Cli::Claude => None,
        }
    }

    fn record(&self, cli: Cli) -> Record {
        std::fs::read(self.home(cli).join(RECORD))
            .ok()
            .and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default()
    }

    fn save(&self, cli: Cli, record: &Record) -> io::Result<()> {
        let home = self.home(cli);
        let text = serde_json::to_vec_pretty(record).map_err(io::Error::other)?;
        let staged = home.join(format!("{RECORD}{STAGED}"));
        // On the disk before it gets its name: a power loss leaves the
        // old record or the new one, never an empty file.
        let mut file = std::fs::File::create(&staged)?;
        io::Write::write_all(&mut file, &text)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(staged, home.join(RECORD))
    }

    /// The copy chats run: the program of the version in use, if it is
    /// there as an ordinary runnable file. `None`: the user's install.
    pub fn program(&self, cli: Cli) -> Option<(PathBuf, Version)> {
        let version = self.record(cli).current?;
        let program = self.program_in(cli, &version);
        runnable(&program).then_some((program, version))
    }

    pub fn state(&self, cli: Cli) -> CopyState {
        if let Some(reason) = self.not_offered(cli) {
            return CopyState {
                not_offered: Some(reason),
                ..CopyState::default()
            };
        }
        let record = self.record(cli);
        let live = lock(&self.live);
        let live = live.get(&cli);
        CopyState {
            current: self.program(cli).map(|(_, version)| version),
            previous: record
                .previous
                .filter(|version| runnable(&self.program_in(cli, version))),
            newest: live.and_then(|live| live.newest.clone().map(|(_, version)| version)),
            running: live.and_then(|live| live.running),
            failed: live.and_then(|live| live.failed.clone()),
            not_offered: None,
        }
    }

    fn set(&self, cli: Cli, change: impl FnOnce(&mut Live)) {
        change(lock(&self.live).entry(cli).or_default());
        self.tell();
    }

    /// Asks the source for its newest version; by itself at most once a
    /// day, with `now` whenever asked. It sends nothing but the request.
    pub async fn newest(&self, cli: Cli, now: bool) -> Result<Version, UpdateError> {
        if let Some(reason) = self.not_offered(cli) {
            return Err(UpdateError::NotOffered(reason));
        }
        let known = lock(&self.live)
            .get(&cli)
            .and_then(|live| live.newest.clone());
        if let Some((at, version)) = known
            && !now
            && at.elapsed() < LOOK_EVERY
        {
            return Ok(version);
        }
        // A source that didn't answer isn't asked again right away: a
        // page that opens doesn't wait for it every time.
        let unanswered = lock(&self.live).get(&cli).and_then(|live| live.unanswered);
        if !now && unanswered.is_some_and(|at| at.elapsed() < LOOK_AGAIN) {
            return Err(UpdateError::Source("It didn't answer a moment ago.".into()));
        }
        let asked = async {
            let text = self
                .downloader
                .small(&format!("{}/latest", self.releases), MAX_VERSION)
                .await
                .map_err(|error| UpdateError::Source(error.to_string()))?;
            std::str::from_utf8(&text)
                .ok()
                .and_then(|text| Version::parse(text.trim()))
                .ok_or_else(|| UpdateError::Source("its newest version isn't a version".into()))
        };
        // Noted before asking: a caller that stops waiting, as a page
        // does, has still asked.
        lock(&self.live).entry(cli).or_default().unanswered = Some(Instant::now());
        let answer = asked.await;
        self.set(cli, |live| {
            if let Ok(version) = &answer {
                live.newest = Some((Instant::now(), version.clone()));
                live.unanswered = None;
            }
        });
        answer
    }

    /// Downloads the newest version next to the one in use, checks that it
    /// is genuine, runs `trial` on it, and only then makes it the one new
    /// launches get. Any failure leaves everything as it was.
    pub async fn update(&self, cli: Cli, trial: &dyn Trial) -> Result<Version, UpdateError> {
        let Some(_only) = Updating::begin(&self.updating[cli as usize]) else {
            return Err(UpdateError::Busy);
        };
        // A prune that runs right now is over in a moment.
        let _busy = self.busy[cli as usize].lock().await;
        self.set(cli, |live| {
            live.running = Some(Step::Download);
            live.failed = None;
        });
        let result = self.updated(cli, trial).await;
        self.set(cli, |live| {
            live.running = None;
            live.failed = match &result {
                Ok(_) | Err(UpdateError::NoNewer(_)) => None,
                Err(error) => Some(error.to_string()),
            };
        });
        result
    }

    async fn updated(&self, cli: Cli, trial: &dyn Trial) -> Result<Version, UpdateError> {
        let newest = self.newest(cli, true).await?;
        let record = self.record(cli);
        if let Some(current) = self.program(cli).map(|(_, version)| version) {
            match newest.cmp(&current) {
                std::cmp::Ordering::Greater => {}
                std::cmp::Ordering::Equal => return Err(UpdateError::NoNewer(current)),
                std::cmp::Ordering::Less => {
                    return Err(UpdateError::Older {
                        offered: newest,
                        current,
                    });
                }
            }
        }
        trial.wanted(cli, &newest).await?;
        let home = self.home(cli);
        create_private(&home)?;
        let folder = home.join(newest.as_str());
        if record.previous.as_ref() == Some(&newest) && runnable(&self.program_in(cli, &newest)) {
            // After "Go back": it is on the disk as it was downloaded and
            // checked, and a chat may still run from it. Tested again, it
            // is the one in use again.
            let program = self.program_in(cli, &newest);
            self.set(cli, |live| live.running = Some(Step::Starts));
            let step = |step: Step| self.set(cli, |live| live.running = Some(step));
            trial.all(cli, &program, &newest, &step).await?;
            self.save(
                cli,
                &Record {
                    previous: record.current,
                    current: Some(newest.clone()),
                },
            )?;
            return Ok(newest);
        }
        if lock(&self.used).contains_key(&folder) {
            // A chat still runs from a folder of that name.
            return Err(UpdateError::Busy);
        }
        let staged = home.join(format!("{newest}{STAGED}"));
        let program = staged.join(cli.name());
        if let Err(error) = self.staged(cli, &newest, &staged, &program, trial).await {
            // An interrupted download goes on from its part next time.
            if !matches!(
                error,
                UpdateError::Download(DownloadError::Interrupted | DownloadError::Paused)
            ) {
                let _ = std::fs::remove_dir_all(&staged);
            }
            return Err(error);
        }
        // Passed: it gets its name, and the record points to it. Nothing
        // is pruned meanwhile: this update holds the lock a prune needs.
        if folder.exists() {
            std::fs::remove_dir_all(&folder)?;
        }
        std::fs::rename(&staged, &folder)?;
        self.save(
            cli,
            &Record {
                previous: record.current.filter(|version| *version != newest),
                current: Some(newest.clone()),
            },
        )?;
        self.prune(cli, true);
        Ok(newest)
    }

    async fn staged(
        &self,
        cli: Cli,
        version: &Version,
        staged: &Path,
        program: &Path,
        trial: &dyn Trial,
    ) -> Result<(), UpdateError> {
        let platform = self
            .platform
            .ok_or_else(|| UpdateError::NotOffered("No download for this device.".into()))?;
        let base = format!("{}/{version}", self.releases);
        let source = |error: DownloadError| UpdateError::Source(error.to_string());
        let manifest = self
            .downloader
            .small(&format!("{base}/manifest.json"), MAX_MANIFEST)
            .await
            .map_err(source)?;
        let signed = self
            .downloader
            .small(&format!("{base}/manifest.json.sig"), MAX_SIGNATURE)
            .await
            .map_err(source)?;
        self.set(cli, |live| live.running = Some(Step::Check));
        // Nothing of the manifest is read before its signature holds.
        self.key
            .verify(&manifest, &signed)
            .map_err(|_| UpdateError::NotGenuine("the manifest's signature".into()))?;
        let file = Manifest::file(&manifest, version, platform, cli)?;

        self.set(cli, |live| live.running = Some(Step::Download));
        create_private(staged)?;
        let remote = Remote {
            url: format!("{base}/{platform}/{}", cli.name()),
            size: file.size,
            sha256: file.checksum,
        };
        let (done, _) = watch::channel(0);
        let (_go, stop) = watch::channel(false);
        self.downloader
            .fetch(&remote, program, self.system.as_ref(), &done, stop)
            .await
            .map_err(|error| match error {
                DownloadError::WrongFile => {
                    UpdateError::NotGenuine("the program isn't the one the manifest names".into())
                }
                other => UpdateError::Download(other),
            })?;

        self.set(cli, |live| live.running = Some(Step::Check));
        make_runnable(program)?;
        let (code, checked) = (self.code.clone(), program.to_owned());
        tokio::task::spawn_blocking(move || code.genuine(cli, &checked))
            .await
            .map_err(io::Error::other)?
            .map_err(UpdateError::NotGenuine)?;

        self.set(cli, |live| live.running = Some(Step::Starts));
        let step = |step: Step| self.set(cli, |live| live.running = Some(step));
        trial.all(cli, program, version, &step).await?;
        Ok(())
    }

    /// Makes the version before the one in use again, after it started.
    pub async fn go_back(&self, cli: Cli, trial: &dyn Trial) -> Result<Version, UpdateError> {
        let Some(_only) = Updating::begin(&self.updating[cli as usize]) else {
            return Err(UpdateError::Busy);
        };
        // A prune that runs right now is over in a moment.
        let _busy = self.busy[cli as usize].lock().await;
        let record = self.record(cli);
        let previous = record
            .previous
            .clone()
            .filter(|version| runnable(&self.program_in(cli, version)))
            .ok_or(UpdateError::NoPrevious)?;
        self.set(cli, |live| {
            live.running = Some(Step::Starts);
            live.failed = None;
        });
        let result = trial
            .starts(cli, &self.program_in(cli, &previous), &previous)
            .await
            .map_err(UpdateError::from)
            .and_then(|()| {
                self.save(
                    cli,
                    &Record {
                        current: Some(previous.clone()),
                        previous: record.current.clone(),
                    },
                )
                .map_err(UpdateError::from)
            });
        self.set(cli, |live| {
            live.running = None;
            live.failed = result.as_ref().err().map(ToString::to_string);
        });
        result.map(|()| previous)
    }

    /// A CLI runs from `program`: its version's folder stays until the
    /// lease is dropped, whatever updates happen meanwhile.
    pub fn lease(self: &Arc<Self>, program: &Path) -> Option<Lease> {
        let folder = program.parent()?.to_owned();
        let cli = Cli::ALL
            .into_iter()
            .find(|cli| folder.parent() == Some(self.home(*cli).as_path()))?;
        *lock(&self.used).entry(folder.clone()).or_default() += 1;
        Some(Lease {
            copies: self.clone(),
            cli,
            folder,
        })
    }

    /// Deletes what nothing needs: versions other than the one in use and
    /// the one before, unless a CLI still runs from them. Only the caller
    /// that holds the update's lock runs it. With `staged`, after an
    /// update that passed, also what earlier ones left half done; an
    /// interrupted download's part stays until then.
    fn prune(&self, cli: Cli, staged: bool) {
        // A record that is there and can't be read, or isn't a record,
        // says nothing about what is in use: then nothing is deleted.
        let record = match std::fs::read(self.home(cli).join(RECORD)) {
            Ok(text) => match serde_json::from_slice::<Record>(&text) {
                Ok(record) => record,
                Err(_) => return,
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => Record::default(),
            Err(_) => return,
        };
        let keep: Vec<&str> = [&record.current, &record.previous]
            .into_iter()
            .flatten()
            .map(Version::as_str)
            .collect();
        let Ok(entries) = std::fs::read_dir(self.home(cli)) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let path = entry.path();
            let half_done = name.ends_with(STAGED);
            let version = name.strip_suffix(STAGED).unwrap_or(name);
            if Version::parse(version).is_none()
                || (half_done && !staged)
                || (!half_done && keep.contains(&name))
                || lock(&self.used).get(&path).is_some_and(|count| *count > 0)
            {
                continue;
            }
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

/// Marks a CLI's update as running until it is dropped.
struct Updating<'a>(&'a std::sync::atomic::AtomicBool);

impl<'a> Updating<'a> {
    fn begin(flag: &'a std::sync::atomic::AtomicBool) -> Option<Self> {
        use std::sync::atomic::Ordering;
        flag.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .ok()
            .map(|_| Updating(flag))
    }
}

impl Drop for Updating<'_> {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Keeps a version's folder while a CLI runs from it.
#[derive(Debug)]
pub struct Lease {
    copies: Arc<Copies>,
    cli: Cli,
    folder: PathBuf,
}

impl Drop for Lease {
    fn drop(&mut self) {
        {
            let mut used = lock(&self.copies.used);
            if let Some(count) = used.get_mut(&self.folder) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    used.remove(&self.folder);
                }
            }
        }
        // Not during an update: its folders aren't recorded yet, and it
        // prunes when it is done.
        if let Ok(_idle) = self.copies.busy[self.cli as usize].try_lock() {
            self.copies.prune(self.cli, false);
        }
    }
}

/// The part of Anthropic's release manifest that is used.
#[derive(Debug, Deserialize)]
struct Manifest {
    version: String,
    platforms: HashMap<String, ManifestFile>,
}

#[derive(Debug, Deserialize)]
struct ManifestFile {
    binary: String,
    checksum: String,
    size: u64,
}

struct Checked {
    checksum: Sha256Hex,
    size: u64,
}

impl Manifest {
    /// What a verified manifest says about this platform's program. It has
    /// to be about `version`: a signed manifest of an older release, served
    /// under the newer one's address, is refused.
    fn file(
        text: &[u8],
        version: &Version,
        platform: &str,
        cli: Cli,
    ) -> Result<Checked, UpdateError> {
        let wrong = |what: &str| UpdateError::NotGenuine(what.to_owned());
        let manifest: Manifest =
            serde_json::from_slice(text).map_err(|_| wrong("the manifest can't be read"))?;
        if manifest.version != version.as_str() {
            return Err(wrong("the manifest is for another version"));
        }
        let file = manifest
            .platforms
            .get(platform)
            .ok_or_else(|| wrong("the manifest has no program for this device"))?;
        if file.binary != cli.name() || file.size == 0 || file.size > MAX_PROGRAM {
            return Err(wrong("the manifest names a program that can't be right"));
        }
        Ok(Checked {
            checksum: Sha256Hex::try_from(file.checksum.clone())
                .map_err(|_| wrong("the manifest's checksum isn't one"))?,
            size: file.size,
        })
    }
}

/// An ordinary file the user may run: no link, no folder.
fn runnable(program: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(program) else {
        return false;
    };
    #[cfg(unix)]
    let runs = std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o100 != 0;
    #[cfg(not(unix))]
    let runs = true;
    meta.is_file() && runs
}

fn make_runnable(program: &Path) -> io::Result<()> {
    #[cfg(unix)]
    std::fs::set_permissions(program, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    #[cfg(not(unix))]
    let _ = program;
    Ok(())
}

/// Agents read and run what is in here, so it is no secret: others may
/// look, only the user writes.
fn create_private(folder: &Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o755);
    builder.create(folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_numbers_with_dots_are_versions() {
        for text in ["2.1.358", "0.166.0", "1.2", "1.2.3.4"] {
            assert_eq!(Version::parse(text).unwrap().as_str(), text);
        }
        for text in [
            "",
            "1",
            "1.",
            ".1",
            "1..2",
            "1.2.3.4.5",
            "1.2-beta",
            "v1.2",
            "../1.2",
            "1.2/3",
            "1.2 ",
            "1.+2",
            "1.1234567890",
            "１.２",
        ] {
            assert_eq!(Version::parse(text), None, "{text:?}");
        }
    }

    #[test]
    fn versions_order_by_their_numbers() {
        let v = |text| Version::parse(text).unwrap();
        assert!(v("2.1.100") > v("2.1.99"));
        assert!(v("2.10.0") > v("2.9.9"));
        assert!(v("2.1") < v("2.1.0"));
        assert_eq!(v("2.1.5"), v("2.1.5"));
    }

    /// The real manifest, as far as it is used.
    #[test]
    fn a_real_manifest_names_this_devices_program() {
        let text = include_bytes!("fixtures/manifest.json");
        let version = Version::parse("2.1.358").unwrap();
        let file = Manifest::file(text, &version, "darwin-arm64", Cli::Claude)
            .unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(file.size, 339_743_312);
        assert!(file.checksum.as_str().starts_with("82c0947e"));
        let other = Version::parse("2.1.359").unwrap();
        assert!(Manifest::file(text, &other, "darwin-arm64", Cli::Claude).is_err());
        assert!(Manifest::file(text, &version, "plan9-mips", Cli::Claude).is_err());
        assert!(Manifest::file(text, &version, "darwin-arm64", Cli::Codex).is_err());
    }
}
