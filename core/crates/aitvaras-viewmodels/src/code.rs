//! A project's code on this device (#614; projects.md, "The code on each
//! device"): how its folder stands, and getting the code into it.
//!
//! A download starts only for the user here, a device that may use this one
//! (D35), or a chat that starts here. What syncs (the storage mode, the
//! address) says where the code would come from, never that it should come:
//! synced changes carry no proof of who made them.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use aitvaras_chat::CodeHere;
use aitvaras_chat::git::{self, CloneError, Contents, RepoAddress, Staging};
use aitvaras_contain::{Caught, supervised};
use aitvaras_mesh::DeviceId;
use aitvaras_model::{
    InvocationId, Mode, ProjectCode, ProjectId, Provenance, Risk, StorageMode, Tool,
    ToolDefinition, ToolError, ToolOutput, Trigger,
};
use aitvaras_policy::ToolCall;
use aitvaras_store::project_code::{self, Ask, Code, CodeState};
use aitvaras_store::{Change, StoreError, WriteCtx, access, chats, moves, ops};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use crate::DeviceLink;
use crate::core::Core;
use crate::error::CoreError;
use crate::moves::{Asked, AskedFiles, Mover};
use crate::remote::wire::{Action, CodeOffer, FilesOffer};

/// The policy's name for getting a project's code onto this device.
pub const DOWNLOAD_CODE_TOOL: &str = "project.download_code";
/// The policy's name for giving it to another device.
pub const SEND_CODE_TOOL: &str = "project.send_code";
/// The policy's name for copying a project's files to this device, the one
/// it is to live on.
pub const COPY_FILES_TOOL: &str = "project.copy_files";
/// The policy's name for giving them to that device.
pub const SEND_FILES_TOOL: &str = "project.send_files";

/// A server that can't be reached is tried again after this, then twice as
/// long, up to [`RETRY_SLOWEST`].
const RETRY_FIRST: Duration = Duration::from_secs(60);
const RETRY_SLOWEST: Duration = Duration::from_secs(60 * 60);
/// A download that waits for a Move into the same folder.
const RETRY_BUSY: Duration = Duration::from_secs(10);
/// How long code that arrived waits for a chat that began to work in the
/// folder meanwhile.
const WORK_ENDS: Duration = Duration::from_secs(10 * 60);
/// How soon other devices are told again what they still have to hear (the
/// project may be on its way there), and at the slowest.
const TELL_FIRST: Duration = Duration::from_secs(1);
const TELL_SLOWEST: Duration = Duration::from_secs(60);
/// How long the user's word counts as said now.
const JUST_NOW: Duration = Duration::from_secs(10);
const NO_LONGER: &str = "The device that asked for the code may no longer use this one.";
/// Downloads at once.
const AT_ONCE: usize = 2;

/// How a project's folder stands on the device that has the row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ProjectSetup {
    pub state: SetupState,
    /// What is missing, for the user. Empty when nothing is.
    pub problem: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum SetupState {
    /// Chats can start.
    Ready,
    Downloading,
    /// The server that has the repository doesn't let the device read it.
    NeedsSignIn,
    /// Empty, and nothing is on its way.
    FolderEmpty,
    /// Only another device has the code, and none that gives it is online.
    WaitingForDevice,
    /// Files that aren't the project's repository.
    OtherFiles,
    /// The folder lies in another project's repository. Chats can start.
    InsideRepository,
    /// The download failed; it can be tried again.
    Failed,
}

impl From<Code> for ProjectSetup {
    fn from(code: Code) -> Self {
        ProjectSetup {
            state: match code.state {
                CodeState::Ready => SetupState::Ready,
                CodeState::Downloading => SetupState::Downloading,
                CodeState::NeedsSignIn => SetupState::NeedsSignIn,
                CodeState::FolderEmpty => SetupState::FolderEmpty,
                CodeState::WaitingForDevice => SetupState::WaitingForDevice,
                CodeState::OtherFiles => SetupState::OtherFiles,
                CodeState::InsideRepository => SetupState::InsideRepository,
                CodeState::Failed => SetupState::Failed,
            },
            problem: code.problem,
        }
    }
}

const COMING: &str = "This project's code is being downloaded to this device.";
const OTHER_FILES: &str = "The project's folder has other files in it, so its code can't be \
                           downloaded there. Nothing was changed. Choose an empty folder, or the \
                           one with the project's repository.";
const NOT_SYNCED: &str = "The project's folder is empty here, but another device has files. Wait \
                          until your sync brought them, or change the project's Files setting.";
const MOVING: &str = "Another chat of this project is arriving here with the project's code.";
const IN_USE: &str = "A chat is still working in the project's folder. The code comes once it's \
                      done.";
const NO_CODE: &str = "The project's code isn't on this device yet.";
const COPYING: &str = "This project's files are being copied to this device.";

fn files_on(name: &str) -> String {
    format!(
        "This project's files are on {name}. Copy them here, or choose the folder that has them."
    )
}

/// What the folder holds, compared with what it should.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Found {
    /// Nothing to set up here.
    NoFolder,
    Ready,
    /// Empty, and no other device has files either.
    New,
    /// Empty although there are files elsewhere.
    Missing,
    OtherFiles,
    Inside(PathBuf),
    /// A Move is filling it, and empties it again if it fails.
    Arriving,
    /// The folder is gone or can't be read.
    Broken(&'static str),
}

struct Look {
    git: bool,
    code: ProjectCode,
    address: Option<RepoAddress>,
    folder: Option<PathBuf>,
    row: Option<Code>,
    contents: Contents,
    found: Found,
    /// The project is to live only here, its folder is empty, and this
    /// other device has the files.
    copy_from: Option<DeviceId>,
}

impl Look {
    /// What was asked for, if it still fits the project: a change that
    /// synced never turns a copy into a download or the other way round.
    fn wanted(&self) -> Option<&Code> {
        let row = self.row.as_ref()?;
        (row.wanted && row.files == self.copy_from.is_some()).then_some(row)
    }

    fn fetches(&self) -> bool {
        self.git || self.copy_from.is_some()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    /// The repository's address, then the other devices.
    Anywhere,
    /// Only the other devices: one came online.
    Devices,
}

/// Looks after the folders of this device's projects.
pub(crate) struct Keeper {
    core: Weak<Core>,
    /// Projects whose code arrives now.
    running: Mutex<HashSet<ProjectId>>,
    /// Those of them asked for again meanwhile: what the running try was
    /// refused may be allowed now.
    once_more: Mutex<HashSet<ProjectId>>,
    /// When a download is tried again, and how often it was.
    due: Mutex<HashMap<ProjectId, (Instant, u32)>>,
    /// Those of them that wait for a Move into the same folder.
    moving: Mutex<HashSet<ProjectId>>,
    slots: tokio::sync::Semaphore,
    look_again: Arc<tokio::sync::Notify>,
    tell_again: Arc<tokio::sync::Notify>,
    /// What the user just said that no device was told yet, by its number.
    just_said: Arc<Mutex<HashMap<i64, (Instant, u64)>>>,
    mover: OnceLock<Weak<Mover>>,
}

impl std::fmt::Debug for Keeper {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Keeper").finish_non_exhaustive()
    }
}

struct Running(Arc<Keeper>, ProjectId);

impl Drop for Running {
    fn drop(&mut self) {
        lock(&self.0.running).remove(&self.1);
        self.0.look_again.notify_one();
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Keeper {
    pub(crate) fn new(core: Weak<Core>) -> Arc<Self> {
        Arc::new(Keeper {
            core,
            running: Mutex::default(),
            once_more: Mutex::default(),
            due: Mutex::default(),
            moving: Mutex::default(),
            slots: tokio::sync::Semaphore::new(AT_ONCE),
            look_again: Arc::default(),
            tell_again: Arc::default(),
            just_said: Arc::default(),
            mover: OnceLock::new(),
        })
    }

    fn core(&self) -> Result<Arc<Core>, CoreError> {
        self.core.upgrade().ok_or_else(|| CoreError::Unreachable {
            message: "this device is shutting down".into(),
        })
    }

    pub(crate) fn downloading(&self, project: ProjectId) -> bool {
        lock(&self.running).contains(&project)
    }

    /// Has a try that runs now followed by another one.
    fn try_after(&self, project: ProjectId) -> bool {
        let running = lock(&self.running);
        let runs = running.contains(&project);
        if runs {
            lock(&self.once_more).insert(project);
        }
        runs
    }

    async fn git_arriving(&self, project: ProjectId) -> Result<bool, CoreError> {
        match self.mover.get().and_then(Weak::upgrade) {
            Some(mover) => mover.git_arriving(project).await,
            None => {
                let core = self.core()?;
                core.read_blocking(move |conn| moves::arriving_in(conn, project))
                    .await
            }
        }
    }

    async fn git_fills(&self, project: ProjectId, folder: &Path) -> Result<bool, CoreError> {
        match self.mover.get().and_then(Weak::upgrade) {
            Some(mover) => mover.git_fills(project, folder).await,
            None => self.git_arriving(project).await,
        }
    }

    /// Keeps the folders' states current from now on, and goes on with
    /// downloads the app's end interrupted.
    pub(crate) fn start(self: &Arc<Self>, core: &Arc<Core>) {
        let keeper = Arc::downgrade(self);
        let (store, look_again) = (core.store().clone(), self.look_again.clone());
        core.runtime().spawn(supervised(move || {
            let (keeper, look_again) = (keeper.clone(), look_again.clone());
            let mut changes = store.subscribe();
            async move {
                use tokio::sync::broadcast::error::RecvError;
                loop {
                    let next = {
                        let Some(keeper) = keeper.upgrade() else {
                            return;
                        };
                        let _ = keeper.look_after_all().await;
                        keeper.next_due()
                    };
                    let wait = tokio::time::sleep_until(next);
                    tokio::pin!(wait);
                    loop {
                        tokio::select! {
                            () = &mut wait => break,
                            () = look_again.notified() => break,
                            change = changes.recv() => match change {
                                Ok(Change::Projects) | Err(RecvError::Lagged(_)) => break,
                                Ok(_) => {}
                                Err(RecvError::Closed) => return,
                            },
                        }
                    }
                }
            }
        }));
    }

    /// Looks at every folder again at once.
    pub(crate) fn look_now(&self) {
        self.look_again.notify_one();
    }

    /// A Move ended here: what waited for one is looked at again at once,
    /// not when its time comes.
    pub(crate) fn move_ended(&self) {
        let waited = std::mem::take(&mut *lock(&self.moving));
        let mut due = lock(&self.due);
        for project in waited {
            if let Some((at, _)) = due.get_mut(&project) {
                *at = Instant::now();
            }
        }
        drop(due);
        self.look_now();
    }

    /// The mesh is there: other devices can be asked and told.
    pub(crate) fn attach(
        self: &Arc<Self>,
        core: &Arc<Core>,
        mover: &Arc<Mover>,
        devices: tokio::sync::watch::Receiver<Vec<crate::DeviceRow>>,
    ) {
        mover.sweep_code();
        let _ = self.mover.set(Arc::downgrade(mover));
        self.look_again.notify_one();
        let (keeper, tell_again) = (Arc::downgrade(self), self.tell_again.clone());
        core.runtime().spawn(supervised(move || {
            let (keeper, tell_again) = (keeper.clone(), tell_again.clone());
            let mut devices = devices.clone();
            async move {
                let mut online = HashSet::new();
                let mut pause = TELL_FIRST;
                loop {
                    let now: HashSet<String> = devices
                        .borrow_and_update()
                        .iter()
                        .filter(|row| row.link == DeviceLink::Online)
                        .map(|row| row.id.clone())
                        .collect();
                    let came = now.difference(&online).next().is_some();
                    online = now;
                    let waits = {
                        let Some(keeper) = keeper.upgrade() else {
                            return;
                        };
                        if came {
                            let _ = keeper.ask_devices().await;
                        }
                        keeper.tell(&online).await.unwrap_or(true)
                    };
                    let again = if waits { pause } else { RETRY_SLOWEST };
                    tokio::select! {
                        changed = devices.changed() => if changed.is_err() {
                            return;
                        },
                        () = tokio::time::sleep(again) => {
                            pause = (pause * 2).min(TELL_SLOWEST);
                        }
                        () = tell_again.notified() => pause = TELL_FIRST,
                    }
                }
            }
        }));
    }

    // MARK: Looking

    async fn look(&self, project: ProjectId) -> Result<Option<Look>, CoreError> {
        let core = self.core()?;
        let found = core
            .read_blocking(move |conn| {
                if project == ProjectId::GENERAL || !ops::project_is_live(conn, project)? {
                    return Ok(None);
                }
                Ok(Some((
                    ops::project_settings(conn, project)?,
                    chats::folder(conn, project)?,
                    project_code::get(conn, project)?,
                )))
            })
            .await?;
        let Some((settings, folder, row)) = found else {
            return Ok(None);
        };
        let me = core.device_id();
        if me.is_none() && matches!(settings.storage, StorageMode::OneDevice { .. }) {
            // Before the mesh is attached this device doesn't know which one
            // it is, and so not whether the project lives here: what was
            // asked for stays as it is until it does.
            return Err(CoreError::Invalid {
                message: "This device isn't ready yet.".into(),
            });
        }
        let elsewhere = settings
            .code
            .on
            .as_ref()
            .is_some_and(|on| Some(on) != me.as_ref() && core.may_exist(on));
        let address = settings
            .code
            .address
            .as_deref()
            .and_then(RepoAddress::parse);
        let folder = folder.map(PathBuf::from);
        let git = settings.storage == StorageMode::Git;
        let only_here = matches!(
            &settings.storage,
            StorageMode::OneDevice { device } if Some(device) == me.as_ref()
        );
        let here = only_here || !matches!(settings.storage, StorageMode::OneDevice { .. });
        let (contents, found) = match folder.as_ref() {
            None => (Contents::Empty, Found::NoFolder),
            // Nothing to set up here, but it may be where the files are.
            Some(folder) if !here => {
                let at = folder.clone();
                let contents = tokio::task::spawn_blocking(move || git::contents(&at))
                    .await
                    .map_err(|error| CoreError::from(Caught::from(error)))?;
                (contents, Found::NoFolder)
            }
            Some(folder) => {
                let at = folder.clone();
                let (is_dir, contents) =
                    tokio::task::spawn_blocking(move || (at.is_dir(), git::contents(&at)))
                        .await
                        .map_err(|error| CoreError::from(Caught::from(error)))?;
                let expected = elsewhere || (git && address.is_some());
                let found = match &contents {
                    _ if !is_dir => Found::Broken("The project's folder isn't there any more."),
                    Contents::Unreadable => Found::Broken("The project's folder can't be read."),
                    Contents::Checkout => Found::Ready,
                    Contents::Empty if expected => Found::Missing,
                    Contents::Empty => Found::New,
                    Contents::Files => match git::foreign_repository(folder).await {
                        // Part of a bigger repository.
                        None if git::repository_around(folder).is_some() => Found::Ready,
                        _ if git && expected => Found::OtherFiles,
                        Some(around) => Found::Inside(around),
                        None => Found::Ready,
                    },
                };
                (contents, found)
            }
        };
        // An empty folder may not be a new project's: which device has the
        // code may not have synced yet. How it stood before says nothing.
        let arriving = match (&found, &folder) {
            (Found::New, _) if git => self.git_arriving(project).await?,
            (Found::Ready, Some(folder)) if git && contents == Contents::Checkout => {
                self.git_fills(project, folder).await?
            }
            _ => false,
        };
        let found = if arriving { Found::Arriving } else { found };
        let copy_from = settings
            .code
            .on
            .as_deref()
            .filter(|_| only_here && elsewhere && found == Found::Missing)
            .and_then(DeviceId::from_hex);
        Ok(Some(Look {
            git,
            code: settings.code,
            address,
            folder,
            row,
            contents,
            found,
            copy_from,
        }))
    }

    /// Keeps for every device where the project's files can come from, the
    /// first time this one knows.
    async fn remember(&self, project: ProjectId, look: &Look) -> Result<(), CoreError> {
        if matches!(look.contents, Contents::Empty | Contents::Unreadable)
            || look.folder.is_none()
            || look.found == Found::Arriving
        {
            return Ok(());
        }
        let core = self.core()?;
        let on = match &look.code.on {
            Some(on) if core.may_exist(on) => None,
            _ => core.device_id(),
        };
        let address = match (&look.folder, &look.contents) {
            (Some(folder), Contents::Checkout) if look.git && look.address.is_none() => {
                git::origin(folder).await
            }
            _ => None,
        };
        if on.is_none() && address.is_none() {
            return Ok(());
        }
        let was = look.code.clone();
        core.store()
            .write(move |ctx| {
                // Another device's word may have arrived meanwhile.
                if ops::project_settings(ctx.conn(), project)?.code != was {
                    return Ok(());
                }
                ctx.set_project_code(
                    project,
                    &ProjectCode {
                        address: address.map(|a| a.to_string()).or(was.address),
                        on: on.or(was.on),
                    },
                )
            })
            .await?;
        Ok(())
    }

    async fn look_after_all(self: &Arc<Self>) -> Result<(), CoreError> {
        let core = self.core()?;
        let projects = core.read_blocking(project_code::with_folder).await?;
        for project in projects {
            let _ = self.look_after(project).await;
        }
        Ok(())
    }

    /// Brings the project's state here in line with its folder, and goes on
    /// with a download that was asked for.
    async fn look_after(self: &Arc<Self>, project: ProjectId) -> Result<Option<Look>, CoreError> {
        let look = self.look(project).await?;
        if self.downloading(project) {
            return Ok(look);
        }
        let Some(look) = look else {
            self.core()?
                .store()
                .write(move |ctx| project_code::clear(ctx, project))
                .await?;
            return Ok(None);
        };
        self.remember(project, &look).await?;
        let wanted = look.wanted().is_some();
        let text;
        let state = match &look.found {
            Found::NoFolder => None,
            Found::Ready => Some((CodeState::Ready, "", false)),
            Found::New => Some((CodeState::Ready, "", look.git && wanted)),
            Found::Missing if look.fetches() && wanted => {
                let due = lock(&self.due).get(&project).map(|(at, _)| *at);
                if due.is_none_or(|at| at <= Instant::now()) {
                    self.fetch(project, Source::Anywhere);
                }
                return Ok(Some(look));
            }
            Found::Missing if look.git => Some((CodeState::FolderEmpty, NO_CODE, false)),
            Found::Missing if let Some(from) = &look.copy_from => {
                text = files_on(&self.core()?.device_name(from));
                Some((CodeState::FolderEmpty, text.as_str(), false))
            }
            Found::Missing => Some((CodeState::FolderEmpty, NOT_SYNCED, false)),
            Found::OtherFiles => Some((CodeState::OtherFiles, OTHER_FILES, false)),
            Found::Inside(around) => {
                text = format!(
                    "The project's folder lies inside another repository ({}). Agents are told \
                     that its history isn't this project's.",
                    around.display()
                );
                Some((CodeState::InsideRepository, text.as_str(), false))
            }
            Found::Arriving => {
                self.after_move(project).await;
                if wanted {
                    self.progress(project, CodeState::Downloading, MOVING.into(), true)
                        .await?;
                }
                return Ok(Some(look));
            }
            Found::Broken(why) => Some((CodeState::Failed, *why, false)),
        };
        let settled = matches!(look.found, Found::Ready | Found::Inside(_));
        let was = look.row.as_ref().map(|row| row.state);
        let state = state.map(|(state, problem, wanted)| (state, problem.to_owned(), wanted));
        let seen = look.row.clone();
        self.core()?
            .store()
            .write(move |ctx| {
                // Asked for since: that write has everything looked at again.
                if project_code::get(ctx.conn(), project)? == seen {
                    keep(ctx, project, state)?;
                }
                Ok(())
            })
            .await?;
        if settled {
            lock(&self.due).remove(&project);
        }
        // A chat can start in a new project's empty folder, too.
        if (settled || look.found == Found::New)
            && was.is_none_or(|was| was != CodeState::Ready && was != CodeState::InsideRepository)
        {
            self.core()?.chats().code_arrived(project).await;
        }
        Ok(Some(look))
    }

    /// How the download goes that was asked for.
    async fn progress(
        &self,
        project: ProjectId,
        state: CodeState,
        problem: String,
        wanted: bool,
    ) -> Result<(), CoreError> {
        self.core()?
            .store()
            .write(move |ctx| project_code::progress(ctx, project, state, &problem, wanted))
            .await?;
        Ok(())
    }

    fn next_due(&self) -> Instant {
        let now = Instant::now();
        lock(&self.due)
            .values()
            .map(|(at, _)| *at)
            .filter(|at| *at > now)
            .min()
            .unwrap_or(now + RETRY_SLOWEST)
    }

    // MARK: Asking for the code

    /// The user here, or `by`, wants the project's code in its folder here.
    pub(crate) async fn set_up(
        self: &Arc<Self>,
        project: ProjectId,
        by: Option<DeviceId>,
    ) -> Result<(), CoreError> {
        self.set_up_with(project, by, false).await
    }

    /// With `copy`, they asked for it in so many words: only that copies
    /// the files of a project that is to live here. A folder that was just
    /// chosen doesn't.
    pub(crate) async fn set_up_with(
        self: &Arc<Self>,
        project: ProjectId,
        by: Option<DeviceId>,
        copy: bool,
    ) -> Result<(), CoreError> {
        let Some(look) = self.look(project).await? else {
            return if project == ProjectId::GENERAL {
                Ok(())
            } else {
                Err(CoreError::not_found("project"))
            };
        };
        let copies = copy && look.copy_from.is_some();
        if copies || (look.git && matches!(look.found, Found::Missing | Found::New)) {
            let by = by.map(|by| by.to_hex());
            self.core()?
                .store()
                .write(move |ctx| project_code::want(ctx, project, by.as_deref(), copies))
                .await?;
            // After the write: a try that ended meanwhile has set its own
            // wait, which this asking ends.
            if !self.try_after(project) {
                lock(&self.due).remove(&project);
            }
        }
        self.look_after(project).await.map(drop)
    }

    /// Whether a chat finds the project's files here; it is about to start,
    /// so missing code is fetched.
    pub(crate) async fn here(self: &Arc<Self>, project: ProjectId) -> CodeHere {
        let Ok(Some(look)) = self.look_after(project).await else {
            return CodeHere::Yes;
        };
        match look.found {
            Found::Arriving => {
                // If the Move fails, the chat still waits for the code.
                let kept = match self.core() {
                    Ok(core) => core
                        .store()
                        .write(move |ctx| project_code::want(ctx, project, None, false))
                        .await
                        .map_err(CoreError::from),
                    Err(error) => Err(error),
                };
                match kept {
                    Ok(_) => CodeHere::Coming(MOVING.into()),
                    Err(_) => CodeHere::Missing(NO_CODE.into()),
                }
            }
            // The folder is about to be replaced, or was just now.
            Found::Ready | Found::New if self.downloading(project) => {
                CodeHere::Coming(COMING.into())
            }
            // A copy is never begun by a chat: the user asks for it.
            Found::Missing if look.copy_from.is_some() => match (look.wanted(), &look.copy_from) {
                (Some(row), _) if !row.problem.is_empty() => CodeHere::Coming(row.problem.clone()),
                (Some(_), _) => CodeHere::Coming(COPYING.into()),
                (None, Some(from)) => match self.core() {
                    Ok(core) => CodeHere::Missing(files_on(&core.device_name(from))),
                    Err(_) => CodeHere::Missing(NOT_SYNCED.into()),
                },
                (None, None) => CodeHere::Missing(NOT_SYNCED.into()),
            },
            Found::Missing if look.git => {
                match look.wanted().cloned() {
                    Some(row) if !row.problem.is_empty() => {
                        return CodeHere::Coming(row.problem);
                    }
                    Some(_) => {}
                    None => {
                        if self.set_up(project, None).await.is_err() {
                            return CodeHere::Missing(NO_CODE.into());
                        }
                    }
                }
                CodeHere::Coming(COMING.into())
            }
            Found::Missing => CodeHere::Missing(NOT_SYNCED.into()),
            Found::OtherFiles => CodeHere::Missing(OTHER_FILES.into()),
            _ => CodeHere::Yes,
        }
    }

    /// The user made it a git project here: every device it is on gets the
    /// code, from the address of the repository here if there is one.
    pub(crate) async fn became_git(self: &Arc<Self>, project: ProjectId) -> Result<(), CoreError> {
        let core = self.core()?;
        if let Some(look) = self.look(project).await?
            && let (Contents::Checkout, Some(folder)) = (&look.contents, &look.folder)
        {
            let code = ProjectCode {
                address: git::origin(folder).await.map(|a| a.to_string()),
                on: core.device_id().or(look.code.on.clone()),
            };
            if code != look.code {
                core.store()
                    .write(move |ctx| ctx.set_project_code(project, &code))
                    .await?;
            }
        }
        let asks = core
            .paired_devices()
            .into_iter()
            .map(|device| Ask {
                project,
                about: device.to_hex(),
                device: device.to_hex(),
                put: true,
            })
            .collect();
        self.ask(asks).await?;
        self.set_up(project, None).await
    }

    /// The user put the project on `device` from here (or took it away): it
    /// may get the code from here, and from the others that let this one say
    /// so.
    pub(crate) async fn put_on(
        &self,
        project: ProjectId,
        device: DeviceId,
        on: bool,
    ) -> Result<(), CoreError> {
        let core = self.core()?;
        if project == ProjectId::GENERAL {
            // It has no code.
            return Ok(());
        }
        let others = core.paired_devices();
        // Kept before the write is seen: the device must hear that the user
        // said it just now, or one that was shut out before stays so.
        let (just_said, now) = (
            Arc::clone(&self.just_said),
            (Instant::now(), core.store().now_ms()),
        );
        core.store()
            .write(move |ctx| {
                if on && !ops::project_is_live(ctx.conn(), project)? {
                    return Err(StoreError::NotFound("project"));
                }
                let about = device.to_hex();
                project_code::share(ctx, project, &about, on)?;
                let mut said = Vec::new();
                for other in others {
                    let itself = other == device;
                    // It asks for the code again, now that it may have it.
                    if itself && !on {
                        continue;
                    }
                    let ask = Ask {
                        project,
                        device: other.to_hex(),
                        about: about.clone(),
                        put: on,
                    };
                    said.push(project_code::ask(ctx, &ask)?);
                }
                lock(&just_said).extend(said.into_iter().map(|seq| (seq, now)));
                Ok(())
            })
            .await?;
        self.tell_again.notify_one();
        Ok(())
    }

    async fn ask(&self, asks: Vec<Ask>) -> Result<(), CoreError> {
        self.core()?
            .store()
            .write(move |ctx| {
                asks.iter()
                    .try_for_each(|ask| project_code::ask(ctx, ask).map(drop))
            })
            .await?;
        self.tell_again.notify_one();
        Ok(())
    }

    /// Tells the devices online what they still have to hear. Returns
    /// whether something is left.
    async fn tell(&self, online: &HashSet<String>) -> Result<bool, CoreError> {
        let core = self.core()?;
        let asks = core
            .read_blocking(|conn| {
                project_code::asks(conn)?
                    .into_iter()
                    .map(|(seq, ask)| {
                        let live = ops::project_is_live(conn, ask.project)?;
                        let git = live
                            && ops::project_settings(conn, ask.project)?.storage
                                == StorageMode::Git;
                        // Changed back, or deleted, before the device heard.
                        let counts = live && (git || ask.about != ask.device);
                        Ok((seq, ask, counts))
                    })
                    .collect::<Result<Vec<_>, StoreError>>()
            })
            .await?;
        let mut left = false;
        for (seq, ask, counts) in asks {
            // What the user does right now, until the device heard it. This
            // device's own clock counts too: the other stops while it sleeps.
            let now = lock(&self.just_said).get(&seq).is_some_and(|&(at, ms)| {
                let passed = core.store().now_ms().checked_sub(ms);
                at.elapsed() < JUST_NOW
                    && passed.is_some_and(|ms| u128::from(ms) < JUST_NOW.as_millis())
            });
            let known = DeviceId::from_hex(&ask.device)
                .filter(|_| core.may_exist(&ask.device) && core.may_exist(&ask.about));
            let done = match known {
                None => true,
                Some(_) if !counts => true,
                Some(_) if !online.contains(&ask.device) => false,
                // The user said something else since this list was read.
                Some(_)
                    if !core
                        .read_blocking(move |conn| project_code::is_pending(conn, seq))
                        .await? =>
                {
                    true
                }
                Some(device) => {
                    let project = ask.project.to_string();
                    let action = if ask.about == ask.device {
                        Action::SetUpProject {
                            project,
                            asked: false,
                        }
                    } else {
                        Action::ShareProject {
                            project,
                            device: ask.about.clone(),
                            put: ask.put,
                            now,
                        }
                    };
                    let said = core.act_on(device, action).await;
                    if said.is_ok() && ask.put && ask.about != ask.device {
                        // That one may have been refused the code before.
                        let again = Ask {
                            device: ask.about.clone(),
                            ..ask.clone()
                        };
                        self.ask(vec![again]).await?;
                        left = true;
                    }
                    // The project may not have synced there yet.
                    !matches!(
                        said,
                        Err(CoreError::Unreachable { .. }
                            | CoreError::NotFound { .. }
                            | CoreError::Storage { .. })
                    )
                }
            };
            if done {
                lock(&self.just_said).remove(&seq);
                core.store()
                    .write(move |ctx| project_code::answered(ctx, seq))
                    .await?;
            } else {
                left = true;
            }
        }
        Ok(left)
    }

    // MARK: Fetching

    /// A device came online: it may have what a download here waits for.
    async fn ask_devices(self: &Arc<Self>) -> Result<(), CoreError> {
        let wanted = self.core()?.read_blocking(project_code::wanted).await?;
        for project in wanted {
            if self.try_after(project) {
                continue;
            }
            self.fetch(project, Source::Devices);
        }
        Ok(())
    }

    fn fetch(self: &Arc<Self>, project: ProjectId, source: Source) {
        let Some(core) = self.core.upgrade() else {
            return;
        };
        if !lock(&self.running).insert(project) {
            return;
        }
        let running = Running(Arc::clone(self), project);
        core.runtime().spawn(async move {
            let keeper = Arc::clone(&running.0);
            let result = aitvaras_contain::caught(keeper.attempt(project, source)).await;
            if !matches!(result, Ok(Ok(()))) {
                keeper.again_in(project, RETRY_FIRST);
            }
            drop(running);
            if lock(&keeper.once_more).remove(&project) {
                lock(&keeper.due).remove(&project);
            }
            // What waits hears that it's here, or what is missing now.
            let _ = keeper.look_after(project).await;
            if let Ok(core) = keeper.core() {
                core.chats().code_arrived(project).await;
            }
        });
    }

    /// Looks again soon at a folder that is busy: no try that failed.
    fn soon(&self, project: ProjectId) {
        let at = Instant::now() + RETRY_BUSY;
        lock(&self.due)
            .entry(project)
            .and_modify(|due| due.0 = at)
            .or_insert((at, 0));
    }

    /// Looks again when the Move into the folder ended, or soon.
    async fn after_move(&self, project: ProjectId) {
        lock(&self.moving).insert(project);
        self.soon(project);
        // It may have ended since it was seen.
        if matches!(self.git_arriving(project).await, Ok(false)) {
            self.move_ended();
        }
    }

    fn again_in(&self, project: ProjectId, wait: Duration) {
        let mut due = lock(&self.due);
        let tries = due.get(&project).map_or(0, |(_, tries)| *tries);
        due.insert(project, (Instant::now() + wait, tries + 1));
    }

    async fn attempt(
        self: &Arc<Self>,
        project: ProjectId,
        source: Source,
    ) -> Result<(), CoreError> {
        let core = self.core()?;
        let _slot = self.slots.acquire().await;
        let Some(look) = self.look(project).await? else {
            return Ok(());
        };
        let row = look.wanted().cloned();
        let (Some(folder), Some(row)) = (look.folder, row) else {
            return Ok(());
        };
        if !(look.git || look.copy_from.is_some()) || look.found != Found::Missing {
            return Ok(());
        }
        let asker = Asker(Arc::downgrade(&core), row.asked_by.clone());
        if !asker.may_still().await {
            return self
                .progress(project, CodeState::FolderEmpty, NO_CODE.into(), false)
                .await;
        }
        let busy = if self.git_arriving(project).await? {
            Some(MOVING)
        } else if core
            .read_blocking(move |conn| project_code::in_use(conn, project))
            .await?
        {
            Some(IN_USE)
        } else {
            None
        };
        if let Some(why) = busy {
            if why == MOVING {
                self.after_move(project).await;
            } else {
                self.soon(project);
            }
            return self
                .progress(project, CodeState::Downloading, why.into(), true)
                .await;
        }
        let mover = self.mover.get().and_then(Weak::upgrade);
        if let Some(from) = look.copy_from {
            return self.copy(project, from, folder, &row, asker, mover).await;
        }
        let address = look.address;
        let reference = row
            .asked_by
            .as_deref()
            .map(|by| format!("request from device {}", by.get(..12).unwrap_or(by)));
        let mut missing = None;
        if let (Source::Anywhere, Some(address)) = (source, &address) {
            self.progress(project, CodeState::Downloading, String::new(), true)
                .await?;
            let input = serde_json::json!({
                "project": project,
                "address": address.as_str(),
                "folder": folder,
            });
            let title = format!("Download the project's code from {}", address.host());
            let (from, to, id) = (address.clone(), folder.clone(), project.0);
            let asker = asker.clone();
            let work = async move {
                // Not stopped halfway: its folder would stay behind.
                let staging = Staging::new(&to, id).await?;
                let fetched = asker.while_allowed(async {
                    git::may_read(&from).await?;
                    staging.clone_from(&from).await
                });
                fetched.await?;
                asker.settle(project, staging).await
            };
            let tool = CodeTool::new(DOWNLOAD_CODE_TOOL, title, work);
            match core
                .run_code_tool(tool, input, project, reference.clone())
                .await
            {
                Ok(()) => {
                    core.chats().folder_replaced(project).await;
                    return Ok(());
                }
                Err(error) => missing = Some(error),
            }
        }
        let another = !matches!(
            missing,
            Some(CloneError::Files | CloneError::NoSpace | CloneError::NoGit)
        ) && asker.may_still().await;
        let mut without = None;
        let mut lost = false;
        if let (true, Some(mover)) = (another, mover) {
            for device in core.online_devices() {
                let asked = tokio::select! {
                    biased;
                    () = asker.lost() => break,
                    asked = mover.ask_for_code(device, project) => asked,
                };
                let offer = match asked {
                    Asked::Offer(offer) => offer,
                    Asked::Nothing => {
                        if look.code.on.as_deref() == Some(&*device.to_hex()) {
                            without = Some(core.device_name(&device));
                        }
                        continue;
                    }
                    Asked::Refused => continue,
                    Asked::Unreachable => {
                        lost = true;
                        continue;
                    }
                };
                self.progress(project, CodeState::Downloading, String::new(), true)
                    .await?;
                let name = core.device_name(&device);
                let input = serde_json::json!({
                    "project": project,
                    "from": device.to_hex(),
                    "fromName": name,
                    "folder": folder,
                });
                let title = format!("Get the project's code from {name}");
                let work = receive(
                    Arc::clone(&mover),
                    device,
                    offer,
                    folder.clone(),
                    project,
                    address.clone(),
                    asker.clone(),
                );
                let tool = CodeTool::new(DOWNLOAD_CODE_TOOL, title, work);
                match core
                    .run_code_tool(tool, input, project, reference.clone())
                    .await
                {
                    Ok(()) => {
                        core.chats().folder_replaced(project).await;
                        return Ok(());
                    }
                    Err(error) => {
                        // What the server said is what the user can fix.
                        missing.get_or_insert(error);
                    }
                }
            }
        }
        if source == Source::Devices && missing.is_none() && without.is_none() && !lost {
            // Nothing new: what the last full try said still holds.
            return self.progress(project, row.state, row.problem, true).await;
        }
        let (state, mut problem, wait) = verdict(missing.as_ref(), address.as_ref());
        if let (None, Some(name)) = (&missing, without) {
            problem = format!(
                "{name} has this project's files, but no code it can give to this device. Its \
                 folder has to be a git repository with a commit."
            );
        }
        let tries = lock(&self.due).get(&project).map_or(0, |(_, tries)| *tries);
        let more = 2u32.saturating_pow(tries.min(9));
        let wait = match wait {
            // It may never count as gone, so nothing says that it's back.
            _ if lost => RETRY_BUSY * more,
            Some(wait) => wait,
            None => RETRY_FIRST * more,
        };
        self.again_in(project, wait.min(RETRY_SLOWEST));
        let wanted = state != CodeState::OtherFiles;
        self.progress(project, state, problem, wanted).await
    }
}

impl Keeper {
    /// Copies the project's files from `from`, the device that has them, to
    /// this one, where the project is to live.
    async fn copy(
        self: &Arc<Self>,
        project: ProjectId,
        from: DeviceId,
        folder: PathBuf,
        row: &Code,
        asker: Asker,
        mover: Option<Arc<Mover>>,
    ) -> Result<(), CoreError> {
        let core = self.core()?;
        let name = core.device_name(&from);
        let rarely = Some(RETRY_SLOWEST);
        self.progress(project, CodeState::Downloading, String::new(), true)
            .await?;
        let asked = match &mover {
            Some(mover) => tokio::select! {
                biased;
                () = asker.lost() => {
                    return self
                        .progress(project, CodeState::FolderEmpty, files_on(&name), false)
                        .await;
                }
                asked = mover.ask_for_files(from, project) => asked,
            },
            None => AskedFiles::Unreachable,
        };
        let failed = match (asked, mover) {
            (AskedFiles::Offer(offer), Some(mover)) => {
                let input = serde_json::json!({
                    "project": project,
                    "from": from.to_hex(),
                    "fromName": name,
                    "folder": folder,
                });
                let title = format!("Copy the project's files from {name}");
                let work = receive_files(mover, from, offer, folder, project, asker);
                let tool = CodeTool::new(COPY_FILES_TOOL, title, work);
                let reference = row
                    .asked_by
                    .as_deref()
                    .map(|by| format!("request from device {}", by.get(..12).unwrap_or(by)));
                match core.run_code_tool(tool, input, project, reference).await {
                    Ok(()) => {
                        // The files are here now: a device the project moves
                        // to later takes them from this one.
                        let me = core.device_id();
                        core.store()
                            .write(move |ctx| {
                                let was = ops::project_settings(ctx.conn(), project)?.code;
                                let code = ProjectCode { on: me, ..was };
                                ctx.set_project_code(project, &code)
                            })
                            .await?;
                        core.chats().folder_replaced(project).await;
                        return Ok(());
                    }
                    Err(CloneError::NoSpace) => (
                        CodeState::Failed,
                        "There isn't enough space on this device for the project's files.".into(),
                        rarely,
                    ),
                    Err(CloneError::Unreachable) => (
                        CodeState::WaitingForDevice,
                        format!("{name} can't be reached any more. The copy goes on once it is."),
                        None,
                    ),
                    Err(CloneError::Files) => (
                        CodeState::Failed,
                        "Files appeared in the folder meanwhile. Nothing was changed.".into(),
                        rarely,
                    ),
                    Err(error) => (
                        CodeState::Failed,
                        format!("The copy didn't work: {error}"),
                        rarely,
                    ),
                }
            }
            (AskedFiles::Nothing, _) => (
                CodeState::Failed,
                format!("{name} has no files in this project's folder that it can read."),
                rarely,
            ),
            (AskedFiles::Failed(why), _) => {
                let why: String = why.chars().filter(|c| !c.is_control()).take(300).collect();
                (
                    CodeState::Failed,
                    format!("{name} can't give this project's files. {why}"),
                    rarely,
                )
            }
            (AskedFiles::Refused, _) => (
                CodeState::Failed,
                format!(
                    "{name} doesn't give this project's files to this device. Let this device \
                     use {name}, or start the copy on {name}."
                ),
                // Asked for on that device, its word may be a moment behind.
                match lock(&self.due).get(&project) {
                    Some((_, tries)) if *tries > 0 => rarely,
                    _ => Some(RETRY_BUSY),
                },
            ),
            (AskedFiles::Unreachable | AskedFiles::Offer(_), _) => (
                CodeState::WaitingForDevice,
                format!(
                    "{name} has this project's files and can't be reached. Open Aitvaras there."
                ),
                rarely,
            ),
        };
        let (state, problem, wait) = failed;
        let tries = lock(&self.due).get(&project).map_or(0, |(_, tries)| *tries);
        let wait = wait.unwrap_or(RETRY_FIRST * 2u32.saturating_pow(tries.min(9)));
        self.again_in(project, wait.min(RETRY_SLOWEST));
        self.progress(project, state, problem, true).await
    }
}

async fn receive_files(
    mover: Arc<Mover>,
    device: DeviceId,
    offer: FilesOffer,
    folder: PathBuf,
    project: ProjectId,
    asker: Asker,
) -> Result<(), CloneError> {
    // Not stopped halfway: its folder would stay behind.
    let staging = Staging::new(&folder, project.0).await?;
    asker
        .while_allowed(mover.fetch_files(device, &offer, &staging))
        .await?;
    asker.settle(project, staging).await
}

fn keep(
    ctx: &mut WriteCtx<'_>,
    project: ProjectId,
    state: Option<(CodeState, String, bool)>,
) -> Result<(), StoreError> {
    match state {
        Some((state, problem, wanted)) => project_code::set(ctx, project, state, &problem, wanted),
        None => project_code::clear(ctx, project),
    }
}

/// Who asked for a download. `None`: the user here, or a chat here.
#[derive(Clone)]
struct Asker(Weak<Core>, Option<String>);

impl Asker {
    /// Whether they may (still) use this device.
    async fn may_still(&self) -> bool {
        let Some(by) = self.1.clone() else {
            return true;
        };
        match self.0.upgrade() {
            Some(core) => core
                .read_blocking(move |conn| access::may_use(conn, &by))
                .await
                .unwrap_or(false),
            None => false,
        }
    }

    /// Ends once they may no longer use this device.
    async fn lost(&self) {
        let Some(core) = self.0.upgrade().filter(|_| self.1.is_some()) else {
            return std::future::pending().await;
        };
        // From before the permission is read, so no change is missed.
        let mut changes = core.store().subscribe();
        drop(core);
        while self.may_still().await {
            use tokio::sync::broadcast::error::RecvError;
            loop {
                match changes.recv().await {
                    Ok(Change::Devices) | Err(RecvError::Lagged(_)) => break,
                    Ok(_) => {}
                    Err(RecvError::Closed) => return,
                }
            }
        }
    }

    /// Does `work`, which stops at once when they lose the permission.
    async fn while_allowed<T>(
        &self,
        work: impl Future<Output = Result<T, CloneError>>,
    ) -> Result<T, CloneError> {
        tokio::select! {
            biased;
            () = self.lost() => Err(CloneError::Other(NO_LONGER.into())),
            done = work => done,
        }
    }

    /// Puts what arrived in place once no chat works there, unless they
    /// lost the permission while it was on its way.
    async fn settle(&self, project: ProjectId, staging: Staging) -> Result<(), CloneError> {
        self.while_allowed(self.unused(project)).await?;
        if !self.may_still().await {
            return Err(CloneError::Other(NO_LONGER.into()));
        }
        staging.settle().await
    }

    /// Waits until no chat works in the project's folder.
    async fn unused(&self, project: ProjectId) -> Result<(), CloneError> {
        let ends = Instant::now() + WORK_ENDS;
        while let Some(core) = self.0.upgrade()
            && core
                .read_blocking(move |conn| project_code::in_use(conn, project))
                .await
                .unwrap_or(true)
        {
            if Instant::now() > ends {
                return Err(CloneError::Other(IN_USE.into()));
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        Ok(())
    }
}

async fn receive(
    mover: Arc<Mover>,
    device: DeviceId,
    offer: CodeOffer,
    folder: PathBuf,
    project: ProjectId,
    address: Option<RepoAddress>,
    asker: Asker,
) -> Result<(), CloneError> {
    // Not stopped halfway: its folder would stay behind.
    let staging = Staging::new(&folder, project.0).await?;
    asker
        .while_allowed(mover.fetch_code(device, &offer, &staging, address.as_ref()))
        .await?;
    asker.settle(project, staging).await
}

/// What a failed download means for the user, and when it is tried again by
/// itself (`None`: soon, then less and less often).
fn verdict(
    missing: Option<&CloneError>,
    address: Option<&RepoAddress>,
) -> (CodeState, String, Option<Duration>) {
    let host = address.map_or("the server", RepoAddress::host);
    let device = "or open Aitvaras on a device that has the code";
    let rarely = Some(RETRY_SLOWEST);
    match missing {
        None => (
            CodeState::WaitingForDevice,
            "Only another device has this project's code, and none that may give it to this one \
             is online. Open Aitvaras there."
                .into(),
            rarely,
        ),
        Some(CloneError::NoAccess) => (
            CodeState::NeedsSignIn,
            format!(
                "This device can't read the project's repository on {host}. Sign in to {host} \
                 with git here, {device}."
            ),
            rarely,
        ),
        Some(CloneError::UnknownServer) => (
            CodeState::NeedsSignIn,
            format!(
                "This device never connected to {host} with SSH. Connect to it once in a \
                 terminal here and check its key, {device}."
            ),
            rarely,
        ),
        Some(CloneError::Unreachable) => (
            CodeState::Failed,
            match address {
                Some(_) => format!("{host} can't be reached, or the download broke off."),
                None => "The other device can't be reached any more.".into(),
            },
            None,
        ),
        Some(CloneError::NoSpace) => (
            CodeState::Failed,
            "There isn't enough space on this device for the project's code.".into(),
            rarely,
        ),
        Some(CloneError::NoGit) => (
            CodeState::Failed,
            "Git isn't installed on this device.".into(),
            rarely,
        ),
        Some(CloneError::Files) => (CodeState::OtherFiles, OTHER_FILES.into(), rarely),
        Some(CloneError::Other(why)) => (
            CodeState::Failed,
            format!("The download failed: {why}"),
            None,
        ),
    }
}

type Work<T> = Pin<Box<dyn Future<Output = Result<T, CloneError>> + Send>>;

/// One download, or one device given the code: it passes this device's
/// policy and is logged with where the code came from or went. Made for one
/// call and never registered, so no agent can call it.
pub(crate) struct CodeTool<T> {
    definition: ToolDefinition,
    work: Mutex<Option<Work<T>>>,
    result: Arc<Mutex<Option<Result<T, CloneError>>>>,
}

impl<T> std::fmt::Debug for CodeTool<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CodeTool")
            .field("name", &self.definition.name)
            .finish_non_exhaustive()
    }
}

impl<T: Send + 'static> CodeTool<T> {
    pub(crate) fn new(
        name: &str,
        title: String,
        work: impl Future<Output = Result<T, CloneError>> + Send + 'static,
    ) -> Self {
        CodeTool {
            definition: ToolDefinition {
                name: name.to_owned(),
                title,
                description: if [COPY_FILES_TOOL, SEND_FILES_TOOL].contains(&name) {
                    "Copies a project's files to the one device of the user it is to live on."
                } else {
                    "Gets a git project's code from its repository or between the user's devices."
                }
                .to_owned(),
                risk: Risk::ReversibleWrite,
                input_schema: serde_json::json!({"type": "object"}),
                annotations: None,
                always_asks: false,
            },
            work: Mutex::new(Some(Box::pin(work))),
            result: Arc::default(),
        }
    }
}

#[async_trait]
impl<T: Send + 'static> Tool for CodeTool<T> {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _input: &serde_json::Value) -> String {
        self.definition.title.clone()
    }

    async fn run(&self, _input: serde_json::Value) -> Result<ToolOutput, ToolError> {
        let work = lock(&self.work)
            .take()
            .ok_or_else(|| ToolError::Failed("This ran already.".into()))?;
        let result = work.await;
        let said = result.as_ref().map(drop).map_err(ToString::to_string);
        *lock(&self.result) = Some(result);
        match said {
            Ok(()) => Ok(ToolOutput {
                summary: self.definition.title.clone(),
                detail: None,
            }),
            Err(why) => Err(ToolError::Failed(why)),
        }
    }
}

impl Core {
    pub(crate) fn code(&self) -> &Arc<Keeper> {
        &self.keeper
    }

    /// Runs a [`CodeTool`] through this device's policy.
    pub(crate) async fn run_code_tool<T: Send + 'static>(
        &self,
        tool: CodeTool<T>,
        input: serde_json::Value,
        project: ProjectId,
        reference: Option<String>,
    ) -> Result<T, CloneError> {
        let result = Arc::clone(&tool.result);
        let call = ToolCall {
            tool: tool.definition.name.clone(),
            input,
            project: Some(project),
            provenance: Provenance {
                input: reference,
                trigger: Trigger::User,
                ..Provenance::default()
            },
            chat_mode: false,
            mode: Mode::Auto,
        };
        let id = InvocationId::new(self.store().ids().as_ref());
        let answer = self.engine().invoke_tool(id, Arc::new(tool), call).await;
        if let Some(result) = lock(&result).take() {
            return result;
        }
        Err(CloneError::Other(match answer {
            Ok(other) => other.message_for_agent(),
            Err(error) => error.to_string(),
        }))
    }

    /// Gets the project's code into its folder here, or tries again.
    pub async fn set_up_project(&self, project: &str) -> Result<(), CoreError> {
        self.set_up_project_for(project, None).await
    }

    pub(crate) async fn set_up_project_for(
        &self,
        project: &str,
        by: Option<&DeviceId>,
    ) -> Result<(), CoreError> {
        let project = project
            .parse()
            .map_err(|_| CoreError::not_found("project"))?;
        self.keeper.set_up_with(project, by.copied(), true).await
    }

    /// `by` changed the project to git: its code comes here if it has a
    /// folder here. Not found while that change hasn't synced, so `by` says
    /// it again.
    pub(crate) async fn project_became_git(
        &self,
        project: &str,
        by: &DeviceId,
    ) -> Result<(), CoreError> {
        let id: ProjectId = project
            .parse()
            .map_err(|_| CoreError::not_found("project"))?;
        let settings = self
            .read_blocking(move |conn| ops::project_settings(conn, id))
            .await?;
        if settings.storage != StorageMode::Git {
            return Err(CoreError::not_found("project"));
        }
        self.set_up_project_for(project, Some(by)).await
    }

    /// The user put the project on `device`, so it may get the code here, or
    /// took it away again.
    pub(crate) async fn share_project(
        &self,
        project: &str,
        device: &str,
        put: bool,
        now: bool,
    ) -> Result<(), CoreError> {
        let project = project
            .parse()
            .map_err(|_| CoreError::not_found("project"))?;
        if project == ProjectId::GENERAL {
            return Ok(());
        }
        let device = self.known_device(device)?.to_hex();
        self.store()
            .write(move |ctx| {
                if put && !ops::project_is_live(ctx.conn(), project)? {
                    return Err(StoreError::NotFound("project"));
                }
                project_code::heard(ctx, project, &device, put, now)
            })
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only what waited for the Move is due at once.
    #[test]
    fn a_move_that_ended_makes_due_what_waited_for_it() {
        let keeper = Keeper::new(Weak::new());
        let project = |n| ProjectId::from_slice(&[n; 16]).unwrap();
        let (waited, busy) = (project(1), project(2));
        keeper.soon(waited);
        keeper.soon(busy);
        lock(&keeper.moving).insert(waited);
        keeper.move_ended();
        let now = Instant::now();
        let due = |project| lock(&keeper.due)[&project].0;
        assert!(due(waited) <= now);
        assert!(due(busy) > now);
        assert!(lock(&keeper.moving).is_empty());
    }
}
