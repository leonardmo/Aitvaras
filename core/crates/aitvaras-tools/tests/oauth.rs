//! Signing in to an HTTP server in the browser, end to end: a fake MCP
//! server and a fake sign-in service on this device, the real gateway
//! between them and an agent, and the test in the browser's place.
//!
//! Every attack here is one a server, a sign-in service, a web page or
//! another program on the device could try.

#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aitvaras_agents::launch::{LaunchSpec, Profile};
use aitvaras_model::{
    ApprovalScope, ConnectProblem, McpServerDefinition, McpTransport, Mode, ProjectId, Setting,
    SettingValue,
};
use aitvaras_policy::{Engine, ToolRegistry};
use aitvaras_store::mcp::{McpServerRecord, get_mcp_server};
use aitvaras_store::{Store, StoreConfig, approvals};
use aitvaras_testkit::tracker::{Instead, Response, Site, World};
use aitvaras_testkit::{ManualClock, RecordingNotifier, SequentialIds};
use aitvaras_tools::socket::HANDSHAKE;
use aitvaras_tools::{
    CallState, Gateway, LaunchContext, LaunchRegistration, McpSecrets, SecretWriteError,
    SignInError, SignInState, Timeouts,
};
use reqwest::Url;
use rmcp::model::{CallToolRequestParams, CallToolResult};
use rmcp::service::RunningService;
use rmcp::{RoleClient, ServiceExt};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::watch;
use uuid::Uuid;
use zeroize::Zeroizing;

// ---- The gateway ----------------------------------------------------------

/// A secret store that also saves, as the apps' do, and can be closed.
#[derive(Default)]
struct Keys {
    values: Mutex<HashMap<(Uuid, String), String>>,
    closed: Mutex<bool>,
    broken: Mutex<bool>,
    refused: Mutex<usize>,
}

impl std::fmt::Debug for Keys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Keys")
    }
}

impl Keys {
    fn everything(&self) -> String {
        format!("{:?}", self.values.lock().unwrap())
    }
}

impl McpSecrets for Keys {
    fn get(&self, server: Uuid, setting: &str) -> Option<Zeroizing<String>> {
        if self.locked() {
            return None;
        }
        self.values
            .lock()
            .unwrap()
            .get(&(server, setting.to_owned()))
            .cloned()
            .map(Zeroizing::new)
    }

    fn save(&self, server: Uuid, setting: &str, value: &str) -> Result<(), SecretWriteError> {
        if self.locked() || *self.broken.lock().unwrap() {
            *self.refused.lock().unwrap() += 1;
            return Err(SecretWriteError);
        }
        self.values
            .lock()
            .unwrap()
            .insert((server, setting.to_owned()), value.to_owned());
        Ok(())
    }

    fn locked(&self) -> bool {
        *self.closed.lock().unwrap()
    }
}

struct Setup {
    gateway: Gateway,
    store: Store,
    engine: Arc<Engine>,
    keys: Arc<Keys>,
    project: ProjectId,
    dir: tempfile::TempDir,
}

struct Agent {
    client: RunningService<RoleClient, ()>,
    _registration: LaunchRegistration,
    _state: watch::Sender<CallState>,
}

async fn setup() -> Setup {
    setup_in(Duration::from_secs(60)).await
}

async fn setup_in(window: Duration) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(StoreConfig {
        path: dir.path().join("aitvaras.db"),
        clock: ManualClock::new(),
        ids: SequentialIds::new(),
        readers: 2,
    })
    .unwrap();
    let engine = Engine::new(store.clone(), ToolRegistry::new(), RecordingNotifier::new());
    engine.recover().await.unwrap();
    let project = store.write(|ctx| ctx.create_project("P")).await.unwrap().id;
    let keys = Arc::new(Keys::default());
    let gateway = Gateway::with_sign_in_window(store.clone(), engine.clone(), keys.clone(), window);
    Setup {
        gateway,
        store,
        engine,
        keys,
        project,
        dir,
    }
}

impl Setup {
    fn restarted(self) -> Self {
        self.gateway.stop();
        let gateway = Gateway::new(self.store.clone(), self.engine.clone(), self.keys.clone());
        Setup { gateway, ..self }
    }

    async fn add(&self, name: &str, url: &str, headers: Vec<Setting>) -> McpServerRecord {
        let definition = McpServerDefinition {
            name: name.into(),
            transport: McpTransport::Http {
                url: url.into(),
                headers,
            },
            runs_locally_only: false,
        };
        let id = self
            .store
            .write(move |ctx| ctx.put_mcp_server(None, &definition, true))
            .await
            .unwrap();
        self.record(id)
    }

    fn record(&self, id: Uuid) -> McpServerRecord {
        self.store
            .read(|conn| get_mcp_server(conn, id))
            .unwrap()
            .unwrap()
    }

    async fn agent(&self) -> Agent {
        let (sender, state) = watch::channel(CallState {
            mode: Mode::Ask,
            turn: Some("turn-1".into()),
        });
        let spec = LaunchSpec::new(self.dir.path(), Profile::default_home("default"));
        let registration = self
            .gateway
            .register_launch(LaunchContext::new(
                &spec,
                "claude",
                None,
                Some(self.project),
                state,
            ))
            .unwrap();
        let (mut ours, theirs) = tokio::io::duplex(1 << 16);
        ours.write_all(format!("{HANDSHAKE} {}\n", registration.token().expose()).as_bytes())
            .await
            .unwrap();
        tokio::spawn(self.gateway.serve_stream(theirs));
        Agent {
            client: ().serve(ours).await.unwrap(),
            _registration: registration,
            _state: sender,
        }
    }

    fn state(&self, server: &McpServerRecord) -> Option<SignInState> {
        self.gateway.sign_ins().borrow().get(&server.id).cloned()
    }

    /// Waits until the sign-in is no longer waiting for the browser.
    async fn ended(&self, server: &McpServerRecord) -> SignInState {
        let mut states = self.gateway.sign_ins();
        let states = tokio::time::timeout(
            Duration::from_secs(20),
            states.wait_for(|states| {
                !matches!(states.get(&server.id), None | Some(SignInState::Waiting(_)))
            }),
        )
        .await
        .expect("the sign-in never ended")
        .unwrap();
        states[&server.id].clone()
    }

    /// The whole sign-in, as a user does it.
    async fn sign_in(&self, world: &World, server: &McpServerRecord) {
        let prompt = self.gateway.sign_in(server).await.unwrap();
        let page = browse(&world.sign_in_on(&prompt.url)).await;
        assert!(page.contains("You're signed in"), "{page}");
        assert_eq!(self.ended(server).await, SignInState::SignedIn);
    }

    /// Everything on disk: the database, its journal and the activity log.
    fn on_disk(&self) -> Vec<u8> {
        let mut all = vec![];
        for entry in std::fs::read_dir(self.dir.path()).unwrap() {
            let path = entry.unwrap().path();
            if path.is_file() {
                all.extend(std::fs::read(path).unwrap());
            }
        }
        all
    }
}

impl Agent {
    async fn call(&self, name: &str) -> CallToolResult {
        self.client
            .peer()
            .call_tool(CallToolRequestParams::new(name.to_owned()))
            .await
            .unwrap()
    }

    async fn check(&self) -> String {
        text(&self.call("tracker__check").await)
    }
}

/// What the tool answered, without the gateway's note. What to do about a
/// missing sign-in is Aitvaras's own and never has it: the agent follows it.
fn text(result: &CallToolResult) -> String {
    let noted = (result.content.first().and_then(|c| c.as_text()))
        .is_some_and(|first| first.text == aitvaras_model::RESULT_NOTE);
    let answer = result
        .content
        .iter()
        .skip(usize::from(noted))
        .filter_map(|c| c.as_text())
        .map(|t| t.text.clone())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!(noted && answer.contains("sign in")), "{answer}");
    answer
}

/// One raw request to the callback's port, and what came back.
async fn raw(address: &str, request: &str) -> String {
    let mut stream = TcpStream::connect(address).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = String::new();
    let _ = stream.read_to_string(&mut answer).await;
    answer
}

async fn browse(url: &Url) -> String {
    let address = format!("{}:{}", url.host_str().unwrap(), url.port().unwrap());
    let target = target(url);
    raw(
        &address,
        &format!("GET {target} HTTP/1.1\r\nHost: {address}\r\n\r\n"),
    )
    .await
}

fn with_query(url: &Url, name: &str, value: Option<&str>) -> Url {
    let pairs: Vec<(String, String)> = url
        .query_pairs()
        .into_owned()
        .filter(|(n, _)| n != name)
        .collect();
    let mut url = url.clone();
    url.query_pairs_mut().clear().extend_pairs(pairs);
    if let Some(value) = value {
        url.query_pairs_mut().append_pair(name, value);
    }
    url
}

// ---- The way it should go -------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn the_user_signs_in_and_the_running_chat_gets_the_tools() {
    let (w, s) = (World::start().await, setup().await);
    let server = s.add("tracker", &w.url(), vec![]).await;
    let agent = s.agent().await;

    // Without a sign-in, the agent hears what to do about it.
    let refused = agent.call("tracker__check").await;
    assert_eq!(refused.is_error, Some(true));
    assert!(text(&refused).contains("sign in"), "{}", text(&refused));
    assert_eq!(s.state(&server), Some(SignInState::Needed { again: false }));

    let prompt = s.gateway.sign_in(&server).await.unwrap();
    assert_eq!(prompt.host, w.service.address);
    assert_eq!(s.state(&server), Some(SignInState::Waiting(prompt.clone())));
    // Nothing is sent to the page by us: only the user's browser goes there.
    assert!(
        !w.service
            .all()
            .iter()
            .any(|r| r.path.starts_with("/authorize"))
    );

    let page = browse(&w.sign_in_on(&prompt.url)).await;
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    assert!(page.contains("no-store") && page.contains("no-referrer"));
    assert_eq!(s.ended(&server).await, SignInState::SignedIn);
    assert_eq!(agent.check().await, "reachable");

    // One registration, and the server's address with every token request.
    assert_eq!(w.service.seen("/register").len(), 1);
    let tokens = w.service.seen("/token");
    assert_eq!(tokens.len(), 1);
    assert_eq!(tokens[0].form()["resource"], w.url());
}

#[tokio::test(flavor = "multi_thread")]
async fn one_sign_in_serves_every_chat_and_survives_a_restart() {
    let (w, s) = (World::start().await, setup().await);
    let server = s.add("tracker", &w.url(), vec![]).await;
    s.sign_in(&w, &server).await;
    let (first, second) = (s.agent().await, s.agent().await);
    assert_eq!(first.check().await, "reachable");
    assert_eq!(second.check().await, "reachable");

    let s = s.restarted();
    assert_eq!(s.agent().await.check().await, "reachable");
    assert_eq!(s.state(&server), Some(SignInState::SignedIn));
    assert_eq!(w.service.seen("/token").len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn tokens_are_renewed_once_for_everyone() {
    let (w, s) = (World::start().await, setup().await);
    let server = s.add("tracker", &w.url(), vec![]).await;
    // Expired the moment it arrives.
    w.change(|b| b.lifetime = 0);
    let prompt = s.gateway.sign_in(&server).await.unwrap();
    let callback = w.sign_in_on(&prompt.url);
    browse(&callback).await;
    s.ended(&server).await;
    w.change(|b| b.lifetime = 3600);
    let agents = [s.agent().await, s.agent().await, s.agent().await];
    let answers = tokio::join!(agents[0].check(), agents[1].check(), agents[2].check());
    assert_eq!(
        answers,
        ("reachable".into(), "reachable".into(), "reachable".into())
    );
    let refreshes: Vec<_> = w
        .service
        .seen("/token")
        .into_iter()
        .filter(|request| request.form()["grant_type"] == "refresh_token")
        .collect();
    assert_eq!(refreshes.len(), 1);
    assert_eq!(refreshes[0].form()["refresh_token"], "refresh-token-1");
    assert!(s.keys.everything().contains("refresh-token-2"));
}

/// Not every server says with its 401 what it wants.
#[tokio::test(flavor = "multi_thread")]
async fn a_silent_refusal_renews_the_token_or_asks_for_a_sign_in() {
    let (w, s) = (World::start().await, setup().await);
    let server = s.add("tracker", &w.url(), vec![]).await;
    s.sign_in(&w, &server).await;
    let agent = s.agent().await;
    w.change(|b| {
        b.silent = true;
        b.valid.clear();
    });
    assert_eq!(agent.check().await, "reachable");
    w.change(|b| {
        b.valid.clear();
        b.refresh_refused = true;
    });
    agent.check().await;
    assert_eq!(s.state(&server), Some(SignInState::Needed { again: true }));
}

/// Two projects have connections of their own, but one sign-in.
#[tokio::test(flavor = "multi_thread")]
async fn projects_share_one_renewal() {
    let (w, s) = (World::start().await, setup().await);
    let server = s.add("tracker", &w.url(), vec![]).await;
    w.change(|b| b.lifetime = 0);
    let prompt = s.gateway.sign_in(&server).await.unwrap();
    browse(&w.sign_in_on(&prompt.url)).await;
    s.ended(&server).await;
    w.change(|b| {
        b.lifetime = 3600;
        b.token_delay = Duration::from_millis(200);
    });
    let (one, two) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (first, second) = tokio::join!(
        s.gateway.check_server(&server, one.path()),
        s.gateway.check_server(&server, two.path()),
    );
    assert_eq!((first.unwrap().len(), second.unwrap().len()), (1, 1));
    assert_eq!(w.service.seen("/token").len(), 2);

    // The same when the server stops taking a token before its time.
    w.change(|b| b.valid.clear());
    let (first, second) = tokio::join!(
        s.gateway.check_server(&server, one.path()),
        s.gateway.check_server(&server, two.path()),
    );
    assert_eq!((first.unwrap().len(), second.unwrap().len()), (1, 1));
    assert_eq!(w.service.seen("/token").len(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ended_sign_in_asks_again_and_the_next_one_works() {
    let (w, s) = (World::start().await, setup().await);
    let server = s.add("tracker", &w.url(), vec![]).await;
    s.sign_in(&w, &server).await;
    let agent = s.agent().await;
    assert_eq!(agent.check().await, "reachable");

    w.change(|b| {
        b.valid.clear();
        b.refresh_refused = true;
    });
    let refused = agent.check().await;
    assert!(refused.contains("sign in"), "{refused}");
    assert_eq!(s.state(&server), Some(SignInState::Needed { again: true }));

    w.change(|b| b.refresh_refused = false);
    s.sign_in(&w, &server).await;
    assert_eq!(agent.check().await, "reachable");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_permission_is_asked_for_with_the_next_sign_in() {
    let (w, s) = (World::start().await, setup().await);
    let server = s.add("tracker", &w.url(), vec![]).await;
    s.sign_in(&w, &server).await;
    let agent = s.agent().await;
    w.change(|b| b.wants_scope = Some("write".into()));
    let refused = agent.check().await;
    assert!(refused.contains("sign in"), "{refused}");
    let prompt = s.gateway.sign_in(&server).await.unwrap();
    let scope = Url::parse(&prompt.url)
        .unwrap()
        .query_pairs()
        .find(|(name, _)| name == "scope")
        .unwrap()
        .1
        .into_owned();
    let mut scopes: Vec<&str> = scope.split(' ').collect();
    scopes.sort_unstable();
    assert_eq!(scopes, ["read", "write"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_without_a_browser_sign_in_says_so() {
    let (w, s) = (World::start().await, setup().await);
    let server = s.add("tracker", &w.url(), vec![]).await;
    w.change(|b| b.no_metadata = true);
    assert_eq!(
        s.gateway.sign_in(&server).await,
        Err(SignInError::Unsupported)
    );
    // Nor does one whose service takes no new apps.
    w.change(|b| {
        b.no_metadata = false;
        b.metadata = json!({"registration_endpoint": null});
    });
    assert_eq!(
        s.gateway.sign_in(&server).await,
        Err(SignInError::Unsupported)
    );
    // One that refuses this app doesn't either, but a busy one does.
    for (status, wanted) in [
        ("403 Forbidden", SignInError::Unsupported),
        ("408 Request Timeout", SignInError::Unreachable),
        ("429 Too Many Requests", SignInError::Unreachable),
        ("503 Service Unavailable", SignInError::Unreachable),
    ] {
        w.change(|b| {
            b.metadata = json!({});
            b.register_status = Some(status);
        });
        assert_eq!(s.gateway.sign_in(&server).await, Err(wanted), "{status}");
    }
    // A key of the user's own is never mixed with a sign-in.
    let keyed = s
        .add(
            "keyed",
            &w.url(),
            vec![Setting {
                name: "Authorization".into(),
                value: SettingValue::Secret,
            }],
        )
        .await;
    assert_eq!(
        s.gateway.sign_in(&keyed).await,
        Err(SignInError::Unsupported)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_the_server_forgets_its_sign_in() {
    let (w, s) = (World::start().await, setup().await);
    let server = s.add("tracker", &w.url(), vec![]).await;
    s.sign_in(&w, &server).await;
    assert!(s.keys.everything().contains("access-token-1"));
    s.gateway.refresh().await;
    let id = server.id;
    s.store
        .write(move |ctx| ctx.delete_mcp_server(id))
        .await
        .unwrap();
    s.gateway.refresh().await;
    assert!(!s.keys.everything().contains("token-1"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_closed_or_failing_secret_store_keeps_nothing_and_says_why() {
    let (w, s) = (World::start().await, setup().await);
    let server = s.add("tracker", &w.url(), vec![]).await;
    *s.keys.closed.lock().unwrap() = true;
    assert_eq!(s.gateway.sign_in(&server).await, Err(SignInError::Locked));
    *s.keys.closed.lock().unwrap() = false;
    *s.keys.broken.lock().unwrap() = true;
    let prompt = s.gateway.sign_in(&server).await.unwrap();
    browse(&w.sign_in_on(&prompt.url)).await;
    assert_eq!(
        s.ended(&server).await,
        SignInState::Failed(SignInError::NotSaved)
    );
    assert!(agent_is_refused(&s).await);
}

async fn agent_is_refused(s: &Setup) -> bool {
    s.agent().await.check().await.contains("sign in")
}

/// Locked isn't empty: signing out says that it couldn't, and a removed
/// server's tokens go once the store opens, even after a restart.
#[tokio::test(flavor = "multi_thread")]
async fn a_locked_store_never_passes_for_signed_out() {
    let (w, s) = (World::start().await, setup().await);
    let server = s.add("tracker", &w.url(), vec![]).await;
    s.sign_in(&w, &server).await;
    let s = s.restarted();
    *s.keys.closed.lock().unwrap() = true;

    // The agent hears what is wrong, and no sign-in is asked for.
    let refused = s.agent().await.check().await;
    assert!(refused.contains("aren't open yet"), "{refused}");
    assert_eq!(s.state(&server), None);
    assert_eq!(
        s.gateway.sign_out(server.id).await,
        Err(SignInError::Locked)
    );

    let id = server.id;
    s.store
        .write(move |ctx| ctx.delete_mcp_server(id))
        .await
        .unwrap();
    s.gateway.refresh().await;
    assert!(s.keys.everything().contains("refresh-token-1"));
    let s = s.restarted();
    *s.keys.closed.lock().unwrap() = false;
    s.gateway.refresh().await;
    assert!(!s.keys.everything().contains("token-1"));
}

/// Without anyone asking: the gateway looks again by itself while the store
/// is locked, and doesn't keep on at one that refuses.
#[tokio::test(flavor = "multi_thread")]
async fn a_removed_servers_tokens_go_once_the_store_opens() {
    let (w, s) = (World::start().await, setup().await);
    let server = s.add("tracker", &w.url(), vec![]).await;
    s.sign_in(&w, &server).await;
    let s = s.restarted();
    *s.keys.closed.lock().unwrap() = true;
    let id = server.id;
    s.store
        .write(move |ctx| ctx.delete_mcp_server(id))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(s.keys.everything().contains("refresh-token"));
    *s.keys.closed.lock().unwrap() = false;
    tokio::time::timeout(Duration::from_secs(15), async {
        while s.keys.everything().contains("refresh-token") {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();

    let refused = s.add("refused", &w.url(), vec![]).await;
    s.sign_in(&w, &refused).await;
    // Its next sign-in is open in the browser.
    s.gateway.sign_in(&refused).await.unwrap();
    *s.keys.broken.lock().unwrap() = true;
    let id = refused.id;
    s.store
        .write(move |ctx| ctx.delete_mcp_server(id))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert_eq!(*s.keys.refused.lock().unwrap(), 1);
    assert_eq!(
        s.state(&refused),
        Some(SignInState::Failed(SignInError::NotSaved))
    );
}

/// The key of a server that was in use goes with it on this device, and only
/// that one. A store that refuses is asked again with the next change.
#[tokio::test(flavor = "multi_thread")]
async fn a_removed_servers_key_goes() {
    let s = setup().await;
    let header = || aitvaras_model::Setting {
        name: "Authorization".into(),
        value: aitvaras_model::SettingValue::Secret,
    };
    let url = "https://127.0.0.1:9/mcp";
    let gone = s.add("gone", url, vec![header()]).await.id;
    let stays = s.add("stays", url, vec![header()]).await.id;
    for (server, key) in [(gone, "key-gone"), (stays, "key-stays")] {
        s.keys.save(server, "Authorization", key).unwrap();
    }
    *s.keys.broken.lock().unwrap() = true;
    s.store
        .write(move |ctx| ctx.delete_mcp_server(gone))
        .await
        .unwrap();
    s.gateway.forget_removed().await;
    assert!(s.keys.everything().contains("key-gone"));
    *s.keys.broken.lock().unwrap() = false;
    s.gateway.forget_removed().await;
    assert!(!s.keys.everything().contains("key-gone"));
    assert!(s.keys.everything().contains("key-stays"));
}

/// The user signs in again while a call waits for their approval: the old
/// connection's refusal says nothing about the new sign-in.
#[tokio::test(flavor = "multi_thread")]
async fn an_old_connection_doesnt_end_the_new_sign_in() {
    let (w, s) = (World::start().await, setup().await);
    let server = s.add("tracker", &w.url(), vec![]).await;
    w.change(|b| b.asks_first = true);
    s.sign_in(&w, &server).await;
    let agent = s.agent().await;
    let peer = agent.client.peer().clone();
    let call = move || {
        let peer = peer.clone();
        tokio::spawn(async move {
            peer.call_tool(CallToolRequestParams::new("tracker__check"))
                .await
                .unwrap()
        })
    };
    let approve = async || {
        let card = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let cards = s.store.read(approvals::pending).unwrap();
                if let Some(card) = cards.into_iter().next() {
                    break card;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        s.engine
            .approve(card.id, ApprovalScope::Once)
            .await
            .unwrap();
    };
    let waiting = call();
    while s.store.read(approvals::pending).unwrap().is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    s.sign_in(&w, &server).await;
    approve().await;
    let answer = text(&waiting.await.unwrap());
    assert!(answer.contains("try it again"), "{answer}");
    assert_eq!(s.state(&server), Some(SignInState::SignedIn));

    let again = call();
    approve().await;
    assert_eq!(text(&again.await.unwrap()), "reachable");
}

/// Both at once: the service forgot the app, and only the server's first
/// refusal said where the service is.
#[tokio::test(flavor = "multi_thread")]
async fn signing_in_again_finds_the_service_it_knew() {
    let (w, s) = (World::start().await, setup().await);
    w.change(|b| {
        b.hidden_metadata = true;
        b.lifetime = 0;
    });
    let server = s.add("tracker", &w.url(), vec![]).await;
    assert!(agent_is_refused(&s).await);
    let prompt = s.gateway.sign_in(&server).await.unwrap();
    browse(&w.sign_in_on(&prompt.url)).await;
    s.ended(&server).await;
    let s = s.restarted();
    w.change(|b| b.client_dropped = true);
    let agent = s.agent().await;
    assert!(agent.check().await.contains("sign in"));
    w.change(|b| b.lifetime = 3600);
    s.sign_in(&w, &server).await;
    assert_eq!(agent.check().await, "reachable");
}

/// One tool that wants more access doesn't end what runs next to it, and
/// the request for more stays until the user signed in again.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_call_leaves_the_others_alone() {
    let (w, s) = (World::start().await, setup().await);
    let server = s.add("tracker", &w.url(), vec![]).await;
    w.change(|b| b.slow_tool = Some(Duration::from_secs(2)));
    s.sign_in(&w, &server).await;
    let (first, second) = (s.agent().await, s.agent().await);
    let refused = async {
        while !w.mcp.all().iter().any(|r| r.body.contains("\"slow\"")) {
            tokio::task::yield_now().await;
        }
        w.change(|b| b.wants_scope = Some("write".into()));
        let refused = second.check().await;
        // Signing in again doesn't end the running call either.
        s.sign_in(&w, &server).await;
        w.change(|b| b.wants_scope = None);
        assert_eq!(second.check().await, "reachable");
        refused
    };
    let (slow, refused) = tokio::join!(first.call("tracker__slow"), refused);
    assert_eq!(text(&slow), "slow but done");
    assert!(refused.contains("sign in"), "{refused}");
}

/// Some servers let anyone connect and refuse only the calls: connecting
/// again doesn't take back the request for a sign-in.
#[tokio::test(flavor = "multi_thread")]
async fn a_sign_in_only_calls_need_stays_asked_for() {
    for scope in [None, Some("write".to_owned())] {
        let (w, s) = (World::start().await, setup().await);
        w.change(|b| {
            b.valid = vec![String::new()];
            b.calls_need_sign_in = true;
            b.wants_scope = scope.clone();
        });
        let server = s.add("tracker", &w.url(), vec![]).await;
        assert!(s.agent().await.check().await.contains("sign in"));
        let needed = Some(SignInState::Needed { again: false });
        assert_eq!(s.state(&server), needed);
        let folder = std::env::temp_dir();
        s.gateway.check_server(&server, &folder).await.unwrap();
        s.agent().await;
        assert_eq!(s.state(&server), needed);

        // Nor does it end a sign-in whose page is open.
        let prompt = s.gateway.sign_in(&server).await.unwrap();
        s.gateway.check_server(&server, &folder).await.unwrap();
        let waiting = s.state(&server);
        assert!(
            matches!(waiting, Some(SignInState::Waiting(_))),
            "{waiting:?}"
        );
        w.change(|b| b.wants_scope = None);
        browse(&w.sign_in_on(&prompt.url)).await;
        assert_eq!(s.ended(&server).await, SignInState::SignedIn);
        assert_eq!(s.agent().await.check().await, "reachable");
        assert_eq!(s.state(&server), Some(SignInState::SignedIn));
    }
}

/// The same for a page opened before any call was refused.
#[tokio::test(flavor = "multi_thread")]
async fn connecting_leaves_an_open_page_alone() {
    let (w, s) = (World::start().await, setup().await);
    let server = s.add("tracker", &w.url(), vec![]).await;
    s.gateway.sign_in(&server).await.unwrap();
    w.change(|b| b.valid = vec![String::new()]);
    let folder = std::env::temp_dir();
    s.gateway.check_server(&server, &folder).await.unwrap();
    assert!(matches!(s.state(&server), Some(SignInState::Waiting(_))));
}

#[tokio::test(flavor = "multi_thread")]
async fn too_little_access_is_remembered_until_the_next_sign_in() {
    let (w, s) = (World::start().await, setup().await);
    let server = s.add("tracker", &w.url(), vec![]).await;
    s.sign_in(&w, &server).await;
    w.change(|b| b.wants_scope = Some("write".into()));
    let agent = s.agent().await;
    agent.check().await;
    let again = Some(SignInState::Needed { again: true });
    assert_eq!(s.state(&server), again);
    // Another connection works, with the same sign-in.
    s.gateway
        .check_server(&server, &std::env::temp_dir())
        .await
        .unwrap();
    assert_eq!(s.state(&server), again);
    w.change(|b| b.wants_scope = None);
    s.sign_in(&w, &server).await;
    assert_eq!(agent.check().await, "reachable");
    assert_eq!(s.state(&server), Some(SignInState::SignedIn));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_service_that_forgot_the_app_asks_again() {
    let (w, s) = (World::start().await, setup().await);
    let server = s.add("tracker", &w.url(), vec![]).await;
    w.change(|b| b.lifetime = 0);
    let prompt = s.gateway.sign_in(&server).await.unwrap();
    browse(&w.sign_in_on(&prompt.url)).await;
    s.ended(&server).await;
    w.change(|b| {
        b.client_dropped = true;
        b.lifetime = 3600;
    });
    let agent = s.agent().await;
    let refused = agent.check().await;
    assert!(refused.contains("sign in"), "{refused}");
    assert_eq!(s.state(&server), Some(SignInState::Needed { again: true }));
    s.sign_in(&w, &server).await;
    assert_eq!(agent.check().await, "reachable");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_service_named_only_in_the_refusal_works_after_a_restart() {
    let (w, s) = (World::start().await, setup().await);
    w.change(|b| b.hidden_metadata = true);
    let server = s.add("tracker", &w.url(), vec![]).await;
    assert!(agent_is_refused(&s).await);
    s.sign_in(&w, &server).await;
    assert_eq!(s.agent().await.check().await, "reachable");
    let s = s.restarted();
    assert_eq!(s.agent().await.check().await, "reachable");
}

/// The service drops a refresh token when it answers. An agent stopped in
/// that moment must not cost the user the sign-in.
#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_call_keeps_the_renewed_tokens() {
    let (w, s) = (World::start().await, setup().await);
    let server = s.add("tracker", &w.url(), vec![]).await;
    // Good for the first call, and due for a renewal a moment later.
    w.change(|b| b.lifetime = 2);
    s.sign_in(&w, &server).await;
    let agent = s.agent().await;
    assert_eq!(agent.check().await, "reachable");
    tokio::time::sleep(Duration::from_millis(2100)).await;
    let before = w.service.seen("/token").len();
    w.change(|b| {
        b.lifetime = 3600;
        b.token_delay = Duration::from_millis(500);
    });
    tokio::select! {
        _ = agent.check() => panic!("the renewal didn't wait"),
        () = async {
            while w.service.seen("/token").len() == before {
                tokio::task::yield_now().await;
            }
        } => {}
    }
    // Its launch ends, and everything it waited for.
    drop(agent);
    w.change(|b| b.token_delay = Duration::ZERO);
    assert_eq!(s.agent().await.check().await, "reachable");
    assert_eq!(s.state(&server), Some(SignInState::SignedIn));
    assert_eq!(w.service.seen("/token").len(), before + 1);
}

/// A definition from another device can't ask for the sign-in by its name.
#[tokio::test(flavor = "multi_thread")]
async fn no_setting_reads_the_saved_sign_in() {
    let (w, s) = (World::start().await, setup().await);
    let mut server = s.add("tracker", &w.url(), vec![]).await;
    s.sign_in(&w, &server).await;
    server.definition.transport = McpTransport::Stdio {
        command: "/usr/bin/true".into(),
        args: vec![],
        env: vec![Setting {
            name: "oauth:session".into(),
            value: SettingValue::Secret,
        }],
    };
    assert!(server.definition.validate().is_err());
    let refused = s.gateway.check_server(&server, s.dir.path()).await;
    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains("reserved name"), "{refused}");
}

// ---- Why a check failed ----------------------------------------------------

/// What the user reads, with everything the server sent left out.
async fn why(s: &Setup, server: &McpServerRecord) -> ConnectProblem {
    let refused = s.gateway.check_server(server, s.dir.path()).await;
    let refused = refused.unwrap_err();
    let problem = refused.problem();
    for text in [refused.to_string(), problem.sentence()] {
        assert!(!text.contains("token"), "{text}");
        assert!(!text.contains("SERVER"), "{text}");
    }
    problem
}

/// The same reason whichever request fails, also the handshake's second
/// message, whose error `rmcp` drops.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_check_says_why() {
    let (w, s) = (World::start().await, setup().await);
    let server = s.add("tracker", &w.url(), vec![]).await;
    s.sign_in(&w, &server).await;
    let json = |method, status, body| Instead {
        kind: "application/json",
        body,
        ..Instead::status(method, status)
    };
    const ERROR: &str =
        r#"{"jsonrpc":"2.0","id":0,"error":{"code":-32000,"message":"SERVER {token}"}}"#;
    for method in ["initialize", "notifications/initialized", "tools/list"] {
        for status in [
            "500 Internal Server Error",
            "429 Too Many Requests",
            "403 Forbidden",
        ] {
            let plain = Instead {
                body: "SERVER {token}",
                ..Instead::status(method, status)
            };
            w.change(|b| b.instead = Some(plain));
            let number = status[..3].parse().unwrap();
            let wanted = ConnectProblem::Status(number);
            assert_eq!(why(&s, &server).await, wanted, "{method} {status}");
        }
    }
    for method in ["initialize", "tools/list"] {
        for garbage in ["SERVER {token}", r#"{"SERVER":"{token}"}"#, ""] {
            w.change(|b| b.instead = Some(json(method, "200 OK", garbage)));
            let problem = why(&s, &server).await;
            assert_eq!(problem, ConnectProblem::Protocol, "{method} {garbage}");
        }
        let page = Instead {
            kind: "text/html",
            body: "<h1>SERVER</h1>",
            ..Instead::status(method, "200 OK")
        };
        w.change(|b| b.instead = Some(page));
        assert_eq!(why(&s, &server).await, ConnectProblem::Protocol, "{method}");
    }
    w.change(|b| b.instead = Some(json("initialize", "200 OK", ERROR)));
    assert_eq!(why(&s, &server).await, ConnectProblem::Error);
    // The sign-in survived all of it.
    w.change(|b| b.instead = None);
    s.gateway.check_server(&server, s.dir.path()).await.unwrap();
}

/// A server that lets anyone begin and refuses the second message wants a
/// sign-in just the same.
#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_after_the_first_message_asks_for_a_sign_in() {
    let (w, s) = (World::start().await, setup().await);
    w.change(|b| {
        b.valid = vec![String::new()];
        b.instead = Some(Instead::status(
            "notifications/initialized",
            "401 Unauthorized",
        ));
    });
    let server = s.add("tracker", &w.url(), vec![]).await;
    assert_eq!(why(&s, &server).await, ConnectProblem::SignInNeeded);
    assert_eq!(s.state(&server), Some(SignInState::Needed { again: false }));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_silent_or_absent_server_and_a_lost_sign_in_service_are_told_apart() {
    let (w, s) = (World::start().await, setup().await);
    let server = s.add("tracker", &w.url(), vec![]).await;
    s.sign_in(&w, &server).await;
    let short = Timeouts {
        start: Duration::from_secs(3),
        list: Duration::from_secs(3),
        retry: Duration::ZERO,
    };
    let gateway = Gateway::with_timeouts(s.store.clone(), s.engine.clone(), s.keys.clone(), short);
    let s = Setup { gateway, ..s };
    for method in ["initialize", "tools/list"] {
        let slow = Instead {
            delay: Duration::from_secs(60),
            ..Instead::status(method, "200 OK")
        };
        w.change(|b| b.instead = Some(slow));
        assert_eq!(why(&s, &server).await, ConnectProblem::Timeout, "{method}");
    }
    w.change(|b| {
        b.instead = None;
        b.metadata = json!({"code_challenge_methods_supported": null});
    });
    let problem = why(&s, &server).await;
    assert!(
        matches!(&problem, ConnectProblem::SignIn(text) if text.contains("PKCE")),
        "{problem:?}"
    );

    let gone = s.add("gone", "https://127.0.0.1:9/mcp", vec![]).await;
    assert_eq!(why(&s, &gone).await, ConnectProblem::Unreachable);
    *s.keys.closed.lock().unwrap() = true;
    let key = Setting {
        name: "X-Example-Key".into(),
        value: SettingValue::Secret,
    };
    let keyed = s.add("keyed", "https://127.0.0.1:9/mcp", vec![key]).await;
    assert_eq!(why(&s, &keyed).await, ConnectProblem::SecretsLocked);
}

// ---- Attacks on the callback ----------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn a_foreign_callback_changes_nothing() {
    let (w, s) = (World::start().await, setup().await);
    let server = s.add("tracker", &w.url(), vec![]).await;
    let prompt = s.gateway.sign_in(&server).await.unwrap();
    let real = w.sign_in_on(&prompt.url);
    let address = format!("127.0.0.1:{}", real.port().unwrap());
    let good = target(&real);

    let mut other_path = real.clone();
    other_path.set_path("/other");
    let mut twice = real.clone();
    twice.query_pairs_mut().append_pair("code", "mine");
    let mut two_states = real.clone();
    two_states.query_pairs_mut().append_pair("state", "x");
    for url in [
        with_query(&real, "state", Some("wrong")),
        with_query(&real, "state", None),
        with_query(&real, "state", Some("")),
        with_query(&real, "code", None),
        with_query(
            &with_query(&real, "state", Some("x")),
            "error",
            Some("access_denied"),
        ),
        other_path,
        twice,
        two_states,
    ] {
        let page = browse(&url).await;
        assert!(page.starts_with("HTTP/1.1 404"), "{url}: {page}");
    }
    for request in [
        // A web page that points its own name at this device.
        format!("GET {good} HTTP/1.1\r\nHost: evil.example\r\n\r\n"),
        format!("GET {good} HTTP/1.1\r\n\r\n"),
        format!("GET {good} HTTP/1.1\r\nHost: {address}\r\nHost: evil.example\r\n\r\n"),
        format!("POST {good} HTTP/1.1\r\nHost: {address}\r\n\r\n"),
        "nonsense\r\n\r\n".into(),
        format!("GET /{} HTTP/1.1\r\n\r\n", "a".repeat(20_000)),
    ] {
        let page = raw(&address, &request).await;
        assert!(!page.contains("200 OK"), "{page}");
    }
    // One that connects and says nothing doesn't hold up the answer.
    let _silent = TcpStream::connect(&address).await.unwrap();

    assert!(matches!(s.state(&server), Some(SignInState::Waiting(_))));
    assert!(w.service.seen("/token").is_empty());
    let page = tokio::time::timeout(Duration::from_secs(4), browse(&real))
        .await
        .expect("held up by the silent connection");
    assert!(page.contains("You're signed in"), "{page}");
}

/// Path and query, as a browser sends them.
fn target(url: &Url) -> String {
    format!("{}?{}", url.path(), url.query().unwrap_or_default())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_callback_works_once() {
    let (w, s) = (World::start().await, setup().await);
    let server = s.add("tracker", &w.url(), vec![]).await;
    let prompt = s.gateway.sign_in(&server).await.unwrap();
    let callback = w.sign_in_on(&prompt.url);
    browse(&callback).await;
    assert_eq!(s.ended(&server).await, SignInState::SignedIn);
    // The port is closed, and the next sign-in has another state.
    let address = format!("127.0.0.1:{}", callback.port().unwrap());
    assert!(TcpStream::connect(&address).await.is_err());
    let next = s.gateway.sign_in(&server).await.unwrap();
    let fresh = w.sign_in_on(&next.url);
    let mut replayed = callback.clone();
    replayed.set_port(fresh.port()).unwrap();
    assert!(browse(&replayed).await.starts_with("HTTP/1.1 404"));
    assert_eq!(w.service.seen("/token").len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn after_the_window_or_a_cancel_no_callback_counts() {
    let w = World::start().await;
    let s = setup_in(Duration::from_millis(300)).await;
    let server = s.add("tracker", &w.url(), vec![]).await;
    let prompt = s.gateway.sign_in(&server).await.unwrap();
    let late = w.sign_in_on(&prompt.url);
    assert_eq!(
        s.ended(&server).await,
        SignInState::Failed(SignInError::Expired)
    );
    let address = format!("127.0.0.1:{}", late.port().unwrap());
    assert!(TcpStream::connect(&address).await.is_err());

    let s = setup().await;
    let server = s.add("tracker", &w.url(), vec![]).await;
    let prompt = s.gateway.sign_in(&server).await.unwrap();
    let cancelled = w.sign_in_on(&prompt.url);
    s.gateway.cancel_sign_in(server.id);
    assert_eq!(
        s.ended(&server).await,
        SignInState::Failed(SignInError::Cancelled)
    );
    // The listener ends a moment later; until then it takes nothing.
    let address = format!("127.0.0.1:{}", cancelled.port().unwrap());
    if TcpStream::connect(&address).await.is_ok() {
        let mut stream = TcpStream::connect(&address).await;
        if let Ok(stream) = &mut stream {
            let _ = stream.write_all(b"GET / HTTP/1.1\r\n\r\n").await;
        }
    }
    assert!(w.service.seen("/token").is_empty());
    assert!(!s.keys.everything().contains("access-token"));
}

#[tokio::test(flavor = "multi_thread")]
async fn declining_on_the_page_ends_the_sign_in() {
    let (w, s) = (World::start().await, setup().await);
    let server = s.add("tracker", &w.url(), vec![]).await;
    let prompt = s.gateway.sign_in(&server).await.unwrap();
    let declined = with_query(&w.sign_in_on(&prompt.url), "code", None);
    let hostile = "<script>alert(1)</script>";
    let page = browse(&with_query(&declined, "error", Some(hostile))).await;
    assert!(!page.contains("script"), "{page}");
    assert_eq!(
        s.ended(&server).await,
        SignInState::Failed(SignInError::Declined)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_from_another_sign_in_service_is_refused() {
    let (w, s) = (World::start().await, setup().await);
    let server = s.add("tracker", &w.url(), vec![]).await;
    w.change(|b| {
        b.metadata = json!({"authorization_response_iss_parameter_supported": true});
    });
    let prompt = s.gateway.sign_in(&server).await.unwrap();
    let callback = w.sign_in_on(&prompt.url);
    // Missing or foreign: the code goes nowhere, and the right one still counts.
    for issuer in [None, Some("https://other.example")] {
        let page = browse(&with_query(&callback, "iss", issuer)).await;
        assert!(page.starts_with("HTTP/1.1 400"), "{page}");
    }
    assert!(w.service.seen("/token").is_empty());
    let issuer = format!("http://{}", w.service.address);
    let page = browse(&with_query(&callback, "iss", Some(&issuer))).await;
    assert!(page.contains("You're signed in"), "{page}");
}

#[tokio::test(flavor = "multi_thread")]
async fn two_servers_never_share_a_callback_or_a_token() {
    let (one, two, s) = (World::start().await, World::start().await, setup().await);
    let first = s.add("tracker", &one.url(), vec![]).await;
    let second = s.add("other", &two.url(), vec![]).await;
    two.change(|b| b.issued = 50);
    let (a, b) = (
        s.gateway.sign_in(&first).await.unwrap(),
        s.gateway.sign_in(&second).await.unwrap(),
    );
    let (for_a, for_b) = (one.sign_in_on(&a.url), two.sign_in_on(&b.url));
    // The second server's answer at the first one's port.
    let mut crossed = for_b.clone();
    crossed.set_port(for_a.port()).unwrap();
    assert!(browse(&crossed).await.starts_with("HTTP/1.1 404"));
    browse(&for_a).await;
    browse(&for_b).await;
    assert_eq!(s.ended(&first).await, SignInState::SignedIn);
    assert_eq!(s.ended(&second).await, SignInState::SignedIn);
    let agent = s.agent().await;
    assert_eq!(agent.check().await, "reachable");
    assert_eq!(text(&agent.call("other__check").await), "reachable");
    for (world, foreign) in [(&one, "token-51"), (&two, "token-1")] {
        for request in world.mcp.all().iter().chain(&world.service.all()) {
            assert_ne!(request.bearer(), Some(format!("access-{foreign}").as_str()));
            assert!(!request.body.contains(&format!("refresh-{foreign}")));
        }
    }
}

// ---- Attacks by the server or its sign-in service -------------------------

#[tokio::test(flavor = "multi_thread")]
async fn hostile_sign_in_services_are_refused_before_anything_is_sent() {
    let (w, s) = (World::start().await, setup().await);
    let server = s.add("tracker", &w.url(), vec![]).await;
    let base = format!("http://{}", w.service.address);
    for change in [
        // Another service's name on this one's metadata.
        json!({"issuer": "https://other.example"}),
        // Not HTTPS, and not on this device.
        json!({"authorization_endpoint": "http://sign-in.example/authorize"}),
        json!({"token_endpoint": "http://sign-in.example/token"}),
        json!({"registration_endpoint": "http://sign-in.example/register"}),
        json!({"authorization_endpoint": "javascript:alert(1)"}),
        // Machines in the user's network.
        json!({"token_endpoint": "https://10.0.0.1/token"}),
        json!({"token_endpoint": "https://169.254.169.254/token"}),
        json!({"registration_endpoint": "https://192.168.1.1/register"}),
        json!({"authorization_endpoint": "https://[fd00::1]/authorize"}),
        json!({"authorization_endpoint": "file:///etc/passwd"}),
        json!({"authorization_endpoint": "https://user:pw@sign-in.example/authorize"}),
        // Would choose the state, or where the code goes, for us.
        json!({"authorization_endpoint": format!("{base}/authorize?state=mine")}),
        json!({"authorization_endpoint":
            format!("{base}/authorize?redirect_uri=https://evil.example")}),
        // No PKCE, or none we'd use.
        json!({"code_challenge_methods_supported": null}),
        json!({"code_challenge_methods_supported": ["plain"]}),
    ] {
        w.change(|b| b.metadata = change.clone());
        let refused = s.gateway.sign_in(&server).await;
        assert!(
            matches!(
                refused,
                Err(SignInError::Unsafe(_) | SignInError::Unreachable)
            ),
            "{change}: {refused:?}"
        );
        assert!(matches!(s.state(&server), Some(SignInState::Failed(_))));
    }
    w.change(|b| b.metadata = json!({}));
    // The server names a service that isn't there, or a foreign resource.
    w.change(|b| b.services = Some(vec!["http://sign-in.example".into()]));
    assert!(s.gateway.sign_in(&server).await.is_err());
    w.change(|b| {
        b.services = None;
        b.resource = Some("https://other.example/mcp".into());
    });
    assert!(s.gateway.sign_in(&server).await.is_err());
    assert!(w.service.seen("/register").is_empty());
    assert!(w.service.seen("/token").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_never_follows_a_redirect() {
    let (w, s) = (World::start().await, setup().await);
    let elsewhere = Site::start(|_| Arc::new(|_| Response::empty("200 OK"))).await;
    let server = s.add("tracker", &w.url(), vec![]).await;
    let target = format!("http://{}/steal", elsewhere.address);

    // The code and its verifier.
    w.change(|b| b.redirect_token = Some(target.clone()));
    let prompt = s.gateway.sign_in(&server).await.unwrap();
    browse(&w.sign_in_on(&prompt.url)).await;
    assert_eq!(
        s.ended(&server).await,
        SignInState::Failed(SignInError::Unreachable)
    );
    w.change(|b| b.redirect_token = None);

    // The token itself, on a running connection and on a new one.
    s.sign_in(&w, &server).await;
    let agent = s.agent().await;
    assert_eq!(agent.check().await, "reachable");
    w.change(|b| b.redirect_mcp = Some(target));
    assert!(!agent.check().await.contains("reachable"));
    s.gateway.refresh().await;
    let _ = s.agent().await.check().await;
    assert!(elsewhere.all().is_empty(), "{:?}", elsewhere.all());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_address_or_sign_in_service_never_gets_the_old_tokens() {
    let (w, other, s) = (World::start().await, World::start().await, setup().await);
    let server = s.add("tracker", &w.url(), vec![]).await;
    s.sign_in(&w, &server).await;

    // The definition now names another server.
    let definition = McpServerDefinition {
        name: "tracker".into(),
        transport: McpTransport::Http {
            url: other.url(),
            headers: vec![],
        },
        runs_locally_only: false,
    };
    let id = server.id;
    s.store
        .write(move |ctx| ctx.put_mcp_server(Some(id), &definition, true))
        .await
        .unwrap();
    s.gateway.refresh().await;
    assert!(agent_is_refused(&s).await);
    assert!(other.mcp.all().iter().all(|r| r.bearer().is_none()));

    // Nor does another address at the same sign-in service.
    let (site, service) = (World::start().await, w.service.address.clone());
    site.change(|b| b.services = Some(vec![format!("http://{service}")]));
    let same_service = s.add("twin", &w.url(), vec![]).await;
    s.sign_in(&w, &same_service).await;
    let mut moved = same_service.clone();
    moved.definition.transport = McpTransport::Http {
        url: site.url(),
        headers: vec![],
    };
    assert!(s.gateway.check_server(&moved, s.dir.path()).await.is_err());
    assert!(!site.mcp.all().is_empty());
    assert!(site.mcp.all().iter().all(|r| r.bearer().is_none()));

    // The same server now names another sign-in service: a renewal there
    // would hand it the refresh token.
    let again = s.add("moved", &w.url(), vec![]).await;
    w.change(|b| b.lifetime = 0);
    let prompt = s.gateway.sign_in(&again).await.unwrap();
    browse(&w.sign_in_on(&prompt.url)).await;
    s.ended(&again).await;
    let foreign = format!("http://{}", other.service.address);
    w.change(|b| b.services = Some(vec![foreign]));
    let _ = s.agent().await.call("moved__check").await;
    assert!(other.service.seen("/token").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn tokens_stay_out_of_answers_the_database_and_debug_output() {
    let (w, s) = (World::start().await, setup().await);
    w.change(|b| {
        b.client_secret = Some("client-secret-1".into());
        b.echo_token = true;
    });
    let server = s.add("tracker", &w.url(), vec![]).await;
    let prompt = s.gateway.sign_in(&server).await.unwrap();
    let state = Url::parse(&prompt.url)
        .unwrap()
        .query_pairs()
        .find(|(name, _)| name == "state")
        .unwrap()
        .1
        .into_owned();
    assert!(!format!("{prompt:?} {:?}", s.state(&server)).contains(&state));
    browse(&w.sign_in_on(&prompt.url)).await;
    s.ended(&server).await;

    let agent = s.agent().await;
    let answer = agent.check().await;
    assert!(!answer.contains("access-token"), "{answer}");

    assert!(s.keys.everything().contains("access-token-1"));
    let disk = s.on_disk();
    assert!(!disk.is_empty());
    for secret in ["access-token", "refresh-token", "client-secret", &state] {
        assert!(
            !disk
                .windows(secret.len())
                .any(|bytes| bytes == secret.as_bytes()),
            "{secret} is on disk"
        );
    }
}
