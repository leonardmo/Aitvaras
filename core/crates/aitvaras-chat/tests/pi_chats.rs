//! Chats on Pi: every command asks, Full access keeps the sandbox, and a
//! session that can't be opened again is replaced with a catch-up
//! (local-models.md).

#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use aitvaras_agents::transcript::{Marker, Row};
use aitvaras_agents::{
    AgentEvent, AgentKind, Answer, ModelInfo, RequestId, RequestKind, Role, SessionStart,
};
use aitvaras_model::{ApprovalScope, ChatId, Mode, ProjectId};
use aitvaras_store::approvals;
use aitvaras_store::chats::ChatStatus;
use common::{FakeAgent, FakeLauncher, Setup, setup, wait_sent};
use serde_json::{Value, json};

const PI: AgentKind = AgentKind::Pi;
const CLAUDE: AgentKind = AgentKind::Claude;

async fn start(kind: AgentKind, mode: Option<Mode>) -> (Setup, Arc<FakeLauncher>, ChatId) {
    let fake = Arc::new(FakeLauncher::default());
    *fake.models.lock().unwrap() = vec![ModelInfo {
        id: "m-1".into(),
        aliases: Vec::new(),
        name: "m-1".into(),
        description: String::new(),
        efforts: Vec::new(),
        default_effort: None,
        default: true,
        more: false,
    }];
    *fake.version.lock().unwrap() = Some("1.0.0".into());
    let s = setup(fake.clone()).await;
    for kind in [CLAUDE, PI] {
        s.service.refresh_models(kind, false).await.unwrap();
    }
    let chat = s
        .service
        .start_chat_in_mode(ProjectId::GENERAL, kind, "plan the garden", mode)
        .await
        .unwrap();
    agent(&s, &fake, 1).await;
    (s, fake, chat)
}

/// The `n`th agent, once it has its message.
async fn agent(s: &Setup, fake: &FakeLauncher, n: usize) -> Arc<FakeAgent> {
    s.wait_until("the launch", |_| (fake.launched() == n).then_some(()))
        .await;
    let agent = fake.latest();
    wait_sent(&agent, 1).await;
    agent
}

/// The agent that got `text`.
async fn has(fake: &FakeLauncher, text: &str) -> Arc<FakeAgent> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let agent = fake.latest();
        if agent.sent().iter().any(|sent| sent == text) {
            return agent;
        }
        assert!(tokio::time::Instant::now() < deadline, "{text} never came");
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
}

async fn end(s: &Setup, chat: ChatId, agent: &FakeAgent, session: &str) {
    agent.emit(AgentEvent::SessionStarted {
        session: session.into(),
    });
    agent.emit(AgentEvent::Message {
        item: format!("answer-{session}"),
        role: Role::Assistant,
        text: "Start with the beds.".into(),
        input: None,
        commentary: false,
    });
    agent.end_turn();
    s.wait_until("the turn's end", |s| {
        (s.chat(chat).status == ChatStatus::Idle).then_some(())
    })
    .await;
}

fn ask(agent: &FakeAgent, id: &str, tool: &str, input: Value) {
    agent.emit(AgentEvent::Request {
        id: RequestId(id.into()),
        call: Some(format!("call-{id}")),
        kind: RequestKind::Approval {
            tool: tool.into(),
            input,
        },
    });
}

async fn answered(agent: &FakeAgent, n: usize) -> Answer {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        if let Some((_, answer)) = agent.answers.lock().unwrap().get(n) {
            return answer.clone();
        }
        assert!(tokio::time::Instant::now() < deadline, "no answer {n}");
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
}

/// Auto on Pi: reads and edits in the project run, every other command and
/// any unknown tool is a card. The launcher has no reviewer for it.
#[tokio::test(flavor = "multi_thread")]
async fn commands_and_unknown_tools_ask_in_auto() {
    let (s, fake, chat) = start(PI, Some(Mode::Auto)).await;
    let pi = fake.latest();
    let runs = [
        ("read", json!({"path": "notes.txt"})),
        ("bash", json!({"command": "ls"})),
        ("write", json!({"path": "notes.txt", "content": "x"})),
        (
            "edit",
            json!({"path": "notes.txt", "edits": [{"oldText": "a", "newText": "b"}]}),
        ),
    ];
    for (n, (tool, input)) in runs.iter().enumerate() {
        ask(&pi, &format!("run-{n}"), tool, input.clone());
        let answer = answered(&pi, n).await;
        assert!(matches!(answer, Answer::Allow { .. }), "{tool}: {answer:?}");
    }
    let cards = [
        ("bash", json!({"command": "cargo test"})),
        // Pi doesn't read these keys: they must not make it a read or
        // another folder's.
        ("bash", json!({"command": "ls; touch x", "cwd": "/tmp"})),
        ("bash", json!({"command": "rm -rf build"})),
        ("bash", json!({"cmd": "ls"})),
        ("write", json!({"path": "~/x", "content": "x"})),
        ("write", json!({"path": "../x", "content": "x"})),
        ("write", json!({"path": "file:///tmp/x", "content": "x"})),
        ("edit", json!({"path": 7})),
        ("powershell", json!({"command": "ls"})),
        ("new_tool", json!({"path": "notes.txt"})),
    ];
    for (n, (tool, input)) in cards.iter().enumerate() {
        ask(&pi, &format!("card-{n}"), tool, input.clone());
        let card = s.pending_card().await;
        s.engine.deny(card.id, Some("No.".into())).await.unwrap();
        let answer = answered(&pi, runs.len() + n).await;
        assert!(matches!(answer, Answer::Deny { .. }), "{tool} {input}");
        s.wait_until("no card", |s| {
            let open = s.store.read(approvals::pending).unwrap();
            open.is_empty().then_some(())
        })
        .await;
    }
    end(&s, chat, &pi, "one").await;
}

/// A command can't get a grant: the card allows it once.
#[tokio::test(flavor = "multi_thread")]
async fn a_command_is_only_ever_allowed_once() {
    let (s, fake, _) = start(PI, Some(Mode::Auto)).await;
    let pi = fake.latest();
    ask(&pi, "one", "bash", json!({"command": "cargo test"}));
    let card = s.pending_card().await;
    // An app that offers it anyway changes nothing.
    s.engine
        .approve(card.id, ApprovalScope::Project)
        .await
        .unwrap();
    assert!(matches!(answered(&pi, 0).await, Answer::Allow { .. }));
    ask(&pi, "two", "bash", json!({"command": "cargo test"}));
    let again = s.pending_card().await;
    assert_ne!(again.id, card.id);
}

/// Full access on Pi starts in the sandbox. Leaving it is a choice of its
/// own, ends the idle process and goes when Full access ends.
#[tokio::test(flavor = "multi_thread")]
async fn full_access_keeps_the_sandbox_until_the_user_leaves_it() {
    let (s, fake, chat) = start(PI, None).await;
    assert_eq!(s.chat(chat).mode, Mode::Ask, "Pi's default");
    end(&s, chat, &fake.latest(), "one").await;
    assert!(s.service.set_leaves_sandbox(chat, true).await.is_err());

    s.service.set_mode(chat, Mode::FullAccess).await.unwrap();
    s.service.send(chat, "two").await.unwrap();
    let inside = has(&fake, "two").await;
    assert!(
        fake.modes
            .lock()
            .unwrap()
            .iter()
            .all(|mode| mode.sandboxed())
    );
    assert!(
        s.service.set_leaves_sandbox(chat, true).await.is_err(),
        "not during a turn"
    );
    end(&s, chat, &inside, "one").await;

    let before = fake.launched();
    s.service.set_leaves_sandbox(chat, true).await.unwrap();
    assert!(inside.shut_down.load(Ordering::SeqCst));
    s.service.send(chat, "three").await.unwrap();
    let outside = agent(&s, &fake, before + 1).await;
    assert!(!fake.modes.lock().unwrap().last().unwrap().sandboxed());
    end(&s, chat, &outside, "two").await;

    s.service.set_mode(chat, Mode::Auto).await.unwrap();
    assert!(outside.shut_down.load(Ordering::SeqCst));
    s.service.set_mode(chat, Mode::FullAccess).await.unwrap();
    s.service.send(chat, "four").await.unwrap();
    agent(&s, &fake, before + 2).await;
    assert!(fake.modes.lock().unwrap().last().unwrap().sandboxed());
}

/// A switch between Pi and another agent in Full access ends it, with or
/// without a time limit: the agent
/// outside stops and the next one starts in the sandbox and asks.
#[tokio::test(flavor = "multi_thread")]
async fn a_switch_never_carries_full_access_over() {
    for (from, to, open) in [
        (CLAUDE, PI, false),
        (PI, CLAUDE, false),
        (CLAUDE, PI, true),
        (PI, CLAUDE, true),
    ] {
        let (s, fake, chat) = start(from, Some(Mode::Ask)).await;
        end(&s, chat, &fake.latest(), "one").await;
        s.service.set_full_access(chat, open).await.unwrap();
        if from == PI {
            s.service.set_leaves_sandbox(chat, true).await.unwrap();
        }
        assert!(!s.chat(chat).sandboxed());
        s.service.send(chat, "outside").await.unwrap();
        let outside = agent(&s, &fake, 2).await;
        assert!(!fake.modes.lock().unwrap()[1].sandboxed());
        // Picked during the turn: it applies with the next message.
        s.service.set_agent(chat, to, "m-1", "").await.unwrap();
        end(&s, chat, &outside, "one").await;
        s.service.send(chat, "go on").await.unwrap();
        let next = agent(&s, &fake, 3).await;
        assert!(outside.shut_down.load(Ordering::SeqCst));
        assert_eq!(fake.kinds.lock().unwrap()[2], to);
        let mode = fake.modes.lock().unwrap()[2];
        assert!(mode.sandboxed() && mode.mode == Mode::Ask, "{mode:?}");
        end(&s, chat, &next, "two").await;

        // And back in an idle chat.
        s.service.set_full_access(chat, open).await.unwrap();
        s.service.set_agent(chat, from, "m-1", "").await.unwrap();
        assert_eq!(s.chat(chat).mode, Mode::Ask);
        s.service.send(chat, "back").await.unwrap();
        agent(&s, &fake, 4).await;
        assert!(fake.modes.lock().unwrap()[3].sandboxed());
    }
}

/// A session the next launch may not open: a new one starts, with the
/// whole chat as its catch-up, once.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_that_cant_be_opened_is_replaced_with_a_catch_up() {
    let (s, fake, chat) = start(PI, None).await;
    end(&s, chat, &fake.latest(), "one").await;
    let s = s.restart(fake.clone()).await;
    fake.no_resume.store(true, Ordering::SeqCst);
    s.service.send(chat, "and the fence?").await.unwrap();
    let next = agent(&s, &fake, 2).await;
    assert_eq!(fake.starts.lock().unwrap()[1], SessionStart::New);
    let caught_up: Vec<String> = s
        .rows(chat)
        .into_iter()
        .filter_map(|row| match row {
            Row::Marker(Marker::CaughtUp { text, .. }) => Some(text),
            _ => None,
        })
        .collect();
    assert_eq!(caught_up.len(), 1);
    assert!(caught_up[0].contains("plan the garden"));
    assert!(caught_up[0].contains("Start with the beds."));
    assert!(!caught_up[0].contains("and the fence?"));
    assert_eq!(
        next.catch_ups.lock().unwrap()[0],
        Some(caught_up[0].clone())
    );
    end(&s, chat, &next, "two").await;

    fake.no_resume.store(false, Ordering::SeqCst);
    let s = s.restart(fake.clone()).await;
    s.service.send(chat, "thanks").await.unwrap();
    agent(&s, &fake, 3).await;
    let resumed = SessionStart::Resume {
        session: "two".into(),
    };
    assert_eq!(fake.starts.lock().unwrap()[2], resumed);
}

/// Full access on Pi stays in the sandbox, so a choice into or out of it
/// counts at once and never touches the process.
#[tokio::test(flavor = "multi_thread")]
async fn full_access_changes_during_a_turn_without_a_new_process() {
    let (s, fake, chat) = start(PI, Some(Mode::Ask)).await;
    let mut pi = fake.latest();
    for (text, next) in [("two", Mode::FullAccess), ("three", Mode::Ask)] {
        s.service.set_mode(chat, next).await.unwrap();
        let record = s.chat(chat);
        assert_eq!(record.mode, next);
        assert_eq!(s.service.sandbox(&record), (true, None));
        end(&s, chat, &pi, "one").await;
        assert!(!pi.shut_down.load(Ordering::SeqCst));
        s.service.send(chat, text).await.unwrap();
        pi = has(&fake, text).await;
    }
    // Also with another agent picked for the next message.
    s.service.set_agent(chat, CLAUDE, "m-1", "").await.unwrap();
    s.service.set_mode(chat, Mode::FullAccess).await.unwrap();
    assert_eq!(s.chat(chat).mode, Mode::FullAccess);
}

/// What Pi kept of a chat goes with the chat.
#[tokio::test(flavor = "multi_thread")]
async fn a_deleted_chats_sessions_go_with_it() {
    let (s, fake, chat) = start(PI, None).await;
    end(&s, chat, &fake.latest(), "one").await;
    assert!(fake.forgotten.lock().unwrap().is_empty());
    s.service.delete(chat).await.unwrap();
    assert_eq!(*fake.forgotten.lock().unwrap(), [chat]);
}

/// Sessions of a deleted chat that couldn't be removed then are removed at
/// the next start. Those of a chat this database doesn't know stay: every
/// state folder under one home keeps its chats' sessions in the same place.
#[tokio::test(flavor = "multi_thread")]
async fn only_a_deleted_chats_sessions_are_removed_at_the_next_start() {
    let (s, fake, chat) = start(PI, None).await;
    end(&s, chat, &fake.latest(), "one").await;
    let elsewhere = ChatId(uuid::Uuid::from_u128(77));
    *fake.kept.lock().unwrap() = vec![chat, elsewhere];
    s.service.recover().await.unwrap();
    assert!(fake.forgotten.lock().unwrap().is_empty());

    s.service.delete(chat).await.unwrap();
    fake.forgotten.lock().unwrap().clear();
    s.service.recover().await.unwrap();
    assert_eq!(*fake.forgotten.lock().unwrap(), [chat]);
}

/// A chat on a model of the user's own server: the server can go away and
/// come back in the middle of it. Only a model that is really gone stops
/// Send, and nothing takes its place by itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_keeps_its_model_while_the_server_is_away_and_stops_once_it_is_gone() {
    use aitvaras_chat::{ModelState, ServerModels, model_choice};
    use aitvaras_testkit::model_server::{FakeModelServer, ollama_model};

    let fake = Arc::new(FakeLauncher::default());
    *fake.version.lock().unwrap() = Some("1.0.0".into());
    let s = setup(fake.clone()).await;
    let server = FakeModelServer::start().await;
    let running = json!([{"name": "small:4b", "context_length": 32_768}]);
    let small = ollama_model("small:4b", 262_144);
    let other = ollama_model("other:4b", 262_144);
    server.ollama(&json!([other, small]), &running);
    let address = aitvaras_model::model_server::ServerAddress::parse(&server.address()).unwrap();
    let added = s
        .store
        .write(move |ctx| aitvaras_store::model_servers::add(ctx, "Mine", &address))
        .await
        .unwrap();
    let network = Arc::new(aitvaras_models::SystemNetwork);
    let servers = aitvaras_models::ModelServers::new(s.store.clone(), network);
    *fake.local.lock().unwrap() = Some(Arc::new(ServerModels(servers.clone())));
    servers.refresh(true).await.unwrap();

    let chat = s
        .service
        .start_chat_in_mode(ProjectId::GENERAL, PI, "plan the garden", None)
        .await
        .unwrap();
    let mut pi = agent(&s, &fake, 1).await;
    let choice = model_choice(added.id, "small:4b");
    assert_eq!(s.chat(chat).model, choice, "the one that runs");
    let state = || s.service.model_state(chat);

    // Away in the middle of the turn, and for the next message too.
    server.answer("/api/tags", 500, "");
    server.answer("/v1/models", 500, "");
    servers.refresh(true).await.unwrap();
    pi.end_turn();
    s.wait_until("the end", |s| {
        (!s.chat(chat).status.is_active()).then_some(())
    })
    .await;
    assert_eq!(state().await.unwrap(), ModelState::Ok);
    s.service.send(chat, "and now?").await.unwrap();
    pi = has(&fake, "and now?").await;
    pi.end_turn();

    // Back, without the model.
    server.ollama(&json!([other]), &json!([]));
    servers.refresh(true).await.unwrap();
    let gone = state().await.unwrap();
    assert!(
        matches!(&gone, ModelState::Gone { why } if why.contains("Mine doesn't have small:4b")),
        "{gone:?}"
    );
    let refused = s.service.send(chat, "still?").await.unwrap_err();
    assert!(refused.to_string().contains("Pick another model"));
    assert_eq!(s.chat(chat).model, choice, "nothing took its place");
    let set = s.service.set_model(chat, "no/such model", "").await;
    assert!(set.is_err());

    // Another one goes on, until its server is removed.
    let next = model_choice(added.id, "other:4b");
    s.service.set_model(chat, &next, "").await.unwrap();
    s.service.send(chat, "with the other").await.unwrap();
    has(&fake, "with the other").await.end_turn();
    let id = added.id;
    s.store
        .write(move |ctx| aitvaras_store::model_servers::remove(ctx, id))
        .await
        .unwrap();
    let gone = state().await.unwrap();
    assert!(matches!(&gone, ModelState::Gone { why } if why.contains("was removed")));
}

/// With no model named, a chat starts on one that is here, also when nobody
/// asked the servers yet, and never on one in the cloud that nobody picked.
#[tokio::test(flavor = "multi_thread")]
async fn an_unnamed_model_is_asked_for_and_never_in_the_cloud() {
    use aitvaras_chat::{ServerModels, model_choice};
    use aitvaras_testkit::model_server::{FakeModelServer, ollama_model};

    for (name, starts) in [("small:4b", true), ("big:cloud", false)] {
        let fake = Arc::new(FakeLauncher::default());
        *fake.version.lock().unwrap() = Some("1.0.0".into());
        let s = setup(fake.clone()).await;
        let server = FakeModelServer::start().await;
        server.ollama(&json!([ollama_model(name, 262_144)]), &json!([]));
        let address =
            aitvaras_model::model_server::ServerAddress::parse(&server.address()).unwrap();
        let added = s
            .store
            .write(move |ctx| aitvaras_store::model_servers::add(ctx, "Mine", &address))
            .await
            .unwrap();
        let network = Arc::new(aitvaras_models::SystemNetwork);
        let servers = aitvaras_models::ModelServers::new(s.store.clone(), network);
        *fake.local.lock().unwrap() = Some(Arc::new(ServerModels(servers)));

        let (model, _) = s.service.pin(&PI.into(), "", "").await.unwrap();
        assert!(server.asked().iter().any(|path| path.contains("/api/tags")));
        let expected = if starts {
            model_choice(added.id, name)
        } else {
            String::new()
        };
        assert_eq!(model, expected);
    }
}
