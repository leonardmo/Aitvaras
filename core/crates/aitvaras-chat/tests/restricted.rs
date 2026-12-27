//! A restricted chat's own model (local-models.md, "Restricted chats"):
//! nothing of it reaches a model that counts as cloud, whichever way the
//! turn starts.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use aitvaras_agents::{AgentEvent, AgentKind, ModelInfo, Role};
use aitvaras_chat::{ChatError, SendTiming, Sent};
use aitvaras_model::conversation::{Draft, Kind, Message, Status, grants};
use aitvaras_model::{ApprovalCard, ApprovalScope, ChatId, Mode, ProjectId};
use aitvaras_store::chats::{self, ChatStatus, NewChat};
use aitvaras_store::restricted::{self, Access};
use aitvaras_store::{StoreError, approvals, conversation};
use common::{FakeAgent, FakeLauncher, Setup, WINDOW, setup, wait_sent, watched};

const CLAUDE: AgentKind = AgentKind::Claude;
const PI: AgentKind = AgentKind::Pi;
const WEB_SETTING: &str = aitvaras_model::settings::id::WEB_ACCESS;

/// An idle chat on a local model with one answered turn.
async fn local_chat() -> (Setup, Arc<FakeLauncher>, ChatId, Arc<FakeAgent>) {
    let fake = Arc::new(FakeLauncher::default());
    fake.counts_local.store(true, Ordering::SeqCst);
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
        .start_chat(ProjectId::GENERAL, PI, "the blood results")
        .await
        .unwrap();
    s.wait_until("the launch", |_| (fake.launched() == 1).then_some(()))
        .await;
    let agent = fake.latest();
    wait_sent(&agent, 1).await;
    end(&s, chat, &agent).await;
    (s, fake, chat, agent)
}

async fn end(s: &Setup, chat: ChatId, agent: &FakeAgent) {
    agent.emit(AgentEvent::SessionStarted {
        session: "native-1".into(),
    });
    agent.emit(AgentEvent::Message {
        item: "answer".into(),
        role: Role::Assistant,
        text: "They look fine.".into(),
        input: None,
        commentary: false,
    });
    agent.end_turn();
    idle(s, chat).await;
}

async fn idle(s: &Setup, chat: ChatId) {
    s.wait_until("the turn's end", |s| {
        (s.chat(chat).status == ChatStatus::Idle).then_some(())
    })
    .await;
}

async fn restrict(s: &Setup, chat: ChatId) {
    s.store
        .write(move |ctx| restricted::restrict(ctx, chat))
        .await
        .unwrap();
}

/// Pi reads its tools once, so a search service that is set up or removed
/// reaches a chat with its next message (#515).
#[tokio::test(flavor = "multi_thread")]
async fn a_search_service_applies_from_the_next_message() {
    use aitvaras_model::search::{SearchProvider, SearchService};
    let (s, fake, chat, _agent) = local_chat().await;
    let exa = SearchService::new(SearchProvider::Exa, "").unwrap();
    let brave = SearchService::new(SearchProvider::Brave, "").unwrap();
    // Another service is the same tool.
    for (service, launches) in [(Some(exa), 2), (Some(brave), 2), (None, 3)] {
        s.store
            .write(move |ctx| aitvaras_store::web_search::set(ctx, service.as_ref()))
            .await
            .unwrap();
        s.service.send(chat, "again").await.unwrap();
        s.wait_until("the turn", |s| {
            s.chat(chat).status.is_active().then_some(())
        })
        .await;
        s.wait_until("the agent", |_| (fake.launched() == launches).then_some(()))
            .await;
        fake.latest().end_turn();
        idle(&s, chat).await;
        assert_eq!(fake.launched(), launches);
    }
}

fn refused<T: std::fmt::Debug>(result: Result<T, ChatError>) {
    match result {
        Err(ChatError::Store(StoreError::Refused(why))) => assert_eq!(why, restricted::NEEDS_LOCAL),
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restricted_chat_cant_pick_a_cloud_model() {
    let (s, fake, chat, agent) = local_chat().await;
    restrict(&s, chat).await;
    refused(s.service.set_agent(chat, CLAUDE, "m-1", "").await);
    assert_eq!(s.chat(chat).agent, "pi");
    assert_eq!(fake.launched(), 1);
    // On its own model it goes on.
    s.service.send(chat, "and the second page?").await.unwrap();
    common::poll("the next launch", || fake.launched() == 2).await;
    wait_sent(&fake.latest(), 1).await;
    assert_eq!(agent.sent().len(), 1);
}

/// Web access is on by default. The user's yes brings it back.
#[tokio::test(flavor = "multi_thread")]
async fn a_restricted_chat_has_no_web_without_the_users_yes() {
    let (s, fake, chat, _agent) = local_chat().await;
    let web = |n: usize| fake.modes.lock().unwrap()[n].web;
    assert!(web(0));
    for (n, answer, expected) in [
        (1, None, false),
        (2, Some(true), true),
        (3, Some(false), false),
    ] {
        restrict(&s, chat).await;
        s.store
            .write(move |ctx| {
                ctx.conn().execute(
                    "UPDATE chats SET web_answer = ?2 WHERE id = ?1",
                    rusqlite::params![chat.as_bytes().as_slice(), answer],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        s.service.send(chat, "go on").await.unwrap();
        common::poll("the launch", || fake.launched() == n + 1).await;
        let agent = fake.latest();
        wait_sent(&agent, 1).await;
        assert_eq!(web(n), expected);
        end(&s, chat, &agent).await;
    }
}

/// The switch was picked before the running turn got sensitive text.
#[tokio::test(flavor = "multi_thread")]
async fn a_waiting_switch_to_a_cloud_model_gets_nothing() {
    let (s, fake, chat, agent) = local_chat().await;
    s.service.send(chat, "look again").await.unwrap();
    wait_sent(&agent, 2).await;
    s.service.set_agent(chat, CLAUDE, "m-1", "").await.unwrap();
    // While both are open, what comes in may reach either.
    assert_eq!(
        s.service.takes_restricted(chat).await.unwrap(),
        Access::Never
    );
    restrict(&s, chat).await;
    agent.end_turn();
    idle(&s, chat).await;
    refused(s.service.send(chat, "now you").await);
    assert_eq!(s.chat(chat).status, ChatStatus::Idle);
    assert_eq!(fake.kinds.lock().unwrap().as_slice(), [PI]);
    // Nor through the queue.
    assert!(s.queue(chat).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_no_longer_counts_as_local_gets_nothing() {
    let (s, fake, chat, agent) = local_chat().await;
    restrict(&s, chat).await;
    fake.counts_local.store(false, Ordering::SeqCst);
    refused(s.service.send(chat, "and the second page?").await);
    refused(s.service.send_note(chat, "prepare the Move").await);
    assert_eq!(agent.sent().len(), 1);
    fake.counts_local.store(true, Ordering::SeqCst);
    s.service.send(chat, "and the second page?").await.unwrap();
    common::poll("the next launch", || fake.launched() == 2).await;
    wait_sent(&fake.latest(), 1).await;
}

/// The mark arrives after the turn was accepted and before its text goes
/// out: the check right before sending sees it.
#[tokio::test(flavor = "multi_thread")]
async fn a_mark_set_while_the_agent_starts_still_stops_the_turn() {
    let gated = common::GatedLauncher::new();
    let s = setup(gated.clone()).await;
    let chat = s
        .service
        .start_chat(ProjectId::GENERAL, CLAUDE, "the blood results")
        .await
        .unwrap();
    common::poll("the launch", || gated.waiting.load(Ordering::SeqCst) == 1).await;
    restrict(&s, chat).await;
    gated.open();
    s.wait_until("the turn's end", |s| {
        (s.chat(chat).status == ChatStatus::Failed).then_some(())
    })
    .await;
    assert!(gated.inner.latest().sent().is_empty());
}

/// The same on a model that counts as local: the agent has web access, or
/// was started before its model counted, so its address would go on
/// answering if that changed. The next message starts it anew.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_from_before_the_mark_gets_no_restricted_turn() {
    for (web, early) in [(true, false), (false, true), (false, false)] {
        let gated = common::GatedLauncher::new();
        gated.inner.counts_local.store(true, Ordering::SeqCst);
        gated.inner.early.store(early, Ordering::SeqCst);
        let s = setup(gated.clone()).await;
        s.store
            .write(move |ctx| ctx.set_setting(WEB_SETTING, None, web.into()))
            .await
            .unwrap();
        let chat = s
            .service
            .start_chat(ProjectId::GENERAL, PI, "the blood results")
            .await
            .unwrap();
        common::poll("the launch", || gated.waiting.load(Ordering::SeqCst) == 1).await;
        restrict(&s, chat).await;
        gated.open();
        common::poll("the agent", || gated.inner.launched() == 1).await;
        let first = gated.inner.latest();
        if !web && !early {
            wait_sent(&first, 1).await;
            continue;
        }
        s.wait_until("the turn's end", |s| {
            (s.chat(chat).status == ChatStatus::Failed).then_some(())
        })
        .await;
        assert!(first.sent().is_empty(), "web {web}, early {early}");
        gated.inner.early.store(false, Ordering::SeqCst);
        s.service.send(chat, "the blood results").await.unwrap();
        common::poll("the next agent", || gated.inner.launched() == 2).await;
        wait_sent(&gated.inner.latest(), 1).await;
        assert!(!gated.inner.modes.lock().unwrap()[1].web);
    }
}

/// While nobody can say whether the model is local, nothing goes to it, and
/// what comes from other chats waits instead of failing for good.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_doesnt_answer_gets_nothing_and_fails_nothing() {
    let (s, fake, chat, agent) = local_chat().await;
    s.store
        .write(|ctx| ctx.set_setting(WEB_SETTING, None, false.into()))
        .await
        .unwrap();
    let takes = async || s.service.takes_restricted(chat).await.unwrap();
    assert_eq!(takes().await, Access::Open);
    fake.silent.store(true, Ordering::SeqCst);
    assert_eq!(takes().await, Access::NotAllowed);
    restrict(&s, chat).await;
    refused(s.service.send(chat, "and the second page?").await);
    assert_eq!(agent.sent().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_queued_message_of_a_restricted_chat_waits_says_why_and_goes_on() {
    let (s, fake, chat, agent) = local_chat().await;
    s.service.send(chat, "look again").await.unwrap();
    wait_sent(&agent, 2).await;
    s.service.send(chat, "and the second page?").await.unwrap();
    assert_eq!(s.queue(chat).len(), 1);
    restrict(&s, chat).await;
    fake.counts_local.store(false, Ordering::SeqCst);
    agent.end_turn();
    let why = || {
        s.rows(chat)
            .iter()
            .filter(|row| format!("{row:?}").contains(restricted::NEEDS_LOCAL))
            .count()
    };
    s.wait_until("the notice", |_| (why() == 1).then_some(()))
        .await;
    s.clock.advance_ms(61_000);
    s.service.fire_due_triggers().await;
    assert_eq!(s.queue(chat).len(), 1);
    assert_eq!((agent.sent().len(), why()), (2, 1));

    // The server is back.
    fake.counts_local.store(true, Ordering::SeqCst);
    s.clock.advance_ms(61_000);
    s.service.fire_due_triggers().await;
    common::poll("the next launch", || fake.launched() == 2).await;
    wait_sent(&fake.latest(), 1).await;
    assert!(s.queue(chat).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_running_restricted_chat_is_listed_without_title_branch_or_files() {
    let (s, _fake, chat, agent) = local_chat().await;
    s.service.send(chat, "look again").await.unwrap();
    wait_sent(&agent, 2).await;
    let listed = async || {
        let rows = s.service.running_chats(ProjectId::GENERAL).await.unwrap();
        rows.into_iter().find(|row| row.chat == chat).unwrap()
    };
    assert!(!listed().await.restricted);
    restrict(&s, chat).await;
    let row = listed().await;
    assert_eq!(row.title, restricted::HIDDEN_TITLE);
    assert!(row.restricted && row.branch.is_none() && row.files.is_empty());
}

fn message(s: &Setup, source: ChatId, chat: ChatId, permission: String) -> Message {
    Message {
        id: s.store.ids().new_uuid(),
        project: ProjectId::GENERAL,
        source,
        draft: Draft {
            chat,
            kind: Kind::Info,
            text: "the blood results".into(),
            reply_to: None,
            wake_on_receipt: false,
            topic: None,
        },
        permission,
        status: Status::Delivered,
        reported: false,
        dispatched: true,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_from_a_restricted_chat_marks_the_chat_or_stays_out() {
    let (s, fake, chat, _agent) = local_chat().await;
    let source = ChatId::new(s.store.ids().as_ref());
    let permission = s
        .store
        .write(move |ctx| {
            let new = NewChat {
                mode: Some(Mode::Ask),
                ..NewChat::by_user(source, ProjectId::GENERAL, "pi", "Clinic")
            };
            chats::create(ctx, &new)?;
            restricted::restrict(ctx, source)?;
            ctx.set_grant(&grants(ProjectId::GENERAL, source, chat)[0], true)?;
            let conn = ctx.conn();
            Ok(conversation::permission(conn, ProjectId::GENERAL, source, chat, None)?.unwrap())
        })
        .await
        .unwrap();
    let message = message(&s, source, chat, permission);
    let stored = || {
        s.store
            .read(|conn| conversation::find(conn, chat, message.id))
            .unwrap()
            .is_some()
    };

    fake.counts_local.store(false, Ordering::SeqCst);
    let sent = s.service.store_message(chat, message.clone(), true).await;
    assert!(sent.is_err() && !stored());
    assert!(!s.chat(chat).mark.restricted);

    // It has web access, and the user wasn't asked.
    fake.counts_local.store(true, Ordering::SeqCst);
    let sent = s.service.store_message(chat, message.clone(), true).await;
    assert!(sent.is_err() && !stored());
    assert!(!s.chat(chat).mark.restricted);

    s.store
        .write(|ctx| ctx.set_setting(WEB_SETTING, None, false.into()))
        .await
        .unwrap();
    s.service
        .store_message(chat, message.clone(), true)
        .await
        .unwrap();
    assert!(stored() && s.chat(chat).mark.restricted);
}

/// A cloud agent names a chat after its turn, from the chat's text.
#[tokio::test(flavor = "multi_thread")]
async fn a_restricted_chat_is_named_without_a_cloud_model() {
    for restricts in [false, true] {
        let fake = Arc::new(FakeLauncher::default());
        *fake.name.lock().unwrap() = "Named by a model".into();
        let s = setup(fake.clone()).await;
        let chat = s
            .service
            .start_chat(ProjectId::GENERAL, CLAUDE, "sort the blood results")
            .await
            .unwrap();
        common::poll("the launch", || fake.launched() == 1).await;
        let agent = fake.latest();
        wait_sent(&agent, 1).await;
        if restricts {
            restrict(&s, chat).await;
        }
        end(&s, chat, &agent).await;
        s.wait_until("the name", |s| (!s.chat(chat).title_pending).then_some(()))
            .await;
        assert_eq!(fake.name_prompts.lock().unwrap().is_empty(), restricts);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restricted_chat_cant_change_to_a_model_that_isnt_local() {
    let (s, fake, chat, _agent) = local_chat().await;
    restrict(&s, chat).await;
    fake.counts_local.store(false, Ordering::SeqCst);
    refused(s.service.set_model(chat, "m-1", "").await);
}

/// A chat that starts with text of a restricted one gets its mark with the
/// row, or isn't there at all.
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_started_with_restricted_text_has_the_mark_or_doesnt_start() {
    let (s, fake, _chat, _agent) = local_chat().await;
    let options = || aitvaras_chat::StartOptions {
        mark: restricted::Mark {
            restricted: true,
            web: Some(false),
        },
        ..Default::default()
    };
    let count = || s.store.read(chats::list).unwrap().len();
    let start = |kind: AgentKind| {
        s.service
            .start_chat_with(ProjectId::GENERAL, kind, "the blood results", options())
    };
    assert!(start(CLAUDE).await.is_err());
    fake.silent.store(true, Ordering::SeqCst);
    assert!(start(PI).await.is_err());
    assert_eq!((count(), fake.launched()), (1, 1));
    fake.silent.store(false, Ordering::SeqCst);
    let new = start(PI).await.unwrap();
    assert_eq!(s.chat(new).mark, options().mark);
    common::poll("the launch", || fake.launched() == 2).await;
    wait_sent(&fake.latest(), 1).await;
}

/// Nor does an agent that runs since then get another chat's text in its
/// turn: it waits for the next agent.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_from_before_its_model_counted_takes_nothing_in() {
    let fake = Arc::new(FakeLauncher::default());
    fake.counts_local.store(true, Ordering::SeqCst);
    fake.early.store(true, Ordering::SeqCst);
    let s = setup(fake.clone()).await;
    s.store
        .write(|ctx| ctx.set_setting(WEB_SETTING, None, false.into()))
        .await
        .unwrap();
    let chat = s
        .service
        .start_chat(ProjectId::GENERAL, PI, "the garden")
        .await
        .unwrap();
    common::poll("the launch", || fake.launched() == 1).await;
    let agent = fake.latest();
    wait_sent(&agent, 1).await;
    let takes = async || s.service.takes_restricted(chat).await.unwrap();
    assert_eq!(takes().await, Access::NotAllowed);
    // Nor while the turn waits for the user.
    s.store
        .write(move |ctx| chats::set_status(ctx, chat, ChatStatus::NeedsYou, None))
        .await
        .unwrap();
    assert_eq!(takes().await, Access::NotAllowed);
    end(&s, chat, &agent).await;
    assert_eq!(takes().await, Access::Open);
}

/// A message waits to wake the chat while its model's server is down: the
/// user hears it once, and nothing is tried at every change.
#[tokio::test(flavor = "multi_thread")]
async fn a_restricted_chat_isnt_woken_over_and_over() {
    let (s, fake, chat, agent) = local_chat().await;
    let source = ChatId::new(s.store.ids().as_ref());
    let permission = s
        .store
        .write(move |ctx| {
            let new = NewChat::by_user(source, ProjectId::GENERAL, "pi", "Other");
            chats::create(ctx, &new)?;
            ctx.set_grant(&grants(ProjectId::GENERAL, source, chat)[0], true)?;
            restricted::restrict(ctx, chat)?;
            let conn = ctx.conn();
            Ok(conversation::permission(conn, ProjectId::GENERAL, source, chat, None)?.unwrap())
        })
        .await
        .unwrap();
    let mut message = message(&s, source, chat, permission);
    message.draft.kind = Kind::Request;
    s.service.store_message(chat, message, false).await.unwrap();
    fake.silent.store(true, Ordering::SeqCst);
    let told = || {
        let rows = s.rows(chat);
        let is_it = |row: &&_| format!("{row:?}").contains(restricted::NEEDS_LOCAL);
        rows.iter().filter(is_it).count()
    };
    let tried = || {
        s.store
            .read(|conn| {
                let sql = "SELECT count(*) FROM activity WHERE tool = 'chat.wake'";
                Ok(conn.query_row(sql, [], |row| row.get::<_, i64>(0))?)
            })
            .unwrap()
    };
    for _ in 0..3 {
        for _ in 0..3 {
            s.service.fire_due_triggers().await;
        }
        s.clock.advance_ms(61_000);
    }
    assert_eq!((told(), tried(), agent.sent().len()), (1, 0, 1));
    fake.silent.store(false, Ordering::SeqCst);
    s.service.fire_due_triggers().await;
    common::poll("the next launch", || fake.launched() == 2).await;
    wait_sent(&fake.latest(), 1).await;
    assert_eq!((told(), tried()), (1, 1));
}

/// Every way to pick a model for a restricted chat, against a real list of
/// servers: one that only looks local is refused like Claude, and so is an
/// empty choice while nothing local is there to be the default.
#[tokio::test(flavor = "multi_thread")]
async fn no_way_to_pick_a_model_takes_a_restricted_chat_to_the_cloud() {
    use aitvaras_chat::{ServerModels, StartOptions, model_choice};
    use aitvaras_testkit::model_server::{FakeModelServer, ollama_model};
    use serde_json::json;

    let (s, fake, chat, _agent) = local_chat().await;
    let server = FakeModelServer::start().await;
    let cloud = ollama_model("big:cloud", 262_144);
    let small = ollama_model("small:4b", 262_144);
    server.ollama(&json!([cloud, small]), &json!([]));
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
    let pick = |name| model_choice(added.id, name);

    s.service.set_model(chat, "", "").await.unwrap();
    assert_eq!(s.chat(chat).model, pick("small:4b"));
    let mark = s
        .store
        .write(move |ctx| {
            restricted::restrict(ctx, chat)?;
            restricted::mark(ctx.conn(), chat)
        })
        .await
        .unwrap();
    let start = |model: Option<String>| {
        let options = StartOptions {
            model,
            mark,
            ..StartOptions::default()
        };
        s.service
            .start_chat_with(ProjectId::GENERAL, PI, "about the results", options)
    };
    let refused = |result: Result<(), aitvaras_chat::ChatError>| {
        let why = result.unwrap_err();
        assert!(
            matches!(
                &why,
                aitvaras_chat::ChatError::Store(StoreError::Refused(_))
            ),
            "{why:?}"
        );
        assert_eq!(s.chat(chat).model, pick("small:4b"));
        assert_eq!(s.chat(chat).agent, "pi");
    };
    refused(s.service.set_model(chat, &pick("big:cloud"), "").await);
    refused(s.service.set_agent(chat, PI, &pick("big:cloud"), "").await);
    refused(s.service.set_agent(chat, CLAUDE, "", "").await);
    refused(start(Some(pick("big:cloud"))).await.map(drop));
    // What a new chat's draft kept, or the project's last choice.
    let kept = start(Some(pick("small:4b"))).await.unwrap();
    assert!(s.chat(kept).mark.restricted);
    assert_eq!(s.chat(kept).model, pick("small:4b"));

    // Only the cloud model is left.
    server.ollama(&json!([cloud]), &json!([]));
    servers.refresh(true).await.unwrap();
    refused(s.service.set_model(chat, "", "").await);
    refused(start(None).await.map(drop));
    assert!(s.service.replace_retired_model(chat).await.is_err());
    assert!(s.service.send(chat, "go on").await.is_err());
    assert_eq!(s.chat(chat).model, pick("small:4b"));
}

/// The session that replaces a broken one (#576) starts its agent through the
/// same checks.
#[tokio::test(flavor = "multi_thread")]
async fn a_restricted_chat_stays_local_after_its_session_broke() {
    let (s, fake, chat, agent) = local_chat().await;
    s.store
        .write(move |ctx| restricted::restrict(ctx, chat))
        .await
        .unwrap();
    s.service.send(chat, "what do they mean?").await.unwrap();
    common::poll("the relaunch", || fake.launched() == 2).await;
    let second = fake.latest();
    wait_sent(&second, 1).await;
    assert!(agent.shut_down.load(Ordering::SeqCst));
    *second.panics_in.lock().unwrap() = Some("next_event");
    second.end_turn();
    s.wait_until("the failed turn", |s| {
        (s.chat(chat).status == ChatStatus::Failed).then_some(())
    })
    .await;
    assert!(s.chat(chat).mark.restricted);

    fake.counts_local.store(false, Ordering::SeqCst);
    assert!(s.service.send(chat, "and now?").await.is_err());
    assert_eq!(fake.launched(), 2);
    fake.counts_local.store(true, Ordering::SeqCst);
    s.service.send(chat, "and now?").await.unwrap();
    common::poll("the next agent", || fake.launched() == 3).await;
    wait_sent(&fake.latest(), 1).await;
    let modes = fake.modes.lock().unwrap();
    assert!(!modes.last().unwrap().web);
}

fn cards(s: &Setup) -> Vec<ApprovalCard> {
    s.store.read(approvals::pending).unwrap()
}

async fn question(s: &Setup) -> ApprovalCard {
    s.wait_until("the question", |s| cards(s).pop()).await
}

/// The chat is restricted only by what it saved or got from another chat, and
/// the user has web access on. Its web tools stay off until they said yes.
#[tokio::test(flavor = "multi_thread")]
async fn a_restricted_chat_asks_once_before_it_gets_web_access() {
    for yes in [true, false] {
        let (s, fake, chat, _agent) = local_chat().await;
        restrict(&s, chat).await;
        // Both turns start while the question is open.
        for n in [1, 2] {
            s.service.send(chat, "go on").await.unwrap();
            let agent = if n == 1 {
                common::poll("the launch", || fake.launched() == 2).await;
                fake.latest()
            } else {
                fake.latest()
            };
            wait_sent(&agent, n).await;
            let card = question(&s).await;
            assert_eq!(card.provenance.chat, Some(chat));
            // Nobody can allow it for more than this chat.
            assert_eq!(card.project, None);
            end(&s, chat, &agent).await;
            assert_eq!(cards(&s).len(), 1);
        }
        assert!(!fake.modes.lock().unwrap()[1].web);
        let card = question(&s).await;
        if yes {
            s.engine
                .approve(card.id, ApprovalScope::Once)
                .await
                .unwrap();
        } else {
            s.engine.deny(card.id, None).await.unwrap();
        }
        s.wait_until("the answer", |s| {
            (s.chat(chat).mark.web == Some(yes)).then_some(())
        })
        .await;
        s.service.send(chat, "go on").await.unwrap();
        let launches = if yes { 3 } else { 2 };
        common::poll("the launch", || fake.launched() == launches).await;
        let agent = fake.latest();
        wait_sent(&agent, if yes { 1 } else { 3 }).await;
        assert_eq!(fake.modes.lock().unwrap()[launches - 1].web, yes);
        end(&s, chat, &agent).await;
        assert!(cards(&s).is_empty(), "asked once");
        let expected = if yes { Access::Open } else { Access::Refused };
        assert_eq!(s.service.takes_restricted(chat).await.unwrap(), expected);
    }
}

/// Full access doesn't answer for the user, and everybody who needs the
/// answer waits for the same card.
#[tokio::test(flavor = "multi_thread")]
async fn full_access_doesnt_answer_the_question() {
    let (s, _fake, chat, _agent) = local_chat().await;
    s.service.set_mode(chat, Mode::FullAccess).await.unwrap();
    let waiting: Vec<_> = (0..3)
        .map(|_| {
            let service = Arc::clone(&s.service);
            tokio::spawn(async move { service.may_use_sensitive(chat).await })
        })
        .collect();
    let card = question(&s).await;
    s.service.ask_about_sensitive(chat);
    assert!(waiting.iter().all(|asked| !asked.is_finished()));
    assert_eq!(cards(&s).len(), 1);
    s.engine
        .approve(card.id, ApprovalScope::Once)
        .await
        .unwrap();
    for asked in waiting {
        assert!(asked.await.unwrap());
    }
    assert!(cards(&s).is_empty());
}

/// Once the answer matters no more, the card goes, and nothing is stored.
#[tokio::test(flavor = "multi_thread")]
async fn a_question_that_is_moot_is_withdrawn() {
    for case in ["web off", "archived", "deleted", "dropped", "quit"] {
        let (s, _fake, chat, _agent) = local_chat().await;
        let service = Arc::clone(&s.service);
        let asked = tokio::spawn(async move { service.may_use_sensitive(chat).await });
        question(&s).await;
        match case {
            "web off" => s
                .store
                .write(|ctx| ctx.set_setting(WEB_SETTING, None, false.into()))
                .await
                .unwrap(),
            "archived" => s.service.set_archived(chat, true).await.unwrap(),
            "deleted" => s.service.delete(chat).await.unwrap(),
            "quit" => s.service.shutdown().await,
            _ => asked.abort(),
        }
        s.wait_until("no card", |s| cards(s).is_empty().then_some(()))
            .await;
        if case != "dropped" {
            assert!(!asked.await.unwrap(), "{case}");
        }
        if case != "deleted" {
            assert_eq!(s.chat(chat).mark.web, None, "{case}");
        }
    }
}

/// The user lifts the mark between turns; what comes in later sets it again.
#[tokio::test(flavor = "multi_thread")]
async fn a_lifted_chat_goes_to_a_cloud_model_again() {
    let (s, fake, chat, agent) = local_chat().await;
    restrict(&s, chat).await;
    s.service.send(chat, "go on").await.unwrap();
    common::poll("the launch", || fake.launched() == 2).await;
    wait_sent(&fake.latest(), 1).await;
    assert!(matches!(
        s.service.lift_restriction(chat).await,
        Err(ChatError::Busy)
    ));
    assert!(s.chat(chat).mark.restricted);
    drop(agent);
    s.service.stop(chat).await.unwrap();
    s.wait_until("the stop", |s| {
        (!s.chat(chat).status.is_active()).then_some(())
    })
    .await;
    refused(s.service.set_agent(chat, CLAUDE, "m-1", "").await);
    s.service.lift_restriction(chat).await.unwrap();
    assert!(!s.chat(chat).mark.restricted);
    s.service.set_agent(chat, CLAUDE, "m-1", "").await.unwrap();
}

/// A message waits for a local model that is gone. Lifting the mark lets it
/// go on by itself.
#[tokio::test(flavor = "multi_thread")]
async fn lifting_the_mark_lets_a_waiting_message_go_on() {
    let (s, fake, chat, agent) = local_chat().await;
    s.service.send(chat, "look again").await.unwrap();
    wait_sent(&agent, 2).await;
    s.service.send(chat, "and the second page?").await.unwrap();
    restrict(&s, chat).await;
    fake.counts_local.store(false, Ordering::SeqCst);
    agent.end_turn();
    s.wait_until("the notice", |s| {
        let rows = format!("{:?}", s.rows(chat));
        rows.contains(restricted::NEEDS_LOCAL).then_some(())
    })
    .await;
    assert_eq!(s.queue(chat).len(), 1);
    s.service.lift_restriction(chat).await.unwrap();
    s.wait_until("the queue", |s| s.queue(chat).is_empty().then_some(()))
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_moving_chat_keeps_its_mark() {
    let (s, _fake, chat, _agent) = local_chat().await;
    restrict(&s, chat).await;
    s.store
        .write(move |ctx| chats::set_status(ctx, chat, ChatStatus::Moving, None))
        .await
        .unwrap();
    assert!(matches!(
        s.service.lift_restriction(chat).await,
        Err(ChatError::Moving)
    ));
    assert!(s.chat(chat).mark.restricted);
}

/// A running turn on a local model whose agent takes messages. `web`: it was
/// started with web access.
async fn taking(web: bool) -> (Setup, Arc<FakeLauncher>, ChatId, Arc<FakeAgent>) {
    let (s, fake, chat, _) = local_chat().await;
    if !web {
        restrict(&s, chat).await;
    }
    s.service.send(chat, "go on").await.unwrap();
    if !web {
        common::poll("the launch", || fake.launched() == 2).await;
    }
    let agent = fake.latest();
    agent.steers.store(true, Ordering::SeqCst);
    wait_sent(&agent, if web { 2 } else { 1 }).await;
    (s, fake, chat, agent)
}

async fn into_turn(s: &Setup, chat: ChatId, text: &str) {
    let sent = s
        .service
        .send_with(chat, text, Vec::new(), SendTiming::IntoTurn)
        .await;
    assert!(matches!(sent.unwrap(), Sent::Queued(_)));
}

fn tool_finished(agent: &FakeAgent) {
    agent.emit(AgentEvent::ToolFinished {
        call: "call".into(),
        status: aitvaras_agents::ToolStatus::Succeeded,
        output: serde_json::Value::Null,
    });
}

/// The turn got sensitive text while its agent has web access: what the user
/// sends now waits for a turn without.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_waits_when_the_running_turn_has_the_web() {
    let (s, fake, chat, agent) = taking(true).await;
    assert!(s.service.takes_messages(&s.chat(chat)));
    restrict(&s, chat).await;
    assert!(!s.service.takes_messages(&s.chat(chat)));
    into_turn(&s, chat, "the second page").await;
    assert!(!s.queue(chat)[0].into_turn);
    agent.end_turn();
    common::poll("the next launch", || fake.launched() == 2).await;
    wait_sent(&fake.latest(), 1).await;
    assert!(agent.steered().is_empty());
}

/// The user said yes to web access with sensitive text, so the running turn
/// still takes messages. After a no it doesn't.
#[tokio::test(flavor = "multi_thread")]
async fn the_answer_about_the_web_decides_for_the_running_turn_too() {
    for yes in [true, false] {
        let (s, _fake, chat, agent) = taking(true).await;
        restrict(&s, chat).await;
        s.store
            .write(move |ctx| restricted::answer(ctx, chat, yes))
            .await
            .unwrap();
        into_turn(&s, chat, "the second page").await;
        if yes {
            common::poll("the message", || agent.steered().len() == 1).await;
        } else {
            tool_finished(&agent);
            assert!(!s.queue(chat)[0].into_turn);
            assert!(agent.steered().is_empty());
        }
    }
}

/// A message already waits to go into the turn when a sensitive memory
/// restricts the chat. The local agent still gets it, if it has no web access
/// or the user said yes to it. Otherwise it waits for a turn without.
#[tokio::test(flavor = "multi_thread")]
async fn a_waiting_message_follows_a_mark_set_during_the_turn() {
    for (web, answer, goes_in) in [
        (false, None, true),
        (true, Some(true), true),
        (true, Some(false), false),
        (true, None, false),
    ] {
        let case = format!("web {web}, answer {answer:?}");
        let (s, fake, chat, _) = local_chat().await;
        s.store
            .write(move |ctx| ctx.set_setting(WEB_SETTING, None, web.into()))
            .await
            .unwrap();
        s.service.send(chat, "go on").await.unwrap();
        s.wait_until("the turn", |_| {
            fake.latest()
                .sent()
                .last()
                .is_some_and(|input| input.contains("go on"))
                .then_some(())
        })
        .await;
        let agent = fake.latest();
        let launched = fake.launched();
        // Not at a step where it takes one yet. The try is over before the
        // chat is restricted, or the message would rightly still go in.
        into_turn(&s, chat, "the second page").await;
        common::poll("a try", || agent.refused_steers.load(Ordering::SeqCst) > 0).await;
        restrict(&s, chat).await;
        agent.steers.store(true, Ordering::SeqCst);
        // Looked at without an answer: not yet, if it has the web.
        tool_finished(&agent);
        if let Some(yes) = answer {
            s.service.ask_about_sensitive(chat);
            let card = question(&s).await;
            if yes {
                s.engine
                    .approve(card.id, ApprovalScope::Once)
                    .await
                    .unwrap();
            } else {
                s.engine.deny(card.id, None).await.unwrap();
            }
            s.wait_until("the answer", |s| {
                (s.chat(chat).mark.web == answer).then_some(())
            })
            .await;
        }
        if goes_in {
            common::poll("the message", || agent.steered().len() == 1).await;
            continue;
        }
        agent.end_turn();
        common::poll("a launch", || fake.launched() == launched + 1).await;
        wait_sent(&fake.latest(), 1).await;
        assert!(agent.steered().is_empty(), "{case}");
        assert!(!fake.modes.lock().unwrap()[launched].web, "{case}");
    }
}

/// A message sent between the restriction and the yes is one for the next
/// turn, and the yes doesn't change that.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_sent_before_the_yes_stays_after_the_turn() {
    let (s, _fake, chat, agent) = taking(true).await;
    restrict(&s, chat).await;
    into_turn(&s, chat, "the second page").await;
    s.service.ask_about_sensitive(chat);
    let card = question(&s).await;
    s.engine
        .approve(card.id, ApprovalScope::Once)
        .await
        .unwrap();
    s.wait_until("the yes", |s| {
        (s.chat(chat).mark.web == Some(true)).then_some(())
    })
    .await;
    tool_finished(&agent);
    // The next turn starts at once, so the chat is hardly ever seen idle.
    agent.end_turn();
    wait_sent(&agent, 3).await;
    assert!(agent.steered().is_empty());
}

/// What the user writes into the turn is never their answer to the question
/// about web access, which stays open.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_into_the_turn_doesnt_answer_the_question() {
    let (s, _fake, chat, agent) = taking(true).await;
    let service = Arc::clone(&s.service);
    let asked = tokio::spawn(async move { service.may_use_sensitive(chat).await });
    let card = question(&s).await;
    into_turn(&s, chat, "yes").await;
    common::poll("the message", || agent.steered().len() == 1).await;
    agent.read_steered();
    s.wait_until("it is read", |s| s.queue(chat).is_empty().then_some(()))
        .await;
    tool_finished(&agent);
    end(&s, chat, &agent).await;
    let open: Vec<_> = cards(&s).into_iter().map(|card| card.id).collect();
    assert_eq!(open, [card.id]);
    assert!(!asked.is_finished());
    assert_eq!(s.chat(chat).mark.web, None);
    s.engine.deny(card.id, None).await.unwrap();
    assert!(!asked.await.unwrap());
    assert_eq!(s.chat(chat).mark.web, Some(false));
}

/// A turn that waits for the user still runs.
#[tokio::test(flavor = "multi_thread")]
async fn no_mark_is_lifted_while_a_turn_waits_at_a_card() {
    let (s, _fake, chat, agent) = taking(false).await;
    agent.request("r1", "Bash");
    s.wait_until("the card", |s| {
        (s.chat(chat).status == ChatStatus::NeedsYou).then_some(())
    })
    .await;
    assert!(matches!(
        s.service.lift_restriction(chat).await,
        Err(ChatError::Busy)
    ));
    assert!(s.chat(chat).mark.restricted);
}

/// The running model stopped counting as local: it gets nothing more, also
/// when the agent asks for the next step.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_never_goes_into_a_turn_on_a_model_that_became_cloud() {
    let (s, fake, chat, agent) = taking(false).await;
    into_turn(&s, chat, "one").await;
    common::poll("the first message", || agent.steered().len() == 1).await;
    agent.read_steered();
    s.wait_until("the first message is read", |s| {
        s.queue(chat).is_empty().then_some(())
    })
    .await;

    fake.counts_local.store(false, Ordering::SeqCst);
    into_turn(&s, chat, "two").await;
    tool_finished(&agent);
    end(&s, chat, &agent).await;
    assert!(
        agent.steered().is_empty(),
        "nothing while it is a cloud model"
    );
    assert_eq!(s.queue(chat).len(), 1, "it waits");
}

/// A CLI that goes on with a message by itself doesn't either.
#[tokio::test(flavor = "multi_thread")]
async fn a_carried_message_starts_nothing_on_a_model_that_became_cloud() {
    let (s, fake, chat, agent) = taking(false).await;
    into_turn(&s, chat, "one").await;
    common::poll("the message", || agent.steered().len() == 1).await;
    fake.counts_local.store(false, Ordering::SeqCst);
    agent.end_turn_carrying();
    common::poll("the agent to end", || {
        agent.shut_down.load(Ordering::SeqCst)
    })
    .await;
    assert_eq!(s.queue(chat).len(), 1);
}

/// Its server went away during the turn: the message waits, and goes out
/// once when the model is back.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_into_the_turn_waits_while_the_model_server_is_away() {
    let (s, fake, chat, agent) = taking(false).await;
    fake.silent.store(true, Ordering::SeqCst);
    into_turn(&s, chat, "the second page").await;
    tool_finished(&agent);
    end(&s, chat, &agent).await;
    s.wait_until("the note", |s| {
        format!("{:?}", s.rows(chat))
            .contains(restricted::NEEDS_LOCAL)
            .then_some(())
    })
    .await;
    assert!(agent.steered().is_empty());
    assert_eq!((agent.sent().len(), s.queue(chat).len()), (1, 1));

    fake.silent.store(false, Ordering::SeqCst);
    s.clock.advance_ms(61_000);
    s.service.fire_due_triggers().await;
    s.wait_until("it goes out", |s| s.queue(chat).is_empty().then_some(()))
        .await;
    wait_sent(&agent, 2).await;
    assert!(agent.steered().is_empty(), "once, as a turn of its own");
}

/// The parent became restricted and answers its subchat's question: that goes
/// into a running turn, so the subchat gets the mark first, or nothing (#595).
#[tokio::test(flavor = "multi_thread")]
async fn a_restricted_parents_answer_marks_its_subchat_or_doesnt_arrive() {
    use aitvaras_agents::{Question, RequestId, RequestKind};
    use aitvaras_store::subchats;
    for (web, local) in [(false, true), (true, true), (false, false)] {
        let (s, fake, child, _) = local_chat().await;
        s.store
            .write(move |ctx| ctx.set_setting(WEB_SETTING, None, web.into()))
            .await
            .unwrap();
        s.service.send(child, "look again").await.unwrap();
        s.wait_until("the turn", |s| {
            (s.chat(child).status == ChatStatus::Running).then_some(())
        })
        .await;
        common::poll("the agent has it", || {
            let sent = fake.latest().sent();
            sent.last().is_some_and(|text| text.contains("look again"))
        })
        .await;
        let agent = fake.latest();
        let parent = s
            .store
            .write(move |ctx| {
                let parent = ChatId::new(ctx.ids());
                let new = NewChat::by_user(parent, ProjectId::GENERAL, "pi", "Parent");
                chats::create(ctx, &new)?;
                subchats::record(ctx, parent, child, None)?;
                subchats::attach(ctx, child, parent, None, None)?;
                Ok(parent)
            })
            .await
            .unwrap();
        agent.emit(AgentEvent::Request {
            id: RequestId("q".into()),
            call: None,
            kind: RequestKind::Questions {
                questions: vec![Question {
                    id: "one".into(),
                    prompt: "Which one?".into(),
                    options: Vec::new(),
                    multiple: false,
                    free_text: true,
                }],
            },
        });
        let ask = s
            .wait_until("the parent is asked", |s| {
                let asks = s.store.read(|c| subchats::asks(c, child)).unwrap();
                asks.first().map(|ask| ask.ask)
            })
            .await;
        restrict(&s, parent).await;
        fake.counts_local.store(local, Ordering::SeqCst);
        let answers = ["The blood results".to_owned()];
        let done = s.service.parent_answers(child, ask, &answers, true).await;
        let arrives = !web && local;
        assert_eq!(done.is_ok(), arrives, "{web} {local}: {done:?}");
        assert_eq!(agent.answers().len(), usize::from(arrives));
        assert_eq!(s.chat(child).mark.restricted, arrives);
        if !arrives {
            // The user has it instead.
            assert_eq!(s.chat(child).status, ChatStatus::NeedsYou);
        }
    }
}

/// A local model needs no internet, so an outage changes nothing for it.
#[tokio::test(flavor = "multi_thread")]
async fn an_outage_leaves_a_chat_on_a_local_model_alone() {
    let (s, fake, chat, _agent) = local_chat().await;
    let network = watched(&s);
    restrict(&s, chat).await;
    s.service.send(chat, "more").await.unwrap();
    // Without the web now, so in a new process.
    s.wait_until("the launch", |_| (fake.launched() == 2).then_some(()))
        .await;
    wait_sent(&fake.latest(), 1).await;
    network.set(0);
    tokio::time::sleep(WINDOW * 2).await;
    assert_eq!(s.service.live(chat).stuck, None);
    network.set(1);
    tokio::time::sleep(WINDOW * 4).await;
    assert_eq!(fake.launched(), 2);
    assert_eq!(s.chat(chat).status, ChatStatus::Running);
}

/// A chat marked while a cloud model answers never goes on there by itself.
#[tokio::test(flavor = "multi_thread")]
async fn an_outage_sends_nothing_restricted_to_a_cloud_model() {
    let fake = Arc::new(FakeLauncher::default());
    let s = setup(fake.clone()).await;
    let network = watched(&s);
    let chat = s
        .service
        .start_chat(ProjectId::GENERAL, CLAUDE, "the blood results")
        .await
        .unwrap();
    s.wait_until("the launch", |_| (fake.launched() == 1).then_some(()))
        .await;
    wait_sent(&fake.latest(), 1).await;
    network.set(0);
    tokio::time::sleep(WINDOW).await;
    restrict(&s, chat).await;
    network.set(1);
    s.wait_until("the stop", |s| {
        (!s.chat(chat).status.is_active()).then_some(())
    })
    .await;
    tokio::time::sleep(WINDOW * 2).await;
    let sent: usize = fake
        .agents
        .lock()
        .unwrap()
        .iter()
        .map(|a| a.sent().len())
        .sum();
    assert_eq!(sent, 1);
}
