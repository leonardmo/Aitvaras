//! Signing in to an MCP server through the core, as an app does it. The
//! sign-in itself and the attacks on it are in `aitvaras-tools/tests/oauth.rs`.

#![allow(clippy::unwrap_used)]

mod common;

use std::sync::{Arc, Mutex};

use aitvaras_store::activity;
use aitvaras_testkit::RecordingNotifier;
use aitvaras_testkit::tracker::World;
use aitvaras_tools::McpSecrets;
use aitvaras_viewmodels::proposals::StoredMcpSecrets;
use aitvaras_viewmodels::{
    Core, CoreConfig, GatewayHelper, McpServerInput, McpServerKind, McpSignIn, McpSignInStatus,
    McpSignInsListener,
};
use common::Deliveries;

struct Mirror {
    latest: Mutex<Vec<McpSignIn>>,
    deliveries: Deliveries,
}

impl McpSignInsListener for Mirror {
    fn on_sign_ins(&self, sign_ins: Vec<McpSignIn>) {
        *self.latest.lock().unwrap() = sign_ins;
        self.deliveries.bump();
    }
}

impl Mirror {
    fn new() -> Arc<Self> {
        Arc::new(Mirror {
            latest: Mutex::default(),
            deliveries: Deliveries::new(),
        })
    }

    async fn until(&self, status: McpSignInStatus) -> McpSignIn {
        let found = || {
            let latest = self.latest.lock().unwrap();
            latest.iter().find(|s| s.status == status).cloned()
        };
        self.deliveries.until(|| found().is_some()).await;
        found().unwrap()
    }
}

async fn open(dir: &tempfile::TempDir) -> (Arc<Core>, Arc<dyn McpSecrets>) {
    let mut config = CoreConfig::new(dir.path().join("core.sqlite"));
    config.home = Some(dir.path().to_path_buf());
    // No chat starts here, so the helper never does either.
    config.gateway_helper = Some(GatewayHelper {
        program: "/nonexistent/aitvaras-mcp".into(),
        args: vec![],
    });
    let secrets: Arc<dyn McpSecrets> = Arc::new(StoredMcpSecrets(Arc::new(
        aitvaras_mesh::MemorySecretStore::new(),
    )));
    config.mcp_secrets = Some(secrets.clone());
    let core = Core::open(config, RecordingNotifier::new()).await.unwrap();
    (core, secrets)
}

async fn add(core: &Core, url: String) -> String {
    core.add_mcp_server(McpServerInput {
        name: "tracker".into(),
        kind: McpServerKind::Http,
        target: url,
        args: vec![],
        settings: vec![],
        runs_locally_only: false,
        all_projects: true,
    })
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tap_gets_the_page_and_the_answer_signs_in() {
    let dir = tempfile::tempdir().unwrap();
    let (core, secrets) = open(&dir).await;
    let world = World::start().await;
    let server = add(&core, world.url()).await;
    let mirror = Mirror::new();
    let _sub = core.subscribe_mcp_sign_ins(mirror.clone());

    core.sign_in_to_mcp_server(&server).await.unwrap();
    let waiting = mirror.until(McpSignInStatus::Waiting).await;
    assert_eq!(waiting.server_id, server);
    assert_eq!(
        waiting.host.as_deref(),
        Some(world.service.address.as_str())
    );
    let page = waiting.url.clone().unwrap();
    assert!(!format!("{waiting:?}").contains("state="));

    let callback = world.sign_in_on(&page);
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", callback.port().unwrap()))
        .await
        .unwrap();
    let request = format!(
        "GET {}?{} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n",
        callback.path(),
        callback.query().unwrap(),
        callback.port().unwrap()
    );
    tokio::io::AsyncWriteExt::write_all(&mut stream, request.as_bytes())
        .await
        .unwrap();
    let done = mirror.until(McpSignInStatus::SignedIn).await;
    assert_eq!((done.host, done.url), (None, None));
    let id = server.parse().unwrap();
    assert!(!secrets.get(id, "oauth:session").unwrap().is_empty());

    core.sign_out_of_mcp_server(&server).await.unwrap();
    mirror
        .deliveries
        .until(|| mirror.latest.lock().unwrap().is_empty())
        .await;
    assert!(secrets.get(id, "oauth:session").unwrap().is_empty());

    // Both are the user's own acts in the log, without the address or a token.
    let log = core
        .store()
        .read(|conn| activity::range(conn, 1, 100))
        .unwrap();
    let tools: Vec<&str> = log.iter().map(|entry| entry.tool.as_str()).collect();
    assert_eq!(tools, ["mcp.add", "mcp.sign_in", "mcp.sign_out"]);
    let log = serde_json::to_string(&log).unwrap();
    assert!(!log.contains("state=") && !log.contains("token-1"), "{log}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_or_impossible_sign_in_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(&dir).await;
    let world = World::start().await;
    let server = add(&core, world.url()).await;
    let mirror = Mirror::new();
    let _sub = core.subscribe_mcp_sign_ins(mirror.clone());

    core.sign_in_to_mcp_server(&server).await.unwrap();
    mirror.until(McpSignInStatus::Waiting).await;
    core.cancel_mcp_sign_in(&server).unwrap();
    let ended = mirror.until(McpSignInStatus::Failed).await;
    assert!(ended.problem.unwrap().contains("cancelled"));

    world.change(|b| b.no_metadata = true);
    let error = core.sign_in_to_mcp_server(&server).await.unwrap_err();
    assert!(error.to_string().contains("no browser sign-in"), "{error}");

    let unknown = uuid::Uuid::new_v4().to_string();
    assert!(core.sign_in_to_mcp_server(&unknown).await.is_err());
    assert!(core.sign_in_to_mcp_server("nonsense").await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_gateway_there_is_nothing_to_sign_in_to() {
    let h = common::open().await;
    let mirror = Mirror::new();
    let _sub = h.core.subscribe_mcp_sign_ins(mirror.clone());
    assert!(mirror.latest.lock().unwrap().is_empty());
    let server = add(&h.core, "https://mcp.example.com/mcp".into()).await;
    assert!(h.core.sign_in_to_mcp_server(&server).await.is_err());
}
