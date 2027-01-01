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
        self.stage_all(turn, vec![change]).await.unwrap()
    }

    async fn stage_all(
        &self,
        turn: &str,
        changes: Vec<ChangeRequest>,
    ) -> Result<String, aitvaras_store::StoreError> {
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
            .write(move |ctx| proposals::stage(ctx, chat, project, provenance, changes))
            .await
            .map(|id| id.to_string())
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
    assert_eq!(tools_in(connect().await.unwrap()), 1000);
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
    let past_the_card = |value: &str| {
        s.core
            .replace_mcp_secret(&id, "Authorization", value.to_owned())
    };
    assert!(past_the_card("early-key").await.is_err());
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
    // The card still waits, so only the card replaces its key.
    let refused = past_the_card("other-key").await.unwrap_err().to_string();
    assert!(refused.contains("on its card"), "{refused}");
    let saved = s.secrets.get(server, "Authorization").unwrap();
    assert_eq!(saved.as_str(), "Bearer example-key");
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
    assert_eq!(tools_in(connect().await.unwrap()), 1);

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

/// A server's first key names it for every device, and none of them would
/// sign in any more: the device that gets it asks the server first.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_with_a_sign_in_takes_no_first_key() {
    let s = setup().await;
    let server = s.core.add_mcp_server(web("tracker", &s.world.url())).await;
    let server = server.unwrap();
    let id: uuid::Uuid = server.parse().unwrap();
    let give = || s.core.set_mcp_server_key(&server, "example-key".into());
    let keyless = || {
        let record = aitvaras_store::mcp::get_mcp_server;
        let record = s.core.store().read(|conn| record(conn, id)).unwrap();
        let aitvaras_model::McpTransport::Http { headers, .. } =
            record.unwrap().definition.transport
        else {
            panic!("a web server")
        };
        headers.is_empty() && s.secrets.get(id, "Authorization").is_none()
    };
    // Neither before anybody signed in, nor after.
    let refused = give().await.unwrap_err().to_string();
    assert!(refused.contains("a sign-in in the browser"), "{refused}");
    assert!(keyless());
    assert_eq!(
        s.core.connect_mcp_server(&server).await.unwrap(),
        McpConnection::SignIn
    );
    assert!(give().await.is_err(), "while its page waits");
    come_back(&s.world.sign_in_on(&s.page().await)).await;
    s.sign_in(|sign_in| sign_in.status == McpSignInStatus::SignedIn)
        .await;
    assert!(give().await.is_err());
    assert!(keyless());
    assert_eq!(
        tools_in(s.core.connect_mcp_server(&server).await.unwrap()),
        1
    );
    let sent = s.world.mcp.all();
    assert!(
        sent.iter()
            .all(|request| request.bearer() != Some("example-key"))
    );
    assert!(!s.on_disk("example-key") && !s.logged().contains("example-key"));
}

/// This device, signed in to its server, started again: the secrets stay and
/// what the last run knew doesn't.
async fn after_a_restart(s: &Setup) -> (Arc<Core>, String) {
    let server = s.core.add_mcp_server(web("tracker", &s.world.url())).await;
    let server = server.unwrap();
    s.core.connect_mcp_server(&server).await.unwrap();
    come_back(&s.world.sign_in_on(&s.page().await)).await;
    s.sign_in(|sign_in| sign_in.status == McpSignInStatus::SignedIn)
        .await;
    let copy = s.dir.path().join("copy.sqlite");
    let file = rusqlite::Connection::open(s.dir.path().join("core.sqlite")).unwrap();
    file.execute("VACUUM INTO ?1", [copy.to_str().unwrap()])
        .unwrap();
    let mut config = CoreConfig::new(copy);
    config.home = Some(s.dir.path().to_path_buf());
    config.agents = AgentSource::Custom {
        launcher: Arc::new(FakeLauncher::default()),
        input_ids: SequentialIds::new(),
    };
    config.gateway_helper = Some(GatewayHelper {
        program: "/nonexistent/aitvaras-mcp".into(),
        args: vec![],
    });
    config.mcp_secrets = Some(s.secrets.clone());
    let core = Core::open(config, RecordingNotifier::new()).await.unwrap();
    (core, server)
}

const HAS_SIGN_IN: &str = "has a sign-in in the browser";
const CANT_TELL: &str = "couldn't find out";

/// A saved sign-in counts whatever the server says right now: one that names
/// its sign-in only in a refusal, or that doesn't answer at all.
#[tokio::test(flavor = "multi_thread")]
async fn a_saved_sign_in_stays_when_a_first_key_comes_after_a_restart() {
    for (hidden, down) in [(false, false), (true, false), (false, true)] {
        let s = setup().await;
        s.world.change(|b| b.hidden_metadata = hidden);
        let (core, server) = after_a_restart(&s).await;
        if down {
            let busy = Instead::status("initialize", "503 Service Unavailable");
            s.world.change(|b| b.instead = Some(busy));
        }
        let said = core.set_mcp_server_key(&server, "example-key".into()).await;
        let said = said.unwrap_err().to_string();
        assert!(said.contains(HAS_SIGN_IN), "{hidden} {down}: {said}");
    }
}

/// A page that isn't the server's (maintenance, a tunnel that is offline) says
/// nothing about it; a refusal without a key does, whatever else the site
/// answers.
async fn a_first_key_by_the_servers_own_words() {
    use aitvaras_testkit::tracker::{Request, Response, Site};
    let page = |status: &'static str| Response {
        headers: vec![("Content-Type", "text/html".into())],
        body: "<h1>Back soon</h1>".into(),
        ..Response::empty(status)
    };
    // What `/mcp` answers, what every other path does, whether the refusal
    // names where the sign-in is, and what comes of a key.
    for (status, other, names, expected) in [
        ("200 OK", "200 OK", false, CANT_TELL),
        ("404 Not Found", "404 Not Found", false, CANT_TELL),
        ("401 Unauthorized", "200 OK", true, CANT_TELL),
        ("401 Unauthorized", "404 Not Found", true, CANT_TELL),
        ("401 Unauthorized", "200 OK", false, "HTTPS"),
        ("401 Unauthorized", "404 Not Found", false, "HTTPS"),
        ("403 Forbidden", "404 Not Found", false, "HTTPS"),
    ] {
        let site = Site::start(move |address| {
            let named = format!("Bearer resource_metadata=\"http://{address}/sign-in\"");
            Arc::new(move |request: &Request| match request.path.as_str() {
                "/mcp" if names => page(status).with("WWW-Authenticate", named.clone()),
                "/mcp" => page(status),
                _ => page(other),
            })
        })
        .await;
        let s = setup().await;
        let address = format!("http://{}/mcp", site.address);
        let server = s.core.add_mcp_server(web("tracker", &address)).await;
        let server = server.unwrap();
        for tried in [false, true] {
            if tried {
                s.core.connect_mcp_server(&server).await.unwrap();
            }
            let given = s.core.set_mcp_server_key(&server, "example-key".into());
            let said = given.await.unwrap_err().to_string();
            let case = format!("{status}, {other}, names it {names}, tried {tried}");
            assert!(said.contains(expected), "{case}: {said}");
        }
    }
    // Connect found none, but the server names one again.
    let s = setup().await;
    s.world.change(|b| b.no_metadata = true);
    let server = s.core.add_mcp_server(web("tracker", &s.world.url())).await;
    let server = server.unwrap();
    s.core.connect_mcp_server(&server).await.unwrap();
    s.world.change(|b| b.no_metadata = false);
    let given = s.core.set_mcp_server_key(&server, "example-key".into());
    let said = given.await.unwrap_err().to_string();
    assert!(said.contains(HAS_SIGN_IN), "{said}");
}

/// Only a server that clearly has no sign-in takes a first key. Here the key
/// then ends at the rule for servers without encryption.
#[tokio::test(flavor = "multi_thread")]
async fn a_first_key_needs_a_clear_answer() {
    type Change = fn(&mut aitvaras_testkit::tracker::Behaviour);
    let cases: [(&str, Change, &str); 7] = [
        (
            "lists for anyone, but calls want a sign-in",
            |b| {
                b.valid = vec![String::new()];
                b.calls_need_sign_in = true;
            },
            HAS_SIGN_IN,
        ),
        ("hidden", |b| b.hidden_metadata = true, HAS_SIGN_IN),
        (
            "down",
            |b| {
                b.no_metadata = true;
                b.valid = vec![String::new()];
                b.instead = Some(Instead::status("initialize", "503 Service Unavailable"));
            },
            CANT_TELL,
        ),
        (
            "its sign-in service is down",
            |b| b.services = Some(vec!["http://127.0.0.1:9".into()]),
            CANT_TELL,
        ),
        ("only a key", |b| b.no_metadata = true, "HTTPS"),
        (
            "open to anyone",
            |b| {
                b.no_metadata = true;
                b.valid = vec![String::new()];
            },
            "HTTPS",
        ),
        (
            "a sign-in this app can't register for",
            |b| b.metadata = serde_json::json!({ "registration_endpoint": null }),
            "HTTPS",
        ),
    ];
    for (name, change, expected) in cases {
        let s = setup().await;
        s.world.change(change);
        let server = s.core.add_mcp_server(web("tracker", &s.world.url())).await;
        let given = s
            .core
            .set_mcp_server_key(&server.unwrap(), "example-key".into())
            .await;
        let said = given.unwrap_err().to_string();
        assert!(said.contains(expected), "{name}: {said}");
    }
    a_first_key_by_the_servers_own_words().await;
    // A sign-in tried in vain says more than the server does, but only about
    // the address it was tried at.
    let s = setup().await;
    s.world
        .change(|b| b.register_status = Some("403 Forbidden"));
    let server = s.core.add_mcp_server(web("tracker", &s.world.url())).await;
    let server = server.unwrap();
    let tried = s.core.connect_mcp_server(&server).await.unwrap();
    assert_eq!(tried, McpConnection::NeedsKey { problem: None });
    for (address, expected) in [
        (s.world.url(), "HTTPS"),
        (format!("{}?v=2", s.world.url()), HAS_SIGN_IN),
    ] {
        let same = s.core.set_mcp_server_address(&server, address).await;
        assert_eq!(same.unwrap(), server);
        let given = s.core.set_mcp_server_key(&server, "example-key".into());
        let said = given.await.unwrap_err().to_string();
        assert!(said.contains(expected), "{said}");
    }
    let server = s.core.add_mcp_server(web("gone", UNREACHABLE)).await;
    let given = s
        .core
        .set_mcp_server_key(&server.unwrap(), "example-key".into())
        .await;
    assert!(given.unwrap_err().to_string().contains(CANT_TELL));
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
    let server = s.core.add_mcp_server(keyed("tracker", UNREACHABLE)).await;
    let server = server.unwrap();
    let connected = s.core.connect_mcp_server(&server).await.unwrap();
    assert_eq!(connected, McpConnection::NeedsKey { problem: None });
    assert_eq!(s.log(), ["mcp.add", "mcp.connect"]);
    s.core
        .set_mcp_server_key(&server, "example-key".into())
        .await
        .unwrap();
    assert_eq!(s.log(), ["mcp.add", "mcp.connect", "mcp.set_key"]);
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
    assert_eq!(s.log().len(), 5);

    let general = aitvaras_model::ProjectId::GENERAL.to_string();
    let switched = s.core.set_mcp_server_on(&server, &general, false).await;
    switched.unwrap();
    s.core.delete_mcp_server(&server).await.unwrap();
    assert_eq!(s.log()[5..], ["mcp.switch", "mcp.remove"]);
    assert!(s.core.delete_mcp_server(&server).await.is_err());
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
    // Nor can its page change it past the card.
    let elsewhere = "https://127.0.0.2:9/mcp".to_owned();
    let mark = ToolMarkKind::Read;
    for refused in [
        s.core
            .set_mcp_server_address(&id, elsewhere)
            .await
            .map(drop),
        s.core
            .set_mcp_tool_mark(&id, "find", mark, "1".into())
            .await,
    ] {
        let refused = refused.unwrap_err().to_string();
        assert!(refused.contains("on its card"), "{refused}");
    }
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

/// A command's change, with `script` as its program.
fn command(s: &Setup, script: &str) -> ChangeRequest {
    let path = s.dir.path().join("server.sh");
    std::fs::write(&path, script).unwrap();
    let mut change = add(String::new(), vec![]);
    if let ChangeRequest::AddMcpServer { transport, .. } = &mut change {
        *transport = Transport::Stdio {
            command: "/bin/sh".into(),
            args: vec![path.to_string_lossy().into()],
            environment: vec![field("EXAMPLE_KEY", None)],
        };
    }
    change
}

/// Nothing is left of a declined server, and the agent can't bring it back.
async fn is_gone(s: &Setup, card: &str, server: &str) {
    let chat = s.chat;
    let store = s.core.store();
    assert_eq!(s.card().status, "rejected");
    assert!(s.card().servers.is_empty());
    assert!(
        s.card().changes[0].after.starts_with("Not added"),
        "{:?}",
        s.card().changes
    );
    assert!(
        store
            .read(|c| proposals::shown(c, chat))
            .unwrap()
            .is_empty()
    );
    assert!(!store.read(|c| proposals::needs_user(c, chat)).unwrap());
    let id = server.parse().unwrap();
    assert!(
        store
            .read(|c| mcp::get_mcp_server(c, id))
            .unwrap()
            .is_none()
    );
    for name in ["Authorization", "EXAMPLE_KEY", "oauth:session"] {
        let kept = s.secrets.get(id, name);
        assert!(kept.is_none_or(|kept| kept.is_empty()), "{name}");
    }
    s.no_sign_ins().await;
    assert!(
        s.logged()
            .contains("Remove the unfinished MCP server tracker")
    );

    // Twice is the same as once, and nothing else works on it any more.
    s.core.decline_proposal_server(card, server).await.unwrap();
    assert_eq!(s.logged().matches("Remove the unfinished").count(), 1);
    let late = s.core.enter_server_key(card, server, key("late-key")).await;
    assert!(late.is_err());
    let _ = s.core.review_proposal_server(card, server, None).await;
    let on = s.core.review_proposal_server(card, server, Some(vec![]));
    assert!(on.await.is_err());
    assert_eq!(s.card().status, "rejected");
    assert!(
        s.secrets
            .get(id, "Authorization")
            .is_none_or(|kept| kept.is_empty())
    );
}

/// The user can say no at every step after the first yes. What was there
/// before stays.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_can_be_declined_at_every_step() {
    for step in ["sign-in", "key", "saved key", "failed", "command"] {
        let s = setup().await;
        let definition = aitvaras_model::McpServerDefinition {
            name: "other".into(),
            transport: aitvaras_model::McpTransport::Http {
                url: UNREACHABLE.into(),
                headers: vec![aitvaras_model::Setting {
                    name: "Authorization".into(),
                    value: aitvaras_model::SettingValue::Secret,
                }],
            },
            runs_locally_only: false,
        };
        let other = s
            .core
            .store()
            .write(move |ctx| ctx.put_mcp_server(None, &definition, true))
            .await
            .unwrap();
        s.secrets.save(other, "Authorization", "other-key").unwrap();

        let card = match step {
            "sign-in" => {
                let card = s.propose(&[], &[]).await;
                s.connect(&card).await;
                s.page().await;
                s.until_server(step, |server| server.needs_sign_in).await;
                card
            }
            "key" | "saved key" => {
                let card = s.stage("turn", add(UNREACHABLE.into(), vec![])).await;
                s.connect(&card).await;
                s.until_server(step, |server| server.status == "failed")
                    .await;
                s.fails(&card, ConnectProblem::KeyMissing).await;
                if step == "saved key" {
                    let id = s.server().id;
                    let entered = s.core.enter_server_key(&card, &id, key("example-key"));
                    entered.await.unwrap();
                    assert!(s.server().has_key);
                    let kept = s.secrets.get(id.parse().unwrap(), "Authorization");
                    assert!(kept.is_some_and(|kept| !kept.is_empty()));
                }
                card
            }
            "failed" => {
                let card = s.stage("turn", add(UNREACHABLE.into(), vec![])).await;
                s.connect(&card).await;
                s.until_server(step, |server| server.status == "failed")
                    .await;
                card
            }
            _ => {
                let card = s.stage("turn", command(&s, COMMAND)).await;
                let mut value = key("example-key");
                value[0].field = "EXAMPLE_KEY".into();
                s.core.decide_proposal(&card, 1, true, value).await.unwrap();
                s.until_server(step, |server| server.status == "ready")
                    .await;
                let id = s.server().id.parse().unwrap();
                assert!(s.secrets.get(id, "EXAMPLE_KEY").is_some());
                card
            }
        };
        let server = s.server().id;
        s.core
            .decline_proposal_server(&card, &server)
            .await
            .unwrap();
        is_gone(&s, &card, &server).await;

        let store = s.core.store();
        let left = store.read(mcp::list_mcp_servers).unwrap();
        assert_eq!(left.len(), 1, "{step}");
        let kept = s.secrets.get(other, "Authorization").unwrap();
        assert_eq!(kept.as_str(), "other-key", "{step}");
        assert_eq!(s.agent().await.sent().len(), 1, "no note to the agent");
    }
}

/// The browser comes back after the user declined, or just before: nothing
/// is signed in, and nothing connects.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_after_declining_changes_nothing() {
    for during in [false, true] {
        let s = setup().await;
        s.world
            .change(|b| b.token_delay = Duration::from_millis(500));
        let card = s.propose(&[], &[]).await;
        s.connect(&card).await;
        let page = s.page().await;
        s.until_server("asked", |server| server.needs_sign_in).await;
        let server = s.server().id;
        let callback = s.world.sign_in_on(&page);
        let request = async {
            let port = callback.port().unwrap();
            let Ok(mut stream) = tokio::net::TcpStream::connect(("127.0.0.1", port)).await else {
                return;
            };
            let text = format!(
                "GET {}?{} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n",
                callback.path(),
                callback.query().unwrap(),
            );
            let _ = tokio::io::AsyncWriteExt::write_all(&mut stream, text.as_bytes()).await;
            let mut page = String::new();
            let _ = tokio::io::AsyncReadExt::read_to_string(&mut stream, &mut page).await;
        };
        if during {
            let decline = async {
                tokio::time::sleep(Duration::from_millis(200)).await;
                s.core.decline_proposal_server(&card, &server).await
            };
            tokio::join!(request, decline).1.unwrap();
        } else {
            s.core
                .decline_proposal_server(&card, &server)
                .await
                .unwrap();
            request.await;
        }
        tokio::time::sleep(Duration::from_millis(800)).await;
        is_gone(&s, &card, &server).await;
        assert_eq!(s.agent().await.sent().len(), 1, "no note to the agent");
    }
}

/// Declining ends a check that runs, with the program it started.
#[tokio::test(flavor = "multi_thread")]
async fn declining_ends_a_running_check() {
    // A web server that doesn't answer.
    let s = setup().await;
    s.world.change(|b| {
        b.valid = vec![String::new()];
        b.instead = Some(Instead {
            delay: Duration::from_secs(20),
            ..Instead::status("tools/list", "200 OK")
        });
    });
    let card = s.propose(&[], &[]).await;
    s.connect(&card).await;
    let server = s.server().id;
    let started = std::time::Instant::now();
    let again = s.core.review_proposal_server(&card, &server, None);
    let decline = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        s.core.decline_proposal_server(&card, &server).await
    };
    let (again, declined) = tokio::join!(again, decline);
    declined.unwrap();
    again.expect("the check just ends");
    assert!(started.elapsed() < Duration::from_secs(10));
    is_gone(&s, &card, &server).await;

    // A program that never answers. It ends by itself after a while.
    let s = setup().await;
    let pid = s.dir.path().join("pid");
    let script = format!("echo $$ > '{}'\nexec sleep 30\n", pid.display());
    let card = s.stage("turn", command(&s, &script)).await;
    let mut value = key("example-key");
    value[0].field = "EXAMPLE_KEY".into();
    s.core.decide_proposal(&card, 1, true, value).await.unwrap();
    let running = || {
        let Ok(pid) = std::fs::read_to_string(&pid) else {
            return false;
        };
        !pid.trim().is_empty()
            && std::process::Command::new("/bin/kill")
                .args(["-0", pid.trim()])
                .output()
                .unwrap()
                .status
                .success()
    };
    until(s.core.store(), "it runs", running).await;
    let server = s.server().id;
    s.core
        .decline_proposal_server(&card, &server)
        .await
        .unwrap();
    until(s.core.store(), "it ended", || !running()).await;
    is_gone(&s, &card, &server).await;
}

/// A connected server stays, whoever is faster.
#[tokio::test(flavor = "multi_thread")]
async fn a_connected_server_cant_be_declined() {
    let s = setup().await;
    s.world.change(|b| b.valid = vec![String::new()]);
    let card = s.propose(&[], &[]).await;
    s.connect(&card).await;
    s.until_server("connected", |server| server.status == "enabled")
        .await;
    let server = s.server().id;
    let error = s.core.decline_proposal_server(&card, &server).await;
    assert!(error.unwrap_err().to_string().contains("Settings"));
    assert_eq!(s.server().status, "enabled");
    let servers = s.core.store().read(mcp::list_mcp_servers).unwrap();
    assert_eq!(servers.len(), 1);
}

/// Each server of a card is declined alone; the other changes stay.
#[tokio::test(flavor = "multi_thread")]
async fn only_the_declined_server_of_a_card_goes() {
    let s = setup().await;
    s.world.change(|b| b.valid = vec![String::new()]);
    let mut second = add(UNREACHABLE.into(), vec![]);
    if let ChangeRequest::AddMcpServer { name, .. } = &mut second {
        *name = "second".into();
    }
    let changes = vec![
        ChangeRequest::Setting {
            setting: "appearance.mode".into(),
            value: serde_json::json!("dark"),
            project: None,
        },
        add(s.world.url(), vec![]),
        second,
    ];
    let card = s.stage_all("turn", changes).await.unwrap();
    s.connect(&card).await;
    let of = |name: &str| s.card().servers.into_iter().find(|on| on.name == name);
    until(s.core.store(), "both tried", || {
        of("tracker").is_some_and(|on| on.status == "enabled")
            && of("second").is_some_and(|on| on.status == "failed")
    })
    .await;
    let second = of("second").unwrap().id;
    s.core
        .decline_proposal_server(&card, &second)
        .await
        .unwrap();
    let view = s.card();
    assert_eq!(view.status, "approved");
    assert_eq!(view.servers.len(), 1);
    assert_eq!(view.servers[0].status, "enabled");
    assert_eq!(view.changes[0].after, "dark");
    assert!(!view.changes[1].after.starts_with("Not added"));
    assert!(view.changes[2].after.starts_with("Not added"));
    let servers = s.core.store().read(mcp::list_mcp_servers).unwrap();
    assert_eq!(servers.len(), 1);

    // With something else in it, the same again would bring the declined one
    // back, too.
    let project = s.core.create_project("Example").await.unwrap().id;
    let folder = s.dir.path().join("example");
    std::fs::create_dir(&folder).unwrap();
    let folder = Some(folder.to_string_lossy().into());
    s.core.set_project_folder(&project, folder).await.unwrap();
    let project = project.parse().unwrap();
    let start = ChangeRequest::StartChat {
        project,
        message: "Look at the tracker.".into(),
    };
    let mut changes = vec![start, add("https://mcp.example.com/mcp".into(), vec![])];
    if let ChangeRequest::AddMcpServer { name, .. } = &mut changes[1] {
        *name = "third".into();
    }
    let card = s.stage_all("second", changes.clone()).await.unwrap();
    let id = card.parse().unwrap();
    let proposal = || s.core.store().read(|c| proposals::get(c, id));
    let store = s.core.store();
    store
        .write(move |ctx| proposals::decide(ctx, id, 1, true, &|_, _, _| Ok(())).map(drop))
        .await
        .unwrap();
    let third = proposal().unwrap().unwrap().servers[0].id;
    s.core
        .decline_proposal_server(&card, &third.to_string())
        .await
        .unwrap();
    let again = s.stage_all("later", changes).await.unwrap_err();
    assert!(again.to_string().contains("turned this"), "{again}");

    // The rest of the first card is there already, such as a new project, so
    // the declined server comes back alone, and only once it is allowed.
    let mut changes = vec![
        ChangeRequest::CreateProject {
            name: "Garden".into(),
        },
        add("https://mcp.example.com/mcp".into(), vec![]),
    ];
    if let ChangeRequest::AddMcpServer { name, .. } = &mut changes[1] {
        *name = "fourth".into();
    }
    let card = s.stage_all("third", changes.clone()).await.unwrap();
    let id = card.parse().unwrap();
    store
        .write(move |ctx| proposals::decide(ctx, id, 1, true, &|_, _, _| Ok(())).map(drop))
        .await
        .unwrap();
    let proposal = || store.read(|c| proposals::get(c, id)).unwrap().unwrap();
    let fourth = proposal().servers[0].id.to_string();
    s.core
        .decline_proposal_server(&card, &fourth)
        .await
        .unwrap();
    let alone = vec![changes[1].clone()];
    for (turn, changes) in [("all", &changes), ("alone", &alone)] {
        let again = s.stage_all(turn, changes.clone()).await.unwrap_err();
        assert!(again.to_string().contains("turned this"), "{again}");
    }
    let revision = proposal().revision;
    store
        .write(move |ctx| proposals::allow_again(ctx, id, revision))
        .await
        .unwrap();
    let again = s.stage_all("allowed all", changes).await.unwrap_err();
    assert!(again.to_string().contains("already exists"), "{again}");
    s.stage_all("allowed alone", alone).await.unwrap();
    assert!(proposal().repeated);
}

/// However its card ended and whether it names a field for a key, a declined
/// server isn't proposed again on its own.
#[tokio::test(flavor = "multi_thread")]
async fn a_declined_server_stays_declined_on_its_own() {
    let s = setup().await;
    let store = s.core.store();
    let server = |name: &str, headers: Vec<Field>| {
        let mut request = add("https://mcp.example.com/mcp".into(), headers);
        if let ChangeRequest::AddMcpServer { name: own, .. } = &mut request {
            *own = name.into();
        }
        request
    };
    let secret = || {
        vec![Field {
            name: "Authorization".into(),
            public_value: None,
        }]
    };
    let both = vec![server("first", secret()), server("second", vec![])];
    let card = s.stage_all("both", both).await.unwrap();
    let id = card.parse().unwrap();
    store
        .write(move |ctx| proposals::decide(ctx, id, 1, true, &|_, _, _| Ok(())).map(drop))
        .await
        .unwrap();
    let proposal = || store.read(|c| proposals::get(c, id)).unwrap().unwrap();
    for (at, name) in ["first", "second"].into_iter().enumerate() {
        let review = proposal().servers[at].id.to_string();
        s.core
            .decline_proposal_server(&card, &review)
            .await
            .unwrap();
        for (turn, headers) in [("key", secret()), ("plain", vec![])] {
            let again = s
                .stage_all(&format!("{name} {turn}"), vec![server("first", headers)])
                .await
                .unwrap_err();
            assert!(again.to_string().contains("turned this"), "{again}");
        }
    }
    assert_eq!(proposal().status, proposals::Status::Rejected);
    let other = vec![server("other", vec![])];
    s.stage_all("another one", other).await.unwrap();
}

/// After a restart the card is still there and can be declined. The key goes
/// once the closed secret store opens.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_can_be_declined_after_a_restart_with_the_keys_still_closed() {
    #[derive(Debug)]
    struct Closed(Arc<dyn McpSecrets>, std::sync::atomic::AtomicBool);
    impl Closed {
        fn closed(&self) -> bool {
            self.1.load(std::sync::atomic::Ordering::SeqCst)
        }
    }
    impl McpSecrets for Closed {
        fn get(&self, server: uuid::Uuid, name: &str) -> Option<zeroize::Zeroizing<String>> {
            (!self.closed()).then(|| self.0.get(server, name)).flatten()
        }
        fn save(
            &self,
            server: uuid::Uuid,
            name: &str,
            value: &str,
        ) -> Result<(), aitvaras_tools::SecretWriteError> {
            if self.closed() {
                return Err(aitvaras_tools::SecretWriteError);
            }
            self.0.save(server, name, value)
        }
        fn locked(&self) -> bool {
            self.closed()
        }
    }

    let s = setup().await;
    let card = s.stage("turn", add(UNREACHABLE.into(), vec![])).await;
    s.connect(&card).await;
    s.until_server("tried", |server| server.status == "failed")
        .await;
    s.fails(&card, ConnectProblem::KeyMissing).await;
    let server = s.server().id;
    let entered = s.core.enter_server_key(&card, &server, key("example-key"));
    entered.await.unwrap();

    let (chat, dir, secrets) = (s.chat, s.dir, s.secrets.clone());
    drop(s.core);
    let closed = Arc::new(Closed(
        secrets.clone(),
        std::sync::atomic::AtomicBool::new(true),
    ));
    let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
    config.home = Some(dir.path().to_path_buf());
    config.agents = AgentSource::Custom {
        launcher: Arc::new(FakeLauncher::default()),
        input_ids: SequentialIds::new(),
    };
    config.gateway_helper = Some(GatewayHelper {
        program: "/nonexistent/aitvaras-mcp".into(),
        args: vec![],
    });
    config.mcp_secrets = Some(closed.clone());
    let core = Core::open(config, RecordingNotifier::new()).await.unwrap();
    let shown = || core.store().read(|c| proposals::shown(c, chat)).unwrap();
    assert_eq!(shown().len(), 1);
    core.decline_proposal_server(&card, &server).await.unwrap();
    assert!(shown().is_empty());
    let id = server.parse().unwrap();
    let kept = || secrets.get(id, "Authorization").unwrap();
    assert_eq!(kept().as_str(), "Bearer example-key");
    closed.1.store(false, std::sync::atomic::Ordering::SeqCst);
    until(core.store(), "the key goes", || kept().is_empty()).await;
}

/// Of two keys, one is saved and the other isn't: no key stays behind.
#[tokio::test(flavor = "multi_thread")]
async fn a_key_saved_before_another_one_failed_goes_too() {
    let s = setup().await;
    let headers = vec![field("X-A-Key", None), field("X-B-Key", None)];
    let card = s.stage("turn", add(UNREACHABLE.into(), headers)).await;
    s.connect(&card).await;
    s.until_server("tried", |server| server.status == "failed")
        .await;
    s.fails(&card, ConnectProblem::KeyMissing).await;
    let server = s.server().id;
    let id = server.parse().unwrap();
    let keys = [("X-A-Key", "first-key"), ("X-B-Key", "second\nkey")].map(|(name, value)| {
        ProposalCredential {
            server: "tracker".into(),
            field: name.into(),
            value: value.into(),
        }
    });
    let entered = s.core.enter_server_key(&card, &server, keys.to_vec());
    assert!(entered.await.is_err());
    assert!(s.secrets.get(id, "X-A-Key").is_none());
    // As if the secret store had refused the second one.
    s.secrets.save(id, "X-A-Key", "first-key").unwrap();
    s.core
        .decline_proposal_server(&card, &server)
        .await
        .unwrap();
    assert!(s.secrets.get(id, "X-A-Key").unwrap().is_empty());
}

/// How many tools a connection that worked found.
fn tools_in(connection: McpConnection) -> usize {
    match connection {
        McpConnection::Connected { tools } => tools.len(),
        other => panic!("{other:?}"),
    }
}

/// One whose key has a name already, but no value on this device.
fn keyed(name: &str, target: &str) -> McpServerInput {
    let key = aitvaras_viewmodels::McpSettingInput {
        name: "Authorization".into(),
        value: None,
    };
    McpServerInput {
        settings: vec![key],
        ..web(name, target)
    }
}

fn web(name: &str, target: &str) -> McpServerInput {
    McpServerInput {
        name: name.into(),
        kind: McpServerKind::Http,
        target: target.into(),
        args: vec![],
        settings: vec![],
        runs_locally_only: false,
        all_projects: true,
    }
}

/// Attack: a server that only this device has keeps its ID with its key, so
/// it can't go to another host. It came through a card, so a tool the user
/// hasn't marked in this version counts as critical.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_of_this_device_stays_on_its_host() {
    let s = setup().await;
    s.world.change(|b| b.valid = vec![String::new()]);
    let card = s.propose(&[], &[]).await;
    s.connect(&card).await;
    s.until_server("connected", |server| server.status == "enabled")
        .await;
    let id = s.server().id;
    let elsewhere = World::start().await;
    let refused = s.core.set_mcp_server_address(&id, elsewhere.url()).await;
    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains("only on this device"), "{refused}");
    let connected = s.core.connect_mcp_server(&id).await.unwrap();
    let McpConnection::Connected { tools } = connected else {
        panic!("{connected:?}");
    };
    assert!(elsewhere.mcp.all().is_empty());
    s.core
        .set_mcp_tool_mark(&id, &tools[0].tool, ToolMarkKind::Read, "older".into())
        .await
        .unwrap();
    let connected = s.core.connect_mcp_server(&id).await.unwrap();
    let McpConnection::Connected { tools } = connected else {
        panic!("{connected:?}");
    };
    assert_eq!(tools[0].mark, ToolMarkKind::Critical);
    assert!(tools[0].changed);
    let same = format!("{}?v=2", s.world.url());
    assert_eq!(s.core.set_mcp_server_address(&id, same).await.unwrap(), id);
}

/// A server's page: what is changed there is in the activity log, a new key
/// takes the old one's place, and no key is shown or logged.
#[tokio::test(flavor = "multi_thread")]
async fn a_servers_page_changes_it_and_keeps_its_key() {
    let s = setup().await;
    let id = s.core.add_mcp_server(keyed("tracker", UNREACHABLE)).await;
    let id = id.unwrap();
    let key = |id: &str| s.secrets.get(id.parse().unwrap(), "Authorization");
    s.core
        .set_mcp_server_key(&id, "first-key".into())
        .await
        .unwrap();
    let same = s
        .core
        .set_mcp_server_address(&id, "https://127.0.0.1:9/v2".into())
        .await
        .unwrap();
    assert_eq!(same, id);
    assert_eq!(key(&id).unwrap().as_str(), "Bearer first-key");

    let replace = |setting: &str, value: &str| {
        let (setting, value) = (setting.to_owned(), value.to_owned());
        let (core, id) = (s.core.clone(), id.clone());
        async move { core.replace_mcp_secret(&id, &setting, value).await }
    };
    replace("Authorization", "second-key").await.unwrap();
    assert_eq!(key(&id).unwrap().as_str(), "Bearer second-key");
    assert!(replace("Authorization", " ").await.is_err());
    assert!(replace("X-Other", "third-key").await.is_err());
    assert_eq!(key(&id).unwrap().as_str(), "Bearer second-key");

    // Attack: the key never follows the server to another host.
    let other = s
        .core
        .set_mcp_server_address(&id, "https://127.0.0.2:9/mcp".into())
        .await
        .unwrap();
    assert_ne!(other, id);
    assert!(key(&other).is_none());
    until(s.core.store(), "the old key is gone", || {
        key(&id).is_none_or(|key| key.is_empty())
    })
    .await;
    assert_eq!(
        s.core.connect_mcp_server(&other).await.unwrap(),
        McpConnection::NeedsKey { problem: None }
    );
    let log = s.log();
    assert_eq!(
        log.iter().filter(|tool| *tool == "mcp.set_address").count(),
        2
    );
    assert!(log.iter().any(|tool| tool == "mcp.set_key"));
    for key in ["first-key", "second-key", "third-key"] {
        assert!(!s.on_disk(key) && !s.logged().contains(key), "{key}");
    }
}

/// Attack: the token of a browser sign-in stays with the host it is for.
#[tokio::test(flavor = "multi_thread")]
async fn a_sign_in_never_follows_a_server_to_another_host() {
    let s = setup().await;
    let id = s.core.add_mcp_server(web("tracker", &s.world.url())).await;
    let id = id.unwrap();
    s.core.connect_mcp_server(&id).await.unwrap();
    come_back(&s.world.sign_in_on(&s.page().await)).await;
    s.sign_in(|sign_in| sign_in.status == McpSignInStatus::SignedIn)
        .await;
    let elsewhere = World::start().await;
    elsewhere.change(|b| b.valid = vec![String::new()]);
    let other = s
        .core
        .set_mcp_server_address(&id, elsewhere.url())
        .await
        .unwrap();
    let connected = s.core.connect_mcp_server(&other).await.unwrap();
    assert!(matches!(connected, McpConnection::Connected { .. }));
    let seen = elsewhere.mcp.all();
    assert!(!seen.is_empty());
    assert!(seen.iter().all(|request| request.bearer().is_none()));
}

/// The page shows what applies to a call. The user's mark counts for the
/// tool they saw, and critical also for a later version of it.
#[tokio::test(flavor = "multi_thread")]
async fn a_tools_mark_is_for_the_version_the_user_saw() {
    let s = setup().await;
    s.world.change(|b| b.valid = vec![String::new()]);
    let id = s.core.add_mcp_server(web("tracker", &s.world.url())).await;
    let id = id.unwrap();
    let tool = async || {
        let connected = s.core.connect_mcp_server(&id).await.unwrap();
        let McpConnection::Connected { mut tools } = connected else {
            panic!("{connected:?}");
        };
        tools.remove(0)
    };
    let before = tool().await;
    assert!(!before.changed);
    let mark = |mark, definition: &str| {
        s.core
            .set_mcp_tool_mark(&id, &before.tool, mark, definition.to_owned())
    };
    mark(ToolMarkKind::Read, &before.definition).await.unwrap();
    let now = tool().await;
    assert_eq!((now.mark, now.changed), (ToolMarkKind::Read, false));
    // The server changed the tool since.
    mark(ToolMarkKind::Read, "older").await.unwrap();
    let now = tool().await;
    assert_ne!(now.mark, ToolMarkKind::Read);
    assert!(now.changed);
    mark(ToolMarkKind::Critical, "older").await.unwrap();
    let now = tool().await;
    assert_eq!((now.mark, now.changed), (ToolMarkKind::Critical, true));
    assert_eq!(s.log().iter().filter(|t| *t == "mcp.set_mark").count(), 3);
}
