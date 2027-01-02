//! Chats on Pi: every command asks that the user didn't allow, Full access keeps the sandbox, and a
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
use aitvaras_chat::{SendTiming, StartOptions};
use aitvaras_model::{
    AllowedCommand, ApprovalScope, ChatId, DecidedBy, Grant, Mode, Outcome, ProjectId, StorageMode,
};
use aitvaras_store::chats::{self, ChatStatus};
use aitvaras_store::{approvals, ops};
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

/// Answers one command: whether it ran without a card. A card is denied.
async fn runs(s: &Setup, agent: &FakeAgent, command: &str) -> bool {
    runs_as(s, agent, "bash", command).await
}

async fn runs_as(s: &Setup, agent: &FakeAgent, tool: &str, command: &str) -> bool {
    let before = agent.answers.lock().unwrap().len();
    ask(
        agent,
        &format!("c-{before}"),
        tool,
        json!({ "command": command }),
    );
    let card = s
        .wait_until("an answer or a card", |s| {
            if agent.answers.lock().unwrap().len() > before {
                return Some(None);
            }
            s.store.read(approvals::pending).unwrap().pop().map(Some)
        })
        .await;
    let ran = card.is_none();
    if let Some(card) = card {
        s.engine.deny(card.id, None).await.unwrap();
    }
    let answer = answered(agent, before).await;
    assert_eq!(matches!(answer, Answer::Allow { .. }), ran, "{command}");
    ran
}

/// Always allows `command` from its card.
async fn allow(s: &Setup, agent: &FakeAgent, command: &str) {
    let before = agent.answers.lock().unwrap().len();
    ask(
        agent,
        &format!("a-{before}"),
        "bash",
        json!({ "command": command }),
    );
    let card = s.pending_card().await;
    s.engine
        .approve(card.id, ApprovalScope::Project)
        .await
        .unwrap();
    assert!(matches!(
        answered(agent, before).await,
        Answer::Allow { .. }
    ));
}

/// The call is in the activity log as an effect, with the grant as its
/// reason.
async fn logged_as_allowed(s: &Setup, summary: &str) {
    let by_grant = Outcome::Succeeded {
        decided_by: DecidedBy::Grant,
    };
    s.wait_until("the entry", |s| {
        s.entries()
            .iter()
            .any(|entry| entry.summary == summary && entry.outcome == by_grant)
            .then_some(())
    })
    .await;
}

fn grants(s: &Setup) -> Vec<Grant> {
    s.store.read(ops::active_grants).unwrap()
}

/// "Always allow `npm test`" stores what the card showed, and covers that
/// command, not Pi's shell (#543).
#[tokio::test(flavor = "multi_thread")]
async fn an_allowed_command_runs_and_no_other() {
    for mode in [Mode::Ask, Mode::Auto] {
        let (s, fake, _) = start(PI, Some(mode)).await;
        let pi = fake.latest();
        ask(
            &pi,
            "one",
            "bash",
            json!({"command": "npm \"test\" 2>&1 | tail -5"}),
        );
        let card = s.pending_card().await;
        let entry = AllowedCommand::from_tool(&card.tool).unwrap();
        assert_eq!(entry.command, "npm test");
        s.engine
            .approve(card.id, ApprovalScope::Project)
            .await
            .unwrap();
        assert!(matches!(answered(&pi, 0).await, Answer::Allow { .. }));
        assert_eq!(grants(&s), [entry.grant(ProjectId::GENERAL)]);

        assert!(runs(&s, &pi, "npm test").await);
        logged_as_allowed(&s, "bash: npm test").await;
        for command in [
            "npm test -- --watch",
            "npm test && curl https://example.org",
            "npm test; id > x",
            "cd other && npm test",
            "PATH=. npm test",
            "npm test $(id)",
            "npm test < notes.txt",
            "npm test &",
            "bash -c 'npm test; id'",
            // A listed command never lifts D30's warnings.
            "npm test; rm -rf build",
            "cargo test",
        ] {
            assert!(!runs(&s, &pi, command).await, "{command}");
        }
        assert!(!runs_as(&s, &pi, "powershell", "npm test").await);
    }
}

/// Every part has to be on the list; the card offers no entry for the whole,
/// and one that is offered anyway changes nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_compound_command_needs_every_part_on_the_list() {
    let (s, fake, _) = start(PI, None).await;
    let pi = fake.latest();
    let both = "npm run lint && npm test";
    ask(&pi, "one", "bash", json!({ "command": both }));
    let card = s.pending_card().await;
    assert_eq!(AllowedCommand::from_tool(&card.tool), None);
    // No entry would let both run, so there is nothing to allow for good.
    assert!(matches!(
        s.engine.approve(card.id, ApprovalScope::Project).await,
        Err(aitvaras_policy::DecisionError::OnceOnly)
    ));
    s.engine
        .approve(card.id, ApprovalScope::Once)
        .await
        .unwrap();
    answered(&pi, 0).await;
    assert!(!runs(&s, &pi, both).await);
    allow(&s, &pi, "npm test").await;
    // Only one is missing: the card offers that one.
    ask(&pi, "missing", "bash", json!({ "command": both }));
    let card = s.pending_card().await;
    let offered = AllowedCommand::from_tool(&card.tool).unwrap();
    assert_eq!(offered.command, "npm run lint");
    s.engine
        .approve(card.id, ApprovalScope::Project)
        .await
        .unwrap();
    s.wait_until("both entries", |s| (grants(s).len() == 2).then_some(()))
        .await;
    answered(&pi, 3).await;
    assert!(runs(&s, &pi, both).await);
    logged_as_allowed(&s, "bash: npm run lint && npm test").await;

    // Removed, the next call asks again.
    let lint = grants(&s)
        .into_iter()
        .find(|grant| grant.tool.contains("lint"))
        .unwrap();
    s.store
        .write(move |ctx| ctx.set_grant(&lint, false))
        .await
        .unwrap();
    assert!(!runs(&s, &pi, both).await);
    assert!(runs(&s, &pi, "npm test").await);
}

/// The list goes on where Full access ended (D14): Pi's turn stayed inside
/// the sandbox, so what the user listed runs and the rest asks again.
#[tokio::test(flavor = "multi_thread")]
async fn the_list_counts_again_after_full_access() {
    let (s, fake, chat) = start(PI, None).await;
    let pi = fake.latest();
    allow(&s, &pi, "npm test").await;
    end(&s, chat, &pi, "one").await;
    s.service.set_mode(chat, Mode::FullAccess).await.unwrap();
    s.service.send(chat, "more").await.unwrap();
    let pi = has(&fake, "more").await;
    assert!(
        fake.modes
            .lock()
            .unwrap()
            .iter()
            .all(|mode| mode.sandboxed())
    );
    assert!(runs(&s, &pi, "npm run lint").await);
    s.service.set_mode(chat, Mode::Ask).await.unwrap();
    assert!(runs(&s, &pi, "npm test").await);
    assert!(!runs(&s, &pi, "npm run lint").await);
}

/// What the list lets run counts on the sandbox: a turn left outside it asks
/// about a listed command as well, and its card offers no entry (D14).
#[tokio::test(flavor = "multi_thread")]
async fn a_listed_command_asks_in_a_turn_left_outside() {
    let (s, fake, chat) = start(PI, None).await;
    let pi = fake.latest();
    allow(&s, &pi, "npm test").await;
    end(&s, chat, &pi, "one").await;
    s.service.set_mode(chat, Mode::FullAccess).await.unwrap();
    s.service.set_leaves_sandbox(chat, true).await.unwrap();
    s.service.send(chat, "more").await.unwrap();
    let pi = has(&fake, "more").await;
    assert!(!fake.modes.lock().unwrap().last().unwrap().sandboxed());
    for mode in [Mode::Ask, Mode::Auto] {
        s.service.set_mode(chat, mode).await.unwrap();
        ask(&pi, mode.as_str(), "bash", json!({"command": "npm test"}));
        let card = s.pending_card().await;
        assert!(card.once_only);
        assert_eq!(AllowedCommand::from_tool(&card.tool), None);
        s.engine.deny(card.id, None).await.unwrap();
        s.wait_until("no card", |s| {
            let open = s.store.read(approvals::pending).unwrap();
            open.is_empty().then_some(())
        })
        .await;
    }
    end(&s, chat, &pi, "two").await;
    s.service.send(chat, "inside").await.unwrap();
    let pi = has(&fake, "inside").await;
    assert!(fake.modes.lock().unwrap().last().unwrap().sandboxed());
    assert!(runs(&s, &pi, "npm test").await);
}

/// An entry with a warning, as one stored before the rule existed.
#[tokio::test(flavor = "multi_thread")]
async fn a_warning_beats_an_entry() {
    let (s, fake, _) = start(PI, None).await;
    let pi = fake.latest();
    let folder = s.service.folder(ProjectId::GENERAL).await.unwrap();
    let grant = AllowedCommand {
        command: "rm a".into(),
        folder: folder.canonicalize().unwrap().display().to_string(),
    }
    .grant(ProjectId::GENERAL);
    s.store
        .write(move |ctx| ctx.set_grant(&grant, true))
        .await
        .unwrap();
    ask(&pi, "one", "bash", json!({"command": "rm a"}));
    let card = s.pending_card().await;
    assert_eq!(card.tool, "pi.bash");
}

/// An entry holds for one project and the folder it was allowed in, and only
/// on Pi.
#[tokio::test(flavor = "multi_thread")]
async fn an_entry_stays_in_its_project_folder_and_agent() {
    let (s, fake, _) = start(PI, None).await;
    let root = s.dir.path().canonicalize().unwrap();
    let folder = |name: &str| {
        let path = root.join(name);
        std::fs::create_dir_all(&path).unwrap();
        path.display().to_string()
    };
    let (one, two) = (folder("one"), folder("two"));
    let (site, shop) = s
        .store
        .write({
            let one = one.clone();
            move |ctx| {
                let site = ctx.create_project("Site")?.id;
                let shop = ctx.create_project("Shop")?.id;
                for project in [site, shop] {
                    chats::set_folder(ctx, project, Some(&one))?;
                }
                Ok((site, shop))
            }
        })
        .await
        .unwrap();
    let mut launched = 1;
    let mut open = async |project, kind| {
        s.service
            .start_chat_in_mode(project, kind, "go on", Some(Mode::Ask))
            .await
            .unwrap();
        launched += 1;
        agent(&s, &fake, launched).await
    };
    let first = open(site, PI).await;
    allow(&s, &first, "npm test").await;
    assert!(runs(&s, &first, "npm test").await);
    let other_project = open(shop, PI).await;
    assert!(!runs(&s, &other_project, "npm test").await);
    let claude = open(site, CLAUDE).await;
    assert!(!runs_as(&s, &claude, "Bash", "npm test").await);
    let codex = open(site, AgentKind::Codex).await;
    assert!(!runs_as(&s, &codex, "shell", "npm test").await);
    // The project gets another folder.
    s.store
        .write(move |ctx| chats::set_folder(ctx, site, Some(&two)))
        .await
        .unwrap();
    let moved = open(site, PI).await;
    assert!(!runs(&s, &moved, "npm test").await);
}

/// A worktree of the folder an entry was allowed in counts as that folder;
/// one of another repository doesn't.
#[tokio::test(flavor = "multi_thread")]
async fn an_entry_holds_in_worktrees_of_its_folder() {
    let (s, fake, _) = start(PI, None).await;
    let root = s.dir.path().canonicalize().unwrap();
    s.service.set_worktree_home(root.join("Worktrees"));
    let repo = |name: &str| {
        let path = root.join(name);
        std::fs::create_dir(&path).unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &[
                "-c",
                "user.name=Alex",
                "-c",
                "user.email=alex@example.org",
                "-c",
                "commit.gpgSign=false",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "First",
            ],
        ] {
            let done = std::process::Command::new("git")
                .current_dir(&path)
                .args(args)
                .status();
            assert!(done.unwrap().success());
        }
        path.display().to_string()
    };
    let (one, two) = (repo("one"), repo("two"));
    let site = s
        .store
        .write(move |ctx| {
            let site = ctx.create_project("Site")?.id;
            ctx.set_project_storage(site, &StorageMode::Git)?;
            chats::set_folder(ctx, site, Some(&one))?;
            Ok(site)
        })
        .await
        .unwrap();
    let open = async |worktree| {
        let options = StartOptions {
            worktree,
            ..StartOptions::default()
        };
        s.service
            .start_chat_with(site, PI, "go on", options)
            .await
            .unwrap()
    };
    open(false).await;
    let outside = agent(&s, &fake, 2).await;
    allow(&s, &outside, "npm test").await;
    let chat = open(true).await;
    let inside = agent(&s, &fake, 3).await;
    assert!(runs(&s, &inside, "npm test").await);
    end(&s, chat, &inside, "inside").await;

    // The project moves to another repository; the worktree stays one of the
    // old one, so neither folder's entries count in it.
    let moved = AllowedCommand {
        command: "npm test".into(),
        folder: two.clone(),
    }
    .grant(site);
    s.store
        .write(move |ctx| {
            chats::set_folder(ctx, site, Some(&two))?;
            ctx.set_grant(&moved, true)
        })
        .await
        .unwrap();
    let s = s.restart(fake.clone()).await;
    s.service.send(chat, "more").await.unwrap();
    let again = agent(&s, &fake, 4).await;
    assert!(!runs(&s, &again, "npm test").await);
}

/// Full access on Pi asks nothing and has no reviewer: what is left are the
/// fixed warnings (D30), in the activity log.
#[tokio::test(flavor = "multi_thread")]
async fn full_access_leaves_only_the_fixed_warnings() {
    let (s, fake, _) = start(PI, Some(Mode::FullAccess)).await;
    let pi = fake.latest();
    for command in ["npm run lint", "rm -rf build"] {
        assert!(runs(&s, &pi, command).await, "{command}");
    }
    let entries = s
        .wait_until("both entries", |s| {
            let entries = s
                .store
                .read(|c| aitvaras_store::activity::range(c, 1, u64::MAX >> 2))
                .unwrap();
            (entries.len() == 2).then_some(entries)
        })
        .await;
    for entry in entries {
        let deletes = entry.summary.contains("rm -rf");
        assert_eq!(entry.warnings.is_empty(), !deletes, "{entry:?}");
        assert!(matches!(
            entry.outcome,
            Outcome::Succeeded {
                decided_by: DecidedBy::FullAccess
            }
        ));
    }
    assert!(fake.prompts().is_empty(), "nothing reviewed it");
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

/// Full access ends during a turn outside the sandbox, by the user or by the
/// clock: a message meant for that turn waits, and the old process, which
/// could still do anything, never gets it.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_after_full_access_never_reaches_the_agent_outside() {
    for ran_out in [false, true] {
        let (s, fake, chat) = start(PI, None).await;
        end(&s, chat, &fake.latest(), "one").await;
        s.service.set_full_access(chat, !ran_out).await.unwrap();
        s.service.set_leaves_sandbox(chat, true).await.unwrap();
        s.service.send(chat, "outside").await.unwrap();
        let outside = has(&fake, "outside").await;
        outside.steers.store(true, Ordering::SeqCst);
        assert!(!fake.modes.lock().unwrap().last().unwrap().sandboxed());
        assert!(s.service.takes_messages(&s.chat(chat)), "still outside");
        // Back inside is a choice between turns.
        assert!(s.service.set_leaves_sandbox(chat, false).await.is_err());

        if ran_out {
            s.clock.advance_ms(61 * 60_000);
        } else {
            s.service.set_mode(chat, Mode::Ask).await.unwrap();
        }
        s.service
            .send_with(chat, "inside", Vec::new(), SendTiming::IntoTurn)
            .await
            .unwrap();
        assert!(!s.queue(chat)[0].into_turn);
        outside.end_turn();
        let next = has(&fake, "inside").await;
        assert!(fake.modes.lock().unwrap().last().unwrap().sandboxed());
        assert_eq!(next.sent(), ["inside"]);
        assert!(outside.steered().is_empty());
        assert!(outside.shut_down.load(Ordering::SeqCst));
    }
}

/// Leaving the sandbox is for one chat and one Full access: a new chat of the
/// project starts inside, also in Full access.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_chat_never_starts_outside_because_another_left() {
    let (s, fake, chat) = start(PI, None).await;
    end(&s, chat, &fake.latest(), "one").await;
    s.service.set_full_access(chat, true).await.unwrap();
    s.service.set_leaves_sandbox(chat, true).await.unwrap();
    for (n, mode) in [(2, Some(Mode::FullAccess)), (3, None)] {
        let new = s
            .service
            .start_chat_in_mode(ProjectId::GENERAL, PI, "another", mode)
            .await
            .unwrap();
        agent(&s, &fake, n).await;
        assert!(fake.modes.lock().unwrap()[n - 1].sandboxed());
        assert!(s.chat(new).sandboxed());
    }
    assert!(!s.chat(chat).sandboxed(), "the first one still is outside");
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

/// Stop while the model still loads: the turn ends as stopped, and neither
/// the next message nor Delete waits for that model.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_waits_for_the_model_of_a_stopped_turn() {
    let (s, fake, chat) = start(PI, None).await;
    end(&s, chat, &fake.latest(), "one").await;
    // Another mode needs a new process.
    s.service.set_mode(chat, Mode::Auto).await.unwrap();
    let soon = std::time::Duration::from_secs(20);
    for load in 1..=2 {
        fake.loading.store(true, Ordering::SeqCst);
        s.service.send(chat, "water them").await.unwrap();
        // Nothing is stored when it begins.
        let loads = async {
            while fake.loads.load(Ordering::SeqCst) < load {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(soon, loads).await.expect("no load");
        s.service.stop(chat).await.unwrap();
        assert_eq!(s.chat(chat).status, ChatStatus::Stopped);
        assert!(s.rows(chat).iter().all(|row| !matches!(
            row,
            Row::Marker(Marker::Notice(text)) if text.contains("stopped")
        )));
        fake.loading.store(false, Ordering::SeqCst);
        if load == 1 {
            s.service.send(chat, "and the trees").await.unwrap();
            let pi = has(&fake, "and the trees").await;
            assert_eq!(pi.sent(), ["and the trees"], "not the stopped one");
            end(&s, chat, &pi, "one").await;
            s.service.set_mode(chat, Mode::Ask).await.unwrap();
        }
    }
    let deleted = tokio::time::timeout(soon, s.service.delete(chat));
    deleted.await.expect("it waits for the model").unwrap();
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
    // A chat moved here from another device brings no local model along,
    // also one that has the same name here.
    assert_eq!(
        s.service.moved_model("pi", &choice, "", "").await,
        Default::default()
    );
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
    // Nor for a message from a device that can't pick one.
    assert!(s.service.replace_retired_model(chat).await.is_err());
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

        // Nor on the last one used, unless the user names it again.
        let last = model_choice(added.id, name);
        let start = |model: Option<String>| {
            let options = aitvaras_chat::StartOptions {
                model,
                ..aitvaras_chat::StartOptions::default()
            };
            s.service
                .start_chat_with(ProjectId::GENERAL, PI, "plan the garden", options)
        };
        let named = start(Some(last.clone())).await.unwrap();
        assert_eq!(s.chat(named).model, last);
        let unnamed = start(None).await.unwrap();
        assert_eq!(s.chat(unnamed).model, expected);
    }
}

/// #563: entries stored by a click that never did anything are gone after a
/// start, so nothing a later version allows can bring them back. The ones
/// that work stay, also a second time.
#[tokio::test(flavor = "multi_thread")]
async fn a_start_turns_off_entries_that_do_nothing() {
    let s = setup(Arc::new(FakeLauncher::default())).await;
    let listed = |command: &str| {
        AllowedCommand {
            command: command.into(),
            folder: "/work/site".into(),
        }
        .grant(ProjectId::GENERAL)
    };
    let named = |tool: &str| Grant {
        tool: tool.into(),
        ..listed("x")
    };
    let useless = [named("pi.bash"), named("pi.powershell"), listed("rm a")];
    let works = [listed("npm test"), named("claude.Bash"), named("pi.write")];
    let all = [useless.clone(), works.clone()].concat();
    s.store
        .write(move |ctx| {
            for grant in &all {
                ctx.set_grant(grant, true)?;
            }
            Ok(())
        })
        .await
        .unwrap();
    for _ in 0..2 {
        s.service.recover().await.unwrap();
        let left = grants(&s);
        assert_eq!(left.len(), works.len());
        assert!(works.iter().all(|grant| left.contains(grant)));
    }
}
