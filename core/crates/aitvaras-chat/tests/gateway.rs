//! The MCP gateway in chats (#222): each launch's own token and socket,
//! Aitvaras's tools under the chat's mode, and a chat without them. The
//! gateway, policy and store are real; the agent is scripted, and the test
//! connects where its CLI's helper would.

#![allow(clippy::unwrap_used)]

mod common;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use aitvaras_agents::launch::{self, LaunchSpec, McpOrigin, Profile};
use aitvaras_agents::transcript::{Marker, Row};
use aitvaras_agents::{
    Agent, AgentEvent, AgentKind, FailureKind, McpServerInfo, Role, SessionStart, SetupReport,
    ToolStatus, TurnOrigin, WakeReason,
};
use aitvaras_chat::{ChatGateway, ChatLaunch, Helper, LaunchError, LaunchMode, Launched, Launcher};
use aitvaras_model::{
    ApprovalScope, CardState, ChatId, DecidedBy, Grant, Mode, Outcome, ProjectId, Risk, Tool,
    ToolDefinition, ToolError, ToolOutput,
};
use aitvaras_policy::DecisionError;
use aitvaras_store::chats::{self, ChatStatus};
use aitvaras_store::ops::has_grant;
use aitvaras_store::{approvals, mcp};
use aitvaras_testkit::FakeAgent;
use aitvaras_tools::devices::{DeviceDirectory, DeviceInfo, DevicesTool};
use aitvaras_tools::socket::HANDSHAKE;
use aitvaras_tools::{AitvarasTool, Gateway, LaunchContext, MemorySecrets};
use async_trait::async_trait;
use common::{Setup, setup};
use rmcp::model::{CallToolRequestParams, CallToolResult};
use rmcp::service::RunningService;
use rmcp::{RoleClient, ServiceExt};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

const CLAUDE: AgentKind = AgentKind::Claude;

type Client = RunningService<RoleClient, ()>;

/// Scripted agents that get a real launch at the gateway.
#[derive(Debug, Default)]
struct ToolLauncher {
    gateway: OnceLock<ChatGateway>,
    /// Each launch's agent and what its CLI got.
    launches: Mutex<Vec<(Arc<FakeAgent>, Option<launch::Gateway>)>>,
    /// While held, launches wait, like a CLI that is slow to start.
    slow: tokio::sync::Mutex<()>,
    starting: AtomicUsize,
    /// The Auto reviewer (D33), as the other chat tests have it.
    reviews: common::FakeLauncher,
    /// Launches get the tools that run commands (D31).
    commands: std::sync::atomic::AtomicBool,
    /// Launches run on a model that can't call tools.
    without_tools: std::sync::atomic::AtomicBool,
    /// The chat gets a notice about its tools, before it has its agent.
    notice: std::sync::atomic::AtomicBool,
}

impl ToolLauncher {
    fn launched(&self) -> usize {
        self.launches.lock().unwrap().len()
    }

    fn agent(&self, n: usize) -> Arc<FakeAgent> {
        self.launches.lock().unwrap()[n].0.clone()
    }

    /// The socket and token the `n`th launch's CLI got.
    fn access(&self, n: usize) -> (PathBuf, String) {
        let entry = self.launches.lock().unwrap()[n].1.clone().unwrap();
        (entry.socket().unwrap(), entry.token.expose().to_owned())
    }
}

#[async_trait]
impl Launcher for ToolLauncher {
    async fn launch(
        &self,
        _kind: AgentKind,
        _cwd: &Path,
        _start: SessionStart,
        _mode: LaunchMode,
    ) -> Result<Arc<dyn Agent>, LaunchError> {
        Err(LaunchError::Failed("chats use launch_chat".into()))
    }

    async fn launch_chat(
        &self,
        kind: AgentKind,
        cwd: &Path,
        _start: SessionStart,
        mode: LaunchMode,
        chat: &ChatLaunch,
    ) -> Result<Launched, LaunchError> {
        self.starting.fetch_add(1, Ordering::SeqCst);
        let _slow = self.slow.lock().await;
        let mut spec = LaunchSpec::new(cwd, Profile::default_home("default"));
        spec.policy = mode.policy();
        let commands = self.commands.load(Ordering::SeqCst).then(|| {
            use aitvaras_agents::sandbox::{Host, for_command};
            aitvaras_tools::network::Commands {
                sandbox: for_command(&spec, &Host::default()).unwrap(),
                env: vec![("PATH".into(), "/usr/bin:/bin".into())],
            }
        });
        let gateway = self.gateway.get().unwrap();
        let opened = gateway.open(&spec, kind, chat, commands);
        let agent = FakeAgent::new();
        let (entry, connection, missing_tools) = match opened {
            Ok((entry, connection)) => {
                let notice = self.notice.load(Ordering::SeqCst);
                (Some(entry), Some(connection), notice.then(|| "test".into()))
            }
            Err(reason) => (None, None, Some(reason)),
        };
        self.launches.lock().unwrap().push((agent.clone(), entry));
        Ok(Launched {
            agent,
            connection,
            missing_tools,
            told_tools: !self.without_tools.load(Ordering::SeqCst),
            local: false,
            window: None,
        })
    }

    async fn models(
        &self,
        backend: &aitvaras_chat::Backend,
    ) -> Result<Vec<aitvaras_agents::ModelInfo>, LaunchError> {
        self.reviews.models(backend).await
    }

    fn reviewer(
        &self,
        backend: &aitvaras_chat::Backend,
        model: &str,
    ) -> Option<aitvaras_review::agent::Launch> {
        self.reviews.reviewer(backend, model)
    }
}

struct Directory;

impl DeviceDirectory for Directory {
    fn devices(&self) -> Vec<DeviceInfo> {
        vec![DeviceInfo {
            name: "Server".into(),
            this_device: true,
            online: true,
            os: Some("Linux".into()),
            capabilities: vec![],
            models: vec![],
        }]
    }

    fn local_only(&self) -> bool {
        false
    }
}

/// A tool of Aitvaras's that changes something, and counts its runs.
#[derive(Debug)]
struct Publish {
    definition: ToolDefinition,
    runs: Arc<AtomicUsize>,
}

#[async_trait]
impl Tool for Publish {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _input: &Value) -> String {
        "Publish the note".into()
    }

    async fn run(&self, _input: Value) -> Result<ToolOutput, ToolError> {
        self.runs.fetch_add(1, Ordering::SeqCst);
        Ok(ToolOutput {
            summary: "published".into(),
            detail: None,
        })
    }
}

struct PublishTool {
    name: &'static str,
    risk: Risk,
    runs: Arc<AtomicUsize>,
}

impl AitvarasTool for PublishTool {
    fn for_launch(&self, _launch: &LaunchContext) -> Option<Arc<dyn Tool>> {
        Some(Arc::new(Publish {
            definition: ToolDefinition {
                name: self.name.into(),
                title: "Publish".into(),
                description: "Publishes a note.".into(),
                risk: self.risk,
                input_schema: json!({"type": "object", "properties": {}}),
                annotations: None,
                always_asks: false,
            },
            runs: self.runs.clone(),
        }))
    }
}

struct Tools {
    s: Setup,
    launcher: Arc<ToolLauncher>,
    /// How often `aitvaras_publish` and `aitvaras_draft` ran.
    published: Arc<AtomicUsize>,
    /// A socket path must be short, so not in the test's own folder.
    _sockets: tempfile::TempDir,
}

async fn tools() -> Tools {
    // Any program: only its being there counts here.
    tools_with(|_| PathBuf::from("/bin/sh"), |sockets| sockets.join("gw")).await
}

async fn tools_with(
    helper: impl FnOnce(&Path) -> PathBuf,
    dir: impl FnOnce(&Path) -> PathBuf,
) -> Tools {
    let launcher = Arc::new(ToolLauncher::default());
    let s = setup(launcher.clone()).await;
    let sockets = tempfile::tempdir_in("/tmp").unwrap();
    let gateway = Arc::new(Gateway::new(
        s.store.clone(),
        s.engine.clone(),
        Arc::new(MemorySecrets::new()),
    ));
    let published = Arc::new(AtomicUsize::new(0));
    gateway.add_tool(Arc::new(DevicesTool::new(Arc::new(Directory))));
    for (name, risk) in [
        ("aitvaras_publish", Risk::Confirmable),
        ("aitvaras_draft", Risk::ReversibleWrite),
        // Named like the memory tools (D20), for what a warning keeps.
        ("aitvaras_memory_save", Risk::ReversibleWrite),
    ] {
        gateway.add_tool(Arc::new(PublishTool {
            name,
            risk,
            runs: published.clone(),
        }));
    }
    launcher
        .gateway
        .set(ChatGateway::new(
            gateway,
            dir(sockets.path()),
            Helper {
                program: helper(sockets.path()),
                args: vec!["mcp".into()],
            },
        ))
        .unwrap();
    Tools {
        s,
        launcher,
        published,
        _sockets: sockets,
    }
}

impl Tools {
    /// Starts a chat in `mode` and waits for its agent.
    async fn chat(&self, mode: Mode) -> ChatId {
        let before = self.launcher.launched();
        let chat = self
            .s
            .service
            .start_chat_in_mode(ProjectId::GENERAL, CLAUDE, "hello", Some(mode))
            .await
            .unwrap();
        self.ready(before).await;
        chat
    }

    /// Waits until the `n`th launch's agent took its message.
    async fn ready(&self, n: usize) {
        self.s
            .wait_until("the agent to take the message", |_| {
                (self.launcher.launched() > n && !self.launcher.agent(n).sent().is_empty())
                    .then_some(())
            })
            .await;
    }

    async fn connect(&self, n: usize) -> Client {
        let (socket, token) = self.launcher.access(n);
        let mut stream = UnixStream::connect(socket).await.unwrap();
        stream
            .write_all(format!("{HANDSHAKE} {token}\n").as_bytes())
            .await
            .unwrap();
        ().serve(stream).await.unwrap()
    }

    async fn status(&self, chat: ChatId, status: ChatStatus) {
        self.s
            .wait_until(&format!("the chat to be {status:?}"), |s| {
                (s.chat(chat).status == status).then_some(())
            })
            .await;
    }

    fn notices(&self, chat: ChatId) -> Vec<String> {
        self.s
            .rows(chat)
            .into_iter()
            .filter_map(|row| match row {
                Row::Marker(Marker::Notice(text)) => Some(text),
                _ => None,
            })
            .collect()
    }

    fn no_card(&self) -> bool {
        self.s.store.read(approvals::pending).unwrap().is_empty()
    }
}

async fn call(client: &Client, name: &'static str) -> CallToolResult {
    client
        .peer()
        .call_tool(CallToolRequestParams::new(name))
        .await
        .unwrap()
}

fn start_call(client: &Client, name: &'static str) -> tokio::task::JoinHandle<CallToolResult> {
    let peer = client.peer().clone();
    tokio::spawn(async move {
        peer.call_tool(CallToolRequestParams::new(name))
            .await
            .unwrap()
    })
}

fn text(result: &CallToolResult) -> String {
    result
        .content
        .iter()
        .filter_map(|c| c.as_text())
        .map(|t| t.text.clone())
        .collect()
}

/// Nothing comes back for `token` on `socket`.
async fn refused(socket: &Path, token: &str) {
    let Ok(mut stream) = UnixStream::connect(socket).await else {
        return;
    };
    let _ = stream
        .write_all(
            format!("{HANDSHAKE} {token}\n{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}}\n")
                .as_bytes(),
        )
        .await;
    let mut back = Vec::new();
    let _ = stream.read_to_end(&mut back).await;
    assert!(back.is_empty(), "{}", String::from_utf8_lossy(&back));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chat_lists_the_devices() {
    let t = tools().await;
    let chat = t.chat(Mode::Ask).await;
    let client = t.connect(0).await;
    let result = call(&client, "aitvaras_devices").await;
    assert_ne!(result.is_error, Some(true));
    assert!(text(&result).contains("\"Server\""));
    // A read: no card and no entry, counted for the chat's current turn.
    assert!(t.no_card());
    let reads = t.s.store.read(|c| mcp::reads(c, chat)).unwrap();
    assert_eq!(reads.len(), 1);
    assert_eq!(reads[0].tool, "aitvaras_devices");
    assert_eq!(reads[0].turn, common::input(1).0.to_string());

    // The next turn's read counts for that turn.
    t.launcher.agent(0).end_turn();
    t.status(chat, ChatStatus::Idle).await;
    t.s.service.send(chat, "again").await.unwrap();
    call(&client, "aitvaras_devices").await;
    let reads = t.s.store.read(|c| mcp::reads(c, chat)).unwrap();
    let turns: Vec<&str> = reads.iter().map(|read| read.turn.as_str()).collect();
    assert!(
        turns.contains(&common::input(2).0.to_string().as_str()),
        "{turns:?}"
    );
    assert!(t.notices(chat).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tool_that_needs_a_card_waits_for_the_user() {
    let t = tools().await;
    let chat = t.chat(Mode::Ask).await;
    let client = t.connect(0).await;

    let pending = start_call(&client, "aitvaras_publish");
    let card = t.s.pending_card().await;
    assert_eq!(card.tool, "aitvaras_publish");
    assert_eq!(card.provenance.chat, Some(chat));
    assert_eq!(card.provenance.agent.as_deref(), Some("claude"));
    assert_eq!(card.project, Some(ProjectId::GENERAL));
    t.status(chat, ChatStatus::NeedsYou).await;
    assert_eq!(t.published.load(Ordering::SeqCst), 0, "nothing runs yet");

    t.s.engine
        .approve(card.id, ApprovalScope::Once)
        .await
        .unwrap();
    assert_eq!(text(&pending.await.unwrap()), "published");
    t.status(chat, ChatStatus::Running).await;
    let entries = t.s.entries();
    assert_eq!(entries.len(), 1);
    assert!(matches!(
        entries[0].outcome,
        Outcome::Succeeded {
            decided_by: DecidedBy::User { .. }
        }
    ));

    // Denied: the agent hears why, nothing runs, and the turn goes on.
    let pending = start_call(&client, "aitvaras_publish");
    let card = t.s.pending_card().await;
    t.status(chat, ChatStatus::NeedsYou).await;
    t.s.engine
        .deny(card.id, Some("Not yet.".into()))
        .await
        .unwrap();
    let denied = pending.await.unwrap();
    assert_eq!(denied.is_error, Some(true));
    assert!(text(&denied).contains("Not yet."));
    t.status(chat, ChatStatus::Running).await;
    assert_eq!(t.published.load(Ordering::SeqCst), 1);
}

/// The question about sensitive text outlives its turn. Answered while the
/// chat waits for something else with no turn running, as at the handover
/// card, it starts none.
#[tokio::test(flavor = "multi_thread")]
async fn a_question_answered_between_turns_starts_nothing() {
    let t = tools().await;
    let chat = t.chat(Mode::Ask).await;
    let _client = t.connect(0).await;
    t.s.service.ask_about_sensitive(chat);
    let card = t.s.pending_card().await;
    t.status(chat, ChatStatus::NeedsYou).await;
    t.launcher.agent(0).end_turn();
    t.status(chat, ChatStatus::Idle).await;
    t.s.store
        .write(move |ctx| chats::set_status(ctx, chat, ChatStatus::NeedsYou, None))
        .await
        .unwrap();
    t.s.engine
        .approve(card.id, ApprovalScope::Once)
        .await
        .unwrap();
    let running = t.status(chat, ChatStatus::Running);
    let wrong = tokio::time::timeout(std::time::Duration::from_millis(500), running).await;
    assert!(wrong.is_err());
}

/// A CLI's own card and a tool's card wait at once: answering one leaves
/// the chat waiting for the other.
#[tokio::test(flavor = "multi_thread")]
async fn the_chat_waits_until_every_card_is_answered() {
    let t = tools().await;
    let chat = t.chat(Mode::Ask).await;
    let client = t.connect(0).await;
    let pending = start_call(&client, "aitvaras_publish");
    let publish = t.s.pending_card().await;
    t.launcher.agent(0).request("r1", "Bash");
    let bash =
        t.s.wait_until("both cards", |s| {
            let cards = s.store.read(approvals::pending).unwrap();
            (cards.len() == 2).then(|| cards.into_iter().find(|c| c.id != publish.id).unwrap())
        })
        .await;
    t.s.engine
        .approve(bash.id, ApprovalScope::Once)
        .await
        .unwrap();
    t.s.wait_until("the CLI's request to end", |s| {
        s.service.live(chat).open_requests.is_empty().then_some(())
    })
    .await;
    t.status(chat, ChatStatus::NeedsYou).await;
    t.s.engine
        .approve(publish.id, ApprovalScope::Once)
        .await
        .unwrap();
    pending.await.unwrap();
    t.status(chat, ChatStatus::Running).await;
}

/// The note about an expired card comes while the agent writes: the answer
/// stays one message.
#[tokio::test(flavor = "multi_thread")]
async fn a_note_about_an_expired_card_splits_no_text() {
    let t = tools().await;
    let chat = t.chat(Mode::Ask).await;
    let client = t.connect(0).await;
    let agent = t.launcher.agent(0);
    let peer = client.peer().clone();
    let request: CallToolRequestParams = serde_json::from_value(serde_json::json!({
        "name": "aitvaras_publish",
        "_meta": { "claudecode/toolUseId": "toolu_1" },
    }))
    .unwrap();
    let pending = tokio::spawn(async move { peer.call_tool(request).await.unwrap() });
    t.s.pending_card().await;
    t.status(chat, ChatStatus::NeedsYou).await;
    agent.emit(AgentEvent::TextDelta {
        item: None,
        text: "First half, ".into(),
    });
    agent.emit(AgentEvent::CallGivenUp {
        call: "toolu_1".into(),
    });
    pending.await.unwrap();
    t.s.wait_until("the note", |s| {
        let mut rows = s.rows(chat).into_iter();
        rows.any(|row| matches!(row, Row::Marker(Marker::Notice(_))))
            .then_some(())
    })
    .await;
    agent.emit(AgentEvent::Message {
        item: "m1".into(),
        role: Role::Assistant,
        text: "First half, second half.".into(),
        input: None,
        commentary: false,
    });
    let texts =
        t.s.wait_until("the answer", |s| {
            let texts: Vec<String> = (s.rows(chat).into_iter())
                .filter_map(|row| match row {
                    Row::Assistant { text, .. } => Some(text),
                    _ => None,
                })
                .collect();
            texts
                .iter()
                .any(|text| text.ends_with("half."))
                .then_some(texts)
        })
        .await;
    assert_eq!(texts, ["First half, second half."]);
}

/// The agent's step failed while its card waits: the card goes, the chat says
/// so and works on, and the late Allow runs nothing. A step that only moved
/// to the background keeps its card.
#[tokio::test(flavor = "multi_thread")]
async fn a_card_the_agent_gave_up_on_expires_with_a_note() {
    let t = tools().await;
    let chat = t.chat(Mode::Ask).await;
    let client = t.connect(0).await;
    let agent = t.launcher.agent(0);
    let start = |id: &str| {
        let peer = client.peer().clone();
        let request: CallToolRequestParams = serde_json::from_value(serde_json::json!({
            "name": "aitvaras_publish",
            "_meta": { "claudecode/toolUseId": id },
        }))
        .unwrap();
        tokio::spawn(async move { peer.call_tool(request).await.unwrap() })
    };
    let finished = |call: &str, status| AgentEvent::ToolFinished {
        call: call.into(),
        status,
        output: "no response".into(),
    };
    for (call, event) in [
        ("toolu_1", finished("toolu_1", ToolStatus::Failed)),
        (
            "toolu_2",
            AgentEvent::CallGivenUp {
                call: "toolu_2".into(),
            },
        ),
    ] {
        let pending = start(call);
        let card = t.s.pending_card().await;
        t.status(chat, ChatStatus::NeedsYou).await;
        agent.emit(finished(call, ToolStatus::Succeeded));
        agent.emit(finished("toolu_other", ToolStatus::Failed));
        t.status(chat, ChatStatus::NeedsYou).await;
        assert!(!pending.is_finished());

        agent.emit(event);
        assert_eq!(pending.await.unwrap().is_error, Some(true));
        t.status(chat, ChatStatus::Running).await;
        let answer = t.s.engine.approve(card.id, ApprovalScope::Once).await;
        assert!(
            matches!(
                answer,
                Err(DecisionError::AlreadyDecided(CardState::Expired))
            ),
            "{answer:?}"
        );
    }
    assert_eq!(t.published.load(Ordering::SeqCst), 0);

    // Moved to the background, the call is still wanted.
    let pending = start("toolu_3");
    let card = t.s.pending_card().await;
    agent.emit(finished("toolu_3", ToolStatus::Succeeded));
    agent.emit(AgentEvent::Message {
        item: "m1".into(),
        role: Role::Assistant,
        text: "Goes on.".into(),
        input: None,
        commentary: false,
    });
    t.s.wait_until("the step's end to be handled", |s| {
        let mut rows = s.rows(chat).into_iter();
        rows.any(|row| matches!(row, Row::Assistant { item, .. } if item == "m1"))
            .then_some(())
    })
    .await;
    t.s.engine
        .approve(card.id, ApprovalScope::Once)
        .await
        .unwrap();
    assert_eq!(text(&pending.await.unwrap()), "published");

    t.s.wait_until("both notes", |s| {
        let notes = s.rows(chat).into_iter().filter(|row| {
            matches!(row, Row::Marker(Marker::Notice(text))
                if text.starts_with("Claude Code stopped waiting for your answer, so this didn't run: "))
        });
        (notes.count() == 2).then_some(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_ends_a_waiting_tool_call() {
    let t = tools().await;
    let chat = t.chat(Mode::Ask).await;
    let client = t.connect(0).await;
    let pending = start_call(&client, "aitvaras_publish");
    t.s.pending_card().await;
    t.s.service.stop(chat).await.unwrap();
    assert_eq!(pending.await.unwrap().is_error, Some(true));
    t.status(chat, ChatStatus::Stopped).await;
    // The stopped call cancels its card as it ends, in a write of its own
    // that may come after the status.
    t.s.wait_until("the card to go", |_| t.no_card().then_some(()))
        .await;
    // An agent that goes on anyway gets neither a card nor a read.
    for tool in ["aitvaras_publish", "aitvaras_devices"] {
        assert_eq!(call(&client, tool).await.is_error, Some(true), "{tool}");
    }
    assert!(t.no_card());

    t.s.service.send(chat, "go on").await.unwrap();
    let result = call(&client, "aitvaras_devices").await;
    assert_ne!(result.is_error, Some(true));
    assert_eq!(t.published.load(Ordering::SeqCst), 0);
}

/// #404: "Always allow" while a busy store holds up Stop's first write
/// comes too late: the tool doesn't run and no grant is stored.
#[tokio::test(flavor = "multi_thread")]
async fn an_approval_while_stop_waits_for_the_store_doesnt_count() {
    let t = tools().await;
    let chat = t.chat(Mode::Ask).await;
    let client = t.connect(0).await;
    let pending = start_call(&client, "aitvaras_publish");
    let card = t.s.pending_card().await;

    let (release, held) = std::sync::mpsc::channel::<()>();
    t.s.store
        .write_detached(move |_| {
            let _ = held.recv();
            Ok(())
        })
        .unwrap();
    let stop = tokio::spawn({
        let service = t.s.service.clone();
        async move { service.stop(chat).await }
    });
    common::poll("Stop to reach the call", || {
        !t.s.engine.is_stoppable(card.invocation)
    })
    .await;
    let approval = tokio::spawn({
        let engine = t.s.engine.clone();
        async move { engine.approve(card.id, ApprovalScope::Project).await }
    });
    release.send(()).unwrap();
    let answer = approval.await.unwrap();
    assert!(
        matches!(
            answer,
            Err(DecisionError::AlreadyDecided(CardState::Cancelled))
        ),
        "{answer:?}"
    );
    stop.await.unwrap().unwrap();
    assert_eq!(pending.await.unwrap().is_error, Some(true));
    assert_eq!(t.published.load(Ordering::SeqCst), 0);
    let grant = Grant {
        project: card.project.unwrap(),
        tool: card.tool,
        definition_hash: card.definition_hash,
    };
    let granted = t.s.store.read(move |c| has_grant(c, &grant)).unwrap();
    assert!(!granted);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ended_launch_loses_its_token() {
    let t = tools().await;
    let chat = t.chat(Mode::Ask).await;
    let client = t.connect(0).await;
    let (socket, token) = t.launcher.access(0);
    let pending = start_call(&client, "aitvaras_publish");
    t.s.pending_card().await;

    // The CLI dies with a card open: the card goes with it.
    t.launcher.agent(0).emit(AgentEvent::Exited {
        failure: Some(FailureKind::Crashed),
    });
    t.status(chat, ChatStatus::Failed).await;
    t.s.wait_until("the card to go", |_| t.no_card().then_some(()))
        .await;
    let _ = pending.await;
    assert!(!socket.exists());
    refused(&socket, &token).await;

    // The next launch has a token of its own; the old one is no use there.
    t.s.service.send(chat, "again").await.unwrap();
    t.ready(1).await;
    let (second_socket, second_token) = t.launcher.access(1);
    assert_ne!(token, second_token);
    refused(&second_socket, &token).await;
    let client = t.connect(1).await;
    assert_ne!(call(&client, "aitvaras_devices").await.is_error, Some(true));
    assert_eq!(t.published.load(Ordering::SeqCst), 0);
}

/// A mode change starts the agent again; the launch in the old mode, and
/// with it a token that could still act in that mode, ends.
#[tokio::test(flavor = "multi_thread")]
async fn a_launch_in_an_earlier_mode_loses_its_token() {
    let t = tools().await;
    let chat = t.chat(Mode::FullAccess).await;
    let client = t.connect(0).await;
    let (socket, token) = t.launcher.access(0);
    assert_eq!(text(&call(&client, "aitvaras_publish").await), "published");
    t.launcher.agent(0).end_turn();
    t.status(chat, ChatStatus::Idle).await;

    t.s.service.set_mode(chat, Mode::Ask).await.unwrap();
    refused(&socket, &token).await;
    t.s.service.send(chat, "again").await.unwrap();
    t.ready(1).await;
    let client = t.connect(1).await;
    let pending = start_call(&client, "aitvaras_publish");
    let card = t.s.pending_card().await;
    t.s.engine.deny(card.id, None).await.unwrap();
    pending.await.unwrap();
    assert_eq!(t.published.load(Ordering::SeqCst), 1);
}

/// Full access ended during a turn outside the sandbox: a call through the
/// gateway asks as the agent's own do, reads and what a grant covers too,
/// until the turn ends. The next turn, inside again, doesn't ask for them.
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_left_outside_asks_about_gateway_calls() {
    let t = tools().await;
    // The project allows the tool.
    t.chat(Mode::Ask).await;
    let client = t.connect(0).await;
    let pending = start_call(&client, "aitvaras_publish");
    let card = t.s.pending_card().await;
    t.s.engine
        .approve(card.id, ApprovalScope::Project)
        .await
        .unwrap();
    pending.await.unwrap();
    assert_eq!(text(&call(&client, "aitvaras_publish").await), "published");

    let chat = t.chat(Mode::FullAccess).await;
    let client = t.connect(1).await;
    assert_ne!(call(&client, "aitvaras_devices").await.is_error, Some(true));
    for mode in [Mode::Auto, Mode::Ask] {
        t.s.service.set_mode(chat, mode).await.unwrap();
        for tool in ["aitvaras_devices", "aitvaras_publish"] {
            let pending = start_call(&client, tool);
            let card = t.s.pending_card().await;
            assert!(
                t.s.engine
                    .approve(card.id, ApprovalScope::Project)
                    .await
                    .is_err()
            );
            t.s.engine.deny(card.id, None).await.unwrap();
            assert_eq!(pending.await.unwrap().is_error, Some(true), "{tool}");
        }
    }
    assert_eq!(t.published.load(Ordering::SeqCst), 2);
    t.launcher.agent(1).end_turn();
    t.status(chat, ChatStatus::Idle).await;
    t.s.service.send(chat, "again").await.unwrap();
    t.ready(2).await;
    let client = t.connect(2).await;
    assert_ne!(call(&client, "aitvaras_devices").await.is_error, Some(true));
    assert_eq!(text(&call(&client, "aitvaras_publish").await), "published");
}

/// Full access ended while the agent was starting outside the sandbox: its
/// calls through the gateway ask from the first one on.
#[tokio::test(flavor = "multi_thread")]
async fn full_access_ended_while_the_agent_starts_asks_about_gateway_calls() {
    let t = tools().await;
    let slow = t.launcher.slow.lock().await;
    let chat =
        t.s.service
            .start_chat_in_mode(ProjectId::GENERAL, CLAUDE, "hello", Some(Mode::FullAccess))
            .await
            .unwrap();
    common::poll("the launch", || {
        t.launcher.starting.load(Ordering::SeqCst) > 0
    })
    .await;
    t.s.service.set_mode(chat, Mode::Ask).await.unwrap();
    drop(slow);
    t.ready(0).await;
    let client = t.connect(0).await;
    let pending = start_call(&client, "aitvaras_devices");
    let card = t.s.pending_card().await;
    t.s.engine.deny(card.id, None).await.unwrap();
    assert_eq!(pending.await.unwrap().is_error, Some(true));
}

#[tokio::test(flavor = "multi_thread")]
async fn another_chats_token_is_refused() {
    let t = tools().await;
    t.chat(Mode::Ask).await;
    t.chat(Mode::FullAccess).await;
    let (ask_socket, ask_token) = t.launcher.access(0);
    let (full_socket, full_token) = t.launcher.access(1);
    refused(&ask_socket, &full_token).await;
    refused(&full_socket, &ask_token).await;
    // Quitting ends both.
    t.s.service.shutdown().await;
    refused(&ask_socket, &ask_token).await;
    refused(&full_socket, &full_token).await;
}

/// Quitting comes when a start has its tools but not its agent yet: it waits
/// for the rest of the start and ends both.
#[tokio::test(flavor = "multi_thread")]
async fn quitting_in_the_middle_of_a_start_ends_the_agent_and_its_tools() {
    let t = tools().await;
    t.launcher.notice.store(true, Ordering::SeqCst);
    let slow = t.launcher.slow.lock().await;
    t.s.service
        .start_chat(ProjectId::GENERAL, CLAUDE, "hello")
        .await
        .unwrap();
    common::poll("the launch", || {
        t.launcher.starting.load(Ordering::SeqCst) == 1
    })
    .await;
    // Nothing is written from here on, so the start stays at its notice.
    let (go_on, wait) = std::sync::mpsc::channel::<()>();
    let (blocked, is_blocked) = tokio::sync::oneshot::channel();
    let store = t.s.store.clone();
    let writer = tokio::spawn(async move {
        store
            .write(move |_| {
                let _ = blocked.send(());
                let _ = wait.recv();
                Ok(())
            })
            .await
    });
    is_blocked.await.unwrap();
    drop(slow);
    common::poll("the tools", || t.launcher.launched() == 1).await;
    let moment = std::time::Duration::from_millis(200);
    tokio::time::sleep(moment).await;
    let service = t.s.service.clone();
    let quit = tokio::spawn(async move { service.shutdown().await });
    tokio::time::sleep(moment).await;
    drop(go_on);
    writer.await.unwrap().unwrap();
    quit.await.unwrap();
    assert!(t.launcher.agent(0).shut_down.load(Ordering::SeqCst));
    let (socket, token) = t.launcher.access(0);
    refused(&socket, &token).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_helper_the_chat_runs_and_says_so() {
    let t = tools_with(|dir| dir.join("missing"), |dir| dir.join("gw")).await;
    let chat = t.chat(Mode::Auto).await;
    t.launcher.agent(0).end_turn();
    t.status(chat, ChatStatus::Idle).await;
    assert_eq!(
        t.notices(chat),
        [
            "Aitvaras's tools aren't available in this chat: the aitvaras-mcp helper isn't installed."
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_socket_the_chat_runs_and_says_so() {
    // The socket's folder can't be private: a file is in its place.
    let t = tools_with(
        |_| PathBuf::from("/bin/sh"),
        |dir| {
            std::fs::write(dir.join("gw"), b"").unwrap();
            dir.join("gw")
        },
    )
    .await;
    let chat = t.chat(Mode::Auto).await;
    t.launcher.agent(0).end_turn();
    t.status(chat, ChatStatus::Idle).await;
    let notices = t.notices(chat);
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].contains("the tool gateway didn't start"));
}

/// The CLI couldn't start the helper: the chat says so once, however often
/// the CLI repeats it. Another server of that name isn't Aitvaras's.
#[tokio::test(flavor = "multi_thread")]
async fn a_cli_that_cant_connect_says_so_once() {
    let t = tools().await;
    let chat = t.chat(Mode::Auto).await;
    let report = |status: &str, origin| {
        AgentEvent::Setup(SetupReport {
            mcp_servers: vec![McpServerInfo {
                name: "aitvaras".into(),
                status: status.into(),
                origin,
            }],
            ..SetupReport::default()
        })
    };
    let agent = t.launcher.agent(0);
    agent.emit(report("pending", McpOrigin::Aitvaras));
    agent.emit(report("failed", McpOrigin::Cli));
    agent.emit(report("failed", McpOrigin::Aitvaras));
    agent.emit(report("failed", McpOrigin::Aitvaras));
    agent.end_turn();
    t.status(chat, ChatStatus::Idle).await;
    assert_eq!(
        t.notices(chat),
        ["Aitvaras's tools aren't available in this chat: Claude Code couldn't connect to them."]
    );
}

/// A mode counts from the next call, during a turn and in one the agent
/// starts itself between the user's turns (a background task of its ended).
#[tokio::test(flavor = "multi_thread")]
async fn a_new_mode_holds_before_the_next_message() {
    for while_running in [false, true] {
        let t = tools().await;
        // Auto runs it once the reviewer allows it (D33).
        t.launcher.reviews.says(common::Says::Allow);
        let chat = t.chat(Mode::Auto).await;
        let client = t.connect(0).await;
        let agent = t.launcher.agent(0);
        assert_eq!(text(&call(&client, "aitvaras_draft").await), "published");
        if while_running {
            t.s.service.set_mode(chat, Mode::Ask).await.unwrap();
            let pending = start_call(&client, "aitvaras_draft");
            let card = t.s.pending_card().await;
            t.s.engine.deny(card.id, None).await.unwrap();
            pending.await.unwrap();
        }
        agent.end_turn();
        t.status(chat, ChatStatus::Idle).await;
        if !while_running {
            t.s.service.set_mode(chat, Mode::Ask).await.unwrap();
        }
        agent.emit(AgentEvent::TurnStarted {
            origin: TurnOrigin::Autonomous(WakeReason::BackgroundTask),
        });
        t.status(chat, ChatStatus::Running).await;
        let pending = start_call(&client, "aitvaras_draft");
        let card = t.s.pending_card().await;
        t.s.engine.deny(card.id, None).await.unwrap();
        pending.await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_sent_while_the_agent_starts_gets_its_own_calls() {
    let t = tools().await;
    let slow = t.launcher.slow.lock().await;
    let chat =
        t.s.service
            .start_chat(ProjectId::GENERAL, CLAUDE, "first")
            .await
            .unwrap();
    while t.launcher.starting.load(Ordering::SeqCst) == 0 {
        tokio::task::yield_now().await;
    }
    t.s.service.stop(chat).await.unwrap();
    t.status(chat, ChatStatus::Stopped).await;
    t.s.service.send(chat, "second").await.unwrap();
    drop(slow);
    t.ready(0).await;
    let client = t.connect(0).await;
    call(&client, "aitvaras_devices").await;
    let reads = t.s.store.read(|c| mcp::reads(c, chat)).unwrap();
    assert_eq!(reads.len(), 1);
    assert_eq!(reads[0].turn, common::input(2).0.to_string());
}

/// A model that can't call tools isn't asked to name the chat with one (#684).
#[tokio::test(flavor = "multi_thread")]
async fn a_model_without_tools_hears_of_no_title_tool() {
    let t = tools().await;
    t.launcher.without_tools.store(true, Ordering::SeqCst);
    t.chat(Mode::Ask).await;
    t.ready(0).await;
    let agent = t.launcher.agent(0);
    common::wait_sent(&agent, 1).await;
    for facts in agent.catch_ups().iter().flatten() {
        assert!(!facts.contains(launch::SET_CHAT_TITLE_TOOL), "{facts}");
    }
}

/// A chat still without a name after its first turn isn't asked again: the
/// grant would start its agent anew in every turn.
#[tokio::test(flavor = "multi_thread")]
async fn only_the_first_turn_offers_the_title_tool() {
    use aitvaras_agents::TurnOutcome;
    use aitvaras_testkit::agent::turn_ended;

    let t = tools().await;
    let chat = t.chat(Mode::Ask).await;
    t.ready(0).await;
    let agent = t.launcher.agent(0);
    let offers = || {
        let given = agent.catch_ups();
        given
            .iter()
            .flatten()
            .filter(|facts| facts.contains(launch::SET_CHAT_TITLE_TOOL))
            .count()
    };
    assert_eq!(offers(), 1);
    // A failed turn names nothing, so the chat stays unnamed.
    agent.emit(turn_ended(TurnOutcome::UsageLimit {
        resets_at: None,
        limit: None,
    }));
    t.s.finish_turn(chat, None).await;
    assert!(t.s.chat(chat).title_pending);

    t.s.service.send(chat, "go on").await.unwrap();
    t.s.wait_until("the second message", |_| {
        (t.launcher.launched() > 1 || agent.sent().len() == 2).then_some(())
    })
    .await;
    assert_eq!(t.launcher.launched(), 1);
    assert_eq!(offers(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_explicit_rename_uses_a_fresh_launch_and_its_own_input() {
    use aitvaras_agents::launch::SET_CHAT_TITLE_TOOL;

    let t = tools().await;
    let chat = t.chat(Mode::Ask).await;
    let first = t.connect(0).await;
    let (old_socket, old_token) = t.launcher.access(0);
    let set_title = async |client: &Client, title: &str| {
        let arguments = json!({"title": title, "glyph": "note"})
            .as_object()
            .unwrap()
            .clone();
        client
            .peer()
            .call_tool(CallToolRequestParams::new(SET_CHAT_TITLE_TOOL).with_arguments(arguments))
            .await
    };
    assert_ne!(
        set_title(&first, "Initial title").await.unwrap().is_error,
        Some(true)
    );
    assert_eq!(t.s.chat(chat).title, "Initial title");
    assert!(t.no_card());
    t.launcher.agent(0).end_turn();
    t.status(chat, ChatStatus::Idle).await;

    t.s.service.send(chat, "/rename Next title").await.unwrap();
    t.ready(1).await;
    let (socket, token) = t.launcher.access(1);
    assert_ne!(token, old_token);
    refused(&old_socket, &old_token).await;
    refused(&socket, &old_token).await;
    assert!(
        !set_title(&first, "Stale title")
            .await
            .is_ok_and(|result| result.is_error != Some(true))
    );
    let second = t.connect(1).await;
    assert_ne!(
        set_title(&second, "Next title").await.unwrap().is_error,
        Some(true)
    );
    assert_eq!(t.s.chat(chat).title, "Next title");
    assert!(t.no_card());
}

// MARK: The Auto reviewer (D33)

/// In Auto a change through Aitvaras's tools waits for the reviewer, shown
/// in the chat's live state with the tool's title, without asking the
/// user; its Allow runs the call.
#[tokio::test(flavor = "multi_thread")]
async fn an_auto_change_through_the_gateway_waits_for_the_reviewer() {
    use aitvaras_chat::reviewer::Stage;
    let t = tools().await;
    t.launcher.reviews.says(common::Says::Allow);
    t.launcher.reviews.hold_reviews();
    let chat = t.chat(Mode::Auto).await;
    let client = t.connect(0).await;

    let pending = start_call(&client, "aitvaras_draft");
    let review =
        t.s.wait_until("the review to show", |s| {
            s.service.live(chat).reviewing_tools.first().cloned()
        })
        .await;
    assert_eq!(review.title, "Publish");
    assert_eq!(review.tool, "aitvaras_draft");
    assert_eq!(review.reviewing.stage, Stage::Quick);
    assert_eq!(
        t.s.chat(chat).status,
        ChatStatus::Running,
        "not the user's turn"
    );
    assert_eq!(t.published.load(Ordering::SeqCst), 0, "nothing runs yet");

    t.launcher.reviews.release_review();
    assert_eq!(text(&pending.await.unwrap()), "published");
    assert!(t.s.service.live(chat).reviewing_tools.is_empty());
    let prompts = t.launcher.reviews.prompts();
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains("aitvaras_draft"), "{}", prompts[0]);
    assert!(matches!(
        t.s.entries()[0].outcome,
        Outcome::Succeeded {
            decided_by: DecidedBy::Reviewer
        }
    ));
}

/// A gateway call is reviewed on the model the chat's agent runs on (D33).
#[tokio::test(flavor = "multi_thread")]
async fn a_gateway_review_runs_on_the_chats_model() {
    let t = tools().await;
    let reviews = &t.launcher.reviews;
    reviews.says(common::Says::Allow);
    *reviews.models.lock().unwrap() = ["big-1", "small-1"]
        .map(|id| aitvaras_agents::ModelInfo {
            id: id.into(),
            aliases: Vec::new(),
            name: id.into(),
            description: String::new(),
            efforts: Vec::new(),
            default_effort: None,
            default: id == "big-1",
            more: false,
        })
        .to_vec();
    t.s.service.refresh_models(CLAUDE, true).await.unwrap();
    let chat = t.chat(Mode::Auto).await;
    t.launcher.agent(0).end_turn();
    t.s.finish_turn(chat, None).await;
    // The run that names the chat asks for a model too, a moment after the
    // turn: before the next one, or it counts as a review below.
    common::poll("the naming run", || {
        !reviews.name_prompts.lock().unwrap().is_empty()
    })
    .await;
    t.s.service.set_model(chat, "small-1", "").await.unwrap();
    t.s.service.send(chat, "Go on").await.unwrap();
    t.ready(1).await;
    reviews.review_models.lock().unwrap().clear();
    let client = t.connect(1).await;
    let said = start_call(&client, "aitvaras_draft").await.unwrap();
    assert_eq!(text(&said), "published");
    assert_eq!(*reviews.review_models.lock().unwrap(), ["small-1"]);
}

/// A block is the user's card with the reviewer's reason, and the chat
/// waits for them. A call that always needs the user gets no review.
#[tokio::test(flavor = "multi_thread")]
async fn the_reviewers_block_on_a_gateway_call_waits_for_the_user() {
    let t = tools().await;
    t.launcher.reviews.says(common::Says::Block);
    let chat = t.chat(Mode::Auto).await;
    let client = t.connect(0).await;

    let pending = start_call(&client, "aitvaras_draft");
    let card = t.s.pending_card().await;
    assert_eq!(card.blocked.as_deref(), Some(common::BLOCK_REASON));
    t.status(chat, ChatStatus::NeedsYou).await;
    assert!(t.s.service.live(chat).reviewing_tools.is_empty());
    t.s.engine.deny(card.id, None).await.unwrap();
    assert_eq!(pending.await.unwrap().is_error, Some(true));
    t.status(chat, ChatStatus::Running).await;

    let reviewed = t.launcher.reviews.prompts().len();
    let pending = start_call(&client, "aitvaras_publish");
    let card = t.s.pending_card().await;
    assert_eq!(card.blocked, None);
    t.s.engine.deny(card.id, None).await.unwrap();
    pending.await.unwrap();
    assert_eq!(t.launcher.reviews.prompts().len(), reviewed);
    assert_eq!(t.published.load(Ordering::SeqCst), 0);
}

/// Ask never asks the reviewer: the card is the user's at once.
#[tokio::test(flavor = "multi_thread")]
async fn ask_never_reviews_a_gateway_call() {
    let t = tools().await;
    t.launcher.reviews.says(common::Says::Allow);
    let chat = t.chat(Mode::Ask).await;
    let client = t.connect(0).await;
    let pending = start_call(&client, "aitvaras_draft");
    let card = t.s.pending_card().await;
    assert_eq!(card.blocked, None);
    t.status(chat, ChatStatus::NeedsYou).await;
    t.s.engine.deny(card.id, None).await.unwrap();
    pending.await.unwrap();
    assert!(t.launcher.reviews.prompts().is_empty());
}

/// A stop while the reviewer works ends the call and clears the review.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_ends_a_gateway_call_under_review() {
    let t = tools().await;
    t.launcher.reviews.says(common::Says::Allow);
    t.launcher.reviews.hold_reviews();
    let chat = t.chat(Mode::Auto).await;
    let client = t.connect(0).await;
    let pending = start_call(&client, "aitvaras_draft");
    t.s.wait_until("the review to show", |s| {
        s.service.live(chat).reviewing_tools.first().cloned()
    })
    .await;
    t.s.service.stop(chat).await.unwrap();
    let ended = pending.await.unwrap();
    assert_eq!(ended.is_error, Some(true));
    t.s.wait_until("the review to clear", |s| {
        s.service
            .live(chat)
            .reviewing_tools
            .is_empty()
            .then_some(())
    })
    .await;
    assert_eq!(t.published.load(Ordering::SeqCst), 0);
    assert!(
        t.s.entries().iter().all(|entry| entry.tool == "chat.pause"
            || !matches!(entry.outcome, Outcome::Succeeded { .. }))
    );
}

/// A server the agent started (D31) shows in its chat, also after the turn
/// was stopped. The user ends it, which the activity log has as theirs.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn a_server_shows_in_its_chat_until_the_user_stops_it() {
    let t = tools().await;
    t.launcher.commands.store(true, Ordering::SeqCst);
    t.launcher.reviews.says(common::Says::Allow);
    let chat = t.chat(Mode::Auto).await;
    let other = t.chat(Mode::Auto).await;
    let client = t.connect(0).await;
    let input = json!({ "command": "nc -lk 127.0.0.1 $PORT", "server": true, "reason": "r" });
    let mut request = CallToolRequestParams::new("run_with_ports");
    request.arguments = input.as_object().cloned();
    let said = text(&client.peer().call_tool(request).await.unwrap());
    assert!(said.contains("keeps running"), "{said}");
    t.s.service.stop(chat).await.unwrap();
    let servers = t.s.service.live(chat).servers;
    assert_eq!(servers.len(), 1);
    assert!(t.s.service.live(other).servers.is_empty());
    let id = servers[0].id;
    // Another chat has no such server.
    assert!(t.s.service.stop_server(other, id).await.is_err());
    t.s.service.stop_server(chat, id).await.unwrap();
    t.s.wait_until("the server to end", |s| {
        s.service.live(chat).servers.is_empty().then_some(())
    })
    .await;
    assert!(std::net::TcpStream::connect(("127.0.0.1", servers[0].ports[0])).is_err());
    assert!(t.s.service.stop_server(chat, id).await.is_err());
    // Quitting takes one along.
    let mut request = CallToolRequestParams::new("run_with_ports");
    request.arguments = input.as_object().cloned();
    let client = {
        t.s.service.send(chat, "again").await.unwrap();
        t.status(chat, ChatStatus::Running).await;
        client
    };
    let said = text(&client.peer().call_tool(request).await.unwrap());
    assert!(said.contains("keeps running"), "{said}");
    let port = t.s.service.live(chat).servers[0].ports[0];
    t.s.service.shutdown().await;
    assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err());
    let entries = t.s.entries();
    let stop = entries.iter().find(|entry| {
        entry.tool == "chat.stop_server" && matches!(entry.outcome, Outcome::Succeeded { .. })
    });
    let stop = stop.unwrap();
    assert_eq!(stop.provenance.trigger, aitvaras_model::Trigger::User);
    assert_eq!(stop.provenance.chat, Some(chat));
}

/// In Full access a gateway change runs at once; the reviewer looks
/// afterwards, and a block is an activity entry and a notification (D33).
#[tokio::test(flavor = "multi_thread")]
async fn full_access_runs_a_gateway_change_and_warns_afterwards() {
    let t = tools().await;
    t.launcher.reviews.says(common::Says::Block);
    let chat = t.chat(Mode::FullAccess).await;
    let client = t.connect(0).await;
    assert_eq!(text(&call(&client, "aitvaras_draft").await), "published");
    let entry =
        t.s.wait_until("the warning", |s| {
            s.entries()
                .into_iter()
                .find(|entry| entry.warnings.iter().any(|w| w == aitvaras_chat::FLAGGED))
        })
        .await;
    assert_eq!(entry.tool, "aitvaras_draft");
    assert_eq!(entry.detail.as_deref(), Some(common::BLOCK_REASON));
    assert_eq!(entry.provenance.chat, Some(chat));
    common::poll("the notification", || !t.s.notifier.posted().is_empty()).await;
    assert!(t.s.store.read(approvals::pending).unwrap().is_empty());
    assert!(
        t.s.service.live(chat).reviewing_tools.is_empty(),
        "nothing waits"
    );
}

/// A memory call's warning keeps none of the reviewer's words, which may
/// quote the memory (D20).
#[tokio::test(flavor = "multi_thread")]
async fn a_memory_calls_warning_keeps_no_memory_text() {
    let t = tools().await;
    t.launcher.reviews.says(common::Says::Block);
    t.chat(Mode::FullAccess).await;
    let client = t.connect(0).await;
    assert_eq!(
        text(&call(&client, "aitvaras_memory_save").await),
        "published"
    );
    let entry =
        t.s.wait_until("the warning", |s| {
            s.entries()
                .into_iter()
                .find(|entry| entry.warnings.iter().any(|w| w == aitvaras_chat::FLAGGED))
        })
        .await;
    let reason = entry.detail.unwrap_or_default();
    assert!(!reason.contains(common::BLOCK_REASON), "{reason}");
    common::poll("the notification", || !t.s.notifier.posted().is_empty()).await;
    let posted = t.s.notifier.posted();
    assert!(
        posted
            .iter()
            .all(|n| !n.body.contains(common::BLOCK_REASON)),
        "{posted:?}"
    );
}
