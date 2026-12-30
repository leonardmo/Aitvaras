//! The commands as apps show them: the list of all, and one's output.

use std::sync::Arc;
use std::time::Duration;

use aitvaras_contain::caught_now;
use tokio::runtime::Handle;
use tokio::sync::watch;
use uuid::Uuid;

use super::output::{Shown, TerminalPatch};
use super::runs::{Run, Runs, State};
use crate::subscription::Subscription;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum CommandState {
    Running,
    /// The command ended; something it started goes on.
    Background,
    Stopping,
    /// It didn't end, by force neither: maybe it has admin rights.
    CantStop,
    /// `code` is `None` when a signal ended it.
    Ended {
        code: Option<i32>,
    },
    StoppedByUser,
    /// Its output broke the terminal, so Aitvaras ended it.
    Unreadable,
}

impl From<State> for CommandState {
    fn from(state: State) -> Self {
        match state {
            State::Running => CommandState::Running,
            State::Left => CommandState::Background,
            State::Stopping | State::Breaking => CommandState::Stopping,
            State::Stuck => CommandState::CantStop,
            State::Ended(code) => CommandState::Ended { code },
            State::Stopped => CommandState::StoppedByUser,
            State::Unreadable => CommandState::Unreadable,
        }
    }
}

/// A command the user ran, while it runs and until its panel closes.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct CommandRow {
    pub id: String,
    pub chat: String,
    /// The answer it is from.
    pub seq: u64,
    pub command: String,
    /// The name of the folder it runs in.
    pub folder: String,
    pub started_ms: u64,
    pub ended_ms: Option<u64>,
    /// Whether anything of it still runs.
    pub running: bool,
    pub state: CommandState,
}

/// The name of the folder a command runs in, as the panel says it.
pub(crate) fn folder_name(folder: &std::path::Path) -> String {
    folder
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

impl CommandRow {
    fn new(run: &Run) -> Self {
        CommandRow {
            id: run.id.to_string(),
            chat: run.chat.to_string(),
            seq: run.seq,
            command: run.command.clone(),
            folder: folder_name(&run.folder),
            started_ms: run.started_ms,
            ended_ms: run.ended_ms,
            running: run.state.runs(),
            state: run.state.into(),
        }
    }
}

#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait CommandsListener: Send + Sync + 'static {
    /// All commands of this device, the oldest first: at most a few dozen,
    /// so always the whole list.
    fn on_commands(&self, commands: Vec<CommandRow>);
}

#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait TerminalListener: Send + Sync + 'static {
    /// A `Reset` first, then what changed, at most once per frame.
    fn on_patches(&self, patches: Vec<TerminalPatch>);
}

pub(crate) fn rows(runs: &[Run]) -> Vec<CommandRow> {
    runs.iter().map(CommandRow::new).collect()
}

pub(crate) fn follow_all(
    runtime: &Handle,
    runs: Arc<Runs>,
    listener: Arc<dyn CommandsListener>,
    frame: Duration,
) -> Subscription {
    let changed = runs.subscribe();
    let mut before = None;
    follow(runtime, changed, frame, move || {
        let now = runs.read(rows);
        if before.as_ref() != Some(&now) {
            before = Some(now.clone());
            listener.on_commands(now);
        }
    })
}

/// `None` when there is no such command.
pub(crate) fn follow_output(
    runtime: &Handle,
    runs: &Runs,
    id: Uuid,
    listener: Arc<dyn TerminalListener>,
    frame: Duration,
) -> Option<Subscription> {
    let screen = runs.screen(id)?;
    let changed = screen.subscribe();
    let mut shown = Shown::default();
    Some(follow(runtime, changed, frame, move || {
        let patches = screen.with(|output| shown.next(output));
        if !patches.is_empty() {
            listener.on_patches(patches);
        }
    }))
}

/// Calls `update` now and after changes, at most once per `frame`, away from
/// the async threads.
fn follow(
    runtime: &Handle,
    mut changed: watch::Receiver<()>,
    frame: Duration,
    update: impl FnMut() + Send + 'static,
) -> Subscription {
    Subscription::from_task(runtime.spawn(async move {
        let mut update = update;
        loop {
            changed.borrow_and_update();
            let result = tokio::task::spawn_blocking(move || {
                // A failure in an app's listener isn't this command's end.
                let _ = caught_now(&mut update);
                update
            })
            .await;
            let Ok(returned) = result else { return };
            update = returned;
            tokio::time::sleep(frame).await;
            if changed.changed().await.is_err() {
                return;
            }
        }
    }))
}
