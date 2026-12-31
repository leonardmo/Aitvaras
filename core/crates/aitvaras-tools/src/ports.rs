//! `run_with_ports`: one command with ports of this device (D31), such as a
//! dev server, or the tests against it.
//!
//! The sandbox opens no port. A command that needs some asks for them here,
//! and Aitvaras runs it itself, in a sandbox like the launch's plus exactly
//! those ports. Free ones are picked at that moment and named in its
//! environment. A second command gets the ports that a running command of the
//! same launch has open, to connect to them; nobody else gets those.
//!
//! macOS opens a port by its number only. So before the start, and for as
//! long as the command runs, Aitvaras looks at who listens there
//! ([`aitvaras_sandbox::ports`]):
//! - A port that another program has isn't given, and a command whose port
//!   another program takes meanwhile is stopped.
//! - A server that listens on more than loopback is stopped. The system
//!   can't refuse it, so until the next look other devices can reach it.
//!
//! A server ends with its launch, by the agent's `running_servers`, or by the
//! user in the chat.

use std::collections::HashSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aitvaras_agents::{Prepared, ProcessSpec};
use aitvaras_commands::Place;
use aitvaras_contain::lock;
use aitvaras_model::{
    CommandWarning, Mode, RUN_WITH_PORTS_TOOL, RUNNING_SERVERS_TOOL, Risk, Screening, Tool,
    ToolDefinition, ToolError, ToolOutput,
};
use aitvaras_sandbox::LocalPort;
use aitvaras_sandbox::ports::{self, Listener};
use aitvaras_sandbox::spawn::{self, Child};
use aitvaras_store::{Change, Store, model_servers};
use async_trait::async_trait;
use rmcp::model::{Tool as McpTool, ToolAnnotations};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::network::Commands;
use crate::outside::{self, Request, shown};

/// Its name for the policy and the activity log.
pub const POLICY_NAME: &str = "network.port";

/// The most ports one command gets.
const MAX_PORTS: usize = 5;
/// The most such commands of one launch at a time.
const MAX_RUNS: usize = 8;
/// Ended servers whose output the agent can still read.
const KEPT_ENDED: usize = 4;
/// The most output kept from each of stdout and stderr: the end of it.
const MAX_OUTPUT: usize = 32 * 1024;
/// How long a start waits for the server to listen.
const START: Duration = Duration::from_secs(30);
/// How often Aitvaras looks who listens: first, and after [`SETTLED`].
const LOOK: Duration = Duration::from_millis(300);
const LOOK_LATER: Duration = Duration::from_secs(5);
const SETTLED: Duration = Duration::from_secs(20);

/// Where free ports are picked: below the range that the system hands out by
/// itself, so another program rarely gets one between the look and the start.
const FREE: std::ops::Range<u16> = 20_000..49_000;

/// Ports where the user's databases and model servers usually are. Never
/// given, also while nothing listens there: a program that looks for its
/// database must not find an agent's server.
const KNOWN: &[u16] = &[
    1234,  // LM Studio
    1337,  // Jan
    1433,  // SQL Server
    1521,  // Oracle
    3306,  // MySQL
    4891,  // GPT4All
    5432,  // Postgres
    5984,  // CouchDB
    6379,  // Redis
    9042,  // Cassandra
    9200,  // Elasticsearch
    11211, // memcached
    11434, // Ollama
    27017, // MongoDB
];

/// Runs its arguments, the sandboxed command, and says at the end how that
/// ended, after the word in `$0`. Then it waits, so that everything the
/// command started can still be found and ended. If this process is gone, its
/// input closes and the group dies.
///
/// It is outside the sandbox itself: the command could kill it otherwise.
const WATCHED: &str = r#"exec 3<&0 4>&2 2>/dev/null
{ /bin/cat <&3 >/dev/null; kill -9 0; } >/dev/null 4>&- &
exec 3<&-
"$@" </dev/null 2>&4 4>&-
printf '\n%s %s\n' "$0" "$?" >&4
wait"#;

/// The ports of all launches that some command has.
#[derive(Clone, Debug, Default)]
pub(crate) struct Taken(Arc<Mutex<HashSet<u16>>>);

/// A port of one launch, for as long as one of its commands has it.
#[derive(Debug)]
struct Lease {
    port: u16,
    /// The mark ([`aitvaras_sandbox::Policy::mark`]) of the command that may
    /// listen there. `None` once that ended and others still connect.
    server: Mutex<Option<String>>,
    taken: Taken,
}

impl Drop for Lease {
    fn drop(&mut self) {
        lock(&self.taken.0).remove(&self.port);
    }
}

impl Lease {
    /// Whether the command that may listen there does.
    fn owns(&self, listener: &Listener) -> bool {
        lock(&self.server)
            .as_ref()
            .is_some_and(|mark| spawn::is_marked(mark, listener.pid))
    }
}

/// A command's hold on a port.
#[derive(Debug)]
struct Held {
    lease: Arc<Lease>,
    /// It may listen there: no other command may meanwhile.
    serves: bool,
}

impl Held {
    /// To listen if nobody else does, else to connect.
    fn new(lease: Arc<Lease>, mark: &str) -> Self {
        let mut server = lock(&lease.server);
        let serves = server.is_none();
        server.get_or_insert_with(|| mark.to_owned());
        drop(server);
        Self { lease, serves }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        if self.serves {
            lock(&self.lease.server).take();
        }
    }
}

/// How a command ended.
#[derive(Clone, Debug, PartialEq, Eq)]
enum End {
    Exited(i32),
    /// It was killed, but not by Aitvaras.
    Lost,
    /// Aitvaras stopped it, and why.
    Stopped(String),
}

#[derive(Debug, Default)]
struct State {
    /// Its listeners, as last looked.
    listening: Vec<Listener>,
    end: Option<End>,
}

/// The end of what a stream said.
#[derive(Debug, Default)]
struct Tail {
    kept: Vec<u8>,
    dropped: usize,
}

impl Tail {
    fn push(&mut self, more: &[u8]) {
        self.kept.extend_from_slice(more);
        let over = self.kept.len().saturating_sub(MAX_OUTPUT);
        self.kept.drain(..over);
        self.dropped += over;
    }

    fn text(&self) -> String {
        let text = String::from_utf8_lossy(&self.kept);
        match self.dropped {
            0 => text.into_owned(),
            bytes => format!("[{bytes} earlier bytes not shown]\n{text}"),
        }
    }
}

/// One command that has ports.
pub(crate) struct Run {
    id: u64,
    command: String,
    ports: Vec<LocalPort>,
    /// It goes on after the call: a server.
    server: bool,
    started_ms: u64,
    held: Mutex<Vec<Held>>,
    mark: String,
    state: watch::Sender<State>,
    out: Mutex<Tail>,
    err: Mutex<Tail>,
    stop: CancellationToken,
    stopped_because: Mutex<Option<String>>,
}

impl fmt::Debug for Run {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Run")
            .field("id", &self.id)
            .field("ports", &self.ports)
            .finish_non_exhaustive()
    }
}

/// A running server, for the chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunningServer {
    pub id: u64,
    pub command: String,
    pub ports: Vec<u16>,
    pub started_ms: u64,
}

impl Run {
    fn ended(&self) -> bool {
        self.state.borrow().end.is_some()
    }

    fn stop(&self, why: &str) {
        lock(&self.stopped_because).get_or_insert_with(|| why.to_owned());
        self.stop.cancel();
    }

    async fn until(&self, done: impl Fn(&State) -> bool) {
        // It never closes: `self` has the sender.
        let _ = self.state.subscribe().wait_for(|state| done(state)).await;
    }

    fn numbers(&self) -> Vec<u16> {
        self.ports.iter().map(|port| port.port).collect()
    }

    /// Its state and output, for the agent.
    fn report(&self) -> String {
        let (end, listening) = {
            let state = self.state.borrow();
            (state.end.clone(), state.listening.clone())
        };
        let how = match end {
            Some(End::Exited(code)) => format!("exit code {code}"),
            Some(End::Lost) => "killed by a signal".into(),
            Some(End::Stopped(why)) => format!("Aitvaras stopped it: {why}"),
            None if listening.is_empty() => "running, but it doesn't listen on its port yet".into(),
            None => {
                let mut places: Vec<String> = listening
                    .iter()
                    .filter_map(|l| Some(std::net::SocketAddr::new(l.address?, l.port).to_string()))
                    .collect();
                places.sort();
                places.dedup();
                format!("running, listens on {}", places.join(" and "))
            }
        };
        format!(
            "{how}\nports: {}\n--- stdout ---\n{}\n--- stderr ---\n{}",
            list(&self.numbers()),
            lock(&self.out).text(),
            lock(&self.err).text().trim_end()
        )
    }
}

fn list(ports: &[u16]) -> String {
    let ports: Vec<String> = ports.iter().map(u16::to_string).collect();
    ports.join(", ")
}

/// The commands with ports of one launch.
#[derive(Debug, Default)]
pub(crate) struct Runs {
    runs: Mutex<Vec<Arc<Run>>>,
    next: std::sync::atomic::AtomicU64,
}

impl Runs {
    /// `port`, if a running command of this launch has it.
    fn lease(&self, port: u16) -> Option<Arc<Lease>> {
        lock(&self.runs)
            .iter()
            .flat_map(|run| {
                let held = lock(&run.held);
                held.iter().map(|h| h.lease.clone()).collect::<Vec<_>>()
            })
            .find(|lease| lease.port == port)
    }

    fn get(&self, id: u64) -> Option<Arc<Run>> {
        lock(&self.runs)
            .iter()
            .find(|run| run.id == id && run.server)
            .cloned()
    }

    fn add(&self, run: Arc<Run>) -> Result<(), String> {
        let mut runs = lock(&self.runs);
        if runs.iter().filter(|run| !run.ended()).count() >= MAX_RUNS {
            return Err(format!(
                "{MAX_RUNS} commands with ports run already. Stop a server you don't need with \
                 {RUNNING_SERVERS_TOOL}."
            ));
        }
        let mut ended = runs.iter().filter(|run| run.ended()).count();
        runs.retain(|run| {
            let keep = !run.ended() || (run.server && ended <= KEPT_ENDED);
            ended -= usize::from(!keep);
            keep
        });
        runs.push(run);
        Ok(())
    }

    /// The servers that run now, oldest first.
    pub(crate) fn servers(&self) -> Vec<RunningServer> {
        lock(&self.runs)
            .iter()
            .filter(|run| run.server && !run.ended())
            .map(|run| RunningServer {
                id: run.id,
                command: run.command.clone(),
                ports: run.numbers(),
                started_ms: run.started_ms,
            })
            .collect()
    }

    /// Ends every command, and returns once they are gone.
    pub(crate) async fn end(&self) {
        let runs: Vec<Arc<Run>> = lock(&self.runs).clone();
        for run in &runs {
            run.stop("the chat's agent ended.");
        }
        for run in &runs {
            run.until(|state| state.end.is_some()).await;
        }
    }

    /// The user stops a server. False when it doesn't run.
    pub(crate) fn stop(&self, id: u64) -> bool {
        match self.get(id).filter(|run| !run.ended()) {
            Some(run) => {
                run.stop("the user stopped it.");
                true
            }
            None => false,
        }
    }
}

/// What a command gets its ports from.
#[derive(Clone, Debug)]
pub(crate) struct Ports {
    pub(crate) taken: Taken,
    pub(crate) runs: Arc<Runs>,
    pub(crate) store: Store,
    /// Ends with the launch.
    pub(crate) ended: CancellationToken,
    pub(crate) chat: Option<aitvaras_model::ChatId>,
}

impl Ports {
    /// Why `port` is never given; `None` if it may be.
    fn never(&self, port: u16) -> Option<String> {
        if port < 1024 {
            return Some(format!("Port {port} is reserved for the system."));
        }
        let theirs = self
            .store
            .read(model_servers::list)
            .map(|servers| servers.iter().any(|server| server.address.port() == port));
        // Unreadable counts as one of them.
        (KNOWN.contains(&port) || theirs.unwrap_or(true))
            .then(|| format!("Port {port} is for the user's own databases and model servers."))
    }

    /// The named ports, and `free` new ones: each either to listen on, with
    /// nobody there, or of a running command of the launch, to connect to.
    async fn hold(&self, fixed: &[u16], free: usize, mark: &str) -> Result<Vec<Held>, String> {
        let used = |port: u16| {
            ports::in_use(port).map_err(|e| format!("Aitvaras couldn't see if a port is free: {e}"))
        };
        let take = |port: u16| {
            lock(&self.taken.0).insert(port).then(|| {
                Arc::new(Lease {
                    port,
                    server: Mutex::new(None),
                    taken: self.taken.clone(),
                })
            })
        };
        let mut held = Vec::new();
        for &port in fixed {
            let lease = match self.runs.lease(port) {
                Some(lease) => lease,
                None => {
                    if let Some(why) = self.never(port) {
                        return Err(why);
                    }
                    take(port).ok_or_else(|| {
                        format!(
                            "Port {port} belongs to another chat's command now. Take another one."
                        )
                    })?
                }
            };
            let one = Held::new(lease, mark);
            let mut busy = one.serves && used(port)?;
            if busy {
                // Look twice: a server that has just ended may still be closing,
                // and a program that starts at the moment of a look gets that
                // look's socket along.
                tokio::time::sleep(Duration::from_millis(300)).await;
                busy = used(port)?;
            }
            if busy {
                return Err(format!(
                    "Port {port} is in use by another program on this computer. Take another \
                     one, or a free one with `free_ports`."
                ));
            }
            held.push(one);
        }
        for _ in 0..1000 {
            if held.len() == fixed.len() + free {
                return Ok(held);
            }
            let mut bytes = [0; 2];
            getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
            let port = FREE.start + u16::from_ne_bytes(bytes) % FREE.len() as u16;
            if self.never(port).is_none()
                && !used(port)?
                && let Some(lease) = take(port)
            {
                held.push(Held::new(lease, mark));
            }
        }
        Err("Aitvaras found no free port.".into())
    }
}

fn description() -> &'static str {
    "Runs one shell command in the project folder that needs ports of this computer: a dev \
     server, tests that start one, or a command that connects to a server you started with this \
     tool. No other command can open or reach a port. Name fixed ones in `ports`, or ask for free \
     ones with `free_ports`; the command finds them in $PORT, $PORT_2 and so on. For a server \
     that keeps running set `server` to true: the call returns once it listens. Name a running \
     server's port in `ports` to connect to it. A server must listen on 127.0.0.1 only, so give \
     it that address (such as --host 127.0.0.1); one that listens on all addresses is stopped. \
     Same sandbox and hosts as your other commands."
}

fn input_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "command": { "type": "string", "description": "The shell command (run with /bin/sh -c)." },
            "ports": {
                "type": "array",
                "items": { "type": "integer", "minimum": 1024, "maximum": 65535 },
                "maxItems": MAX_PORTS,
                "description": "Ports it needs by number, such as 3000."
            },
            "free_ports": {
                "type": "integer", "minimum": 0, "maximum": MAX_PORTS,
                "description": "How many free ports it needs. 1 if you name none in `ports`."
            },
            "server": {
                "type": "boolean",
                "description": "It keeps running after this call, until you stop it with running_servers."
            },
            "reason": { "type": "string", "description": "Why the command needs them, for the user." },
            "timeout_seconds": {
                "type": "integer", "minimum": 1, "maximum": outside::MAX_TIMEOUT.as_secs(),
                "description": "Not for a server."
            }
        },
        "required": ["command", "reason"]
    })
}

/// The tools as the agent sees them.
pub(crate) fn exposed() -> [McpTool; 2] {
    let schema = |value: Value| Arc::new(value.as_object().cloned().unwrap_or_default());
    let mut run = McpTool::default();
    run.name = RUN_WITH_PORTS_TOOL.into();
    run.description = Some(description().into());
    run.input_schema = schema(input_schema());
    let mut hints = ToolAnnotations::new();
    hints.read_only_hint = Some(false);
    hints.destructive_hint = Some(true);
    hints.open_world_hint = Some(false);
    run.annotations = Some(hints);

    let mut servers = McpTool::default();
    servers.name = RUNNING_SERVERS_TOOL.into();
    servers.description = Some(
        "Lists the servers you started with run_with_ports. With `id` it shows what one printed \
         last, and with `stop` it ends that one. They end with this chat's agent, too."
            .into(),
    );
    servers.input_schema = schema(json!({
        "type": "object",
        "properties": {
            "id": { "type": "integer" },
            "stop": { "type": "boolean" }
        }
    }));
    let mut hints = ToolAnnotations::new();
    hints.read_only_hint = Some(false);
    hints.destructive_hint = Some(false);
    hints.open_world_hint = Some(false);
    servers.annotations = Some(hints);
    [run, servers]
}

/// One call. The engine runs it at most once.
#[derive(Debug)]
pub(crate) struct RunWithPorts {
    definition: ToolDefinition,
    commands: Commands,
    cwd: PathBuf,
    place: Ports,
    request: Request,
    /// Ports named by number: to serve on, or of a running command.
    fixed: Vec<u16>,
    free: usize,
    server: bool,
    result: Mutex<Option<String>>,
}

impl RunWithPorts {
    /// The error is for the agent; nobody is asked about such a call.
    pub(crate) fn new(
        commands: &Commands,
        cwd: &Path,
        mode: Mode,
        place: Ports,
        arguments: Option<&Map<String, Value>>,
    ) -> Result<Self, String> {
        let request = Request::parse(arguments)?;
        let get = |name: &str| {
            arguments
                .and_then(|a| a.get(name))
                .filter(|value| !value.is_null())
        };
        let mut fixed: Vec<u16> = Vec::new();
        if let Some(named) = get("ports") {
            let bad = || format!("`ports` must list at most {MAX_PORTS} numbers up to 65535.");
            for port in named.as_array().ok_or_else(bad)? {
                let port = port.as_u64().and_then(|port| u16::try_from(port).ok());
                let port = port.ok_or_else(bad)?;
                if place.runs.lease(port).is_none()
                    && let Some(why) = place.never(port)
                {
                    return Err(format!("{why} Take another one."));
                }
                if !fixed.contains(&port) {
                    fixed.push(port);
                }
            }
        }
        let free = match get("free_ports") {
            None => usize::from(fixed.is_empty()),
            Some(free) => free
                .as_u64()
                .and_then(|free| usize::try_from(free).ok())
                .ok_or("`free_ports` must be a number.")?,
        };
        if !(1..=MAX_PORTS).contains(&fixed.len().saturating_add(free)) {
            return Err(format!("A command gets 1 to {MAX_PORTS} ports."));
        }
        let server = match get("server") {
            None => false,
            Some(server) => server.as_bool().ok_or("`server` must be true or false.")?,
        };
        let mut which: Vec<String> = Vec::new();
        match fixed.as_slice() {
            [] => {}
            [port] => which.push(format!("port {port}")),
            ports => which.push(format!("ports {}", list(ports))),
        }
        match free {
            0 => {}
            1 => which.push("a free port".into()),
            free => which.push(format!("{free} free ports")),
        }
        let what = if server {
            "Start a server"
        } else {
            "Run a command"
        };
        Ok(Self {
            definition: ToolDefinition {
                name: POLICY_NAME.into(),
                title: format!("{what} with {}", which.join(" and ")),
                description: description().into(),
                risk: Risk::ReversibleWrite,
                input_schema: input_schema(),
                annotations: None,
                // In Ask each is a card: a grant would cover every command.
                always_asks: mode == Mode::Ask,
            },
            commands: commands.clone(),
            cwd: cwd.to_owned(),
            place,
            request,
            fixed,
            free,
            server,
            result: Mutex::new(None),
        })
    }

    /// The text for the agent, once the command ran.
    pub(crate) fn take_result(&self) -> Option<String> {
        lock(&self.result).take()
    }

    /// Reserves the ports and starts the command.
    async fn start(&self) -> Result<Arc<Run>, String> {
        let mut word = [0; 16];
        getrandom::fill(&mut word).map_err(|e| e.to_string())?;
        let word: String = word.iter().map(|byte| format!("{byte:02x}")).collect();
        let held = self.place.hold(&self.fixed, self.free, &word).await?;
        let ports: Vec<LocalPort> = (held.iter())
            .map(|held| LocalPort {
                port: held.lease.port,
                serve: held.serves,
            })
            .collect();

        let mut sandbox = self.commands.sandbox.clone();
        sandbox.policy.ports.clone_from(&ports);
        sandbox.policy.mark = Some(word.clone());
        let mut env = self.commands.env.clone();
        env.retain(|(key, _)| key != "PORT" && !key.starts_with("PORT_"));
        for (at, port) in ports.iter().enumerate() {
            let name = match at {
                0 => "PORT".to_owned(),
                at => format!("PORT_{}", at + 1),
            };
            env.push((name, port.port.to_string()));
        }
        let mut prepared = Prepared::new(&ProcessSpec {
            program: PathBuf::from("/bin/sh"),
            args: vec!["-c".into(), self.request.command.clone()],
            cwd: self.cwd.clone(),
            env,
            sandbox: Some(sandbox),
            pi: None,
            model: None,
        })
        .map_err(|e| format!("couldn't start the command: {e}"))?;

        let sandboxed = &mut prepared.command;
        let program = sandboxed.program.to_string_lossy().into_owned();
        let args = std::mem::take(&mut sandboxed.args);
        sandboxed.program = PathBuf::from("/bin/sh");
        sandboxed.args = ["-c".into(), WATCHED.into(), word.clone(), program]
            .into_iter()
            .chain(args)
            .collect();

        let next = &self.place.runs.next;
        let run = Arc::new(Run {
            // Only servers are named by it.
            id: match self.server {
                true => next.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1,
                false => 0,
            },
            command: self.request.command.clone(),
            ports,
            server: self.server,
            started_ms: self.place.store.now_ms(),
            held: Mutex::new(held),
            mark: word,
            state: watch::Sender::default(),
            out: Mutex::default(),
            err: Mutex::default(),
            stop: self.place.ended.child_token(),
            stopped_because: Mutex::new(None),
        });
        self.place.runs.add(run.clone())?;
        let child = match spawn::spawn(&prepared.command) {
            Ok(child) => child,
            Err(error) => {
                finish(&run, End::Lost);
                return Err(format!("couldn't start the command: {error}"));
            }
        };
        self.place.announce();
        tokio::spawn(watch_over(run.clone(), child, prepared, self.place.clone()));
        Ok(run)
    }
}

impl Ports {
    fn announce(&self) {
        if let Some(chat) = self.chat {
            self.store.announce(Change::Chat(chat));
        }
    }
}

fn finish(run: &Run, end: End) {
    // First: whoever sees the end finds the ports free.
    lock(&run.held).clear();
    run.state.send_modify(|state| {
        state.listening.clear();
        state.end.get_or_insert(end);
    });
}

/// Keeps `run` until it ends, or has to.
async fn watch_over(run: Arc<Run>, mut child: Child, prepared: Prepared, place: Ports) {
    let marked = KillMarked(run.mark.clone());
    // Open for as long as this process lives ([`WATCHED`]).
    let _alive = child.stdin.take();
    let (said, mut exit) = watch::channel(None);
    let mut out = tokio::spawn(read(child.stdout.take(), run.clone(), None));
    let mut err = tokio::spawn(read(
        child.stderr.take(),
        run.clone(),
        Some((run.mark.clone(), said)),
    ));
    let started = Instant::now();
    let mut unseen = 0;
    let end = loop {
        let pause = if started.elapsed() < SETTLED {
            LOOK
        } else {
            LOOK_LATER
        };
        tokio::select! {
            biased;
            () = run.stop.cancelled() => {
                let why = lock(&run.stopped_because).clone();
                break End::Stopped(why.unwrap_or_else(|| "the chat's agent ended.".into()));
            }
            Ok(code) = async { exit.wait_for(Option::is_some).await.map(|code| *code) } => {
                // Its last words may still be on their way.
                tokio::time::sleep(Duration::from_millis(50)).await;
                break End::Exited(code.unwrap_or_default());
            }
            _ = child.wait() => break End::Lost,
            () = tokio::time::sleep(pause) => {}
        }
        match look(&run).await {
            Ok(Ok(own)) => {
                unseen = 0;
                run.state.send_if_modified(|state| {
                    let changed = state.listening != own;
                    state.listening = own;
                    changed
                });
            }
            Ok(Err(why)) => break End::Stopped(why),
            Err(_) if unseen < 3 => unseen += 1,
            Err(_) => {
                break End::Stopped("Aitvaras couldn't see any more who uses its ports.".into());
            }
        }
    };
    let _ = child.kill().await;
    // Whatever left its group. Until it is really gone, so are its ports.
    let gone = async {
        while spawn::kill_marked(&run.mark) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let _ = tokio::time::timeout(Duration::from_secs(5), gone).await;
    drop(marked);
    let _ = tokio::time::timeout(Duration::from_secs(1), async {
        let _ = tokio::join!(&mut out, &mut err);
    })
    .await;
    out.abort();
    err.abort();
    drop(prepared);
    finish(&run, end);
    place.announce();
}

/// Ends everything in a command's sandbox, also when Aitvaras stops watching
/// it because it quits.
struct KillMarked(String);

impl Drop for KillMarked {
    fn drop(&mut self) {
        for _ in 0..50 {
            if !spawn::kill_marked(&self.0) {
                break;
            }
        }
    }
}

/// The run's own listeners on its ports, or why it has to stop.
async fn look(run: &Run) -> std::io::Result<Result<Vec<Listener>, String>> {
    let all = ports::listeners().await?;
    let mut foreign = judge(run, &all).1;
    if !foreign.is_empty() {
        // One of its own that ended since the list was made is nobody's now.
        // Another program is still there.
        let again = ports::listeners().await?;
        let still = judge(run, &again).1;
        foreign.retain(|listener| still.contains(listener));
    }
    if let Some(listener) = foreign.first() {
        return Ok(Err(format!(
            "another program on this computer took port {}.",
            listener.port
        )));
    }
    let own = judge(run, &all).0;
    let mut open = (own.iter())
        .find(|listener| !listener.is_loopback())
        .map(|listener| listener.port);
    let serves = run.ports.iter().filter(|port| port.serve);
    for port in serves.map(|port| port.port) {
        if open.is_none() && ports::answers_the_network(port).await? {
            open = Some(port);
        }
    }
    if let Some(open) = open {
        return Ok(Err(format!(
            "it listened on port {open} on more than 127.0.0.1, where other devices in the \
             network reach it. Start it with that address, such as --host 127.0.0.1."
        )));
    }
    Ok(Ok(own))
}

/// Who listens on the run's ports: itself, and others that may not. A server
/// it only connects to is neither.
fn judge(run: &Run, all: &[Listener]) -> (Vec<Listener>, Vec<Listener>) {
    let (mut own, mut foreign) = (Vec::new(), Vec::new());
    for held in lock(&run.held).iter() {
        for listener in all.iter().filter(|l| l.port == held.lease.port) {
            if !held.lease.owns(listener) {
                foreign.push(listener.clone());
            } else if held.serves {
                own.push(listener.clone());
            }
        }
    }
    own.sort_by_key(|l| (l.port, l.address, l.pid));
    (own, foreign)
}

/// Keeps the end of a stream. `exit`: the word after which [`WATCHED`] says
/// how the command ended, which isn't kept.
async fn read(
    stream: Option<Box<dyn AsyncRead + Send + Unpin>>,
    run: Arc<Run>,
    exit: Option<(String, watch::Sender<Option<i32>>)>,
) {
    let Some(mut stream) = stream else {
        return;
    };
    let tail = if exit.is_some() { &run.err } else { &run.out };
    let mut chunk = [0u8; 8192];
    while let Ok(n @ 1..) = stream.read(&mut chunk).await {
        let mut tail = lock(tail);
        tail.push(&chunk[..n]);
        let Some((word, said)) = &exit else {
            continue;
        };
        let line = format!("\n{word} ");
        let at = tail
            .kept
            .windows(line.len())
            .rposition(|w| w == line.as_bytes());
        // Something it left behind may have written more since.
        if let Some(at) = at
            && let from = at + line.len()
            && let Some(length) = tail.kept[from..].iter().position(|b| *b == b'\n')
            && let Ok(code) = String::from_utf8_lossy(&tail.kept[from..from + length]).parse()
        {
            tail.kept.drain(at..from + length);
            let _ = said.send(Some(code));
        }
    }
}

/// Ends the command if the call is dropped before it returned.
struct StopOnDrop<'a>(Option<&'a Run>);

impl Drop for StopOnDrop<'_> {
    fn drop(&mut self) {
        if let Some(run) = self.0 {
            run.stop("the call was cancelled.");
        }
    }
}

#[async_trait]
impl Tool for RunWithPorts {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _input: &Value) -> String {
        format!(
            "{}: `{}`",
            self.definition.title,
            shown(&self.request.command)
        )
    }

    fn warnings(&self, _input: &Value) -> Vec<CommandWarning> {
        aitvaras_commands::warnings(&self.request.command, &Place::new(&self.cwd))
    }

    fn asks_in_full_access(&self) -> bool {
        false
    }

    fn screen(&self, _input: &Value) -> Screening {
        if aitvaras_commands::always_asks(&self.request.command, &Place::new(&self.cwd)) {
            Screening::Blocked("Commands like this are always yours to decide.".into())
        } else {
            Screening::Suspicious
        }
    }

    async fn run(&self, _input: Value) -> Result<ToolOutput, ToolError> {
        let run = self.start().await.map_err(ToolError::Failed)?;
        let mut guard = StopOnDrop(Some(&run));
        if self.server {
            let serves = run.ports.iter().any(|port| port.serve);
            let ready =
                run.until(|state| state.end.is_some() || (serves && !state.listening.is_empty()));
            let wait = if serves {
                START
            } else {
                Duration::from_secs(1)
            };
            let _ = tokio::time::timeout(wait, ready).await;
        } else {
            let end = run.until(|state| state.end.is_some());
            if tokio::time::timeout(self.request.timeout, end)
                .await
                .is_err()
            {
                run.stop(&format!(
                    "it didn't finish within {} seconds.",
                    self.request.timeout.as_secs()
                ));
                run.until(|state| state.end.is_some()).await;
            }
        }
        guard.0 = None;
        let end = run.state.borrow().end.clone();
        let mut text = run.report();
        if end.is_none() {
            text = format!(
                "Server {}: {text}\nIt keeps running. {RUNNING_SERVERS_TOOL} shows what it prints \
                 and stops it. To reach it, name its port in `ports` of {RUN_WITH_PORTS_TOOL}.",
                run.id
            );
        }
        *lock(&self.result) = Some(text);
        let ports = list(&run.numbers());
        match end {
            None => Ok(ToolOutput {
                summary: format!("Started a server with port {ports}"),
                detail: None,
            }),
            Some(End::Exited(0)) => Ok(ToolOutput {
                summary: format!("Ran with port {ports} (exit code 0)"),
                detail: None,
            }),
            Some(End::Exited(code)) => Err(ToolError::Failed(format!(
                "the command ended with exit code {code}"
            ))),
            Some(End::Lost) => Err(ToolError::Failed("the command was killed".into())),
            Some(End::Stopped(why)) => Err(ToolError::Failed(format!(
                "Aitvaras stopped the command: {why}"
            ))),
        }
    }
}

/// `running_servers`: the launch's own servers, for its agent.
pub(crate) fn answer(
    runs: &Runs,
    arguments: Option<&Map<String, Value>>,
) -> Result<String, String> {
    let id = arguments.and_then(|a| a.get("id")).and_then(Value::as_u64);
    let stop = arguments.and_then(|a| a.get("stop")) == Some(&Value::Bool(true));
    let Some(id) = id else {
        if stop {
            return Err("`stop` needs the server's `id`.".into());
        }
        let lines: Vec<String> = (runs.servers().iter())
            .map(|s| format!("{}: ports {}: {}", s.id, list(&s.ports), shown(&s.command)))
            .collect();
        return Ok(match lines.is_empty() {
            true => "No server runs.".into(),
            false => lines.join("\n"),
        });
    };
    let run = runs
        .get(id)
        .ok_or_else(|| format!("You have no server {id}."))?;
    Ok(run.report())
}

/// The agent ends one of its own servers. Nobody is asked, and the activity
/// log has it.
#[derive(Debug)]
pub(crate) struct StopServer {
    definition: ToolDefinition,
    run: Arc<Run>,
}

impl StopServer {
    /// `None` when `arguments` don't ask to stop a server that runs.
    pub(crate) fn new(runs: &Runs, arguments: Option<&Map<String, Value>>) -> Option<Self> {
        let arguments = arguments?;
        if arguments.get("stop") != Some(&Value::Bool(true)) {
            return None;
        }
        let run = runs.get(arguments.get("id")?.as_u64()?)?;
        (!run.ended()).then(|| Self {
            definition: ToolDefinition {
                name: "network.stop_server".into(),
                title: format!("Stop the server on port {}", list(&run.numbers())),
                description: String::new(),
                risk: Risk::ReversibleWrite,
                input_schema: json!({}),
                annotations: None,
                always_asks: false,
            },
            run,
        })
    }
}

#[async_trait]
impl Tool for StopServer {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _input: &Value) -> String {
        format!("{}: `{}`", self.definition.title, shown(&self.run.command))
    }

    async fn run(&self, _input: Value) -> Result<ToolOutput, ToolError> {
        self.run.stop("you stopped it.");
        self.run.until(|state| state.end.is_some()).await;
        Ok(ToolOutput {
            summary: self.definition.title.clone(),
            detail: None,
        })
    }
}
