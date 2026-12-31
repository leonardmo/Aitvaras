//! The commands running on this device, from the click to the end.
//!
//! What a command prints and what the user types stay in this process's
//! memory. The log gets the command and that the user ran it.

use std::path::PathBuf;
use std::process::ExitStatus;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use aitvaras_mesh::DeviceId;
use aitvaras_model::{
    ChatId, CommandWarning, InvocationId, Mode, ProjectId, Provenance, Risk, Tool, ToolDefinition,
    ToolError, ToolOutput, Trigger,
};
use aitvaras_policy::{CallResult, Engine, ToolCall};
use aitvaras_sandbox::terminal::{Event, GRACE, Size, Terminal, UserCommand};
use aitvaras_store::chats::{self, ChatStatus};
use aitvaras_store::{Change, Store, access};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{mpsc, watch};
use uuid::Uuid;

use super::keys::{self, TerminalInput};
use super::output::{Output, Unreadable};
use super::send;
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
/// Panels on other devices whose typing is told apart, per command.
const WRITERS: usize = 32;
/// Reading output pauses after this much work.
const PAUSE: Duration = Duration::from_millis(5);

/// A command that passed every check of what the user saw.
pub(crate) struct Start {
    pub click: Uuid,
    /// The user's other device the click was on.
    pub by: Option<DeviceId>,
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
    /// Being ended because its output can't be read.
    Breaking,
    Unreadable,
}

impl State {
    pub(crate) fn runs(self) -> bool {
        !matches!(self, State::Ended(_) | State::Stopped | State::Unreadable)
    }
}

pub(crate) struct Run {
    pub id: Uuid,
    pub chat: ChatId,
    pub seq: u64,
    pub command: String,
    pub folder: PathBuf,
    pub started_ms: u64,
    pub ended_ms: Option<u64>,
    pub state: State,
    screen: Arc<Screen>,
    /// Until it ended.
    terminal: Option<Arc<Terminal>>,
    /// The last thing each panel on another device typed, by its number.
    typed: Vec<((DeviceId, Uuid), u64)>,
}

/// A command's output, on its own: reading much of it holds up nobody who
/// looks at the list.
pub(crate) struct Screen {
    output: Mutex<Output>,
    changed: watch::Sender<()>,
}

impl Screen {
    fn new(size: Size) -> Arc<Self> {
        Arc::new(Screen {
            output: Mutex::new(Output::new(size)),
            changed: watch::Sender::new(()),
        })
    }

    pub(crate) fn with<T>(&self, look: impl FnOnce(&mut Output) -> T) -> T {
        look(&mut lock(&self.output))
    }

    /// Told after every output.
    pub(crate) fn subscribe(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    /// Reads `bytes` in small pieces, so a panel can look in between.
    /// Blocking.
    fn feed(&self, bytes: &[u8]) -> Result<(), Unreadable> {
        let result = Output::slices(bytes).try_for_each(|slice| self.with(|o| o.feed(slice)));
        self.changed.send_replace(());
        result
    }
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

/// The chat couldn't be read.
#[derive(Debug)]
struct Unread;

/// Whether a running command has to end. One read that failed says nothing
/// about the chat, and the command may be halfway through something.
fn is_closed(answer: &Result<Option<&'static str>, Unread>) -> bool {
    matches!(answer, Ok(Some(_)))
}

#[derive(Default)]
struct List {
    runs: Vec<Run>,
    /// The chat of the command that starts now.
    starting: Option<ChatId>,
    /// Chats that are being archived or moved, or lose their worktree.
    kept_out: Vec<ChatId>,
    /// Aitvaras quits: nothing starts any more.
    closed: bool,
}

/// While it lives, no command starts in the chat.
pub(crate) struct KeptOut {
    runs: Arc<Runs>,
    chat: ChatId,
}

impl Drop for KeptOut {
    fn drop(&mut self) {
        let mut list = self.runs.list();
        if let Some(at) = list.kept_out.iter().position(|chat| *chat == self.chat) {
            list.kept_out.swap_remove(at);
        }
    }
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

    /// Told after every change, but not after output.
    pub(crate) fn subscribe(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    pub(crate) fn uses_fish(&self) -> bool {
        self.shell.is_fish()
    }

    /// Looks at every run, the oldest first.
    pub(crate) fn read<T>(&self, look: impl FnOnce(&[Run]) -> T) -> T {
        look(&self.list().runs)
    }

    /// Keeps commands out of the chat. `None` while one runs or starts
    /// there, so the chat and its folder have to stay.
    pub(crate) fn keep_out(self: &Arc<Self>, chat: ChatId) -> Option<KeptOut> {
        let mut list = self.list();
        if list.starting == Some(chat) || list.runs.iter().any(|r| r.chat == chat && r.state.runs())
        {
            return None;
        }
        list.kept_out.push(chat);
        Some(KeptOut {
            runs: self.clone(),
            chat,
        })
    }

    #[cfg(test)]
    pub(crate) fn starts_in(&self, chat: ChatId) -> bool {
        self.list().starting == Some(chat)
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
        // Under one lock with `keep_out`, so one of the two sees the other.
        {
            let mut list = self.list();
            if list.kept_out.contains(&start.chat) {
                return Err(invalid("This chat is being archived or moved. Try again."));
            }
            list.starting = Some(start.chat);
        }
        let started = self.launch(start).await;
        self.list().starting = None;
        started
    }

    async fn launch(self: &Arc<Self>, start: Start) -> Result<Uuid, CoreError> {
        match self.closed_to_commands(start.chat, start.by).await {
            Ok(None) => {}
            Ok(Some(reason)) => return Err(invalid(reason)),
            Err(Unread) => return Err(invalid("The chat can't be read.")),
        }
        let Start {
            click,
            by,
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
                input: Some(match by {
                    None => seq.to_string(),
                    Some(by) => format!("{seq}, request from device {}", &by.to_hex()[..12]),
                }),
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
        let screen = Screen::new(size);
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
                ended_ms: None,
                state: State::Running,
                screen: screen.clone(),
                terminal: Some(Arc::new(terminal)),
                typed: Vec::new(),
            });
        }
        self.changed.send_replace(());
        self.watch(click, (chat, by), screen, events);
        Ok(click)
    }

    /// Why no command may run in a chat: nobody would see it, its files are
    /// on their way to another device, or the device it was started from
    /// may no longer use this one.
    async fn closed_to_commands(
        &self,
        chat: ChatId,
        by: Option<DeviceId>,
    ) -> Result<Option<&'static str>, Unread> {
        let store = self.store.clone();
        let read = move || {
            store.read(|conn| {
                let allowed = match by {
                    Some(by) => access::may_use(conn, &by.to_hex())?,
                    None => true,
                };
                Ok((allowed, chats::get(conn, chat)?))
            })
        };
        let Ok(Ok((allowed, chat))) = tokio::task::spawn_blocking(read).await else {
            return Err(Unread);
        };
        if !allowed {
            return Ok(Some(aitvaras_peer::NOT_ALLOWED));
        }
        Ok(match chat {
            Some(chat) if chat.archived => Some("Unarchive this chat to run its commands."),
            Some(chat) if chat.status == ChatStatus::Moving => {
                Some("This chat is moving to another device.")
            }
            Some(_) => None,
            None => Some("This chat is gone."),
        })
    }

    /// Follows a command to its end, and ends it when its chat is closed to
    /// commands: gone from this device, archived or moving, or when the
    /// device it was started from may no longer use this one.
    fn watch(
        self: &Arc<Self>,
        id: Uuid,
        (chat, by): (ChatId, Option<DeviceId>),
        screen: Arc<Screen>,
        mut events: mpsc::Receiver<Event>,
    ) {
        let mut changes = self.store.subscribe();
        let runs = self.clone();
        tokio::spawn(async move {
            // Archived or deleted while it started.
            let mut gone = is_closed(&runs.closed_to_commands(chat, by).await);
            if gone {
                runs.stop(id);
            }
            let mut owed = Duration::ZERO;
            loop {
                tokio::select! {
                    event = events.recv() => match event {
                        Some(Event::Output(bytes)) => {
                            let began = Instant::now();
                            let screen = screen.clone();
                            let read = move || screen.feed(&bytes);
                            if !matches!(tokio::task::spawn_blocking(read).await, Ok(Ok(()))) {
                                runs.unreadable(id);
                            }
                            // Endless output takes half a core at most. What
                            // isn't read yet waits in the terminal, and the
                            // command with it.
                            owed += began.elapsed();
                            if owed > PAUSE {
                                tokio::time::sleep(std::mem::take(&mut owed)).await;
                            }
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
                            Ok(Change::Chats | Change::Devices) | Err(RecvError::Lagged(_)) => {
                                is_closed(&runs.closed_to_commands(chat, by).await)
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

    /// Its output broke the emulator. That ends this command, nothing else.
    fn unreadable(&self, id: Uuid) {
        let terminal = self.terminal(id);
        self.change(id, |run| run.state = State::Breaking);
        if let Some(terminal) = terminal {
            tokio::task::spawn_blocking(move || terminal.kill());
        }
    }

    fn ended(&self, id: Uuid, status: Option<ExitStatus>) {
        let now = self.store.now_ms();
        self.change(id, |run| {
            run.ended_ms = Some(now);
            run.state = match run.state {
                State::Stopping | State::Stuck => State::Stopped,
                State::Breaking => State::Unreadable,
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

    pub(crate) fn screen(&self, id: Uuid) -> Option<Arc<Screen>> {
        self.read(|runs| {
            runs.iter()
                .find(|run| run.id == id)
                .map(|run| run.screen.clone())
        })
    }

    /// Types into a running command. What is typed goes nowhere else.
    pub(crate) fn write(&self, id: Uuid, input: &TerminalInput) -> Result<(), CoreError> {
        let ended = || invalid("The command takes no input any more.");
        let terminal = self.terminal(id).ok_or_else(ended)?;
        let screen = self.screen(id).ok_or_else(ended)?;
        let mode = screen.with(|output| output.input_mode());
        let bytes = keys::encode(input, mode)
            .ok_or_else(|| invalid("The command can't take this input."))?;
        if terminal.write(bytes) {
            Ok(())
        } else {
            Err(ended())
        }
    }

    /// Whether `number` is the next thing `writer`, a panel on another
    /// device, typed. The same or an older one is a repeat.
    pub(crate) fn is_next(&self, id: Uuid, writer: (DeviceId, Uuid), number: u64) -> bool {
        let mut list = self.list();
        let Some(run) = list.runs.iter_mut().find(|run| run.id == id) else {
            return false;
        };
        match run.typed.iter_mut().find(|(who, _)| *who == writer) {
            Some((_, last)) if number > *last => *last = number,
            Some(_) => return false,
            None => {
                if run.typed.len() >= WRITERS {
                    run.typed.remove(0);
                }
                run.typed.push((writer, number));
            }
        }
        true
    }

    pub(crate) fn resize(&self, id: Uuid, size: Size) {
        if let Some(terminal) = self.terminal(id) {
            // A terminal that just ended has no size to set.
            let _ = terminal.resize(size);
        }
        if let Some(screen) = self.screen(id) {
            // A failure shows with the next output.
            let _ = screen.with(|output| output.resize(size));
            screen.changed.send_replace(());
        }
    }

    /// The message that brings a command and its output into its chat.
    pub(crate) fn message(&self, id: Uuid) -> Option<(ChatId, String)> {
        let (chat, command, state, screen) = self.read(|runs| {
            let run = runs.iter().find(|run| run.id == id)?;
            Some((run.chat, run.command.clone(), run.state, run.screen.clone()))
        })?;
        let output = screen.with(Output::text);
        Some((chat, send::message(&command, state, &output)))
    }

    /// Asks a command to end, and ends it by force after [`GRACE`].
    pub(crate) fn stop(self: &Arc<Self>, id: Uuid) {
        let Some(terminal) = self.terminal(id) else {
            return;
        };
        let mut first = false;
        self.change(id, |run| {
            first = run.state.runs() && !matches!(run.state, State::Stopping | State::Breaking);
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
    launch: UserCommand,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_that_failed_ends_no_command() {
        assert!(!is_closed(&Err(Unread)));
        assert!(!is_closed(&Ok(None)));
        assert!(is_closed(&Ok(Some("This chat is gone."))));
    }
}
