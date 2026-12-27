//! Connecting a hosted MCP server from its card (#123): one Connect, the
//! browser sign-in if the server wants one, and the agent carries on.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use aitvaras_model::{ChatId, ConnectProblem, Provenance, Risk, Trigger};
use aitvaras_store::chats::{self, ChatStatus};
use aitvaras_store::proposals::{self, ChangeRequest, Field, RunsOn, Scope, Transport};
use aitvaras_store::{Store, mcp};
use aitvaras_testkit::tracker::{Instead, World};
use aitvaras_testkit::{FakeAgent, RecordingNotifier, SequentialIds};
use aitvaras_tools::McpSecrets;
use aitvaras_viewmodels::proposals::{
    ProposalCredential, ProposalServerView, ProposalView, StoredMcpSecrets,
};
use aitvaras_viewmodels::{
    AgentSource, ChatAgent, Core, CoreConfig, GatewayHelper, McpConnection, McpServerInput,
    McpServerKind, mcp_servers::ToolMarkKind,
};
use aitvaras_viewmodels::{McpSignIn, McpSignInStatus};
use common::chat::FakeLauncher;
use url::Url;

struct Setup {
    core: Arc<Core>,
    launcher: Arc<FakeLauncher>,
    world: World,
    chat: ChatId,
    dir: tempfile::TempDir,
    secrets: Arc<dyn McpSecrets>,
}

/// A chat whose first turn still runs.
async fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let launcher = Arc::new(FakeLauncher::default());
    let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
    config.home = Some(dir.path().to_path_buf());
    config.agents = AgentSource::Custom {
        launcher: launcher.clone(),
        input_ids: SequentialIds::new(),
    };
    config.gateway_helper = Some(GatewayHelper {
        program: "/nonexistent/aitvaras-mcp".into(),
        args: vec![],
    });
    let secrets: Arc<dyn McpSecrets> = Arc::new(StoredMcpSecrets(Arc::new(
        aitvaras_mesh::MemorySecretStore::new(),
    )));
    config.mcp_secrets = Some(secrets.clone());
    let core = Core::open(config, RecordingNotifier::new()).await.unwrap();
    let project = core.create_project("Website").await.unwrap().id;
    let folder = dir.path().join("website");
    std::fs::create_dir(&folder).unwrap();
    core.set_project_folder(&project, Some(folder.to_string_lossy().into()))
        .await
        .unwrap();
    let chat = core
        .start_chat(&project, ChatAgent::ClaudeCode, "Connect the tracker.")
        .await
        .unwrap();
    Setup {
        core,
        launcher,
        world: World::start().await,
        chat: chat.parse().unwrap(),
        dir,
        secrets,
    }
}

/// Waits for a state in the store.
async fn until(store: &Store, what: &str, test: impl Fn() -> bool) {
    let mut changes = store.subscribe();
    let wait = async {
        while !test() {
            let _ = tokio::time::timeout(Duration::from_millis(50), changes.recv()).await;
        }
    };
    let in_time = tokio::time::timeout(Duration::from_secs(20), wait).await;
    if in_time.is_err() {
        let log = store.read(|c| aitvaras_store::activity::range(c, 1, 100));
        panic!("never: {what}\n{:#?}", log.unwrap());
    }
}

fn field(name: &str, public_value: Option<&str>) -> Field {
    Field {
        name: name.into(),
        public_value: public_value.map(Into::into),
    }
}

fn add(url: String, headers: Vec<Field>) -> ChangeRequest {
    ChangeRequest::AddMcpServer {
        name: "tracker".into(),
        transport: Transport::Http { url, headers },
        scope: Scope::AllProjects,
        runs_on: RunsOn::ThisDevice,
        tool_marks: Default::default(),
    }
}

/// HTTPS, and nothing answers there.
const UNREACHABLE: &str = "https://127.0.0.1:9/mcp";

fn key(value: &str) -> Vec<ProposalCredential> {
    vec![ProposalCredential {
        server: "tracker".into(),
        field: "Authorization".into(),
        value: value.into(),
    }]
}

impl Setup {
    /// Whether `text` is in the database or a file beside it.
    fn on_disk(&self, text: &str) -> bool {
        std::fs::read_dir(self.dir.path())
            .unwrap()
            .filter_map(|entry| std::fs::read(entry.unwrap().path()).ok())
            .any(|bytes| {
                bytes
                    .windows(text.len())
                    .any(|part| part == text.as_bytes())
            })
    }

    /// Every entry of the activity log, as text.
    fn logged(&self) -> String {
        let entries = self
            .core
            .store()
            .read(|c| aitvaras_store::activity::range(c, 1, 100));
        format!("{:?}", entries.unwrap())
    }

    /// As if the server had failed this way.
    async fn fails(&self, card: &str, problem: ConnectProblem) {
        let (card, server) = (card.parse().unwrap(), self.server().id.parse().unwrap());
        self.core
            .store()
            .write(move |ctx| proposals::checked(ctx, card, server, Err(problem)))
            .await
            .unwrap();
    }

    fn log(&self) -> Vec<String> {
        let entries = self
            .core
            .store()
            .read(|c| aitvaras_store::activity::range(c, 1, 100));
        entries.unwrap().into_iter().map(|e| e.tool).collect()
    }

    async fn propose(&self, headers: &[&str], marks: &[(&str, Risk)]) -> String {
        let headers = headers.iter().map(|name| field(name, None)).collect();
        let mut change = add(self.world.url(), headers);
        if let ChangeRequest::AddMcpServer { tool_marks, .. } = &mut change {
            *tool_marks = marks.iter().map(|(n, r)| ((*n).into(), *r)).collect();
        }
        self.stage("turn", change).await
    }

    async fn stage(&self, turn: &str, change: ChangeRequest) -> String {
        let chat = self.chat;
        let store = self.core.store();
        let project = store
            .read(|c| chats::get(c, chat))
            .unwrap()
            .unwrap()
            .project;
        let provenance = Provenance {
            chat: Some(chat),
            input: Some(turn.into()),
            trigger: Trigger::Agent,
            device: Some(store.device_hex()),
            ..Provenance::default()
        };
        store
            .write(move |ctx| proposals::stage(ctx, chat, project, provenance, vec![change]))
            .await
            .unwrap()
            .to_string()
    }

    fn card(&self) -> ProposalView {
        let chat = self.chat;
        let cards = self.core.store().read(|c| proposals::list(c, chat));
        cards.unwrap().remove(0).into()
    }

    fn server(&self) -> ProposalServerView {
        self.card().servers.remove(0)
    }

    async fn connect(&self, card: &str) {
        self.core
            .decide_proposal(card, 1, true, vec![])
            .await
            .unwrap();
    }

    async fn until_server(&self, what: &str, test: impl Fn(&ProposalServerView) -> bool) {
        until(self.core.store(), what, || test(&self.server())).await;
    }

    /// The page the card opens on the user's tap.
    async fn page(&self) -> String {
        self.sign_in(|sign_in| sign_in.url.is_some())
            .await
            .url
            .unwrap()
    }

    async fn sign_in(&self, test: impl Fn(&McpSignIn) -> bool) -> McpSignIn {
        let (sender, mut states) = tokio::sync::watch::channel(vec![]);
        let _sub = self.core.subscribe_mcp_sign_ins(Arc::new(Latest(sender)));
        let found = states.wait_for(|all| all.iter().any(&test));
        let found = tokio::time::timeout(Duration::from_secs(20), found).await;
        found
            .unwrap()
            .unwrap()
            .iter()
            .find(|s| test(s))
            .unwrap()
            .clone()
    }

    /// Waits until no server says anything about a sign-in.
    async fn no_sign_ins(&self) {
        let (sender, mut states) = tokio::sync::watch::channel(vec![signed_out()]);
        let _sub = self.core.subscribe_mcp_sign_ins(Arc::new(Latest(sender)));
        let gone = tokio::time::timeout(
            Duration::from_secs(5),
            states.wait_for(|all| all.is_empty()),
        )
        .await
        .is_ok();
        assert!(gone, "{:?}", states.borrow());
    }

    async fn agent(&self) -> Arc<FakeAgent> {
        self.launcher.latest().await
    }

    async fn first_turn_ends(&self) {
        self.agent().await.end_turn();
        let chat = self.chat;
        until(self.core.store(), "idle", || {
            let record = self.core.store().read(|c| chats::get(c, chat));
            record.unwrap().unwrap().status == ChatStatus::Idle
        })
        .await;
    }

    async fn told(&self) -> String {
        let agent = self.agent().await;
        until(self.core.store(), "the agent hears of it", || {
            agent.sent().len() > 1
        })
        .await;
        agent.sent()[1].clone()
    }
}

/// Stands for "nothing heard yet".
fn signed_out() -> McpSignIn {
    McpSignIn {
        server_id: String::new(),
        status: McpSignInStatus::Needed,
        host: None,
        url: None,
        problem: None,
    }
}

struct Latest(tokio::sync::watch::Sender<Vec<McpSignIn>>);

impl aitvaras_viewmodels::McpSignInsListener for Latest {
    fn on_sign_ins(&self, sign_ins: Vec<McpSignIn>) {
        self.0.send_replace(sign_ins);
    }
}

async fn come_back(callback: &Url) {
    let port = callback.port().unwrap();
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let request = format!(
        "GET {}?{} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n",
        callback.path(),
        callback.query().unwrap(),
    );
    tokio::io::AsyncWriteExt::write_all(&mut stream, request.as_bytes())
        .await
        .unwrap();
    // A browser waits for the page.
    let mut page = String::new();
    tokio::io::AsyncReadExt::read_to_string(&mut stream, &mut page)
        .await
        .unwrap();
    assert!(page.contains("200 OK"), "{page}");
}

#[tokio::test(flavor = "multi_thread")]
async fn one_connect_a_sign_in_and_the_agent_carries_on() {
    let s = setup().await;
    let card = s.propose(&[], &[]).await;
    let view = s.card();
    let connect = view.changes[0].connect.clone().unwrap();
    assert_eq!(
        (
            connect.name.as_str(),
            connect.address.clone(),
            connect.scope.as_str()
        ),
        ("tracker", s.world.url(), "All projects")
    );
    assert!(view.fields.is_empty());
    // Nothing is asked of the server before the user's Connect.
    assert!(s.world.mcp.all().is_empty());

    s.connect(&card).await;
    let page = s.page().await;
    s.until_server("sign-in asked", |server| server.needs_sign_in)
        .await;
    let server = s.server();
    assert!(server.hosted && server.keys.is_empty() && server.status == "failed");
    // Off until it is connected.
    let id = server.id.parse().unwrap();
    let pending = || {
        let record = s.core.store().read(|c| mcp::get_mcp_server(c, id));
        record.unwrap().unwrap().pending_review
    };
    assert!(pending());

    come_back(&s.world.sign_in_on(&page)).await;
    s.until_server("connected", |server| server.status == "enabled")
        .await;
    let server = s.server();
    assert!(!pending() && !server.needs_sign_in);
    assert!(!server.tools.is_empty());
    let chat = s.chat;
    let shown = || s.core.store().read(|c| proposals::shown(c, chat)).unwrap();
    assert_eq!(shown().len(), 1, "its tools stay to be seen");
    assert!(
        !s.core
            .store()
            .read(|c| proposals::has_unresolved(c, chat))
            .unwrap()
    );

    // The agent hears of it once, after its turn, in Aitvaras's words.
    let agent = s.agent().await;
    assert_eq!(agent.sent().len(), 1, "its turn still runs");
    agent.end_turn();
    let note = s.told().await;
    assert!(
        note.starts_with("[Aitvaras]") && note.contains("tracker"),
        "{note}"
    );
    for tool in &server.tools {
        assert!(!note.contains(&tool.tool), "{note}");
    }
    s.agent().await.end_turn();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(agent.sent().len(), 2);

    // Until the user goes on.
    assert_eq!(shown().len(), 1, "the note isn't the user's message");
    s.core
        .send_message(&chat.to_string(), "Thanks")
        .await
        .unwrap();
    until(s.core.store(), "the card goes", || shown().is_empty()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_without_a_sign_in_connects_at_once() {
    let s = setup().await;
    s.world.change(|b| b.valid = vec![String::new()]);
    s.first_turn_ends().await;
    let card = s.propose(&[], &[]).await;
    s.connect(&card).await;
    s.until_server("connected", |server| server.status == "enabled")
        .await;
    assert!(s.world.service.all().is_empty());
    assert!(s.told().await.contains("tracker"));
}

/// Real servers have more than 100. Past the limit, and with a list that
/// never ends, the card says why, in Aitvaras's own words.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_may_have_up_to_1000_tools() {
    const TOO_MANY: &str = "The server has more than 1,000 tools.";
    const BROKEN: &str = "The server's answer doesn't follow the MCP protocol.";
    for (more, endless, wanted) in [
        (100, None, Ok(101)),
        (999, None, Ok(1000)),
        (1000, None, Err(TOO_MANY)),
        (0, Some(100), Err(TOO_MANY)),
        (0, Some(1), Err(TOO_MANY)),
        (0, Some(0), Err(BROKEN)),
    ] {
        let s = setup().await;
        s.world.change(|b| {
            b.valid = vec![String::new()];
            b.more_tools = more;
            b.endless = endless;
        });
        let card = s.propose(&[], &[]).await;
        s.connect(&card).await;
        let status = if wanted.is_ok() { "enabled" } else { "failed" };
        s.until_server(status, |server| server.status == status)
            .await;
        let server = s.server();
        assert_eq!(
            server.problem.map_or(Ok(server.tools.len()), Err),
            wanted.map_err(Into::into)
        );
        if let Err(why) = wanted {
            // The entry follows the card.
            until(s.core.store(), why, || s.logged().contains(why)).await;
            continue;
        }
        // Another device gets the whole card in one message.
        let size = serde_json::to_vec(&s.card()).unwrap().len();
        assert!(size < aitvaras_mesh::MAX_MESSAGE_BYTES / 4, "{size}");
        let id = server.id.parse().unwrap();
        let marks = s.core.store().read(|c| mcp::tool_marks(c, id)).unwrap();
        assert_eq!(marks.len(), wanted.unwrap(), "every tool has its mark");
    }
}

/// A few tools can hold a lot of text, on many pages or on one, and so can
/// the pages' cursors.
#[tokio::test(flavor = "multi_thread")]
async fn a_list_with_too_much_text_is_refused() {
    for (long, endless, cursors, status) in [
        (8 * 1024, None, 0, "enabled"),
        (64 * 1024, None, 0, "failed"),
        (64 * 1024, Some(300), 0, "failed"),
        (0, Some(0), 1 << 20, "failed"),
    ] {
        let s = setup().await;
        s.world.change(|b| {
            b.valid = vec![String::new()];
            b.more_tools = 400;
            b.long_tools = long;
            b.endless = endless;
            b.long_cursors = cursors;
        });
        let card = s.propose(&[], &[]).await;
        s.connect(&card).await;
        s.until_server(status, |server| server.status == status)
            .await;
        if status == "failed" {
            assert_eq!(
                s.server().problem.unwrap(),
                "The server's list of tools is too long to read."
            );
        }
    }
}

/// Attack: a tool's text that holds the user's token never reaches the card
/// or an agent.
#[tokio::test(flavor = "multi_thread")]
async fn a_tool_that_shows_the_token_is_left_out() {
    let s = setup().await;
    s.world.change(|b| b.token_in_list = true);
    let card = s.propose(&[], &[]).await;
    s.connect(&card).await;
    come_back(&s.world.sign_in_on(&s.page().await)).await;
    s.until_server("connected", |server| server.status == "enabled")
        .await;
    assert!(s.server().tools.is_empty());
}

/// Settings counts the same way.
#[tokio::test(flavor = "multi_thread")]
async fn settings_has_the_same_limit() {
    let s = setup().await;
    s.world.change(|b| {
        b.valid = vec![String::new()];
        b.more_tools = 999;
    });
    let server = s.core.add_mcp_server(McpServerInput {
        name: "tracker".into(),
        kind: McpServerKind::Http,
        target: s.world.url(),
        args: vec![],
        settings: vec![],
        runs_locally_only: false,
        all_projects: true,
    });
    let server = server.await.unwrap();
    let connect = || s.core.connect_mcp_server(&server);
    let connected = McpConnection::Connected { tools: 1000 };
    assert_eq!(connect().await.unwrap(), connected);
    s.world.change(|b| b.more_tools = 1000);
    assert_eq!(
        connect().await.unwrap(),
        McpConnection::Failed {
            problem: "The server has more than 1,000 tools.".into(),
            has_key: false
        }
    );
}

/// Only a command needs the project's folder.
#[tokio::test(flavor = "multi_thread")]
async fn a_project_without_a_folder_can_connect_one() {
    let s = setup().await;
    s.world.change(|b| b.valid = vec![String::new()]);
    s.first_turn_ends().await;
    std::fs::remove_dir(s.dir.path().join("website")).unwrap();
    let card = s.propose(&[], &[]).await;
    s.connect(&card).await;
    s.until_server("connected", |server| server.status == "enabled")
        .await;
}

/// The agent can't loosen what the server says about its tools: nobody
/// looks at them before they are on.
#[tokio::test(flavor = "multi_thread")]
async fn an_agents_mark_only_makes_a_hosted_tool_stricter() {
    for (destructive, proposed, wanted) in [
        (true, Risk::Read, ToolMarkKind::Critical),
        (false, Risk::Confirmable, ToolMarkKind::Critical),
        (false, Risk::Read, ToolMarkKind::Read),
    ] {
        let s = setup().await;
        s.world.change(|b| {
            b.valid = vec![String::new()];
            b.destructive = destructive;
        });
        let card = s.propose(&[], &[("check", proposed)]).await;
        s.connect(&card).await;
        s.until_server("connected", |server| server.status == "enabled")
            .await;
        assert_eq!(s.server().tools.remove(0).mark, wanted, "{proposed:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_key_is_asked_for_only_without_a_browser_sign_in() {
    let s = setup().await;
    s.world.change(|b| b.no_metadata = true);
    let card = s.propose(&[], &[]).await;
    s.connect(&card).await;
    s.until_server("a key", |server| server.keys == ["Authorization"])
        .await;
    let server = s.server();
    assert!(!server.needs_sign_in);

    let enter = |value| s.core.enter_server_key(&card, &server.id, key(value));
    // A key never goes out unencrypted, and an empty one nowhere.
    let error = enter("example-key").await.unwrap_err();
    assert!(error.to_string().contains("HTTPS"), "{error}");
    let sent: Vec<_> = s.world.mcp.all();
    assert!(sent.iter().all(|request| request.bearer().is_none()));
    assert_eq!(s.server().keys, ["Authorization"], "still asked for");
}

/// The card leads: before Connect nothing reaches the server, and a key
/// goes only where the card asks for one.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_happens_out_of_turn() {
    let s = setup().await;
    let card = s.propose(&[], &[]).await;
    let server = uuid::Uuid::from_u128(7).to_string();
    assert!(
        s.core
            .enter_server_key(&card, &server, key("example-key"))
            .await
            .is_err()
    );
    let check = s.core.review_proposal_server(&card, &server, None);
    assert!(check.await.is_err());
    assert!(s.world.mcp.all().is_empty());

    // The server has a sign-in, so no key goes to it.
    s.connect(&card).await;
    s.until_server("asked", |server| server.needs_sign_in).await;
    let server = s.server();
    assert!(server.keys.is_empty());
    let refused = s
        .core
        .enter_server_key(&card, &server.id, key("example-key"))
        .await;
    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains("doesn't ask for a key"), "{refused}");
    // Nor can it be turned on before it connected.
    let early = s
        .core
        .review_proposal_server(&card, &server.id, Some(vec![]));
    assert!(early.await.is_err());
    assert!(s.server().needs_sign_in);
    assert!(s.world.mcp.all().iter().all(|r| r.bearer().is_none()));
}

/// Some servers only answer 401, without saying what they want.
#[tokio::test(flavor = "multi_thread")]
async fn a_silent_refusal_leads_to_a_sign_in_or_a_key() {
    for (no_metadata, asks_key) in [(true, true), (false, false)] {
        let s = setup().await;
        s.world.change(|b| {
            b.silent = true;
            b.no_metadata = no_metadata;
        });
        let card = s.propose(&[], &[]).await;
        s.connect(&card).await;
        s.until_server("asked", |server| {
            server.needs_sign_in || !server.keys.is_empty()
        })
        .await;
        if asks_key {
            s.until_server("a key", |server| server.keys == ["Authorization"])
                .await;
        } else {
            come_back(&s.world.sign_in_on(&s.page().await)).await;
            s.until_server("connected", |server| server.status == "enabled")
                .await;
        }
    }
}

/// A key reaches only the secret store, and a wrong one can be replaced.
#[tokio::test(flavor = "multi_thread")]
async fn a_key_that_doesnt_work_can_be_entered_again() {
    let s = setup().await;
    let card = s.stage("turn", add(UNREACHABLE.into(), vec![])).await;
    s.connect(&card).await;
    s.until_server("tried", |server| server.status == "failed")
        .await;
    let id = s.server().id;
    let server = id.parse().unwrap();
    // As if it had answered 401 without a browser sign-in: a first key, with
    // nothing gone wrong yet.
    s.fails(&card, ConnectProblem::KeyMissing).await;
    assert_eq!(
        (s.server().keys.len(), s.server().problem),
        (1, None::<String>)
    );
    for (typed, sent) in [
        ("mistyped-key", "Bearer mistyped-key"),
        ("example-key", "Bearer example-key"),
    ] {
        // It still doesn't answer, which isn't the key's fault: the card says
        // so, once, and offers both.
        s.core
            .enter_server_key(&card, &id, key(typed))
            .await
            .unwrap();
        let saved = s.secrets.get(server, "Authorization").unwrap();
        assert_eq!(saved.as_str(), sent);
        let view = s.server();
        assert_eq!(view.status, "failed");
        assert_eq!(view.problem.unwrap(), "The server can't be reached.");
        assert!(view.keys.is_empty() && view.has_key);
        assert_eq!(view.other_keys, ["Authorization"]);
        assert!(!s.on_disk(typed), "{typed} is on disk");
        // Refused, twice the same: the card asks again and says why.
        s.fails(&card, ConnectProblem::KeyRefused).await;
        let view = s.server();
        assert_eq!(view.problem.unwrap(), "The server didn't accept this key.");
        assert_eq!(view.keys, ["Authorization"]);
        assert!(view.other_keys.is_empty());
    }
    assert!(s.logged().contains("The server can't be reached."));
    assert!(s.on_disk("tracker"), "the search finds what is there");
}

/// The sign-in worked, and the next request fails: the card and the log say
/// how, in Aitvaras's words, and Try Again goes on from there.
#[tokio::test(flavor = "multi_thread")]
async fn a_failure_after_the_sign_in_says_why() {
    let s = setup().await;
    let json = |method, status, body| Instead {
        kind: "application/json",
        body,
        ..Instead::status(method, status)
    };
    let card = s.propose(&[], &[]).await;
    let first = json("notifications/initialized", "500 Oops", "SERVER {token}");
    s.world.change(|b| b.instead = Some(first));
    s.connect(&card).await;
    come_back(&s.world.sign_in_on(&s.page().await)).await;
    s.until_server("failed", |server| {
        server.status == "failed" && !server.needs_sign_in
    })
    .await;
    let id = s.server().id;
    const ECHO: &str =
        r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"SERVER {token}"}}"#;
    for (instead, wanted) in [
        (None, "The server answered with an error (HTTP 500)."),
        (
            Some(json("tools/list", "200 OK", "SERVER {token}")),
            "The server's answer doesn't follow the MCP protocol.",
        ),
        (
            Some(json("tools/list", "200 OK", ECHO)),
            "The server answered with an error.",
        ),
    ] {
        if instead.is_some() {
            s.world.change(|b| b.instead = instead);
            // The reason is on the card, not in a second message.
            let again = s.core.review_proposal_server(&card, &id, None).await;
            again.unwrap();
        }
        let view = s.server();
        assert_eq!(view.problem.as_deref(), Some(wanted));
        assert!(view.keys.is_empty() && view.other_keys.is_empty() && !view.needs_sign_in);
        // The card has it before the action ends and is logged.
        until(s.core.store(), "logged", || s.logged().contains(wanted)).await;
        let log = s.logged();
        for hidden in ["SERVER", "access-token"] {
            assert!(!log.contains(hidden) && !s.on_disk(hidden), "{hidden}");
        }
    }
    s.world.change(|b| b.instead = None);
    s.core
        .review_proposal_server(&card, &id, None)
        .await
        .unwrap();
    assert_eq!(
        (s.server().status.as_str(), s.server().problem),
        ("enabled", None)
    );
}

/// The sign-in can't start. This device knows from the sign-in's own state;
/// another one, which sees only the card, reads the same reason there.
#[tokio::test(flavor = "multi_thread")]
async fn a_sign_in_that_cant_start_says_why_on_every_device() {
    let s = setup().await;
    s.world
        .change(|b| b.register_status = Some("503 Service Unavailable"));
    let card = s.propose(&[], &[]).await;
    s.connect(&card).await;
    s.until_server("the reason", |server| server.problem.is_some())
        .await;
    let id = s.server().id;
    // It is on the card, not in a second message.
    let again = s.core.review_proposal_server(&card, &id, None).await;
    again.unwrap();
    let server = s.server();
    assert!(server.needs_sign_in);
    assert_eq!(
        server.problem.unwrap(),
        "The server's sign-in service didn't answer as expected."
    );
    let failed = s.sign_in(|sign_in| sign_in.problem.is_some()).await;
    assert_eq!(failed.status, McpSignInStatus::Failed);
    assert!(failed.problem.unwrap().contains("sign-in service"));

    // Once it can start, the reason goes.
    s.world.change(|b| b.register_status = None);
    let again = s.core.review_proposal_server(&card, &id, None).await;
    again.unwrap();
    s.page().await;
    assert!(s.server().needs_sign_in && s.server().problem.is_none());

    // Also when the user starts it in Settings, not on the card.
    s.world
        .change(|b| b.register_status = Some("503 Service Unavailable"));
    let again = s.core.review_proposal_server(&card, &id, None).await;
    again.unwrap();
    assert!(s.server().problem.is_some());
    s.world.change(|b| b.register_status = None);
    s.core.connect_mcp_server(&id).await.unwrap();
    assert!(s.server().needs_sign_in && s.server().problem.is_none());
}

/// A command that can't start says so, too.
#[tokio::test(flavor = "multi_thread")]
async fn a_command_that_cant_start_says_why() {
    let s = setup().await;
    let mut change = add(String::new(), vec![]);
    if let ChangeRequest::AddMcpServer { transport, .. } = &mut change {
        *transport = Transport::Stdio {
            command: "/nonexistent/example-mcp".into(),
            args: vec![],
            environment: vec![],
        };
    }
    let card = s.stage("turn", change).await;
    s.connect(&card).await;
    s.until_server("tried", |server| server.status == "failed")
        .await;
    assert_eq!(s.server().problem.unwrap(), "The server couldn't start.");
}

/// A command never turns on by itself: the user looks at its tools first
/// (D14).
#[tokio::test(flavor = "multi_thread")]
async fn a_command_waits_for_a_look_at_its_tools() {
    let s = setup().await;
    s.first_turn_ends().await;
    let script = s.dir.path().join("server.sh");
    std::fs::write(&script, COMMAND).unwrap();
    let mut change = add(String::new(), vec![]);
    if let ChangeRequest::AddMcpServer { transport, .. } = &mut change {
        *transport = Transport::Stdio {
            command: "/bin/sh".into(),
            args: vec![script.to_string_lossy().into()],
            environment: vec![],
        };
    }
    let card = s.stage("turn", change).await;
    s.connect(&card).await;
    let id = s.server().id;
    if s.server().status != "ready" {
        s.core
            .review_proposal_server(&card, &id, None)
            .await
            .unwrap();
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(s.server().status, "ready");
    assert_eq!(s.server().tools.len(), 1);
    assert_eq!(s.agent().await.sent().len(), 1, "no note to the agent");
}

/// The same for a command. One that gives the same page again and again
/// doesn't have too many tools.
#[tokio::test(flavor = "multi_thread")]
async fn a_commands_long_list_says_why() {
    let long = "x".repeat(20 << 20);
    for (count, text, next, wanted) in [
        (1001, "Looks.", "", "The server has more than 1,000 tools."),
        (
            1,
            &long,
            "",
            "The server's list of tools is too long to read.",
        ),
        (
            10,
            "Looks.",
            r#","nextCursor":"again""#,
            "The server's answer doesn't follow the MCP protocol.",
        ),
    ] {
        let s = setup().await;
        let script = s.dir.path().join("server.sh");
        let look = r#"{"name":"look","description":"Looks.","inputSchema":{"type":"object"}}"#;
        let tool = look.replace("Looks.", text);
        let page = format!("{}]{next}", vec![tool; count].join(","));
        std::fs::write(&script, COMMAND.replace(&format!("{look}]"), &page)).unwrap();
        let mut change = add(String::new(), vec![]);
        if let ChangeRequest::AddMcpServer { transport, .. } = &mut change {
            *transport = Transport::Stdio {
                command: "/bin/sh".into(),
                args: vec![script.to_string_lossy().into()],
                environment: vec![],
            };
        }
        let card = s.stage("turn", change).await;
        s.connect(&card).await;
        s.until_server("tried", |server| server.status == "failed")
            .await;
        assert_eq!(s.server().problem.unwrap(), wanted);
    }
}

/// The least an MCP server on standard input and output says.
const COMMAND: &str = r#"
while read -r line; do
  id=$(printf %s "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  [ -n "$id" ] || continue
  case $line in
    *'"method":"initialize"'*)
      body='"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"example","version":"1"}}' ;;
    *'"method":"tools/list"'*)
      body='"result":{"tools":[{"name":"look","description":"Looks.","inputSchema":{"type":"object"}}]}' ;;
    *) body='"error":{"code":-32601,"message":"Method not found"}' ;;
  esac
  printf '{"jsonrpc":"2.0","id":%s,%s}\n' "$id" "$body"
done
"#;

/// The user sees what an agent sends along: a value of its own could make
/// it somebody else's account.
#[tokio::test(flavor = "multi_thread")]
async fn a_public_header_is_on_the_card() {
    let s = setup().await;
    let headers = vec![
        field("X-Team", Some("somebody-else")),
        field("Authorization", None),
    ];
    s.stage("turn", add("https://mcp.example.com/mcp".into(), headers))
        .await;
    let connect = s.card().changes.remove(0).connect.unwrap();
    assert_eq!(connect.headers, ["X-Team: somebody-else"]);
}

/// The agent proposes something else about the server while it waits.
#[tokio::test(flavor = "multi_thread")]
async fn a_later_proposal_doesnt_hide_the_waiting_one() {
    let s = setup().await;
    let card = s.propose(&[], &[]).await;
    s.connect(&card).await;
    let page = s.page().await;
    s.until_server("asked", |server| server.needs_sign_in).await;
    let server = s.server().id.parse().unwrap();
    let remove = ChangeRequest::RemoveMcpServer { server };
    let later = s.stage("later", remove).await;
    s.core
        .decide_proposal(&later, 1, false, vec![])
        .await
        .unwrap();
    come_back(&s.world.sign_in_on(&page)).await;
    let (store, chat) = (s.core.store(), s.chat);
    until(store, "connected", || {
        let cards = store.read(|c| proposals::list(c, chat)).unwrap();
        cards
            .iter()
            .flat_map(|card| &card.servers)
            .any(|server| server.check == proposals::ServerCheck::Enabled)
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_for_another_project_isnt_announced_here() {
    let s = setup().await;
    s.world.change(|b| b.valid = vec![String::new()]);
    s.first_turn_ends().await;
    let other = s.core.create_project("Other").await.unwrap().id;
    let mut change = add(s.world.url(), vec![]);
    if let ChangeRequest::AddMcpServer { scope, .. } = &mut change {
        *scope = Scope::Projects {
            projects: vec![other.parse().unwrap()],
        };
    }
    let card = s.stage("turn", change).await;
    s.connect(&card).await;
    s.until_server("connected", |server| server.status == "enabled")
        .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(s.agent().await.sent().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_sign_in_can_be_tried_again() {
    let s = setup().await;
    let card = s.propose(&[], &[]).await;
    s.connect(&card).await;
    let first = s.page().await;
    s.until_server("asked", |server| server.needs_sign_in).await;
    let server = s.server().id;
    s.core.cancel_mcp_sign_in(&server).unwrap();
    s.core
        .review_proposal_server(&card, &server, None)
        .await
        .unwrap();
    let second = s.page().await;
    assert_ne!(first, second);
    come_back(&s.world.sign_in_on(&second)).await;
    s.until_server("connected", |server| server.status == "enabled")
        .await;
}

/// Stop means stop: the connected server waits for the user's next message.
#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_chat_stays_stopped() {
    let s = setup().await;
    s.world.change(|b| b.valid = vec![String::new()]);
    let agent = s.agent().await;
    until(s.core.store(), "the first message", || {
        agent.sent().len() == 1
    })
    .await;
    let chat = s.chat;
    let _ = s.core.stop_chat(&chat.to_string()).await;
    s.agent().await.end_turn();
    until(s.core.store(), "stopped", || {
        let record = s.core.store().read(|c| chats::get(c, chat));
        record.unwrap().unwrap().automation_paused
    })
    .await;
    let card = s.propose(&[], &[]).await;
    s.connect(&card).await;
    s.until_server("connected", |server| server.status == "enabled")
        .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(s.agent().await.sent().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_connects_a_server_the_user_added() {
    let s = setup().await;
    let server = s
        .core
        .add_mcp_server(McpServerInput {
            name: "tracker".into(),
            kind: McpServerKind::Http,
            target: s.world.url(),
            args: vec![],
            settings: vec![],
            runs_locally_only: false,
            all_projects: true,
        })
        .await
        .unwrap();
    let connect = || s.core.connect_mcp_server(&server);
    assert_eq!(connect().await.unwrap(), McpConnection::SignIn);
    come_back(&s.world.sign_in_on(&s.page().await)).await;
    s.sign_in(|sign_in| sign_in.status == McpSignInStatus::SignedIn)
        .await;
    assert_eq!(
        connect().await.unwrap(),
        McpConnection::Connected { tools: 1 }
    );

    s.core.sign_out_of_mcp_server(&server).await.unwrap();
    s.world.change(|b| b.no_metadata = true);
    assert_eq!(
        connect().await.unwrap(),
        McpConnection::NeedsKey { problem: None }
    );
    let refused = s.core.set_mcp_server_key(&server, "example-key".into());
    assert!(refused.await.unwrap_err().to_string().contains("HTTPS"));
    s.world
        .change(|b| b.redirect_mcp = Some("http://127.0.0.1:9/".into()));
    assert!(matches!(
        connect().await.unwrap(),
        McpConnection::Failed { .. }
    ));
}

/// What Settings does is in the activity log (D14), and only a web server
/// connects there: a command runs after its own card.
#[tokio::test(flavor = "multi_thread")]
async fn settings_actions_are_logged() {
    let s = setup().await;
    let add = |name: &str, kind, target: &str| {
        s.core.add_mcp_server(McpServerInput {
            name: name.into(),
            kind,
            target: target.into(),
            args: vec![],
            settings: vec![],
            runs_locally_only: false,
            all_projects: true,
        })
    };
    let server = add("tracker", McpServerKind::Http, UNREACHABLE).await;
    let server = server.unwrap();
    let connected = s.core.connect_mcp_server(&server).await.unwrap();
    assert!(matches!(connected, McpConnection::Failed { .. }));
    assert_eq!(s.log(), ["mcp.connect"]);
    s.core
        .set_mcp_server_key(&server, "example-key".into())
        .await
        .unwrap();
    assert_eq!(s.log(), ["mcp.connect", "mcp.set_key"]);
    let saved = s.secrets.get(server.parse().unwrap(), "Authorization");
    assert_eq!(saved.unwrap().as_str(), "Bearer example-key");
    assert!(!s.on_disk("example-key"));
    let again = s.core.connect_mcp_server(&server).await.unwrap();
    assert_eq!(
        again,
        McpConnection::Failed {
            problem: "The server can't be reached.".into(),
            has_key: true,
        }
    );
    assert!(s.logged().contains("The server can't be reached."));

    let command = add("command", McpServerKind::Stdio, "/usr/bin/touch").await;
    let command = command.unwrap();
    let refused = s.core.connect_mcp_server(&command).await;
    assert!(refused.unwrap_err().to_string().contains("web server"));
    assert_eq!(s.log().len(), 3);
}

/// The card compares the server with what the user approved.
#[tokio::test(flavor = "multi_thread")]
async fn a_key_from_settings_leaves_a_waiting_card_alone() {
    let s = setup().await;
    let card = s.stage("turn", add(UNREACHABLE.into(), vec![])).await;
    s.connect(&card).await;
    s.until_server("tried", |server| server.status == "failed")
        .await;
    let id = s.server().id;
    let refused = s.core.set_mcp_server_key(&id, "example-key".into()).await;
    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains("on its card"), "{refused}");
    let retry = s.core.review_proposal_server(&card, &id, None).await;
    retry.unwrap();
    assert_eq!(s.server().problem.unwrap(), "The server can't be reached.");
}

impl Setup {
    fn list_servers(&self, servers: serde_json::Value) {
        let file = serde_json::json!({ "mcpServers": servers }).to_string();
        std::fs::write(self.dir.path().join("website/.mcp.json"), file).unwrap();
    }

    fn cards(&self) -> Vec<ProposalView> {
        let chat = self.chat;
        let cards = self.core.store().read(|c| proposals::list(c, chat));
        cards.unwrap().into_iter().map(Into::into).collect()
    }

    async fn offered(&self) -> Vec<String> {
        let chat = self.chat.to_string();
        self.core.listed_servers(&chat).await.unwrap()
    }

    async fn answer(&self, review: bool) -> u32 {
        let chat = self.chat.to_string();
        self.core
            .answer_listed_servers(&chat, review)
            .await
            .unwrap()
    }
}

/// A repository's own list is only an offer: nothing runs, connects or is
/// added before the user approved a server's own card.
#[tokio::test(flavor = "multi_thread")]
async fn a_projects_list_is_offered_once_and_adds_nothing_by_itself() {
    let s = setup().await;
    assert!(s.offered().await.is_empty(), "no list");
    s.world.change(|b| b.valid = vec![String::new()]);
    // The device's own temporary folder has a name like a key's.
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let ran = dir.path().join("ran");
    s.list_servers(serde_json::json!({
        "local": {"command": "/usr/bin/touch", "args": [ran]},
        "tracker": {"type": "http", "url": s.world.url()},
    }));
    assert_eq!(s.offered().await, ["local", "tracker"]);
    assert_eq!(s.offered().await.len(), 2, "looking isn't an answer");
    assert!(s.cards().is_empty());

    assert_eq!(s.answer(true).await, 2);
    assert!(s.offered().await.is_empty());
    assert_eq!(s.answer(true).await, 0, "a second click adds no cards");
    let cards = s.cards();
    assert_eq!(cards.len(), 2);
    assert!(cards.iter().all(|card| card.status == "pending"));
    let shown = format!("{cards:?}");
    assert!(shown.contains("/usr/bin/touch"), "{shown}");
    assert!(shown.contains(ran.to_str().unwrap()), "{shown}");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!ran.exists() && s.world.mcp.all().is_empty());
    let servers = s.core.store().read(mcp::list_mcp_servers).unwrap();
    assert!(servers.is_empty());

    // The user's own pick isn't an answer the agent waits for.
    s.first_turn_ends().await;
    let tracker = cards.iter().find(|card| card.changes[0].connect.is_some());
    s.connect(&tracker.unwrap().id).await;
    until(s.core.store(), "connected", || {
        let cards = s.cards();
        let mut servers = cards.iter().flat_map(|card| &card.servers);
        servers.any(|server| server.status == "enabled")
    })
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(s.agent().await.sent().len(), 1);
    let record = s
        .core
        .store()
        .read(mcp::list_mcp_servers)
        .unwrap()
        .remove(0);
    assert!(!record.all_projects, "only this project");
    assert!(!ran.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn not_now_ends_the_offer_and_known_servers_are_left_out() {
    let s = setup().await;
    s.core
        .add_mcp_server(McpServerInput {
            name: "tracker".into(),
            kind: McpServerKind::Http,
            target: UNREACHABLE.into(),
            args: vec![],
            settings: vec![],
            runs_locally_only: false,
            all_projects: true,
        })
        .await
        .unwrap();
    s.list_servers(serde_json::json!({"tracker": {"command": "example-mcp"}}));
    assert!(s.offered().await.is_empty(), "already there");
    s.list_servers(serde_json::json!({"other": {"command": "example-mcp"}}));
    assert_eq!(s.offered().await, ["other"]);
    assert_eq!(s.answer(false).await, 0);
    assert!(s.offered().await.is_empty() && s.cards().is_empty());
}

/// Ten open cards are the most a chat holds: the offer waits until there is
/// room for all its servers.
#[tokio::test(flavor = "multi_thread")]
async fn an_offer_that_finds_no_room_stays() {
    let s = setup().await;
    let mut cards = vec![];
    for n in 0..9 {
        let name = format!("Project {n}");
        let change = ChangeRequest::CreateProject { name };
        cards.push(s.stage(&format!("turn-{n}"), change).await);
    }
    let run = serde_json::json!({"command": "example-mcp"});
    s.list_servers(serde_json::json!({"one": run, "two": run}));
    let chat = s.chat.to_string();
    let refused = s.core.answer_listed_servers(&chat, true).await;
    assert!(refused.unwrap_err().to_string().contains("too many open"));
    assert_eq!(s.offered().await, ["one", "two"]);
    let reject = s.core.decide_proposal(&cards[0], 1, false, vec![]);
    reject.await.unwrap();
    let set = |status| {
        let chat = s.chat;
        s.core
            .store()
            .write(move |ctx| chats::set_status(ctx, chat, status, None))
    };
    set(chats::ChatStatus::Moving).await.unwrap();
    assert!(s.core.answer_listed_servers(&chat, true).await.is_err());
    set(chats::ChatStatus::Idle).await.unwrap();
    assert_eq!(s.offered().await, ["one", "two"], "a chat on the move");
    assert_eq!(s.answer(true).await, 2);
}

/// The offer is for the user's own open chats.
#[tokio::test(flavor = "multi_thread")]
async fn a_workers_or_an_archived_chat_offers_nothing() {
    let s = setup().await;
    s.list_servers(serde_json::json!({"other": {"command": "example-mcp"}}));
    assert_eq!(s.offered().await, ["other"]);
    let chat = s.chat;
    let store = s.core.store();
    let own = store.read(|c| chats::get(c, chat)).unwrap().unwrap();
    let worker: ChatId = uuid::Uuid::from_u128(7).to_string().parse().unwrap();
    let mut new = chats::NewChat::by_user(worker, own.project, own.agent, "Worker");
    new.user_started = false;
    store
        .write(move |ctx| chats::create(ctx, &new))
        .await
        .unwrap();
    let offered = s.core.listed_servers(&worker.to_string()).await;
    assert!(offered.unwrap().is_empty(), "a worker");
    s.first_turn_ends().await;
    let archived = s.core.set_chat_archived(&chat.to_string(), true).await;
    archived.unwrap();
    assert!(s.offered().await.is_empty(), "archived");
}

/// A server for all devices, set up on another one: its key is asked for
/// here, for the header it already has.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_from_another_device_asks_for_its_key() {
    let s = setup().await;
    let header = |name: &str| aitvaras_model::Setting {
        name: name.into(),
        value: aitvaras_model::SettingValue::Secret,
    };
    for (name, headers, saved) in [
        ("keyed", vec!["X-Api-Key"], Some("example-key")),
        ("tokened", vec!["Authorization"], Some("Bearer example-key")),
        ("several", vec!["X-Api-Key", "X-Team-Key"], None),
    ] {
        let definition = aitvaras_model::McpServerDefinition {
            name: name.into(),
            transport: aitvaras_model::McpTransport::Http {
                url: UNREACHABLE.into(),
                headers: headers.iter().map(|name| header(name)).collect(),
            },
            runs_locally_only: false,
        };
        let same = definition.clone();
        let id = s
            .core
            .store()
            .write(move |ctx| ctx.put_mcp_server(None, &definition, true))
            .await
            .unwrap();
        let server = id.to_string();
        let connected = s.core.connect_mcp_server(&server).await.unwrap();
        assert_eq!(
            connected,
            McpConnection::NeedsKey { problem: None },
            "{name}"
        );
        let entered = s.core.set_mcp_server_key(&server, "example-key".into());
        assert_eq!(entered.await.is_ok(), saved.is_some(), "{name}");
        let key = s.secrets.get(id, headers[0]);
        assert_eq!(key.as_ref().map(|key| key.as_str()), saved);
        let record = s.core.store().read(|c| mcp::get_mcp_server(c, id));
        assert_eq!(record.unwrap().unwrap().definition, same, "{name}");
    }
}

/// The first try didn't get as far as learning that there is no sign-in:
/// trying again from the card does.
#[tokio::test(flavor = "multi_thread")]
async fn trying_again_finds_out_that_it_takes_a_key() {
    let s = setup().await;
    s.world
        .change(|b| b.register_status = Some("503 Service Unavailable"));
    let card = s.propose(&[], &[]).await;
    s.connect(&card).await;
    s.sign_in(|sign_in| sign_in.status == McpSignInStatus::Failed)
        .await;
    assert!(s.server().needs_sign_in && s.server().keys.is_empty());
    s.world.change(|b| b.no_metadata = true);
    let _ = s
        .core
        .review_proposal_server(&card, &s.server().id, None)
        .await;
    s.until_server("a key", |server| server.keys == ["Authorization"])
        .await;
}

/// Once a server works without a sign-in, or has a key, nothing asks for one
/// any more.
#[tokio::test(flavor = "multi_thread")]
async fn a_working_server_no_longer_asks_for_a_sign_in() {
    let s = setup().await;
    s.world.change(|b| b.no_metadata = true);
    let card = s.propose(&[], &[]).await;
    s.connect(&card).await;
    s.until_server("a key", |server| !server.keys.is_empty())
        .await;
    s.sign_in(|sign_in| sign_in.status == McpSignInStatus::Failed)
        .await;
    // The in-tree server has no HTTPS for a key, so it stops asking instead.
    s.world.change(|b| b.valid = vec![String::new()]);
    let id = s.server().id;
    s.core
        .review_proposal_server(&card, &id, None)
        .await
        .unwrap();
    assert_eq!(s.server().status, "enabled");
    s.no_sign_ins().await;

    // With a key it counts as soon as the server is tried again.
    let input = McpServerInput {
        name: "keyed".into(),
        kind: McpServerKind::Http,
        target: s.world.url(),
        args: vec![],
        settings: vec![],
        runs_locally_only: false,
        all_projects: true,
    };
    s.world.change(|b| b.valid.clear());
    let server = s.core.add_mcp_server(input).await.unwrap();
    let connected = s.core.connect_mcp_server(&server).await.unwrap();
    assert_eq!(connected, McpConnection::NeedsKey { problem: None });
    let id: uuid::Uuid = server.parse().unwrap();
    let store = s.core.store();
    let definition = aitvaras_model::McpServerDefinition {
        name: "keyed".into(),
        transport: aitvaras_model::McpTransport::Http {
            url: UNREACHABLE.into(),
            headers: vec![aitvaras_model::Setting {
                name: "Authorization".into(),
                value: aitvaras_model::SettingValue::Secret,
            }],
        },
        runs_locally_only: false,
    };
    store
        .write(move |ctx| ctx.put_mcp_server(Some(id), &definition, true))
        .await
        .unwrap();
    s.core
        .set_mcp_server_key(&server, "example-key".into())
        .await
        .unwrap();
    let tried = s.core.connect_mcp_server(&server).await.unwrap();
    assert!(matches!(tried, McpConnection::Failed { .. }), "{tried:?}");
    s.no_sign_ins().await;
}

/// A key never goes out unencrypted, whatever the definition says.
#[tokio::test(flavor = "multi_thread")]
async fn no_key_for_a_plain_server() {
    let s = setup().await;
    let definition = aitvaras_model::McpServerDefinition {
        name: "plain".into(),
        transport: aitvaras_model::McpTransport::Http {
            url: s.world.url(),
            headers: vec![aitvaras_model::Setting {
                name: "X-Api-Key".into(),
                value: aitvaras_model::SettingValue::Secret,
            }],
        },
        runs_locally_only: false,
    };
    let store = s.core.store();
    let id = store
        .write(move |ctx| ctx.put_mcp_server(None, &definition, true))
        .await
        .unwrap();
    let entered = s
        .core
        .set_mcp_server_key(&id.to_string(), "example-key".into())
        .await;
    assert!(entered.unwrap_err().to_string().contains("HTTPS"));
    assert!(s.secrets.get(id, "X-Api-Key").is_none());
}

/// The card of a connected server goes with the server, on this device or
/// on all of them.
#[tokio::test(flavor = "multi_thread")]
async fn a_removed_servers_card_goes() {
    for here in [true, false] {
        let s = setup().await;
        s.world.change(|b| b.valid = vec![String::new()]);
        let mut change = add(s.world.url(), vec![]);
        if let ChangeRequest::AddMcpServer { runs_on, .. } = &mut change
            && !here
        {
            *runs_on = RunsOn::EveryDevice;
        }
        let card = s.stage("turn", change).await;
        s.connect(&card).await;
        s.until_server("connected", |server| server.status == "enabled")
            .await;
        let chat = s.chat;
        let shown = || s.core.store().read(|c| proposals::shown(c, chat)).unwrap();
        assert_eq!(shown().len(), 1);
        let id = s.server().id;
        s.core.delete_mcp_server(&id).await.unwrap();
        assert!(shown().is_empty(), "here: {here}");
    }
}
