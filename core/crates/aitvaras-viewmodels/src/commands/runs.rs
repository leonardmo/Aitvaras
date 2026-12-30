//! The commands running on this device, from the click to the end.
//!
//! What a command prints and what the user types stay in this process's
//! memory. The log gets the command and that the user ran it.

use std::path::PathBuf;
use std::process::ExitStatus;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use aitvaras_model::{
    ChatId, CommandWarning, InvocationId, Mode, ProjectId, Provenance, Risk, Tool, ToolDefinition,
    ToolError, ToolOutput, Trigger,
};
use aitvaras_policy::{CallResult, Engine, ToolCall};
use aitvaras_sandbox::spawn::Command;
use aitvaras_sandbox::terminal::{Event, GRACE, Size, Terminal};
use aitvaras_store::{Change, Store, chats};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{mpsc, watch};
use uuid::Uuid;

use super::output::Output;
use super::shell::Shell;
use crate::CoreError;

/// Never registered, so no agent's call can name it.
const TOOL: &str = "terminal.run";
/// Commands that run at once.
const AT_ONCE: usize = 8;
/// Ended ones that are kept for a panel that may still be open.
const KEPT: usize = 24;
/// After the end by force: what still runs then can't be ended.
const FORCED: Duration = Duration::from_secs(1);

/// A command that passed every check of what the user saw.
pub(crate) struct Start {
    pub click: Uuid,
    pub chat: ChatId,
    pub seq: u64,
    pub project: ProjectId,
    pub command: String,
    pub folder: PathBuf,
    pub warnings: Vec<CommandWarning>,
    pub size: Size,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum State {
    Running,
    /// The command ended; something it started goes on.
    Left,
    Stopping,
    /// It took no request to end, by force neither.
    Stuck,
    /// `None`: ended by a signal.
    Ended(Option<i32>),
    /// Ended after the user pressed Stop.
    Stopped,
}

impl State {
    pub(crate) fn runs(self) -> bool {
        !matches!(self, State::Ended(_) | State::Stopped)
    }
}

pub(crate) struct Run {
    pub id: Uuid,
    pub chat: ChatId,
    pub seq: u64,
    pub command: String,
    pub folder: PathBuf,
    pub started_ms: u64,
    pub state: State,
    pub output: Output,
    /// Until it ended.
    terminal: Option<Arc<Terminal>>,
}

/// All commands of this device.
pub(crate) struct Runs {
    store: Store,
    engine: Arc<Engine>,
    shell: Shell,
    list: Mutex<List>,
    /// One start at a time: a doubled click finds the first one's run.
    starting: tokio::sync::Mutex<()>,
    changed: watch::Sender<()>,
}

#[derive(Default)]
struct List {
    runs: Vec<Run>,
    /// Aitvaras quits: nothing starts any more.
    closed: bool,
}

impl Runs {
    pub(crate) fn new(store: Store, engine: Arc<Engine>, shell: Shell) -> Arc<Self> {
        Arc::new(Runs {
            store,
            engine,
            shell,
            list: Mutex::default(),
            starting: tokio::sync::Mutex::default(),
            changed: watch::Sender::new(()),
        })
    }

    fn list(&self) -> MutexGuard<'_, List> {
        self.list.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Told after every change and every output.
    pub(crate) fn subscribe(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    /// Looks at every run, the oldest first.
    pub(crate) fn read<T>(&self, look: impl FnOnce(&[Run]) -> T) -> T {
        look(&self.list().runs)
    }

    pub(crate) fn any_running(&self) -> bool {
        self.read(|runs| runs.iter().any(|run| run.state.runs()))
    }

    fn change(&self, id: Uuid, change: impl FnOnce(&mut Run)) {
        if let Some(run) = self.list().runs.iter_mut().find(|run| run.id == id) {
            change(run);
        }
        self.changed.send_replace(());
    }

    /// Starts a command after the user's click and returns its run: the one
    /// that is there already when this click, or another on the same
    /// suggestion, started it.
    pub(crate) async fn start(self: &Arc<Self>, start: Start) -> Result<Uuid, CoreError> {
        let _one = self.starting.lock().await;
        {
            let list = self.list();
            if list.closed {
                return Err(invalid("Aitvaras is quitting."));
            }
            if let Some(run) = list.runs.iter().find(|run| {
                run.id == start.click
                    || (run.state.runs()
                        && run.chat == start.chat
                        && run.seq == start.seq
                        && run.command == start.command)
            }) {
                return Ok(run.id);
            }
            if list.runs.iter().filter(|run| run.state.runs()).count() >= AT_ONCE {
                return Err(invalid(
                    "Eight commands are running already. Stop one of them first.",
                ));
            }
        }
        let Start {
            click,
            chat,
            seq,
            project,
            command,
            folder,
            warnings,
            size,
        } = start;
        let invocation = InvocationId::from_slice(click.as_bytes())
            .ok_or_else(|| invalid("That click has no ID."))?;
        let tool = Arc::new(RunTool {
            definition: definition(),
            warnings,
            launch: self.shell.launch(&command, &folder),
            size,
            started: Mutex::new(None),
        });
        let call = ToolCall {
            tool: TOOL.to_owned(),
            input: serde_json::json!({ "command": command }),
            project: Some(project),
            provenance: Provenance {
                chat: Some(chat),
                input: Some(seq.to_string()),
                trigger: Trigger::User,
                ..Provenance::default()
            },
            chat_mode: false,
            mode: Mode::Ask,
        };
        let result = self
            .engine
            .invoke_clicked(invocation, tool.clone(), call)
            .await
            .map_err(|error| invalid(&error.to_string()))?;
        match result {
            CallResult::Succeeded(_) => {}
            CallResult::Failed(message) => return Err(invalid(&message)),
            CallResult::Denied { reason } => {
                return Err(invalid(
                    reason.as_deref().unwrap_or("This command can't run."),
                ));
            }
            CallResult::Cancelled => return Err(invalid("Stopped before it ran.")),
        }
        let (terminal, events) = lock(&tool.started)
            .take()
            .ok_or_else(|| invalid("The command didn't start."))?;
        {
            let mut list = self.list();
            // Quit while it started: dropping the terminal ends it.
            if list.closed {
                return Err(invalid("Aitvaras is quitting."));
            }
            while list.runs.iter().filter(|run| !run.state.runs()).count() >= KEPT {
                if let Some(at) = list.runs.iter().position(|run| !run.state.runs()) {
                    list.runs.remove(at);
                }
            }
            list.runs.push(Run {
                id: click,
                chat,
                seq,
                command,
                folder,
                started_ms: self.store.now_ms(),
                state: State::Running,
                output: Output::new(size),
                terminal: Some(Arc::new(terminal)),
            });
        }
        self.changed.send_replace(());
        self.watch(click, chat, events);
        Ok(click)
    }

    /// Follows a command to its end, and ends it when its chat is gone from
    /// this device: nobody would see it any more.
    fn watch(self: &Arc<Self>, id: Uuid, chat: ChatId, mut events: mpsc::Receiver<Event>) {
        let mut changes = self.store.subscribe();
        let runs = self.clone();
        tokio::spawn(async move {
            let mut gone = false;
            loop {
                tokio::select! {
                    event = events.recv() => match event {
                        Some(Event::Output(bytes)) => {
                            runs.change(id, |run| run.output.feed(&bytes));
                        }
                        Some(Event::Left) => runs.change(id, |run| {
                            if run.state == State::Running {
                                run.state = State::Left;
                            }
                        }),
                        Some(Event::Ended(status)) => return runs.ended(id, Some(status)),
                        None => return runs.ended(id, None),
                    },
                    change = changes.recv(), if !gone => {
                        gone = match change {
                            Ok(Change::Chats) | Err(RecvError::Lagged(_)) => {
                                let store = runs.store.clone();
                                let read = move || store.read(|conn| chats::get(conn, chat));
                                matches!(tokio::task::spawn_blocking(read).await, Ok(Ok(None)))
                            }
                            Ok(_) => false,
                            Err(RecvError::Closed) => true,
                        };
                        if gone {
                            runs.stop(id);
                        }
                    }
                }
            }
        });
    }

    fn ended(&self, id: Uuid, status: Option<ExitStatus>) {
        self.change(id, |run| {
            run.state = match run.state {
                State::Stopping | State::Stuck => State::Stopped,
                _ => State::Ended(status.and_then(|status| status.code())),
            };
            run.terminal = None;
        });
    }

    fn terminal(&self, id: Uuid) -> Option<Arc<Terminal>> {
        self.read(|runs| {
            runs.iter()
                .find(|run| run.id == id)
                .and_then(|run| run.terminal.clone())
        })
    }

    /// Types `bytes` into a running command. They go nowhere else.
    pub(crate) fn write(&self, id: Uuid, bytes: Vec<u8>) -> Result<(), CoreError> {
        match self.terminal(id) {
            Some(terminal) if terminal.write(bytes) => Ok(()),
            _ => Err(invalid("The command takes no input any more.")),
        }
    }

    pub(crate) fn resize(&self, id: Uuid, size: Size) {
        if let Some(terminal) = self.terminal(id) {
            // A terminal that just ended has no size to set.
            let _ = terminal.resize(size);
        }
        self.change(id, |run| run.output.resize(size));
    }

    /// Asks a command to end, and ends it by force after [`GRACE`].
    pub(crate) fn stop(self: &Arc<Self>, id: Uuid) {
        let Some(terminal) = self.terminal(id) else {
            return;
        };
        let mut first = false;
        self.change(id, |run| {
            first = run.state.runs() && run.state != State::Stopping;
            if first {
                run.state = State::Stopping;
            }
        });
        if !first {
            return;
        }
        let runs = self.clone();
        tokio::spawn(async move {
            terminal.stop();
            tokio::time::sleep(GRACE).await;
            let _ = tokio::task::spawn_blocking(move || terminal.kill()).await;
            tokio::time::sleep(FORCED).await;
            runs.change(id, |run| {
                if run.state == State::Stopping {
                    run.state = State::Stuck;
                }
            });
        });
    }

    /// Forgets a command that ended, with its output. One that runs stays.
    pub(crate) fn forget(&self, id: Uuid) {
        self.list()
            .runs
            .retain(|run| run.id != id || run.state.runs());
        self.changed.send_replace(());
    }

    /// Ends every command and waits for it, up to the time they have for it.
    /// Nothing starts afterwards.
    pub(crate) async fn shutdown(self: &Arc<Self>) {
        let mut changed = self.subscribe();
        let running: Vec<Uuid> = {
            let mut list = self.list();
            list.closed = true;
            list.runs
                .iter()
                .filter(|run| run.state.runs())
                .map(|run| run.id)
                .collect()
        };
        for id in running {
            self.stop(id);
        }
        let all = async {
            while self.any_running() {
                if changed.changed().await.is_err() {
                    return;
                }
            }
        };
        let _ = tokio::time::timeout(GRACE + FORCED, all).await;
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn invalid(message: &str) -> CoreError {
    CoreError::Invalid {
        message: message.to_owned(),
    }
}

fn definition() -> ToolDefinition {
    ToolDefinition {
        name: TOOL.to_owned(),
        title: "Run a command in the terminal".to_owned(),
        description: "The user runs a command an agent suggested.".to_owned(),
        risk: Risk::Confirmable,
        input_schema: serde_json::json!({
            "type": "object",
            "properties": { "command": { "type": "string" } },
            "required": ["command"],
        }),
        annotations: None,
        always_asks: false,
    }
}

/// One start, made for one click.
struct RunTool {
    definition: ToolDefinition,
    warnings: Vec<CommandWarning>,
    launch: Command,
    size: Size,
    started: Mutex<Option<(Terminal, mpsc::Receiver<Event>)>>,
}

impl std::fmt::Debug for RunTool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunTool").finish_non_exhaustive()
    }
}

#[async_trait::async_trait]
impl Tool for RunTool {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, input: &serde_json::Value) -> String {
        format!("Run {}", input["command"].as_str().unwrap_or_default())
    }

    fn warnings(&self, _input: &serde_json::Value) -> Vec<CommandWarning> {
        self.warnings.clone()
    }

    async fn run(&self, _input: serde_json::Value) -> Result<ToolOutput, ToolError> {
        let (launch, size) = (self.launch.clone(), self.size);
        let started = tokio::task::spawn_blocking(move || Terminal::start(&launch, size))
            .await
            .map_err(|_| ToolError::Failed("The command didn't start.".to_owned()))?
            .map_err(|error| ToolError::Failed(format!("The command didn't start: {error}")))?;
        *lock(&self.started) = Some(started);
        Ok(ToolOutput {
            summary: "Started".to_owned(),
            detail: None,
        })
    }
}
