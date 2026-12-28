//! Aitvaras's own copies of the CLIs (#637, D37; agents.md, "Aitvaras's own
//! copies of the CLIs"): downloaded from the official source, checked,
//! tested, and only then used.
//!
//! One folder per version under `<folder>/<cli>/`, never replaced in place,
//! and `copies.json` next to them with the version in use and the one
//! before. Nothing here runs a CLI: the test of a new copy is the caller's
//! ([`Trial`]), which knows accounts, models and approvals.

pub mod code;
mod codex;
mod package;
pub mod signature;
pub mod sigstore;
pub mod source;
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
pub use codex::CodexReleases;
pub use signature::{BadSignature, ReleaseKey};
pub use source::{ClaudeReleases, Form, Program, Source, this_platform};

use crate::installed::download::Remote;
use crate::installed::{DownloadError, Downloader, System};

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

    /// The program in a copy's folder.
    pub fn program(self) -> &'static str {
        match self {
            Cli::Claude => "claude",
            Cli::Codex => "bin/codex",
        }
    }

    /// Where a copy's programs are. Whatever is in here is run, so all of
    /// it has to be its maker's, a script too.
    fn program_folders(self) -> &'static [&'static str] {
        match self {
            Cli::Claude => &[""],
            Cli::Codex => &["bin", "codex-path", "codex-resources/voice/bin"],
        }
    }

    /// The programs every release of it has, each with the identifier its
    /// maker signs it with for Macs: another genuine program of the same
    /// maker in its place isn't it.
    fn programs(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Cli::Claude => &[("claude", "com.anthropic.claude-code")],
            Cli::Codex => &[
                ("bin/codex", "codex"),
                ("bin/codex-code-mode-host", "codex-code-mode-host"),
                ("bin/codex-exec-server", "codex-exec-server"),
                ("codex-path/rg", "com.openai.codex.rg"),
            ],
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
    #[error("The official source didn't answer. Check this device's network.")]
    NoAnswer,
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
        match DownloadError::from(error) {
            DownloadError::Disk(why) => UpdateError::Disk(why),
            full => UpdateError::Download(full),
        }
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
    /// `failed` is about going back, not about an update.
    pub back_failed: bool,
    /// How many CLIs still run another version than the own copy in use,
    /// the user's install included.
    pub others: u32,
    /// The source didn't answer when it was last asked.
    pub unanswered: bool,
}

#[derive(Debug, Default)]
struct Live {
    running: Option<Step>,
    failed: Option<String>,
    back_failed: bool,
    newest: Option<(Instant, Version)>,
    /// When the source was last asked and didn't answer.
    unanswered: Option<Instant>,
    /// The last question got no answer; false while one is under way.
    silent: bool,
}

/// Stands for the user's install among the version folders in use. No
/// version, so never a folder.
const INSTALLED: &str = "installed";

/// The copies of every CLI on this device.
pub struct Copies {
    folder: PathBuf,
    downloader: Downloader,
    system: Arc<dyn System>,
    /// Where each CLI's releases are and how they are checked, in the
    /// order of [`Cli::ALL`].
    sources: [Arc<dyn Source>; 2],
    code: Arc<dyn CodeCheck>,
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

impl Copies {
    /// The copies in `folder`, from the official sources. `None` only if
    /// this build's release key isn't the documented one.
    pub fn new(folder: PathBuf, system: Arc<dyn System>) -> Option<Arc<Self>> {
        Some(Self::with(
            folder,
            Downloader::for_copies().ok()?,
            system,
            [
                Arc::new(ClaudeReleases::official()?),
                Arc::new(CodexReleases::official()),
            ],
            Arc::new(SystemCodeCheck),
        ))
    }

    /// As [`Copies::new`], with every outside part replaceable.
    pub fn with(
        folder: PathBuf,
        downloader: Downloader,
        system: Arc<dyn System>,
        sources: [Arc<dyn Source>; 2],
        code: Arc<dyn CodeCheck>,
    ) -> Arc<Self> {
        Arc::new(Self {
            folder,
            downloader,
            system,
            sources,
            code,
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
        self.home(cli).join(version.as_str()).join(cli.program())
    }

    fn source(&self, cli: Cli) -> &dyn Source {
        self.sources[cli as usize].as_ref()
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
        if let Some(reason) = self.source(cli).not_offered() {
            return CopyState {
                not_offered: Some(reason),
                ..CopyState::default()
            };
        }
        let record = self.record(cli);
        let current = self.program(cli).map(|(_, version)| version);
        let home = self.home(cli);
        let in_use = current.as_ref().map(|version| home.join(version.as_str()));
        let others = lock(&self.used)
            .iter()
            .filter(|(folder, _)| {
                folder.parent() == Some(&home)
                    && Some(*folder) != in_use.as_ref()
                    // Without a copy in use, the user's install is the one.
                    && (in_use.is_some() || !folder.ends_with(INSTALLED))
            })
            .map(|(_, count)| *count)
            .sum::<usize>();
        let live = lock(&self.live);
        let live = live.get(&cli);
        CopyState {
            current,
            others: u32::try_from(others).unwrap_or(u32::MAX),
            unanswered: live.is_some_and(|live| live.silent),
            previous: record
                .previous
                .filter(|version| runnable(&self.program_in(cli, version))),
            newest: live.and_then(|live| live.newest.clone().map(|(_, version)| version)),
            running: live.and_then(|live| live.running),
            failed: live.and_then(|live| live.failed.clone()),
            back_failed: live.is_some_and(|live| live.back_failed),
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
        if let Some(reason) = self.source(cli).not_offered() {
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
        // Noted before asking: a caller that stops waiting, as a page
        // does, has still asked.
        {
            let mut live = lock(&self.live);
            let live = live.entry(cli).or_default();
            (live.unanswered, live.silent) = (Some(Instant::now()), false);
        }
        let answer = self.source(cli).newest(&self.downloader).await;
        self.set(cli, |live| {
            live.silent = matches!(answer, Err(UpdateError::NoAnswer));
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
            live.back_failed = false;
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
        let files = match self.staged(cli, &newest, &staged, trial).await {
            Ok(files) => files,
            Err(error) => {
                // An interrupted download goes on from its part next time.
                if !matches!(
                    error,
                    UpdateError::Download(DownloadError::Interrupted | DownloadError::Paused)
                ) {
                    let _ = std::fs::remove_dir_all(&staged);
                }
                return Err(error);
            }
        };
        // Passed: it gets its name, and the record points to it. Nothing
        // is pruned meanwhile: this update holds the lock a prune needs.
        if folder.exists() {
            std::fs::remove_dir_all(&folder)?;
        }
        std::fs::rename(&files, &folder)?;
        if files != staged {
            let _ = std::fs::remove_dir_all(&staged);
        }
        // On the disk under its name before the record points to it.
        sync_folder(&home)?;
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
        trial: &dyn Trial,
    ) -> Result<PathBuf, UpdateError> {
        let checking = || self.set(cli, |live| live.running = Some(Step::Check));
        let file = self
            .source(cli)
            .program(&self.downloader, version, &checking)
            .await?;

        self.set(cli, |live| live.running = Some(Step::Download));
        create_private(staged)?;
        // The version's folder as it will be, and what is downloaded.
        let (files, download) = match file.form {
            Form::Plain => (staged.to_owned(), staged.join(cli.program())),
            Form::Package => (staged.join("files"), staged.join("package.tar.gz")),
        };
        let remote = Remote {
            url: file.url,
            size: file.size,
            sha256: file.sha256,
        };
        let (done, _) = watch::channel(0);
        let (_go, stop) = watch::channel(false);
        self.downloader
            .fetch(&remote, &download, self.system.as_ref(), &done, stop)
            .await
            .map_err(|error| match error {
                DownloadError::WrongFile => {
                    UpdateError::NotGenuine("it isn't the file the release names".into())
                }
                other => UpdateError::Download(other),
            })?;

        self.set(cli, |live| live.running = Some(Step::Check));
        let (code, unpacked, form) = (self.code.clone(), files.clone(), file.form);
        tokio::task::spawn_blocking(move || {
            match form {
                Form::Plain => {
                    make_runnable(&download)?;
                    std::fs::File::open(&download)?.sync_all()?;
                    sync_folder(&unpacked)?;
                }
                Form::Package => {
                    // What a crash left of an earlier try.
                    if unpacked.exists() {
                        std::fs::remove_dir_all(&unpacked)?;
                    }
                    package::unpack(&download, &unpacked).map_err(|error| match error.kind() {
                        io::ErrorKind::InvalidData => UpdateError::NotGenuine(error.to_string()),
                        _ => UpdateError::from(error),
                    })?;
                    std::fs::remove_file(&download)?;
                }
            }
            for (name, identifier) in cli.programs() {
                let program = unpacked.join(name);
                if !runnable(&program) {
                    return Err(UpdateError::NotGenuine(format!("it has no {name}")));
                }
                // By its own name, whatever the search below finds.
                code.genuine(cli, &program, Some(identifier))
                    .map_err(UpdateError::NotGenuine)?;
            }
            for program in package::code_in(&unpacked, cli.program_folders())? {
                code.genuine(cli, &program, None)
                    .map_err(UpdateError::NotGenuine)?;
            }
            Ok(())
        })
        .await
        .map_err(io::Error::other)??;

        self.set(cli, |live| live.running = Some(Step::Starts));
        let step = |step: Step| self.set(cli, |live| live.running = Some(step));
        trial
            .all(cli, &files.join(cli.program()), version, &step)
            .await?;
        Ok(files)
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
            live.back_failed = live.failed.is_some();
        });
        result.map(|()| previous)
    }

    /// A CLI runs from `program`: its version's folder stays until the
    /// lease is dropped, whatever updates happen meanwhile.
    pub fn lease(self: &Arc<Self>, program: &Path) -> Option<Lease> {
        let (cli, folder) = Cli::ALL.into_iter().find_map(|cli| {
            let inside = program.strip_prefix(self.home(cli)).ok()?;
            let version = inside
                .to_str()?
                .strip_suffix(cli.program())?
                .strip_suffix('/')?;
            let version = Path::new(version);
            let mut parts = version.components();
            let (Some(_), None) = (parts.next(), parts.next()) else {
                return None;
            };
            Some((cli, self.home(cli).join(version)))
        })?;
        Some(self.hold(cli, folder))
    }

    /// A CLI runs from `program`, a copy or the user's install: it counts
    /// among those on another version once chats use another one.
    pub fn running(self: &Arc<Self>, cli: Cli, program: &Path) -> Lease {
        self.lease(program)
            .unwrap_or_else(|| self.hold(cli, self.home(cli).join(INSTALLED)))
    }

    fn hold(self: &Arc<Self>, cli: Cli, folder: PathBuf) -> Lease {
        *lock(&self.used).entry(folder.clone()).or_default() += 1;
        self.tell();
        Lease {
            copies: self.clone(),
            cli,
            folder,
        }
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
        // The user's install has no folder here, so nothing is free now.
        if self.folder.ends_with(INSTALLED) {
            self.copies.tell();
            return;
        }
        // Not during an update: its folders aren't recorded yet, and it
        // prunes when it is done.
        if let Ok(_idle) = self.copies.busy[self.cli as usize].try_lock() {
            self.copies.prune(self.cli, false);
        }
        self.copies.tell();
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

/// What a folder names is on the disk after this, not only what is in
/// the files.
fn sync_folder(folder: &Path) -> io::Result<()> {
    #[cfg(unix)]
    std::fs::File::open(folder)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = folder;
    Ok(())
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
}
