//! `run_outside_sandbox`: one command outside Aitvaras's sandbox (D31).
//!
//! An agent whose command the sandbox blocked (a host the mode doesn't
//! reach, a write outside the project) can ask for that one command to run
//! outside it. The call always shows a card, in every mode including Full
//! access, can't be granted for later (`always_asks`), and goes into the
//! activity log like every effect (D14). Launches that never leave the
//! sandbox (background jobs, the Aitvaras chat) don't get the tool.
//!
//! The command runs with `/bin/sh -c` in the launch's project folder, as
//! the user, but disclaimed like every agent process: never under
//! Aitvaras's own macOS privacy grants. Its environment is a short list
//! from Aitvaras's own (path, home, locale), never the agent's or a
//! server's secrets. It ends after a timeout. Whenever it ends, so does
//! everything it started ([`spawn::Own::Environment`]), except an app it opened.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aitvaras_commands::Place;
use aitvaras_model::{CommandWarning, Risk, Tool, ToolDefinition, ToolError, ToolOutput};
use aitvaras_sandbox::spawn::{self, Command};
use async_trait::async_trait;
use rmcp::model::{Tool as McpTool, ToolAnnotations};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncRead, AsyncReadExt};

/// The tool's name as the agent sees it (`mcp__aitvaras__run_outside_sandbox`).
pub const RUN_OUTSIDE: &str = aitvaras_agents::launch::RUN_OUTSIDE_TOOL;
/// Its name for the policy, the activity log and grants.
pub const POLICY_NAME: &str = "sandbox.run_outside";

/// How long a command may run unless the agent asks for less.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);
/// The longest timeout an agent can ask for.
pub(crate) const MAX_TIMEOUT: Duration = Duration::from_secs(600);
/// The most output kept from each of stdout and stderr.
const MAX_OUTPUT: usize = 32 * 1024;
/// The longest command shown in the one-line description.
const DESCRIBE_COMMAND: usize = 200;
/// The longest command accepted.
const MAX_COMMAND: usize = 16 * 1024;

/// Variables passed on from Aitvaras's own environment. Nothing else: no
/// tokens, no proxy, no sandbox settings.
const PASSED_ENV: &[&str] = &[
    "PATH", "HOME", "USER", "LOGNAME", "SHELL", "LANG", "LC_ALL", "LC_CTYPE", "TERM", "TMPDIR",
];

pub(crate) fn definition() -> ToolDefinition {
    ToolDefinition {
        name: POLICY_NAME.into(),
        title: "Run a command outside the sandbox".into(),
        description: description().into(),
        risk: Risk::Confirmable,
        input_schema: input_schema(),
        annotations: None,
        always_asks: true,
    }
}

fn description() -> &'static str {
    "Runs one shell command outside Aitvaras's sandbox, in the project folder, with the \
     user's full access to files and network. Use it only when the sandbox blocked a \
     command the task needs, such as a host the chat's mode doesn't reach or a write \
     outside the project. For a command on one of the user's servers use \
     aitvaras_server instead. What it started ends with it, also in the background. The \
     user approves every call; say why in `reason`."
}

fn input_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "command": { "type": "string", "description": "The shell command (run with /bin/sh -c)." },
            "reason": { "type": "string", "description": "Why it has to run outside the sandbox, for the user." },
            "timeout_seconds": { "type": "integer", "minimum": 1, "maximum": MAX_TIMEOUT.as_secs() }
        },
        "required": ["command", "reason"]
    })
}

/// The tool as the agent sees it.
pub(crate) fn exposed() -> McpTool {
    let mut tool = McpTool::default();
    tool.name = RUN_OUTSIDE.into();
    tool.description = Some(description().into());
    tool.input_schema = Arc::new(input_schema().as_object().cloned().unwrap_or_default());
    let mut hints = ToolAnnotations::new();
    hints.read_only_hint = Some(false);
    hints.destructive_hint = Some(true);
    hints.open_world_hint = Some(true);
    tool.annotations = Some(hints);
    tool
}

/// What one call asks for, checked before the card shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Request {
    pub(crate) command: String,
    pub(crate) timeout: Duration,
}

impl Request {
    pub(crate) fn parse(arguments: Option<&Map<String, Value>>) -> Result<Self, String> {
        let arguments = arguments.ok_or("`command` and `reason` are required.")?;
        let command = arguments
            .get("command")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .ok_or("`command` must be a non-empty string.")?;
        if command.len() > MAX_COMMAND || command.contains('\0') {
            return Err(format!(
                "`command` must be text of at most {MAX_COMMAND} bytes."
            ));
        }
        let reason = arguments
            .get("reason")
            .and_then(Value::as_str)
            .map(str::trim);
        if reason.is_none_or(str::is_empty) {
            return Err("`reason` must say why the command needs this, for the user.".into());
        }
        let timeout = match arguments.get("timeout_seconds") {
            None | Some(Value::Null) => DEFAULT_TIMEOUT,
            Some(value) => {
                let seconds = value
                    .as_u64()
                    .filter(|s| (1..=MAX_TIMEOUT.as_secs()).contains(s))
                    .ok_or_else(|| {
                        format!("`timeout_seconds` must be 1 to {}.", MAX_TIMEOUT.as_secs())
                    })?;
                Duration::from_secs(seconds)
            }
        };
        Ok(Self {
            command: command.to_owned(),
            timeout,
        })
    }
}

/// One call. The engine runs it at most once, after the user approved it;
/// the agent gets the full output, the log only the one-line description.
#[derive(Debug)]
pub(crate) struct RunOutside {
    definition: ToolDefinition,
    cwd: PathBuf,
    env: Vec<(String, String)>,
    request: Request,
    result: Mutex<Option<String>>,
}

impl RunOutside {
    pub(crate) fn new(cwd: &Path, request: Request) -> Self {
        Self::with_env(cwd, request, passed_env(std::env::vars()))
    }

    pub(crate) fn with_env(cwd: &Path, request: Request, env: Vec<(String, String)>) -> Self {
        Self {
            definition: definition(),
            cwd: cwd.to_owned(),
            env,
            request,
            result: Mutex::new(None),
        }
    }

    /// The text for the agent, once the command ran.
    pub(crate) fn take_result(&self) -> Option<String> {
        self.result
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }
}

/// The variables a command Aitvaras runs for an agent gets, from `vars`.
pub fn passed_env(vars: impl Iterator<Item = (String, String)>) -> Vec<(String, String)> {
    vars.filter(|(key, _)| PASSED_ENV.contains(&key.as_str()))
        .collect()
}

#[async_trait]
impl Tool for RunOutside {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _input: &Value) -> String {
        format!(
            "Outside the sandbox, with your full access: `{}`",
            shown(&self.request.command)
        )
    }

    fn warnings(&self, _input: &Value) -> Vec<CommandWarning> {
        aitvaras_commands::warnings(&self.request.command, &Place::new(&self.cwd))
    }

    async fn run(&self, _input: Value) -> Result<ToolOutput, ToolError> {
        let word =
            spawn::Own::word().map_err(|e| ToolError::Failed(format!("couldn't start: {e}")))?;
        let ended = execute(
            &Command {
                program: PathBuf::from("/bin/sh"),
                args: vec!["-c".into(), self.request.command.clone()],
                cwd: self.cwd.clone(),
                env: self.env.clone(),
                own: spawn::Own::Environment(word),
            },
            self.request.timeout,
        )
        .await?;
        *self
            .result
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(ended.text.clone());
        ended.outcome("Ran outside the sandbox")
    }
}

/// The command as the one-line description shows it.
pub fn shown(command: &str) -> String {
    let shown: String = command.chars().take(DESCRIBE_COMMAND).collect();
    let more = if shown.len() < command.len() {
        "…"
    } else {
        ""
    };
    format!("{shown}{more}")
}

/// A command that ran.
pub(crate) struct Ended {
    /// How it ended; `None` when it was stopped after its time.
    exit: Option<String>,
    /// What it printed, for the agent.
    pub(crate) text: String,
    succeeded: bool,
}

impl Ended {
    /// For the policy and the log, which don't keep the output.
    pub(crate) fn outcome(self, done: &str) -> Result<ToolOutput, ToolError> {
        match self.exit {
            Some(exit) if self.succeeded => Ok(ToolOutput {
                summary: format!("{done} ({exit})"),
                detail: None,
            }),
            Some(exit) => Err(ToolError::Failed(format!("the command ended with {exit}"))),
            None => Err(ToolError::Failed(self.text)),
        }
    }
}

/// Runs `command` to its end or for `timeout`, whichever comes first, and
/// ends everything it started ([`spawn::Own`]).
pub(crate) async fn execute(command: &Command, timeout: Duration) -> Result<Ended, ToolError> {
    let mut child = spawn::spawn(command)
        .map_err(|e| ToolError::Failed(format!("couldn't start the command: {e}")))?;
    // No input: a command that waits for some sees end of file.
    drop(child.stdin.take());
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let collect = async {
        let (out, err) = tokio::join!(read_capped(stdout), read_capped(stderr));
        let status = child.wait().await;
        (out, err, status)
    };
    let Ok((out, err, status)) = tokio::time::timeout(timeout, collect).await else {
        // The child drops when this returns, which ends it all.
        return Ok(Ended {
            exit: None,
            text: format!(
                "The command didn't finish within {} seconds and was stopped.",
                timeout.as_secs()
            ),
            succeeded: false,
        });
    };
    let code = status
        .map_err(|e| ToolError::Failed(format!("lost the command's exit status: {e}")))?
        .code();
    let exit = code.map_or_else(
        || "killed by a signal".to_owned(),
        |c| format!("exit code {c}"),
    );
    Ok(Ended {
        text: format!("{exit}\n--- stdout ---\n{out}\n--- stderr ---\n{err}"),
        exit: Some(exit),
        succeeded: code == Some(0),
    })
}

/// Reads a stream to the end, keeping at most [`MAX_OUTPUT`] bytes.
async fn read_capped(stream: Option<Box<dyn AsyncRead + Send + Unpin>>) -> String {
    let Some(mut stream) = stream else {
        return String::new();
    };
    let mut kept = Vec::new();
    let mut dropped = 0usize;
    let mut chunk = [0u8; 8192];
    loop {
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let room = MAX_OUTPUT.saturating_sub(kept.len());
                kept.extend_from_slice(&chunk[..n.min(room)]);
                dropped += n.saturating_sub(room);
            }
        }
    }
    let mut text = String::from_utf8_lossy(&kept).into_owned();
    if dropped > 0 {
        text.push_str(&format!("\n[{dropped} more bytes not shown]"));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn requests_need_a_command_and_a_reason() {
        assert!(Request::parse(None).is_err());
        assert!(Request::parse(Some(&args(json!({ "command": "ls" })))).is_err());
        assert!(Request::parse(Some(&args(json!({ "command": " ", "reason": "r" })))).is_err());
        assert!(Request::parse(Some(&args(json!({ "command": 3, "reason": "r" })))).is_err());
        assert!(
            Request::parse(Some(&args(json!({ "command": "a\u{0}b", "reason": "r" })))).is_err()
        );
        let long = "a".repeat(MAX_COMMAND + 1);
        assert!(Request::parse(Some(&args(json!({ "command": long, "reason": "r" })))).is_err());
        let ok = Request::parse(Some(&args(json!({ "command": " ls ", "reason": "r" })))).unwrap();
        assert_eq!(
            ok,
            Request {
                command: "ls".into(),
                timeout: DEFAULT_TIMEOUT
            }
        );
    }

    #[test]
    fn timeouts_stay_within_bounds() {
        let with = |t: Value| {
            Request::parse(Some(&args(
                json!({ "command": "ls", "reason": "r", "timeout_seconds": t }),
            )))
        };
        assert_eq!(with(json!(5)).unwrap().timeout, Duration::from_secs(5));
        for bad in [json!(0), json!(601), json!(-1), json!("5"), json!(1.5)] {
            assert!(with(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_listed_variables_pass() {
        let env = passed_env(
            [
                ("PATH", "/usr/bin"),
                ("HOME", "/home/user"),
                ("AITVARAS_MCP_TOKEN", "t"),
                ("HTTPS_PROXY", "p"),
                // What a sandboxed build cached never runs outside (D31).
                ("CARGO_HOME", "/caches/cargo"),
                ("GRADLE_USER_HOME", "/caches/gradle"),
                ("npm_config_cache", "/caches/npm"),
                ("JAVA_TOOL_OPTIONS", "-javaagent:/caches/x.jar"),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned())),
        );
        assert_eq!(
            env,
            vec![
                ("PATH".into(), "/usr/bin".into()),
                ("HOME".into(), "/home/user".into())
            ]
        );
    }

    #[test]
    fn it_always_asks_and_is_confirmable() {
        let d = definition();
        assert!(d.always_asks);
        assert_eq!(d.risk, Risk::Confirmable);
    }

    fn tool(dir: &Path, command: &str, timeout: Duration) -> RunOutside {
        RunOutside::with_env(
            dir,
            Request {
                command: command.into(),
                timeout,
            },
            vec![("PATH".into(), "/usr/bin:/bin".into())],
        )
    }

    #[tokio::test]
    async fn output_and_exit_codes_come_back() {
        let dir = tempfile::tempdir().unwrap();
        let ok = tool(dir.path(), "pwd; echo err >&2", DEFAULT_TIMEOUT);
        assert!(ok.run(Value::Null).await.is_ok());
        let text = ok.take_result().unwrap();
        assert!(text.starts_with("exit code 0"), "{text}");
        assert!(
            text.contains(&dir.path().canonicalize().unwrap().display().to_string()),
            "{text}"
        );
        assert!(text.contains("err"), "{text}");

        let failed = tool(dir.path(), "exit 3", DEFAULT_TIMEOUT);
        assert!(failed.run(Value::Null).await.is_err());
        assert!(failed.take_result().unwrap().starts_with("exit code 3"));
    }

    /// The card for a command outside the sandbox carries its warnings
    /// (D30, D31).
    #[test]
    fn its_card_has_warnings() {
        let dir = tempfile::tempdir().unwrap();
        let risky = tool(dir.path(), "sudo rm /srv/x", DEFAULT_TIMEOUT);
        assert_eq!(
            risky.warnings(&Value::Null),
            [
                CommandWarning::AdminRights,
                CommandWarning::DeletesFiles,
                CommandWarning::OutsideProject
            ]
        );
        assert!(
            tool(dir.path(), "echo rm", DEFAULT_TIMEOUT)
                .warnings(&Value::Null)
                .is_empty()
        );
    }

    #[tokio::test]
    async fn a_hung_command_is_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let hung = tool(dir.path(), "sleep 30", Duration::from_millis(300));
        let error = hung.run(Value::Null).await.unwrap_err();
        assert!(error.to_string().contains("was stopped"), "{error}");
    }

    #[tokio::test]
    async fn huge_output_is_cut() {
        let dir = tempfile::tempdir().unwrap();
        let big = tool(
            dir.path(),
            "head -c 100000 /dev/zero | tr '\\0' a",
            DEFAULT_TIMEOUT,
        );
        big.run(Value::Null).await.unwrap();
        let text = big.take_result().unwrap();
        assert!(text.contains("more bytes not shown"), "{}", text.len());
        assert!(text.len() < 2 * MAX_OUTPUT);
    }
}
