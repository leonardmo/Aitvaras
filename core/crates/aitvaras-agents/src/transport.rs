//! Line-based transport to an agent CLI.
//!
//! Both native protocols the adapters use (Claude stream-json, Codex
//! `app-server` JSON-RPC) are one JSON value per line over stdin/stdout. The
//! [`Transport`] trait is that and nothing more, so tests can replace the
//! process with a recorded session (`aitvaras-testkit`).
//!
//! [`ProcessTransport`] is the one place every agent process starts, so it
//! is where Aitvaras's sandbox (D31) applies: a [`ProcessSpec`] with a
//! sandbox runs inside it, with its own proxy and temp folder. Without one
//! (Full access in a chat the user started) the process still starts
//! disclaimed, so it never acts under Aitvaras's privacy grants.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use aitvaras_sandbox::placeholder::Placeholders;
use aitvaras_sandbox::proxy::{Answers, HostList, Proxy};
use aitvaras_sandbox::spawn::{self, Child, ChildOutput, ChildStdin};
use aitvaras_sandbox::{Network, SandboxError};
use async_trait::async_trait;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::sync::Mutex;

use crate::launch::PROXY_ENV;
use crate::sandbox::SandboxSpec;

/// The longest line accepted from or sent to a CLI.
pub const MAX_LINE_BYTES: usize = 16 * 1024 * 1024;

/// How Pi's lines start that repeat every message of a run or a turn, with
/// its pictures. The adapter reads none of them, so a long one is skipped.
const REPEATS: &[&str] = &[r#"{"type":"agent_end""#, r#"{"type":"turn_end""#];

#[derive(Debug, thiserror::Error)]
pub enum TransportError {
    #[error("could not start the CLI: {0}")]
    Spawn(std::io::Error),
    /// The CLI's home holds something that can't be cleaned
    /// ([`crate::cli_home`]).
    #[error("{0}")]
    Home(std::io::Error),
    #[error("{0}")]
    Sandbox(#[from] SandboxError),
    #[error("i/o: {0}")]
    Io(#[from] std::io::Error),
    #[error("line longer than {MAX_LINE_BYTES} bytes")]
    LineTooLong,
    #[error("the transport is closed")]
    Closed,
    /// Only test transports: the client wrote a frame the recording didn't
    /// expect. The message is a readable diff.
    #[error("unexpected frame: {0}")]
    Unexpected(String),
}

#[async_trait]
pub trait Transport: Send + Sync + std::fmt::Debug {
    /// Write one line (without the newline).
    async fn send_line(&self, line: &str) -> Result<(), TransportError>;
    /// The next line, or `None` once the CLI closed its output.
    ///
    /// Cancel-safe: dropping the future loses no data.
    async fn recv_line(&self) -> Result<Option<String>, TransportError>;
    /// Close stdin and stop the CLI. Idempotent.
    async fn close(&self);
    /// The exit code, once the CLI has exited.
    async fn exit_code(&self) -> Option<i32>;
    /// The last sign of life that doesn't come from the CLI: its model works
    /// on an open request, which the CLI says nothing about.
    fn last_sign(&self) -> Option<tokio::time::Instant> {
        None
    }
}

/// What to start: an absolute executable, arguments, a working folder,
/// the complete child environment (nothing is inherited implicitly) and
/// the sandbox it runs in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    /// Aitvaras's sandbox; `None` only for Full access in a chat the user
    /// started ([`crate::sandbox::for_launch`]).
    pub sandbox: Option<SandboxSpec>,
    /// What a Pi launch gets as its own folder ([`crate::pi`]).
    pub pi: Option<crate::pi::Folder>,
    /// Answers for the launch's model on the port of its proxy.
    pub model: Option<LaunchModel>,
}

/// What answers for one launch's model. Its address and token end with the
/// process.
#[derive(Clone, Debug)]
pub struct LaunchModel(pub Arc<dyn Answers>);

impl PartialEq for LaunchModel {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for LaunchModel {}

/// The file Claude Code loads before each command it runs.
const COMMAND_ENV_FILE: &str = "CLAUDE_ENV_FILE";

/// Codex's own flag that applies the patch in the next argument.
const APPLY_PATCH_FLAG: &str = "--codex-run-as-apply-patch";

/// Where zsh writes here-documents, as the start of a file name. It doesn't
/// look at `TMPDIR`, and its own `/tmp/zsh` is outside the sandbox.
const ZSH_TEMP: &str = "TMPPREFIX";

/// Options every Java program reads at its start. Java looks at neither the
/// proxy variables nor, on macOS, at `TMPDIR`.
const JAVA_OPTIONS: &str = "JAVA_TOOL_OPTIONS";

/// Variables the sandbox sets itself; the launch's own values are dropped.
const SANDBOX_ENV: &[&str] = &[
    "TMPDIR",
    "TMP",
    "TEMP",
    ZSH_TEMP,
    "CLAUDE_CODE_TMPDIR",
    COMMAND_ENV_FILE,
    PROXY_ENV,
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
    "ALL_PROXY",
    "all_proxy",
    "NO_PROXY",
    "no_proxy",
];

/// A [`ProcessSpec`] made ready to start: inside its sandbox (wrapped,
/// with its own temp folder and proxy) or, without one, as it is. The
/// proxy and the temp folder must live as long as the process.
/// [`ProcessTransport::spawn`] uses it, and the escape tests start their
/// probe exactly the way an agent starts.
#[derive(Debug)]
pub struct Prepared {
    pub command: spawn::Command,
    pub proxy: Option<Proxy>,
    pub temp: Option<tempfile::TempDir>,
    /// Pi's gate, in a folder nothing in the launch may write: in container
    /// mode, where files can't be kept read-only one by one, that holds it.
    pub gate: Option<tempfile::TempDir>,
    /// Linux: the placeholders of protected paths that don't exist yet,
    /// removed again when this is dropped ([`Placeholders`]).
    pub placeholders: Option<Placeholders>,
    sandboxed: bool,
}

impl Prepared {
    /// Call inside a Tokio runtime (the proxy runs on it).
    pub fn new(spec: &ProcessSpec) -> Result<Self, TransportError> {
        crate::cli_home::clean(&spec.env).map_err(TransportError::Home)?;
        let mut env = spec.env.clone();
        let mut program = spec.program.clone();
        let mut args = spec.args.clone();
        let mut proxy = None;
        let mut temp = None;
        let mut placeholders = None;
        let mut own = spawn::Own::Group;
        let model = spec.model.as_ref().map(|model| model.0.clone());
        let gate = match &spec.pi {
            Some(_) => Some(temp_folder("aitvaras-gate-")?),
            None => None,
        };
        if let Some(sandbox) = &spec.sandbox {
            env.retain(|(key, _)| !SANDBOX_ENV.contains(&key.as_str()));
            let dir = temp_folder("aitvaras-agent-")?;
            let mut policy = sandbox.policy.clone();
            policy.write_dir(dir.path());
            // The launch's own temp folder for every way a program finds
            // one. Claude Code ignores `TMPDIR` and uses `/tmp` unless
            // `CLAUDE_CODE_TMPDIR` is set; `/tmp` is outside the sandbox.
            let temp_dir = dir.path().canonicalize().map_err(TransportError::Spawn)?;
            set_temp(&mut env, &temp_dir);
            env.retain(|(key, _)| !sandbox.env.iter().any(|(own, _)| own == key));
            env.extend(sandbox.env.iter().cloned());
            // Claude Code runs commands in a login shell when it has no
            // snapshot of the user's (#400), and the system's login files
            // put their folders first: `PATH` as the launch has it again.
            let get = |name: &str| env.iter().find(|(key, _)| key == name).map(|(_, v)| v);
            if let (Some(home), Some(path)) = (get("CLAUDE_CONFIG_DIR"), get("PATH")) {
                let mut path = path.clone();
                for dir in plugin_commands(Path::new(home), &spec.cwd) {
                    path = format!("{path}:{dir}");
                }
                let file = temp_dir.join("command-env.sh");
                let line = format!("export PATH='{}'\n", path.replace('\'', r"'\''"));
                std::fs::write(&file, line).map_err(TransportError::Spawn)?;
                env.push((COMMAND_ENV_FILE.to_owned(), file.display().to_string()));
            }
            if env.iter().any(|(key, _)| key == "CODEX_HOME")
                && let Some((_, path)) = env.iter_mut().find(|(key, _)| key == "PATH")
            {
                let bin = patch_commands(&temp_dir, &spec.program)?;
                *path = format!("{}:{path}", bin.display());
            }
            if sandbox.hosts.has_chosen()
                && !env.iter().any(|(key, _)| key == CURL_ROOTS)
                && let Some(roots) = system_roots()
            {
                let file = temp_dir.join("roots.pem");
                std::fs::write(&file, roots).map_err(TransportError::Spawn)?;
                env.push((CURL_ROOTS.to_owned(), file.display().to_string()));
            }
            policy.network = Network::Off;
            if !sandbox.hosts.is_empty() || sandbox.gateway.is_some() || spec.pi.is_some() {
                let started =
                    Proxy::with_model(sandbox.hosts.clone(), sandbox.gateway.clone(), model)
                        .map_err(SandboxError::Proxy)?;
                policy.network = Network::Proxy {
                    port: started.port(),
                };
                let url = started.url();
                for key in [
                    "HTTPS_PROXY",
                    "https_proxy",
                    "HTTP_PROXY",
                    "http_proxy",
                    "ALL_PROXY",
                    "all_proxy",
                ] {
                    env.push((key.to_owned(), url.clone()));
                }
                if sandbox.gateway.is_some() {
                    env.push((
                        PROXY_ENV.to_owned(),
                        format!("127.0.0.1:{}", started.port()),
                    ));
                }
                proxy = Some(started);
            }
            // The proxy leads to no port of this device.
            if !policy.ports.is_empty() {
                for key in ["NO_PROXY", "no_proxy"] {
                    env.push((key.to_owned(), "localhost,127.0.0.1,::1".to_owned()));
                }
            }
            set_java(&mut env, &temp_dir, proxy.as_ref().map(Proxy::port));
            if let (Some(pi), Some(gate)) = (&spec.pi, &gate) {
                let gate = gate.path().canonicalize().map_err(TransportError::Spawn)?;
                let port = proxy.as_ref().map(Proxy::port);
                pi.write(
                    &temp_dir,
                    &gate,
                    port,
                    Some(&mut policy),
                    &mut args,
                    &mut env,
                )
                .map_err(TransportError::Spawn)?;
            }
            if cfg!(target_os = "linux") {
                placeholders =
                    Some(Placeholders::create(&mut policy).map_err(TransportError::Spawn)?);
            }
            if cfg!(target_os = "macos") {
                // So that nothing it starts outlives it, whatever group or
                // session that went to.
                let mark = match policy.mark.take() {
                    Some(mark) => mark,
                    None => spawn::Own::word().map_err(TransportError::Spawn)?,
                };
                policy.mark = Some(mark.clone());
                own = spawn::Own::Sandbox(mark);
            }
            if cfg!(target_os = "linux") {
                own = spawn::Own::Sandbox(spawn::Own::word().map_err(TransportError::Spawn)?);
            }
            (program, args) = aitvaras_sandbox::wrap(&policy, &spec.program, &args)?;
            temp = Some(dir);
        } else if let (Some(pi), Some(gate)) = (&spec.pi, &gate) {
            // A temp folder of its own outside the sandbox too: Pi keeps a
            // compiled copy of the gate there, which a command could change
            // for the next launch.
            let dir = temp_folder("aitvaras-agent-")?;
            let temp_dir = dir.path().canonicalize().map_err(TransportError::Spawn)?;
            env.retain(|(key, _)| !SANDBOX_ENV.contains(&key.as_str()));
            env.push((PROXY_ENV.to_owned(), String::new()));
            set_temp(&mut env, &temp_dir);
            let gate = gate.path().canonicalize().map_err(TransportError::Spawn)?;
            // Only its model answers on this port; no variable names it.
            if model.is_some() {
                let started = Proxy::with_model(HostList::default(), None, model);
                proxy = Some(started.map_err(SandboxError::Proxy)?);
            }
            let port = proxy.as_ref().map(Proxy::port);
            pi.write(&temp_dir, &gate, port, None, &mut args, &mut env)
                .map_err(TransportError::Spawn)?;
            temp = Some(dir);
        }
        if cfg!(target_os = "linux") && spec.sandbox.is_none() {
            own = spawn::Own::Environment(spawn::Own::word().map_err(TransportError::Spawn)?);
        }
        Ok(Self {
            command: spawn::Command {
                program,
                args,
                cwd: spec.cwd.clone(),
                env,
                own,
            },
            proxy,
            temp,
            gate,
            placeholders,
            sandboxed: spec.sandbox.is_some(),
        })
    }
}

fn temp_folder(prefix: &str) -> Result<tempfile::TempDir, TransportError> {
    tempfile::Builder::new()
        .prefix(prefix)
        .tempdir()
        .map_err(TransportError::Spawn)
}

/// Points Java programs (Gradle, Maven, sbt) at the launch's temp folder and
/// proxy, after any options the launch has already: the last one counts.
fn set_java(env: &mut Vec<(String, String)>, temp: &Path, proxy: Option<u16>) {
    let mut options: Vec<String> = Vec::new();
    if let Some(at) = env.iter().position(|(key, _)| key == JAVA_OPTIONS) {
        options.push(env.remove(at).1);
    }
    let temp = temp.display().to_string();
    // Java splits the variable at spaces, except between quotes.
    if !temp.contains('"') {
        options.push(format!("\"-Djava.io.tmpdir={temp}\""));
    }
    if let Some(port) = proxy {
        for scheme in ["http", "https"] {
            options.push(format!("-D{scheme}.proxyHost=127.0.0.1"));
            options.push(format!("-D{scheme}.proxyPort={port}"));
        }
    }
    env.push((JAVA_OPTIONS.to_owned(), options.join(" ")));
}

fn set_temp(env: &mut Vec<(String, String)>, dir: &Path) {
    env.push(("TMPDIR".to_owned(), format!("{}/", dir.display())));
    for key in ["TMP", "TEMP", "CLAUDE_CODE_TMPDIR"] {
        env.push((key.to_owned(), dir.display().to_string()));
    }
    env.push((ZSH_TEMP.to_owned(), format!("{}/zsh", dir.display())));
}

/// Where curl finds the certificate authorities it trusts.
const CURL_ROOTS: &str = "CURL_CA_BUNDLE";

/// The certificate authorities macOS trusts, for its `curl`. That one knows
/// fewer by itself and asks a system service about the rest, which the
/// sandbox doesn't open, so it would refuse some public sites (D31). `None`
/// on Linux, where curl has the system's whole list.
fn system_roots() -> Option<&'static [u8]> {
    static ROOTS: std::sync::OnceLock<Option<Vec<u8>>> = std::sync::OnceLock::new();
    if !cfg!(target_os = "macos") {
        return None;
    }
    ROOTS
        .get_or_init(|| {
            let found = std::process::Command::new("/usr/bin/security")
                .args(["find-certificate", "-a", "-p"])
                .arg("/System/Library/Keychains/SystemRootCertificates.keychain")
                .output()
                .ok()?;
            (found.status.success() && !found.stdout.is_empty()).then_some(found.stdout)
        })
        .as_deref()
}

/// The `bin` folders of the plugins Claude Code has in `cwd`, whose
/// commands it finds only through its shell snapshot: installed for the
/// user or for this project, and not switched off in the home's settings.
/// They go last in `PATH`, so none takes the place of another command.
fn plugin_commands(home: &Path, cwd: &Path) -> Vec<String> {
    let read = |file: &str| -> serde_json::Value {
        std::fs::read(home.join(file))
            .ok()
            .and_then(|file| serde_json::from_slice(&file).ok())
            .unwrap_or_default()
    };
    let settings = read("settings.json");
    let installed = read("plugins/installed_plugins.json");
    installed["plugins"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(name, _)| settings["enabledPlugins"][name.as_str()] != false)
        .flat_map(|(_, installs)| installs.as_array().into_iter().flatten())
        .filter(|install| {
            install["projectPath"]
                .as_str()
                .is_none_or(|project| cwd.starts_with(project))
        })
        .filter_map(|install| install["installPath"].as_str())
        .map(|dir| format!("{dir}/bin"))
        .filter(|bin| bin.starts_with('/') && !bin.contains(':') && Path::new(bin).is_dir())
        .collect()
}

/// The launch's own folder with the `apply_patch` command scripts may use.
/// Codex makes one in its home, which is read-only in the sandbox
/// ([`crate::sandbox`]). A script and not a link to the CLI, which may be
/// npm's wrapper: that one doesn't see the name it was called by.
fn patch_commands(temp: &Path, codex: &Path) -> Result<PathBuf, TransportError> {
    use std::os::unix::fs::PermissionsExt;

    let bin = temp.join("bin");
    std::fs::create_dir(&bin).map_err(TransportError::Spawn)?;
    let script = format!(
        "#!/bin/sh\n[ $# -gt 0 ] || set -- \"$(cat)\"\nexec '{}' {APPLY_PATCH_FLAG} \"$@\"\n",
        codex.display().to_string().replace('\'', r"'\''")
    );
    // Codex answers to both spellings.
    for name in ["apply_patch", "applypatch"] {
        let file = bin.join(name);
        std::fs::write(&file, &script).map_err(TransportError::Spawn)?;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755))
            .map_err(TransportError::Spawn)?;
    }
    Ok(bin)
}

/// A real CLI process.
pub struct ProcessTransport {
    stdin: Mutex<Option<ChildStdin>>,
    stdout: Mutex<Lines<BufReader<ChildOutput>>>,
    child: Mutex<Child>,
    /// The last few KiB of stderr, kept only in memory for diagnostics.
    stderr_tail: Arc<Mutex<Vec<u8>>>,
    /// The sandbox's network, temp folder and placeholders; all end with
    /// the process (dropped after `child`, which kills it).
    proxy: Option<Proxy>,
    model: Option<LaunchModel>,
    sandboxed: bool,
    _temp: Option<tempfile::TempDir>,
    _gate: Option<tempfile::TempDir>,
    _placeholders: Option<Placeholders>,
    /// What has to last as long as the process, such as the hold on the
    /// folder its program is in.
    _kept: Option<Box<dyn std::any::Any + Send + Sync>>,
}

const STDERR_TAIL_BYTES: usize = 8 * 1024;

impl std::fmt::Debug for ProcessTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProcessTransport")
            .field("sandboxed", &self.sandboxed)
            .finish_non_exhaustive()
    }
}

impl ProcessTransport {
    /// Keeps `guard` until the process is gone.
    pub fn keep(&mut self, guard: Box<dyn std::any::Any + Send + Sync>) {
        self._kept = Some(guard);
    }

    /// Starts the process, inside its sandbox if the spec has one. Call
    /// inside a Tokio runtime.
    pub fn spawn(spec: &ProcessSpec) -> Result<Self, TransportError> {
        let mut started = Self::start(Prepared::new(spec)?)?;
        started.model = spec.model.clone();
        Ok(started)
    }

    /// [`Self::spawn`] in two steps, for tests that take the proxy's place.
    pub fn start(prepared: Prepared) -> Result<Self, TransportError> {
        let Prepared {
            command,
            proxy,
            temp,
            gate,
            placeholders,
            sandboxed,
        } = prepared;
        let mut child = spawn::spawn(&command).map_err(TransportError::Spawn)?;
        let stdin = child.stdin.take();
        let stdout = child
            .stdout
            .take()
            .ok_or(TransportError::Closed)
            .map(|out| BufReader::new(out).lines())?;
        let stderr_tail = Arc::new(Mutex::new(Vec::new()));
        if let Some(mut stderr) = child.stderr.take() {
            let tail = Arc::clone(&stderr_tail);
            tokio::spawn(async move {
                let mut buffer = [0u8; 4096];
                while let Ok(read) = stderr.read(&mut buffer).await {
                    if read == 0 {
                        break;
                    }
                    let mut tail = tail.lock().await;
                    tail.extend_from_slice(&buffer[..read]);
                    let excess = tail.len().saturating_sub(STDERR_TAIL_BYTES);
                    tail.drain(..excess);
                }
            });
        }
        Ok(Self {
            stdin: Mutex::new(stdin),
            stdout: Mutex::new(stdout),
            child: Mutex::new(child),
            stderr_tail,
            proxy,
            model: None,
            sandboxed,
            _temp: temp,
            _gate: gate,
            _placeholders: placeholders,
            _kept: None,
        })
    }

    /// Hosts the sandbox's proxy refused, for the activity view.
    pub fn refused_hosts(&self) -> Vec<String> {
        self.proxy.as_ref().map(Proxy::refused).unwrap_or_default()
    }

    /// The end of stderr, for a local diagnostics view. Never persisted.
    pub async fn stderr_tail(&self) -> String {
        String::from_utf8_lossy(&self.stderr_tail.lock().await).into_owned()
    }
}

#[async_trait]
impl Transport for ProcessTransport {
    fn last_sign(&self) -> Option<tokio::time::Instant> {
        self.model.as_ref()?.0.last_sign()
    }

    async fn send_line(&self, line: &str) -> Result<(), TransportError> {
        if line.len() > MAX_LINE_BYTES {
            return Err(TransportError::LineTooLong);
        }
        let mut guard = self.stdin.lock().await;
        // Taken until the line is out: a caller that gives up halfway closes
        // the input, or the next line would go on in the middle of this one.
        let mut stdin = guard.take().ok_or(TransportError::Closed)?;
        stdin.write_all(line.as_bytes()).await?;
        stdin.write_all(b"\n").await?;
        stdin.flush().await?;
        *guard = Some(stdin);
        Ok(())
    }

    async fn recv_line(&self) -> Result<Option<String>, TransportError> {
        loop {
            let line = self.stdout.lock().await.next_line().await?;
            match line {
                Some(line) if line.len() > MAX_LINE_BYTES => {
                    if !REPEATS.iter().any(|start| line.starts_with(start)) {
                        return Err(TransportError::LineTooLong);
                    }
                }
                other => return Ok(other),
            }
        }
    }

    async fn close(&self) {
        {
            // Before its input closes: an agent that ended by itself could
            // leave commands behind.
            let mut child = self.child.lock().await;
            if child.try_wait().ok().flatten().is_none() {
                let _ = child.kill().await;
            }
        }
        self.stdin.lock().await.take();
        // Nothing of the launch goes on, also not what outlived the agent.
        if let Some(proxy) = &self.proxy {
            proxy.stop();
        }
    }

    async fn exit_code(&self) -> Option<i32> {
        self.child
            .lock()
            .await
            .try_wait()
            .ok()
            .flatten()
            .and_then(|status| status.code())
    }
}
