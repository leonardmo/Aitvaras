//! A project's setup command, run once in each new worktree before the
//! chat's agent starts there (D31).
//!
//! Only the project's setting names it: the user typed it or approved it on
//! a proposal (D16). Nothing in a repository's files is read for one.

use std::time::Duration;

use aitvaras_agents::{Prepared, ProcessSpec, ToolStatus};
use aitvaras_model::settings::id::PROJECT_SETUP;
use aitvaras_model::{Risk, Tool, ToolDefinition, ToolError, ToolOutput};
use aitvaras_sandbox::spawn;
use aitvaras_store::worktrees::{self as registry, SetupState};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt};

use super::*;
use crate::plain::SETUP_TOOL;

/// The longest a setup command runs: a first Gradle or npm install takes
/// minutes.
const TIME_LIMIT: Duration = Duration::from_secs(20 * 60);
/// How long output may still come after the command itself ended, from
/// something it left running.
const LAST_OUTPUT: Duration = Duration::from_secs(2);
/// How much of the output's end the row keeps, in bytes.
const KEPT_OUTPUT: usize = 32 * 1024;
/// How often new output is stored while it runs.
const SHOW_EVERY: Duration = Duration::from_secs(1);

/// How long clearing the caches waits for one chat's lock.
const LOCK_WAIT: Duration = Duration::from_secs(3);

type Stream = Option<Box<dyn AsyncRead + Send + Unpin>>;

/// How a setup command ended.
#[derive(Debug, PartialEq, Eq)]
enum End {
    Done,
    /// Why, as the end of a sentence.
    Failed(String),
    Stopped,
}

/// The end of what a command printed.
#[derive(Default)]
struct Tail {
    text: String,
    cut: bool,
}

impl Tail {
    fn push(&mut self, text: &str) {
        self.text.push_str(text);
        if self.text.len() > KEPT_OUTPUT {
            let mut from = self.text.len() - KEPT_OUTPUT;
            while !self.text.is_char_boundary(from) {
                from += 1;
            }
            self.text.drain(..from);
            self.cut = true;
        }
    }

    fn shown(&self) -> String {
        let cut = if self.cut {
            "[The start isn't shown.]\n"
        } else {
            ""
        };
        format!("{cut}{}", self.text)
    }
}

/// The next piece of `stream` as text; `None` once it ended. A character
/// split between two reads stays in `rest`.
async fn next(stream: &mut Stream, rest: &mut Vec<u8>) -> Option<String> {
    let open = stream.as_mut()?;
    let mut chunk = [0u8; 8192];
    match open.read(&mut chunk).await {
        Ok(0) | Err(_) => {
            *stream = None;
            let last = String::from_utf8_lossy(rest).into_owned();
            rest.clear();
            Some(last)
        }
        Ok(n) => {
            rest.extend_from_slice(&chunk[..n]);
            let whole = match std::str::from_utf8(rest) {
                Err(error) if error.error_len().is_none() => error.valid_up_to(),
                _ => rest.len(),
            };
            let text = String::from_utf8_lossy(&rest[..whole]).into_owned();
            rest.drain(..whole);
            Some(text)
        }
    }
}

/// Runs `spec` to its end, for `limit`, or until `stopped`, and ends
/// everything it started. `show` gets the output's end while it grows and
/// once at the end.
async fn run<F: Future<Output = ()>>(
    spec: &ProcessSpec,
    limit: Duration,
    stopped: &CancellationToken,
    show: impl Fn(String) -> F,
) -> End {
    let failed = |error: &dyn std::fmt::Display| End::Failed(format!("couldn't start: {error}"));
    // Outlives the command, with its proxy and temp folder.
    let prepared = match Prepared::new(spec) {
        Ok(prepared) => prepared,
        Err(error) => return failed(&error),
    };
    let mut child = match spawn::spawn(&prepared.command) {
        Ok(child) => child,
        Err(error) => return failed(&error),
    };
    // No input: a command that waits for some sees end of file.
    drop(child.stdin.take());
    let (mut out, mut err): (Stream, Stream) = (child.stdout.take(), child.stderr.take());
    let (mut out_rest, mut err_rest) = (Vec::new(), Vec::new());
    let mut tail = Tail::default();
    let mut fresh = false;
    let mut exit = None;
    let deadline = tokio::time::sleep(limit);
    tokio::pin!(deadline);
    let mut tick = tokio::time::interval(SHOW_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut end = loop {
        if out.is_none()
            && err.is_none()
            && let Some(end) = exit.take()
        {
            break end;
        }
        tokio::select! {
            () = stopped.cancelled() => break End::Stopped,
            () = &mut deadline => break match exit.take() {
                // It only left something running that still prints.
                Some(end) => end,
                None => End::Failed(format!(
                    "didn't finish within {} minutes and was stopped",
                    limit.as_secs().div_ceil(60)
                )),
            },
            Some(text) = next(&mut out, &mut out_rest), if out.is_some() => {
                tail.push(&text);
                fresh = true;
            }
            Some(text) = next(&mut err, &mut err_rest), if err.is_some() => {
                tail.push(&text);
                fresh = true;
            }
            status = child.wait(), if exit.is_none() => {
                exit = Some(match status.map(|status| status.code()) {
                    Ok(Some(0)) => End::Done,
                    Ok(Some(code)) => End::Failed(format!("ended with exit code {code}")),
                    Ok(None) => End::Failed("was ended by a signal".into()),
                    Err(error) => End::Failed(format!("lost its exit status: {error}")),
                });
                let last = tokio::time::Instant::now() + LAST_OUTPUT;
                if last < deadline.deadline() {
                    deadline.as_mut().reset(last);
                }
            }
            _ = tick.tick(), if fresh => {
                fresh = false;
                show(tail.shown()).await;
            }
        }
    };
    if end == End::Stopped || exit.is_none() {
        let _ = child.kill().await;
    }
    let refused = prepared
        .proxy
        .as_ref()
        .map(|proxy| proxy.refused())
        .unwrap_or_default();
    if !refused.is_empty() {
        let refused = refused.join(", ");
        tail.push(&format!(
            "\n--- Aitvaras ---\nRefused, because this project can't reach it, or not HTTPS: {refused}"
        ));
        if let End::Failed(why) = &mut end {
            why.push_str(&format!(". It couldn't reach {refused}"));
        }
    }
    show(tail.shown()).await;
    end
}

/// One run of the setup command, so that it passes the policy and is in the
/// activity log (D14): the command and how it ended, never its output.
struct Setup {
    definition: ToolDefinition,
    command: String,
    spec: ProcessSpec,
    call: String,
    session: Arc<Session>,
    service: std::sync::Weak<ChatService>,
    stopped: CancellationToken,
    end: Mutex<Option<End>>,
}

impl std::fmt::Debug for Setup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Setup")
            .field("command", &self.command)
            .finish_non_exhaustive()
    }
}

#[async_trait::async_trait]
impl Tool for Setup {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _: &Value) -> String {
        format!("Set up a new worktree, in the sandbox: `{}`", self.command)
    }

    async fn run(&self, _: Value) -> Result<ToolOutput, ToolError> {
        let end = run(&self.spec, TIME_LIMIT, &self.stopped, |text| async {
            if let Some(service) = self.service.upgrade() {
                service.show_setup(&self.session, &self.call, text).await;
            }
        })
        .await;
        let result = match &end {
            End::Done => Ok(ToolOutput {
                summary: "Set up the worktree".into(),
                detail: None,
            }),
            End::Failed(why) => Err(ToolError::Failed(format!("the setup command {why}"))),
            End::Stopped => Err(ToolError::Failed("the setup command was stopped".into())),
        };
        *lock(&self.end) = Some(end);
        result
    }
}

impl ChatService {
    /// Runs the project's setup command when the chat's worktree is new. A
    /// failure is shown and the turn goes on: the agent can often repair
    /// it. After a stop, or when the app ended meanwhile, it runs again
    /// with the next message.
    pub(super) async fn set_up_worktree(
        self: &Arc<Self>,
        session: &Arc<Session>,
        record: &ChatRecord,
        stopped: CancellationToken,
    ) {
        let (chat, project) = (session.chat, session.project);
        let due = self
            .read(move |store| store.read(|conn| registry::setup(conn, chat)))
            .await;
        if !matches!(due, Ok(Some(SetupState::Due))) {
            return;
        }
        // Read now, so a command the user changed or removed never runs.
        // Unreadable: it stays due.
        let Ok(value) = self
            .read(move |store| {
                store.read(|conn| {
                    aitvaras_store::settings::value(conn, PROJECT_SETUP, Some(project))
                })
            })
            .await
        else {
            return;
        };
        let command = value.as_str().unwrap_or_default().trim().to_owned();
        if command.is_empty() {
            self.setup_ended(chat, None).await;
            return;
        }
        // A folder that is gone is the launch's to report.
        let Ok(folder) = self.chat_folder(chat, project).await else {
            return;
        };
        let Ok(cwd) = real_folder(&folder).await else {
            return;
        };
        self.launch_folders.write().await.insert(cwd.clone());

        let call = format!("setup-{}", Uuid::new_v4());
        self.setup_row(
            session,
            &AgentEvent::ToolStarted {
                call: call.clone(),
                name: SETUP_TOOL.to_owned(),
                input: json!({ "command": command }),
            },
        )
        .await;
        let hosts = self.project_hosts(project).await;
        let end = tokio::select! {
            spec = self.launcher.setup(&cwd, project, &hosts, &command) => match spec {
                Ok(spec) => {
                    self.run_setup(session, record, &call, command, spec, stopped).await
                }
                Err(error) => End::Failed(format!("couldn't start: {error}")),
            },
            () = stopped.cancelled() => End::Stopped,
        };
        self.setup_row(
            session,
            &AgentEvent::ToolFinished {
                call,
                status: match &end {
                    End::Done => ToolStatus::Succeeded,
                    End::Failed(_) | End::Stopped => ToolStatus::Failed,
                },
                // The row keeps the output it has.
                output: Value::Null,
            },
        )
        .await;
        match end {
            End::Done => self.setup_ended(chat, Some(SetupState::Done)).await,
            End::Failed(why) => {
                self.setup_ended(chat, Some(SetupState::Failed)).await;
                let why = why.trim_end_matches('.');
                let _ = self
                    .notice(
                        chat,
                        &format!(
                            "The project's setup command {why}. The agent starts without it. \
                             You can change the command on the project's page."
                        ),
                    )
                    .await;
            }
            // Still due.
            End::Stopped => {}
        }
    }

    async fn run_setup(
        self: &Arc<Self>,
        session: &Arc<Session>,
        record: &ChatRecord,
        call: &str,
        command: String,
        spec: ProcessSpec,
        stopped: CancellationToken,
    ) -> End {
        let tool = Arc::new(Setup {
            definition: ToolDefinition {
                name: "project.setup".into(),
                title: "Set up a new worktree".into(),
                description: "Runs the project's setup command in the sandbox.".into(),
                risk: Risk::ReversibleWrite,
                input_schema: json!({}),
                annotations: None,
                always_asks: false,
            },
            command: command.clone(),
            spec,
            call: call.to_owned(),
            session: Arc::clone(session),
            service: Arc::downgrade(self),
            stopped,
            end: Mutex::new(None),
        });
        let input = json!({ "command": command });
        let invoked = self
            .engine
            .invoke_scoped_write(
                InvocationId::new(self.store.ids().as_ref()),
                Arc::clone(&tool) as Arc<dyn Tool>,
                ToolCall {
                    tool: "project.setup".into(),
                    input,
                    project: Some(session.project),
                    provenance: Provenance {
                        chat: Some(session.chat),
                        trigger: Trigger::Event,
                        ..Provenance::default()
                    },
                    chat_mode: false,
                    mode: record.mode,
                },
            )
            .await;
        let ended = lock(&tool.end).take();
        match (ended, invoked) {
            (Some(end), _) => end,
            (None, Ok(other)) => End::Failed(format!("didn't run: {}", other.message_for_agent())),
            (None, Err(error)) => End::Failed(format!("didn't run: {error}")),
        }
    }

    /// Ends the project's idle agents, so that its caches can be deleted:
    /// each gets new ones with its next turn. Refused while one works.
    pub async fn release_caches(&self, project: ProjectId) -> Result<(), ChatError> {
        let busy = || {
            ChatError::Invalid(
                "An agent works in this project now. Clear its caches when it's done.".into(),
            )
        };
        let sessions: Vec<Arc<Session>> = lock(&self.sessions)
            .values()
            .filter(|session| session.project == project)
            .cloned()
            .collect();
        // Held from before the check until the agents are gone, so that no
        // turn starts in between. A turn that just ended has its lock for a
        // moment; waiting longer could deadlock with a chat that sends to
        // another one.
        let mut held = Vec::with_capacity(sessions.len());
        for session in &sessions {
            let sending = Arc::clone(&session.sending).lock_owned();
            held.push(
                tokio::time::timeout(LOCK_WAIT, sending)
                    .await
                    .map_err(|_| busy())?,
            );
        }
        let working = self
            .read(move |store| {
                store.read(|conn| {
                    Ok(chats::list(conn)?
                        .iter()
                        .any(|chat| chat.project == project && chat.status.is_active()))
                })
            })
            .await?;
        if working {
            return Err(busy());
        }
        for session in &sessions {
            if self.is_current(session) {
                let _launching = session.launching.lock().await;
                self.detach(session).await;
            }
        }
        Ok(())
    }

    async fn setup_ended(&self, chat: ChatId, state: Option<SetupState>) {
        // Not stored: it stays due, and runs again with the next launch.
        let _ = self
            .store
            .write(move |ctx| registry::set_setup(ctx, chat, state))
            .await;
    }

    /// The setup's row changes, and the turn shows a sign of life.
    async fn setup_row(&self, session: &Arc<Session>, event: &AgentEvent) {
        lock(&session.pulse).event(event, Instant::now());
        session.state.lock().await.transcript.apply(event);
        self.flush_now(session).await;
    }

    async fn show_setup(&self, session: &Arc<Session>, call: &str, text: String) {
        let changed = session
            .state
            .lock()
            .await
            .transcript
            .replace_output(call, text);
        if changed {
            self.flush_now(session).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(command: &str) -> ProcessSpec {
        ProcessSpec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), command.into()],
            cwd: std::env::temp_dir(),
            env: vec![("PATH".into(), "/usr/bin:/bin".into())],
            sandbox: None,
            pi: None,
            model: None,
        }
    }

    async fn end_of(command: &str, limit: Duration, stop: &CancellationToken) -> (End, String) {
        let shown = Mutex::new(String::new());
        let end = run(&spec(command), limit, stop, |text| async {
            *lock(&shown) = text;
        })
        .await;
        let shown = lock(&shown).clone();
        (end, shown)
    }

    const LONG: Duration = Duration::from_secs(60);

    #[tokio::test]
    async fn both_streams_and_the_exit_code_come_back() {
        let stop = CancellationToken::new();
        let (end, shown) = end_of("echo one; echo two >&2", LONG, &stop).await;
        assert_eq!(end, End::Done);
        assert!(shown.contains("one") && shown.contains("two"), "{shown}");

        let (end, shown) = end_of("echo why; exit 3", LONG, &stop).await;
        assert_eq!(end, End::Failed("ended with exit code 3".into()));
        assert!(shown.contains("why"));
    }

    #[tokio::test]
    async fn a_command_that_doesnt_end_is_stopped() {
        let started = std::time::Instant::now();
        let stop = CancellationToken::new();
        let (end, _) = end_of("sleep 30", Duration::from_millis(200), &stop).await;
        assert!(matches!(end, End::Failed(why) if why.contains("didn't finish")));

        stop.cancel();
        let (end, _) = end_of("sleep 30", LONG, &stop).await;
        assert_eq!(end, End::Stopped);
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    /// Something left in the background holds the output open.
    #[tokio::test]
    async fn what_it_leaves_running_doesnt_keep_the_chat_waiting() {
        let started = std::time::Instant::now();
        let stop = CancellationToken::new();
        let (end, _) = end_of("sleep 30 & echo ready", LONG, &stop).await;
        assert_eq!(end, End::Done);
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    /// A program that asks sees no input instead of waiting for it.
    #[tokio::test]
    async fn a_question_gets_no_answer() {
        let stop = CancellationToken::new();
        let (end, _) = end_of("read answer || exit 7", LONG, &stop).await;
        assert_eq!(end, End::Failed("ended with exit code 7".into()));
    }

    #[test]
    fn the_end_of_long_output_is_kept() {
        let mut tail = Tail::default();
        for _ in 0..KEPT_OUTPUT {
            tail.push("ä-");
        }
        tail.push("last");
        assert!(tail.text.len() <= KEPT_OUTPUT);
        assert!(tail.shown().starts_with("[The start"));
        assert!(tail.shown().ends_with("last"));
    }

    #[tokio::test]
    async fn a_character_split_between_two_reads_stays_whole() {
        let (mut write, read) = tokio::io::duplex(1);
        let writer = tokio::spawn(async move {
            tokio::io::AsyncWriteExt::write_all(&mut write, "ä€".as_bytes()).await
        });
        let mut stream: Stream = Some(Box::new(read));
        let (mut rest, mut text) = (Vec::new(), String::new());
        while stream.is_some() {
            text.push_str(&next(&mut stream, &mut rest).await.unwrap_or_default());
        }
        writer.await.unwrap().unwrap();
        assert_eq!(text, "ä€");
    }
}
