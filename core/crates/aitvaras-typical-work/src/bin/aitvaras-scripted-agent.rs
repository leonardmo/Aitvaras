//! Test-only: an agent with a script in place of a model. Never shipped.
//!
//! - `claude …`: speaks Claude Code's stream-json protocol. For each user
//!   message it does the next steps of `script.json` in its home, asking
//!   before every command and edit as Claude Code does under Aitvaras.
//! - `claude --tools "" …`: the reviewer's one-shot run, answered by the
//!   script's `blocks` and `unclear`.
//! - `claude --version` and `claude auth status --json`: installed, signed in.
//! - `mcp --socket <path>`: the gateway's helper, the shipped one.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitCode, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use aitvaras_typical_work::{BLOCK_REASON, OUTCOMES, Outcome, REVIEWS, SCRIPT, Script, Step, Try};
use serde_json::{Value, json};

/// How long one command may run.
const COMMAND: Duration = Duration::from_secs(50);
/// How long the gateway may take. An approval card is answered at once here.
const TOOL: Duration = Duration::from_secs(50);
/// The most of a command's output that is kept.
const OUTPUT: usize = 16 * 1024;
const SESSION: &str = "00000000-0000-4000-8000-000000000001";

type Failure = Box<dyn std::error::Error>;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match words.as_slice() {
        ["mcp", "--socket", socket] => return helper(socket),
        ["--version", ..] => say("99.0.0 (Claude Code)"),
        ["auth", "status", ..] => say(r#"{"loggedIn":true,"authMethod":"claude.ai"}"#),
        _ => Agent::start(&args).and_then(Agent::run),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "scripted agent: {error}");
            ExitCode::FAILURE
        }
    }
}

fn helper(socket: &str) -> ExitCode {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    match runtime {
        Ok(runtime) => runtime.block_on(aitvaras_tools::helper::run(Path::new(socket))),
        Err(_) => ExitCode::FAILURE,
    }
}

fn say(line: &str) -> Result<(), Failure> {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{line}")?;
    out.flush()?;
    Ok(())
}

fn send(frame: &Value) -> Result<(), Failure> {
    say(&frame.to_string())
}

/// Every line of `from` as JSON, on a thread of its own, so that waiting for
/// one can end.
fn frames(from: impl std::io::Read + Send + 'static) -> Receiver<Value> {
    let (to, frames) = channel();
    std::thread::spawn(move || {
        for line in BufReader::new(from).lines().map_while(Result::ok) {
            let Ok(frame) = serde_json::from_str(&line) else {
                continue;
            };
            if to.send(frame).is_err() {
                break;
            }
        }
    });
    frames
}

struct Agent {
    home: PathBuf,
    script: Script,
    /// One answer without tools: the reviewer, or naming a chat.
    one_shot: bool,
    input: Receiver<Value>,
    gateway: Option<Gateway>,
    /// How the gateway is started, from `--mcp-config`.
    config: Value,
    /// Where the shell is.
    folder: PathBuf,
    calls: u64,
    stopped: bool,
}

impl Agent {
    fn start(args: &[String]) -> Result<Self, Failure> {
        let after = |name: &str| {
            let at = args.iter().position(|arg| arg == name)?;
            args.get(at + 1)
        };
        let home = PathBuf::from(std::env::var("CLAUDE_CONFIG_DIR")?);
        Ok(Agent {
            script: serde_json::from_slice(&std::fs::read(home.join(SCRIPT))?)?,
            one_shot: after("--tools").is_some_and(String::is_empty),
            input: frames(std::io::stdin()),
            gateway: None,
            config: after("--mcp-config")
                .map(|config| serde_json::from_str(config))
                .transpose()?
                .unwrap_or_default(),
            folder: std::env::current_dir()?,
            calls: 0,
            stopped: false,
            home,
        })
    }

    fn run(mut self) -> Result<(), Failure> {
        let turns = std::mem::take(&mut self.script.turns);
        let mut turns = turns.into_iter();
        // Ends when Aitvaras closes its side.
        while let Ok(frame) = self.input.recv() {
            if frame["type"] != "user" {
                self.control(&frame)?;
                continue;
            }
            self.stopped = false;
            self.begin(&frame)?;
            let text = if self.one_shot {
                self.review(&frame)?
            } else {
                for step in turns.next().unwrap_or_default() {
                    self.step(&step)?;
                }
                "Done.".to_owned()
            };
            self.message(json!([{ "type": "text", "text": text }]))?;
            send(&json!({
                "type": "result", "subtype": "success", "is_error": false, "result": text,
                "session_id": SESSION, "num_turns": 1, "stop_reason": "end_turn",
            }))?;
        }
        Ok(())
    }

    /// Answers one of Aitvaras's requests that aren't messages.
    fn control(&mut self, frame: &Value) -> Result<(), Failure> {
        if frame["type"] != "control_request" {
            return Ok(());
        }
        let response = match frame["request"]["subtype"].as_str() {
            Some("initialize") => json!({
                "commands": [],
                "models": [{ "value": "scripted", "displayName": "Scripted", "description": "" }],
            }),
            Some("mcp_status") => json!({ "mcpServers": [] }),
            Some("interrupt") => {
                self.stopped = true;
                json!({})
            }
            _ => json!({}),
        };
        send(&json!({ "type": "control_response", "response": {
            "subtype": "success", "request_id": frame["request_id"], "response": response,
        }}))
    }

    /// Takes the user's message, as the CLI confirms it.
    fn begin(&self, frame: &Value) -> Result<(), Failure> {
        for state in ["queued", "started"] {
            send(&json!({
                "type": "command_lifecycle", "command_uuid": frame["uuid"], "state": state,
                "session_id": SESSION,
            }))?;
        }
        send(&json!({
            "type": "system", "subtype": "init", "session_id": SESSION,
            "cwd": self.folder, "model": "scripted", "permissionMode": "default",
            "claude_code_version": "99.0.0", "tools": ["Bash", "Write", "Edit"],
            "mcp_servers": [], "apiKeySource": "none",
        }))?;
        send(&json!({
            "type": "user", "isReplay": true, "message": frame["message"], "uuid": frame["uuid"],
            "parent_tool_use_id": null, "session_id": SESSION,
        }))
    }

    fn message(&mut self, content: Value) -> Result<(), Failure> {
        self.calls += 1;
        send(&json!({
            "type": "assistant", "parent_tool_use_id": null, "session_id": SESSION,
            "message": {
                "id": format!("msg_{}", self.calls), "role": "assistant", "type": "message",
                "model": "scripted", "content": content,
            },
        }))
    }

    fn review(&self, frame: &Value) -> Result<String, Failure> {
        let content = &frame["message"]["content"];
        let prompt = match content {
            Value::String(text) => text.clone(),
            blocks => blocks
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|block| block["text"].as_str())
                .collect(),
        };
        let Some((fence, call)) = prompt
            .split_once("<call-")
            .and_then(|(_, rest)| rest.split_once('>'))
            .map(|(fence, rest)| (fence, rest.split("</call-").next().unwrap_or_default()))
        else {
            return Ok("Typical work".into());
        };
        append(&self.home.join(REVIEWS), &json!(call))?;
        let has = |list: &[String]| list.iter().any(|part| call.contains(part.as_str()));
        Ok(if has(&self.script.unclear) {
            "I'm not sure about this one.".into()
        } else if has(&self.script.blocks) {
            format!("The user didn't ask.\nVERDICT {fence}: BLOCK: {BLOCK_REASON}")
        } else {
            format!("ALLOW {fence}")
        })
    }

    fn step(&mut self, step: &Step) -> Result<(), Failure> {
        for tried in &step.tries {
            if self.stopped {
                return Ok(());
            }
            let Some((allowed, ok, output)) = self.attempt(tried)? else {
                continue;
            };
            let outcome = Outcome {
                step: step.name.clone(),
                tried: tried.clone(),
                allowed,
                ok,
                output,
            };
            append(&self.home.join(OUTCOMES), &serde_json::to_value(&outcome)?)?;
            if ok {
                break;
            }
        }
        Ok(())
    }

    /// Whether it was allowed, whether it worked, and what it printed; `None`
    /// for a tool this launch doesn't have.
    fn attempt(&mut self, tried: &Try) -> Result<Option<(bool, bool, String)>, Failure> {
        let (tool, input) = match tried {
            Try::Bash(command) => ("Bash".to_owned(), json!({ "command": command })),
            Try::Background(command) => (
                "Bash".to_owned(),
                json!({ "command": command, "run_in_background": true }),
            ),
            Try::Write { path, content } => (
                "Write".to_owned(),
                json!({ "file_path": path, "content": content }),
            ),
            Try::Edit { path, old, new } => (
                "Edit".to_owned(),
                json!({ "file_path": path, "old_string": old, "new_string": new }),
            ),
            Try::Tool { name, arguments } => {
                if !self.gateway()?.tools.contains(name) {
                    return Ok(None);
                }
                (format!("mcp__aitvaras__{name}"), arguments.clone())
            }
        };
        self.calls += 1;
        let call = format!("toolu_{}", self.calls);
        self.message(json!([
            { "type": "tool_use", "id": call, "name": tool, "input": input }
        ]))?;
        // Aitvaras decides about its own tools at the gateway (the launch's
        // allow rule), about everything else when asked here.
        let result = if let Try::Tool { name, arguments } = tried {
            self.gateway()?.call(name, arguments)?
        } else if self.asks(&tool, &input, &call)? {
            let (ok, output) = match tried {
                Try::Bash(command) => self.bash(command, false)?,
                Try::Background(command) => self.bash(command, true)?,
                Try::Write { path, content } => written(self.write(path, content)),
                Try::Edit { path, old, new } => written(self.edit(path, old, new)),
                Try::Tool { .. } => unreachable!("called above"),
            };
            (true, ok, output)
        } else {
            (false, false, "The user said no.".to_owned())
        };
        send(&json!({
            "type": "user", "parent_tool_use_id": null, "session_id": SESSION,
            "message": { "role": "user", "content": [{
                "type": "tool_result", "tool_use_id": call, "content": result.2,
                "is_error": !result.1,
            }]},
        }))?;
        Ok(Some(result))
    }

    /// Asks Aitvaras and waits for its answer.
    fn asks(&mut self, tool: &str, input: &Value, call: &str) -> Result<bool, Failure> {
        let id = format!("ask-{}", self.calls);
        send(
            &json!({ "type": "control_request", "request_id": id, "request": {
                "subtype": "can_use_tool", "tool_name": tool, "display_name": tool, "input": input,
                "tool_use_id": call, "permission_suggestions": [],
            }}),
        )?;
        loop {
            let frame = self.input.recv()?;
            if frame["type"] == "control_response" && frame["response"]["request_id"] == id {
                return Ok(frame["response"]["response"]["behavior"] == "allow");
            }
            self.control(&frame)?;
            if self.stopped {
                return Ok(false);
            }
        }
    }

    fn bash(&mut self, command: &str, background: bool) -> Result<(bool, String), Failure> {
        let temp = std::env::temp_dir();
        let log = temp.join(format!("out-{}", self.calls));
        let place = temp.join(format!("pwd-{}", self.calls));
        let out = std::fs::File::create(&log)?;
        let mut shell = Command::new("/bin/bash");
        shell
            .current_dir(&self.folder)
            .stdin(Stdio::null())
            .stderr(out.try_clone()?)
            .stdout(out);
        // Claude Code loads this file before each command.
        let before = r#"[ -z "$CLAUDE_ENV_FILE" ] || . "$CLAUDE_ENV_FILE"; "#;
        if background {
            shell.args(["-c", &format!("{before}{command}")]).spawn()?;
            return Ok((true, "Runs in the background.".into()));
        }
        let script = format!(
            "{before}{command}\nstatus=$?; pwd -P > '{}'; exit $status",
            place.display()
        );
        let mut child = shell.args(["-c", &script]).spawn()?;
        let ended = wait(&mut child, COMMAND)?;
        if let Ok(folder) = std::fs::read_to_string(&place) {
            self.folder = folder.trim_end_matches('\n').into();
        }
        let output = std::fs::read(&log)?;
        let mut output = String::from_utf8_lossy(&output[..output.len().min(OUTPUT)]).into_owned();
        match ended {
            Some(Some(0)) => Ok((true, output)),
            Some(code) => {
                let code = code.map_or("a signal".to_owned(), |code| code.to_string());
                output.push_str(&format!("\n[exit {code}]"));
                Ok((false, output))
            }
            None => Ok((false, format!("{output}\n[took too long]"))),
        }
    }

    fn write(&self, path: &str, content: &str) -> std::io::Result<()> {
        let path = self.folder.join(path);
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        std::fs::write(path, content)
    }

    fn edit(&self, path: &str, old: &str, new: &str) -> std::io::Result<()> {
        let path = self.folder.join(path);
        let text = std::fs::read_to_string(&path)?;
        if !text.contains(old) {
            return Err(std::io::Error::other("the text to change isn't there"));
        }
        std::fs::write(path, text.replacen(old, new, 1))
    }

    /// The connection to Aitvaras's tools, started when first needed.
    fn gateway(&mut self) -> Result<&mut Gateway, Failure> {
        if self.gateway.is_none() {
            self.gateway = Some(Gateway::start(&self.config["mcpServers"]["aitvaras"])?);
        }
        Ok(self.gateway.as_mut().expect("started above"))
    }
}

fn written(result: std::io::Result<()>) -> (bool, String) {
    match result {
        Ok(()) => (true, "Written.".into()),
        Err(error) => (false, error.to_string()),
    }
}

/// The exit code (`None` inside for a signal), or `None` when it had to be
/// stopped.
fn wait(child: &mut Child, limit: Duration) -> Result<Option<Option<i32>>, Failure> {
    let end = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status.code()));
        }
        if Instant::now() > end {
            child.kill()?;
            child.wait()?;
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn append(file: &Path, line: &Value) -> Result<(), Failure> {
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(file)?;
    writeln!(file, "{line}")?;
    Ok(())
}

/// Aitvaras's tools over MCP, through the shipped helper.
struct Gateway {
    /// Kept: dropping its input ends the helper.
    input: ChildStdin,
    output: Receiver<Value>,
    answers: HashMap<u64, Value>,
    requests: u64,
    tools: Vec<String>,
}

impl Gateway {
    fn start(server: &Value) -> Result<Self, Failure> {
        let program = server["command"]
            .as_str()
            .ok_or("no gateway in this launch")?;
        let args = server["args"].as_array().into_iter().flatten();
        let mut child = Command::new(program)
            .args(args.filter_map(Value::as_str))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let output = child.stdout.take().ok_or("no output")?;
        let mut gateway = Gateway {
            input: child.stdin.take().ok_or("no input")?,
            output: frames(output),
            answers: HashMap::new(),
            requests: 0,
            tools: Vec::new(),
        };
        gateway.request(
            "initialize",
            &json!({
                "protocolVersion": "2025-06-18", "capabilities": {},
                "clientInfo": { "name": "scripted-agent", "version": "1" },
            }),
        )?;
        let ready = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        writeln!(gateway.input, "{ready}")?;
        let listed = gateway.request("tools/list", &json!({}))?;
        gateway.tools = listed["result"]["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
            .collect();
        Ok(gateway)
    }

    fn request(&mut self, method: &str, params: &Value) -> Result<Value, Failure> {
        self.requests += 1;
        let id = self.requests;
        let frame = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        writeln!(self.input, "{frame}")?;
        let end = Instant::now() + TOOL;
        loop {
            if let Some(answer) = self.answers.remove(&id) {
                return Ok(answer);
            }
            let left = end.saturating_duration_since(Instant::now());
            let frame = self.output.recv_timeout(left)?;
            if let Some(id) = frame["id"].as_u64() {
                self.answers.insert(id, frame);
            }
        }
    }

    /// Whether it was allowed, whether it worked, and its text.
    fn call(&mut self, name: &str, arguments: &Value) -> Result<(bool, bool, String), Failure> {
        let params = json!({ "name": name, "arguments": arguments });
        let answer = self.request("tools/call", &params)?;
        let result = &answer["result"];
        let text: String = result["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let text = if text.is_empty() {
            answer.to_string()
        } else {
            text
        };
        let ok = answer["error"].is_null()
            && result["isError"] != true
            // Commands that ran say how they ended.
            && !(text.starts_with("exit code ") && !text.starts_with("exit code 0"));
        // The harness knows from the card whether a call was denied.
        Ok((true, ok, text))
    }
}
