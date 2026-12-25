//! Live check of switching the agent mid-chat (#282): a chat starts on
//! Claude Code, switches to Codex, which answers from the catch-up, and
//! switches back to Claude Code's own session. Runs the cheapest models in
//! the signed-in recording profiles of both CLIs.

#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use aitvaras_agents::transcript::{Marker, Row};
use aitvaras_agents::{Agent, AgentKind, ModelInfo, SessionStart, TurnOutcome, launch::Profile};
use aitvaras_chat::{
    ChatLaunch, ChatService, CliLauncher, LaunchError, LaunchMode, Launched, Launcher, StartOptions,
};
use aitvaras_model::{ChatId, Mode, NoNotifier, ProjectId, RandomIds};
use aitvaras_policy::{Engine, ToolRegistry};
use aitvaras_store::{Store, StoreConfig, chats};
use aitvaras_testkit::ManualClock;
use aitvaras_testkit::record::{CLAUDE_MODEL, CODEX_MODEL, profile_home};
use async_trait::async_trait;

/// Each agent in its own recording profile.
#[derive(Debug)]
struct ByKind {
    claude: CliLauncher,
    codex: CliLauncher,
}

impl ByKind {
    fn of(&self, kind: AgentKind) -> &CliLauncher {
        match kind {
            AgentKind::Claude => &self.claude,
            AgentKind::Codex => &self.codex,
            AgentKind::Pi => unreachable!("this test has no local model"),
        }
    }
}

#[async_trait]
impl Launcher for ByKind {
    async fn launch(
        &self,
        kind: AgentKind,
        cwd: &Path,
        start: SessionStart,
        mode: LaunchMode,
    ) -> Result<Arc<dyn Agent>, LaunchError> {
        self.of(kind).launch(kind, cwd, start, mode).await
    }

    async fn launch_chat(
        &self,
        kind: AgentKind,
        cwd: &Path,
        start: SessionStart,
        mode: LaunchMode,
        chat: &ChatLaunch,
    ) -> Result<Launched, LaunchError> {
        self.of(kind)
            .launch_chat(kind, cwd, start, mode, chat)
            .await
    }

    async fn cli_version(&self, kind: AgentKind) -> Option<String> {
        self.of(kind).cli_version(kind).await
    }

    async fn models(
        &self,
        backend: &aitvaras_chat::Backend,
    ) -> Result<Vec<ModelInfo>, LaunchError> {
        self.of(backend.kind).models(backend).await
    }
}

fn launcher(kind: AgentKind, model: &str, denied: &Path) -> CliLauncher {
    CliLauncher::from_environment()
        .with_denied(vec![denied.to_path_buf()])
        .with_profile(
            Profile {
                name: "recording".into(),
                home: Some(profile_home(kind).expect("recording profile")),
                env: Vec::new(),
                mcp: Default::default(),
            },
            model,
        )
}

async fn wait_idle(store: &Store, id: ChatId) -> chats::ChatRecord {
    let mut changes = store.subscribe();
    tokio::time::timeout(Duration::from_secs(180), async {
        loop {
            let chat = store.read(|conn| chats::get(conn, id)).unwrap().unwrap();
            if !chat.status.is_active() {
                break chat;
            }
            changes.recv().await.unwrap();
        }
    })
    .await
    .expect("the turn should finish")
}

fn rows(store: &Store, id: ChatId) -> Vec<Row> {
    let rows = store
        .read(|conn| chats::range(conn, id, 1, u64::MAX >> 2))
        .unwrap();
    rows.iter()
        .filter_map(|row| serde_json::from_str(&row.json).ok())
        .collect()
}

fn last_answer(rows: &[Row]) -> String {
    rows.iter()
        .rev()
        .find_map(|row| match row {
            Row::Assistant {
                text,
                commentary: false,
                ..
            } => Some(text.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

fn pick(models: &[ModelInfo], cheapest: &str) -> String {
    models
        .iter()
        .find(|m| m.id.contains(cheapest))
        .unwrap_or_else(|| panic!("{cheapest} isn't listed"))
        .id
        .clone()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "live: uses signed-in Claude Code and Codex profiles"]
async fn a_chat_switches_to_codex_and_back() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(StoreConfig {
        path: dir.path().join("core.sqlite"),
        clock: ManualClock::new(),
        ids: Arc::new(RandomIds),
        readers: 2,
    })
    .unwrap();
    let engine = Engine::new(store.clone(), ToolRegistry::new(), Arc::new(NoNotifier));
    let service = ChatService::new(
        store.clone(),
        engine,
        Arc::new(ByKind {
            claude: launcher(AgentKind::Claude, CLAUDE_MODEL, dir.path()),
            codex: launcher(AgentKind::Codex, CODEX_MODEL, dir.path()),
        }),
        dir.path().join("workspace"),
        Arc::new(RandomIds),
    );
    service.recover().await.unwrap();
    let haiku = pick(
        &service
            .refresh_models(AgentKind::Claude, true)
            .await
            .unwrap(),
        CLAUDE_MODEL,
    );
    let luna = pick(
        &service
            .refresh_models(AgentKind::Codex, true)
            .await
            .unwrap(),
        CODEX_MODEL,
    );

    let id = service
        .start_chat_with(
            ProjectId::GENERAL,
            AgentKind::Claude,
            "Remember this codeword for later: heron. Reply with the single word: OK",
            StartOptions {
                mode: Some(Mode::Ask),
                model: Some(haiku.clone()),
                ..StartOptions::default()
            },
        )
        .await
        .unwrap();
    let first = wait_idle(&store, id).await;
    assert_eq!(first.status, chats::ChatStatus::Idle, "Claude answered");
    let claude_session = first.session.clone().expect("Claude's session");

    // Codex never saw the codeword: it has it only from the catch-up.
    service
        .set_agent(id, AgentKind::Codex, &luna, "")
        .await
        .unwrap();
    service
        .send(
            id,
            "What was the codeword? Reply with only that word, nothing else.",
        )
        .await
        .unwrap();
    let second = wait_idle(&store, id).await;
    assert_eq!(second.ran, "codex");
    let all = rows(&store, id);
    assert!(
        all.iter()
            .any(|row| matches!(row, Row::Marker(Marker::CaughtUp { .. }))),
        "the Caught up note"
    );
    let limited = matches!(
        all.last(),
        Some(Row::Marker(Marker::Stopped(TurnOutcome::UsageLimit { .. })))
    );
    if limited {
        // The Codex account is at its limit: "Continue with…" Claude Code is
        // the same switch back, and Claude answers the question it never
        // saw from its catch-up.
        eprintln!("Codex is at its usage limit; continuing with Claude Code");
        service
            .continue_with(id, second.rows, AgentKind::Claude)
            .await
            .unwrap();
        let back = wait_idle(&store, id).await;
        assert_eq!(back.status, chats::ChatStatus::Idle, "Claude continued");
        assert_eq!(
            back.session.as_deref(),
            Some(claude_session.as_str()),
            "resumed its own session"
        );
        let answer = last_answer(&rows(&store, id));
        assert!(
            answer.to_lowercase().contains("heron"),
            "Claude answered the question it caught up on: {answer}"
        );
        service.shutdown().await;
        return;
    }
    assert_eq!(second.status, chats::ChatStatus::Idle, "Codex answered");
    let answer = last_answer(&all);
    assert!(
        answer.to_lowercase().contains("heron"),
        "Codex answered from the catch-up: {answer}"
    );
    assert_eq!(
        store
            .read(|conn| aitvaras_store::moves::catch_up(conn, id))
            .unwrap(),
        None,
        "the provider took the catch-up"
    );

    // Back to Claude Code: its own session, caught up on Codex's turn.
    service
        .set_agent(id, AgentKind::Claude, &haiku, "")
        .await
        .unwrap();
    service
        .send(id, "Reply with the single word: done")
        .await
        .unwrap();
    let third = wait_idle(&store, id).await;
    assert_eq!(
        third.status,
        chats::ChatStatus::Idle,
        "Claude answered again"
    );
    assert_eq!(
        third.session.as_deref(),
        Some(claude_session.as_str()),
        "resumed"
    );
    service.shutdown().await;
}
