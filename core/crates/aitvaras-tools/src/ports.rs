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
/// It is outside the sandbox itself: the command could kill it otherwise, and
/// a server that got away would keep its port.
const WATCHED: &str = r#"exec 3<&0 4>&2 2>/dev/null
{ /bin/cat <&3 >/dev/null; kill -9 0; } >/dev/null 4>&- &
exec 3<&-
"$@" </dev/null 2>&4 4>&-
printf '\n%s %s\n' "$0" "$?" >&4
wait"#;

/// The ports of all launches that some command has.
#[derive(Clone, Debug, Default)]
pub(crate) struct Taken(Arc<Mutex<HashSet<u16>>>);

/// Ports that belong to one command, and to those that connect to it. Free
/// again when the last of them ended.
#[derive(Debug)]
struct Lease {
    ports: Vec<u16>,
    /// The process that may listen there, with everything it starts.
    root: Mutex<Option<u32>>,
    taken: Taken,
}

impl Drop for Lease {
    fn drop(&mut self) {
        lock(&self.taken.0).retain(|port| !self.ports.contains(port));
    }
}

impl Lease {
    /// Whether the command that has these ports, or something it started, is
    /// the listener.
    fn owns(&self, listener: &Listener) -> bool {
        lock(&self.root).is_some_and(|root| spawn::started_by(root, listener.pid))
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
    leases: Mutex<Vec<Arc<Lease>>>,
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
    /// The ports of the running command that has `port` open.
    fn lease(&self, port: u16) -> Option<Arc<Lease>> {
        lock(&self.runs)
            .iter()
            .filter(|run| !run.ended())
            .flat_map(|run| lock(&run.leases).clone())
            .find(|lease| lease.ports.contains(&port))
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

    /// Reserves `fixed` and `free` new ports, if nobody listens there.
    fn reserve(&self, fixed: &[u16], free: usize) -> Result<Arc<Lease>, String> {
        let mut lease = Lease {
            ports: Vec::new(),
            root: Mutex::new(None),
            taken: self.taken.clone(),
        };
        for &port in fixed {
            if !lock(&self.taken.0).insert(port) {
                return Err(format!(
                    "Port {port} belongs to another chat's command now. Take another one."
                ));
            }
            lease.ports.push(port);
        }
        let used = |port: u16| {
            ports::in_use(port).map_err(|e| format!("Aitvaras couldn't see if a port is free: {e}"))
        };
        for port in fixed {
            if used(*port)? {
                return Err(format!(
                    "Port {port} is in use by another program on this computer. Take another \
                     one, or a free one with `free_ports`."
                ));
            }
        }
        for _ in 0..1000 {
            if lease.ports.len() == fixed.len() + free {
                return Ok(Arc::new(lease));
            }
            let mut bytes = [0; 2];
            getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
            let port = FREE.start + u16::from_ne_bytes(bytes) % FREE.len() as u16;
            if self.never(port).is_none() && !used(port)? && lock(&self.taken.0).insert(port) {
                lease.ports.push(port);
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
        let mut leases: Vec<Arc<Lease>> = Vec::new();
        let mut new = Vec::new();
        for &port in &self.fixed {
            match self.place.runs.lease(port) {
                Some(lease) => leases.push(lease),
                None => match self.place.never(port) {
                    None => new.push(port),
                    Some(why) => return Err(why),
                },
            }
        }
        let own = if new.is_empty() && self.free == 0 {
            None
        } else {
            Some(self.place.reserve(&new, self.free)?)
        };
        let mut ports: Vec<LocalPort> = (self.fixed.iter())
            .map(|&port| LocalPort {
                port,
                serve: new.contains(&port),
            })
            .collect();
        if let Some(own) = &own {
            ports.extend(
                own.ports[new.len()..]
                    .iter()
                    .map(|&port| LocalPort { port, serve: true }),
            );
            leases.push(own.clone());
        }

        let mut word = [0; 16];
        getrandom::fill(&mut word).map_err(|e| e.to_string())?;
        let word: String = word.iter().map(|byte| format!("{byte:02x}")).collect();
        let mut sandbox = self.commands.sandbox.clone();
        sandbox.policy.ports.clone_from(&ports);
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
            leases: Mutex::new(leases),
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
        if let Some(own) = &own {
            *lock(&own.root) = Some(child.id());
        }
        self.place.announce();
        tokio::spawn(watch_over(
            run.clone(),
            child,
            prepared,
            word,
            self.place.clone(),
        ));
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
    lock(&run.leases).clear();
    run.state.send_modify(|state| {
        state.listening.clear();
        state.end.get_or_insert(end);
    });
}

/// Keeps `run` until it ends, or has to.
async fn watch_over(
    run: Arc<Run>,
    mut child: Child,
    prepared: Prepared,
    word: String,
    place: Ports,
) {
    // Open for as long as this process lives ([`WATCHED`]).
    let _alive = child.stdin.take();
    let (said, mut exit) = watch::channel(None);
    let mut out = tokio::spawn(read(child.stdout.take(), run.clone(), None));
    let mut err = tokio::spawn(read(child.stderr.take(), run.clone(), Some((word, said))));
    let leases = lock(&run.leases).clone();
    let started = Instant::now();
    // Who listened, for a command that kills its own shell to be forgotten.
    let mut listened: HashSet<u32> = HashSet::new();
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
        match ports::listeners().await {
            Ok(all) => {
                unseen = 0;
                match look(&run, &leases, &all) {
                    Ok(own) => {
                        listened.extend(own.iter().map(|l| l.pid));
                        run.state.send_if_modified(|state| {
                            let changed = state.listening != own;
                            state.listening = own;
                            changed
                        });
                    }
                    Err(why) => break End::Stopped(why),
                }
            }
            Err(_) if unseen < 3 => unseen += 1,
            Err(_) => {
                break End::Stopped("Aitvaras couldn't see any more who uses its ports.".into());
            }
        }
    };
    let _ = child.kill().await;
    if end == End::Lost
        && let Ok(all) = ports::listeners().await
    {
        for left in all.iter().filter(|l| {
            run.ports
                .iter()
                .any(|port| port.serve && port.port == l.port)
        }) {
            if listened.contains(&left.pid) {
                spawn::kill_one(left.pid);
            }
        }
    }
    let _ = tokio::time::timeout(Duration::from_secs(1), async {
        let _ = tokio::join!(&mut out, &mut err);
    })
    .await;
    out.abort();
    err.abort();
    drop(prepared);
    drop(leases);
    finish(&run, end);
    place.announce();
}

/// The run's own listeners on its ports, or why it has to stop.
fn look(run: &Run, leases: &[Arc<Lease>], all: &[Listener]) -> Result<Vec<Listener>, String> {
    let mut own = Vec::new();
    for port in &run.ports {
        for listener in all.iter().filter(|l| l.port == port.port) {
            let lease = leases.iter().find(|l| l.ports.contains(&port.port));
            if !lease.is_some_and(|lease| lease.owns(listener)) {
                return Err(format!(
                    "another program on this computer took port {}.",
                    port.port
                ));
            }
            if !port.serve {
                continue;
            }
            if !listener.is_loopback() {
                return Err(format!(
                    "it listened on port {} on more than 127.0.0.1, where other devices in the \
                     network reach it. Start it with that address, such as --host 127.0.0.1.",
                    port.port
                ));
            }
            own.push(listener.clone());
        }
    }
    own.sort_by_key(|l| (l.port, l.address, l.pid));
    Ok(own)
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
        if let Some(at) = at
            && tail.kept.ends_with(b"\n")
            && let Ok(code) = String::from_utf8_lossy(&tail.kept[at + line.len()..])
                .trim()
                .parse()
        {
            tail.kept.truncate(at);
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
pub(crate) async fn answer(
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
    if stop && !run.ended() {
        run.stop("you stopped it.");
        run.until(|state| state.end.is_some()).await;
    }
    Ok(run.report())
}
