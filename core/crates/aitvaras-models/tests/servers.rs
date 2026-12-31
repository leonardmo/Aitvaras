//! Model servers against a fake one: what it has, what counts as local, and
//! what happens when it lies, breaks or goes away.

#![allow(clippy::unwrap_used)]

use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};

use aitvaras_model::RandomIds;
use aitvaras_model::model_server::ServerAddress;
use aitvaras_models::servers::Listed;
use aitvaras_models::{
    Coding, Model, ModelServers, Network, Place, Refused, ServerKind, SystemNetwork, Trust,
};
use aitvaras_store::{Store, StoreConfig, StoreError, model_servers};
use aitvaras_testkit::ManualClock;
use aitvaras_testkit::model_server::{
    FakeModelServer, ollama_model, ollama_model_without_size as sizeless,
};
use async_trait::async_trait;
use serde_json::{Value, json};
use uuid::Uuid;

/// A home network with the fake server at `192.168.1.20`.
#[derive(Debug)]
struct Home {
    server: SocketAddr,
    ip: Mutex<IpAddr>,
    card: Mutex<Option<String>>,
}

impl Home {
    fn new(server: &FakeModelServer) -> Arc<Self> {
        Arc::new(Home {
            server: server.at,
            ip: Mutex::new("192.168.1.20".parse().unwrap()),
            card: Mutex::new(Some("card a".into())),
        })
    }

    /// Requests keep the port of the address, so it is the fake server's.
    fn name(&self, scheme: &str) -> String {
        format!("{scheme}://box.example:{}", self.server.port())
    }
}

#[async_trait]
impl Network for Home {
    async fn addresses(&self, _: &str, _: u16) -> std::io::Result<Vec<IpAddr>> {
        Ok(vec![*self.ip.lock().unwrap()])
    }
    async fn connect(&self, _: SocketAddr) -> std::io::Result<SocketAddr> {
        tokio::net::TcpStream::connect(self.server).await?;
        Ok(self.server)
    }
    async fn identity(&self, _: IpAddr) -> Option<String> {
        self.card.lock().unwrap().clone()
    }
}

struct Device {
    store: Store,
    servers: Arc<ModelServers>,
    _dir: tempfile::TempDir,
}

impl Device {
    fn new(network: Arc<dyn Network>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(StoreConfig {
            path: dir.path().join("core.sqlite"),
            clock: ManualClock::new(),
            ids: Arc::new(RandomIds),
            readers: 1,
        })
        .unwrap();
        Device {
            servers: ModelServers::new(store.clone(), network),
            store,
            _dir: dir,
        }
    }

    fn here() -> Self {
        Self::new(Arc::new(SystemNetwork))
    }

    async fn add(&self, name: &'static str, address: &str) -> Uuid {
        let address = ServerAddress::parse(address).unwrap();
        self.store
            .write(move |ctx| model_servers::add(ctx, name, &address))
            .await
            .unwrap()
            .id
    }

    /// Confirms it as the list shows it now.
    async fn confirm(&self, id: Uuid) -> Result<(), Refused> {
        let shown = self.servers.list().await.unwrap();
        let shown = shown.into_iter().find(|listed| listed.server.id == id);
        let shown = shown.and_then(|listed| listed.confirmable());
        self.servers.confirm(id, &shown.unwrap_or_default()).await
    }

    async fn only(&self) -> Listed {
        self.servers.refresh(true).await.unwrap();
        let mut all = self.servers.list().await.unwrap();
        assert_eq!(all.len(), 1);
        all.remove(0)
    }
}

fn models(listed: &Listed) -> &[Model] {
    &listed
        .state
        .as_ref()
        .unwrap()
        .found
        .as_ref()
        .unwrap()
        .models
}

fn kind(listed: &Listed) -> ServerKind {
    listed.state.as_ref().unwrap().found.as_ref().unwrap().kind
}

fn problem(listed: &Listed) -> &str {
    listed.state.as_ref().unwrap().found.as_ref().unwrap_err()
}

/// Every model with whether it counts as local.
fn local(listed: &Listed) -> Vec<(String, bool)> {
    let trust = listed.trust().unwrap();
    models(listed)
        .iter()
        .map(|model| (model.id.clone(), trust.is_local(kind(listed), model)))
        .collect()
}

#[tokio::test]
async fn ollama_reports_its_models_and_the_context_it_really_uses() {
    let server = FakeModelServer::start().await;
    let mut seeing = ollama_model("eyes:12b", 131_072);
    seeing["capabilities"] = json!(["completion", "vision"]);
    let embedding = json!({"name": "embed:latest", "capabilities": ["embedding"]});
    server.ollama(
        &json!([ollama_model("small:4b", 262_144), seeing, embedding]),
        &json!([{"name": "small:4b", "context_length": 4096}]),
    );
    let device = Device::here();
    device.add("Mine", &server.address()).await;
    let listed = device.only().await;
    assert_eq!(kind(&listed), ServerKind::Ollama);
    assert_eq!(listed.trust(), Some(Trust::ThisDevice));
    let models = models(&listed);
    assert_eq!(models.len(), 2, "{models:?}");
    // It could have 262k, but runs with 4k.
    assert_eq!(models[0].context_tokens, Some(4_096));
    assert_eq!(models[0].max_context_tokens, Some(262_144));
    assert_eq!(models[0].running, Some(true));
    assert_eq!(models[0].coding(), Coding::TooSmall);
    assert_eq!(
        (models[0].images, models[0].tools),
        (Some(false), Some(true))
    );
    // Not running: its context isn't known, and nothing is made up.
    assert_eq!(models[1].context_tokens, None);
    assert_eq!(models[1].running, Some(false));
    assert_eq!(
        (models[1].images, models[1].tools),
        (Some(true), Some(false))
    );
    assert_eq!(models[1].coding(), Coding::NoTools);
}

/// Attack: a cloud model in a local Ollama's list, by name and by what
/// Ollama says about it.
#[tokio::test]
async fn ollamas_cloud_models_count_as_cloud() {
    let server = FakeModelServer::start().await;
    let mut renamed = ollama_model("mine:latest", 262_144);
    renamed["remote_host"] = json!("https://ollama.com:443");
    renamed["remote_model"] = json!("x:31b");
    let mut built_on = ollama_model("built:latest", 262_144);
    built_on["details"]["parent_model"] = json!("x:cloud");
    server.ollama(
        &json!([
            ollama_model("x:cloud", 262_144),
            ollama_model("x:31b-cloud", 262_144),
            renamed,
            built_on,
            ollama_model("x:4b", 262_144)
        ]),
        &json!([]),
    );
    let device = Device::here();
    device.add("", &server.address()).await;
    let listed = device.only().await;
    let expected = [
        ("x:cloud", false),
        ("x:31b-cloud", false),
        ("mine:latest", false),
        ("built:latest", false),
        ("x:4b", true),
    ]
    .map(|(id, local)| (id.to_owned(), local));
    assert_eq!(local(&listed), expected);
}

#[tokio::test]
async fn llama_cpp_with_one_model_and_as_a_router() {
    let server = FakeModelServer::start().await;
    server.answer_json(
        "/props",
        &json!({
            "build_info": "b13604-477ff04", "default_generation_settings": {"n_ctx": 32768},
            "modalities": {"vision": true}, "chat_template_caps": {"supports_tools": true}
        }),
    );
    let one = json!({"id": "a.gguf", "owned_by": "llamacpp", "meta": {"n_ctx_train": 131_072}});
    server.answer_json("/v1/models", &json!({ "data": [one] }));
    let device = Device::here();
    device.add("", &server.address()).await;
    let listed = device.only().await;
    assert_eq!(kind(&listed), ServerKind::LlamaCpp);
    let expected = Model {
        id: "a.gguf".into(),
        context_tokens: Some(32_768),
        max_context_tokens: Some(131_072),
        images: Some(true),
        tools: Some(true),
        running: Some(true),
        remote: false,
        silent: false,
    };
    assert_eq!(models(&listed), [expected]);
    assert_eq!(local(&listed), [("a.gguf".to_owned(), true)]);

    // A router's own /props says nothing about its models.
    let routed = |id: &str, status: &str, output: &str| {
        json!({
            "id": id, "owned_by": "llamacpp", "status": {"value": status},
            "context_length": 16_384,
            "architecture": {"input_modalities": ["text"], "output_modalities": [output]}
        })
    };
    let all = [
        routed("a", "loaded", "text"),
        routed("b", "unloaded", "text"),
        routed("c", "unloaded", "audio"),
    ];
    server.answer_json("/v1/models", &json!({ "data": all }));
    let listed = device.only().await;
    let models = models(&listed);
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].running, Some(true));
    assert_eq!(models[1].running, Some(false));
    assert_eq!(models[1].context_tokens, Some(16_384));
    assert_eq!((models[1].images, models[1].tools), (Some(false), None));
}

fn studio(server: &FakeModelServer) {
    server.answer_json(
        "/api/v1/models",
        &json!({"models": [
            {
                "type": "llm", "key": "maker/x", "max_context_length": 262_144,
                "loaded_instances": [
                    {"id": "x", "config": {"context_length": 65_536}},
                    {"id": "x:2", "config": {"context_length": 8_192}}
                ],
                "capabilities": {"vision": true, "trained_for_tool_use": true}
            },
            {"type": "embedding", "key": "e", "loaded_instances": [], "max_context_length": 2048}
        ]}),
    );
    server.plain(&["maker/x", "e"]);
}

#[tokio::test]
async fn an_lm_studio_counts_as_cloud_until_the_user_confirms_it() {
    let server = FakeModelServer::start().await;
    studio(&server);
    let device = Device::here();
    let id = device.add("", &server.address()).await;
    let listed = device.only().await;
    assert_eq!(kind(&listed), ServerKind::LmStudio);
    // The smaller of two running copies: either may answer.
    assert_eq!(models(&listed)[0].context_tokens, Some(8_192));
    assert_eq!(local(&listed), [("maker/x".to_owned(), false)]);
    assert!(listed.trust().unwrap().confirmable(ServerKind::LmStudio));

    device.confirm(id).await.unwrap();
    assert_eq!(local(&device.only().await), [("maker/x".to_owned(), true)]);
    device
        .store
        .write(move |ctx| model_servers::set_confirmed(ctx, id, None))
        .await
        .unwrap();
    assert_eq!(local(&device.only().await), [("maker/x".to_owned(), false)]);
}

#[tokio::test]
async fn an_older_lm_studio_is_still_one() {
    let server = FakeModelServer::start().await;
    server.answer_json(
        "/api/v0/models",
        &json!({"object": "list", "data": [
            {"id": "x", "type": "vlm", "state": "loaded", "max_context_length": 131_072}
        ]}),
    );
    server.plain(&["x"]);
    let device = Device::here();
    device.add("", &server.address()).await;
    let listed = device.only().await;
    assert_eq!(kind(&listed), ServerKind::LmStudio);
    assert_eq!(local(&listed), [("x".to_owned(), false)]);
    assert_eq!(models(&listed)[0].context_tokens, None);
    assert_eq!(models(&listed)[0].coding(), Coding::WhenRunning);
}

/// Attack: a proxy on loopback that only says OpenAI, or answers like two
/// servers at once.
#[tokio::test]
async fn a_plain_or_contradictory_server_on_loopback_counts_as_cloud() {
    let server = FakeModelServer::start().await;
    server.answer_json(
        "/v1/models",
        &json!({"data": [{"id": "gpt", "max_model_len": 40_000}, {"id": "other"}]}),
    );
    let device = Device::here();
    device.add("", &server.address()).await;
    let listed = device.only().await;
    assert_eq!(kind(&listed), ServerKind::Other);
    let cloud = [("gpt".to_owned(), false), ("other".to_owned(), false)];
    assert_eq!(local(&listed), cloud);
    assert_eq!(models(&listed)[0].coding(), Coding::Yes);
    assert_eq!(models(&listed)[1].coding(), Coding::Unknown);

    studio(&server);
    server.ollama(&json!([ollama_model("x:4b", 262_144)]), &json!([]));
    let listed = device.only().await;
    assert_eq!(
        kind(&listed),
        ServerKind::Several {
            ollama: true,
            llama_cpp: false,
            lm_studio: true
        }
    );
    assert_eq!(local(&listed), [("ignored".to_owned(), false)]);
}

#[tokio::test]
async fn a_server_in_the_network_counts_as_local_only_where_it_was_confirmed() {
    let server = FakeModelServer::start().await;
    server.ollama(&json!([ollama_model("x:4b", 262_144)]), &json!([]));
    let home = Home::new(&server);
    let device = Device::new(home.clone());
    let id = device.add("Box", &home.name("http")).await;
    let is_local = async || local(&device.only().await)[0].1;

    // An Ollama elsewhere isn't believed by itself.
    assert!(!is_local().await);
    assert_eq!(device.only().await.trust(), Some(Trust::Unconfirmed));
    device.confirm(id).await.unwrap();
    assert!(is_local().await);

    // Attack: another machine at the same address in another network.
    *home.card.lock().unwrap() = Some("card b".into());
    assert!(!is_local().await);
    assert_eq!(device.only().await.trust(), Some(Trust::Elsewhere));
    // A network that can't be told from others can't be confirmed either.
    *home.card.lock().unwrap() = None;
    assert!(!is_local().await);
    let refused = device.confirm(id).await;
    assert!(matches!(refused, Err(Refused::Unknown)), "{refused:?}");
    // Back home it holds again, also with a new address from the router.
    *home.card.lock().unwrap() = Some("card a".into());
    *home.ip.lock().unwrap() = "192.168.1.77".parse().unwrap();
    assert!(is_local().await);
}

/// Attack: a public address that answers like Ollama, and a name that leads
/// to the internet after it was confirmed at home.
#[tokio::test]
async fn a_public_address_is_never_local() {
    let server = FakeModelServer::start().await;
    server.ollama(&json!([ollama_model("x:4b", 262_144)]), &json!([]));
    let home = Home::new(&server);
    let device = Device::new(home.clone());
    let id = device.add("Box", &home.name("http")).await;
    device.only().await;
    device.confirm(id).await.unwrap();
    *home.ip.lock().unwrap() = "93.184.215.14".parse().unwrap();
    let before = server.asked().len();
    let listed = device.only().await;
    assert_eq!(problem(&listed), "A server on the internet needs https://.");
    assert_eq!(server.asked().len(), before, "nothing was sent there");
    assert!(device.confirm(id).await.is_err());

    let far = home.name("https");
    let other = Device::new(home);
    let id = other.add("Far", &far).await;
    assert!(matches!(other.confirm(id).await, Err(Refused::Public)));
    let listed = other.only().await;
    assert_eq!(listed.state.unwrap().place, Some(Place::Public));
}

#[tokio::test]
async fn a_server_that_is_down_or_answers_garbage_has_no_models() {
    let server = FakeModelServer::start().await;
    let address = server.address();
    let device = Device::here();
    device.add("", &address).await;
    let no_list = "Something answers there, but not with a list of models.";
    assert_eq!(problem(&device.only().await), no_list);
    for garbage in [
        "",
        "<html>",
        "[]",
        "{}",
        r#"{"models": 7}"#,
        r#"{"data": [{"id": 1}]}"#,
        r#"{"error": "Unexpected endpoint or method."}"#,
    ] {
        for path in [
            "/api/version",
            "/api/tags",
            "/api/ps",
            "/props",
            "/v1/models",
            "/api/v1/models",
            "/api/v0/models",
        ] {
            server.answer(path, 200, garbage);
        }
        assert_eq!(problem(&device.only().await), no_list, "{garbage}");
    }
    server.answer("/v1/models", 200, " ".repeat(5 * 1024 * 1024));
    assert_eq!(problem(&device.only().await), no_list);
    server.answer("/v1/models", 401, "{}");
    assert!(problem(&device.only().await).contains("wants a key"));
    server.answer("/v1/models", 403, "");
    assert!(problem(&device.only().await).contains("refuses requests"));

    server.stop().await;
    assert_eq!(
        problem(&device.only().await),
        "Nothing answers at this address."
    );
}

/// Attack: a server that sends requests on to another address.
#[tokio::test]
async fn redirects_arent_followed() {
    let far = FakeModelServer::start().await;
    far.plain(&["x"]);
    let server = FakeModelServer::start().await;
    server.answer("/v1/models", 307, format!("{}/v1/models", far.address()));
    let device = Device::here();
    device.add("", &server.address()).await;
    assert!(problem(&device.only().await).contains("not with a list"));
    assert!(far.asked().is_empty());
}

#[tokio::test]
async fn model_names_and_context_sizes_are_read_narrowly() {
    let server = FakeModelServer::start().await;
    let long = "x".repeat(300);
    let mut odd: Vec<Value> = ["--flag", "a b", "a\u{202e}b", "a\nb", "", &long]
        .iter()
        .map(|name| ollama_model(name, 262_144))
        .collect();
    odd.extend([
        ollama_model("good:4b", 40_960),
        ollama_model("good:4b", 40_960),
        ollama_model("none:4b", 0),
    ]);
    server.ollama(
        &json!(odd),
        // More than the model has, and nothing at all.
        &json!([
            {"name": "good:4b", "context_length": 1_000_000},
            {"name": "none:4b", "context_length": 0}
        ]),
    );
    let device = Device::here();
    device.add("", &server.address()).await;
    let listed = device.only().await;
    let models = models(&listed);
    let ids: Vec<_> = models.iter().map(|model| model.id.as_str()).collect();
    assert_eq!(ids, ["good:4b", "none:4b"]);
    assert_eq!(models[0].context_tokens, Some(40_960));
    assert_eq!(models[1].context_tokens, None);
    assert_eq!(models[1].coding(), Coding::Unknown);
}

#[tokio::test]
async fn a_removed_model_leaves_the_list_and_so_does_a_removed_server() {
    let server = FakeModelServer::start().await;
    server.ollama(
        &json!([ollama_model("a:4b", 262_144), ollama_model("b:4b", 262_144)]),
        &json!([{"name": "b:4b", "context_length": 32_768}]),
    );
    let device = Device::here();
    let id = device.add("", &server.address()).await;
    assert_eq!(models(&device.only().await).len(), 2);
    // Removed, while it is still in memory.
    server.answer_json(
        "/api/tags",
        &json!({"models": [ollama_model("a:4b", 262_144)]}),
    );
    let listed = device.only().await;
    assert_eq!(models(&listed).len(), 1);
    assert_eq!(models(&listed)[0].id, "a:4b");

    device
        .store
        .write(move |ctx| model_servers::remove(ctx, id))
        .await
        .unwrap();
    device.servers.refresh(true).await.unwrap();
    assert!(device.servers.list().await.unwrap().is_empty());
    assert!(device.servers.watch().borrow().is_empty());
    assert!(matches!(
        device.confirm(id).await,
        Err(Refused::Store(StoreError::NotFound(_)))
    ));
}

#[tokio::test]
async fn a_fresh_list_isnt_read_again() {
    let server = FakeModelServer::start().await;
    server.ollama(&json!([]), &json!([]));
    let device = Device::here();
    device.add("", &server.address()).await;
    device.servers.refresh(false).await.unwrap();
    let once = server.asked().len();
    assert!(once > 0);
    device.servers.refresh(false).await.unwrap();
    assert_eq!(server.asked().len(), once);
    device.servers.refresh(true).await.unwrap();
    assert_eq!(server.asked().len(), 2 * once);
}

/// Attack: a confirmed server that stops saying which of its models run
/// elsewhere, or another program on its port.
#[tokio::test]
async fn the_users_word_is_for_the_kind_of_server_they_saw() {
    let server = FakeModelServer::start().await;
    let mut elsewhere = ollama_model("mine:latest", 262_144);
    elsewhere["remote_host"] = json!("https://ollama.com:443");
    server.ollama(
        &json!([elsewhere, ollama_model("x:4b", 262_144)]),
        &json!([]),
    );
    server.plain(&["mine:latest", "x:4b"]);
    let home = Home::new(&server);
    let device = Device::new(home.clone());
    let id = device.add("Box", &home.name("http")).await;
    device.only().await;
    device.confirm(id).await.unwrap();
    let as_ollama = [("mine:latest".to_owned(), false), ("x:4b".to_owned(), true)];
    assert_eq!(local(&device.only().await), as_ollama);

    server.answer("/api/tags", 500, "");
    let cloud = [
        ("mine:latest".to_owned(), false),
        ("x:4b".to_owned(), false),
    ];
    assert_eq!(local(&device.only().await), cloud);

    // It answers like two kinds: what either says still counts, also after
    // the user confirms it as it is, and for a model that can't chat.
    studio(&server);
    server.plain(&["mine:latest", "x:4b"]);
    for can in ["completion", "embedding"] {
        let mut elsewhere = ollama_model("mine:latest", 262_144);
        elsewhere["remote_host"] = json!("https://ollama.com:443");
        elsewhere["capabilities"] = json!([can]);
        server.answer_json("/api/tags", &json!({"models": [elsewhere]}));
        assert_eq!(local(&device.only().await)[0], cloud[0]);
        if can == "completion" {
            device.confirm(id).await.unwrap();
        }
        assert_eq!(local(&device.only().await), as_ollama, "{can}");
    }
    // Then like none of them: that isn't what was confirmed.
    server.answer("/api/tags", 500, "");
    server.answer("/api/v1/models", 500, "");
    assert_eq!(local(&device.only().await), cloud);
}

/// Attack: the server, or the network, changes between what the user saw
/// and their tap, whether the list was read again meanwhile or not.
#[tokio::test]
async fn only_a_server_as_it_was_shown_is_confirmed() {
    let server = FakeModelServer::start().await;
    let mut elsewhere = ollama_model("mine:latest", 262_144);
    elsewhere["remote_host"] = json!("https://ollama.com:443");
    server.ollama(&json!([elsewhere]), &json!([]));
    server.plain(&["mine:latest"]);
    let home = Home::new(&server);
    let device = Device::new(home.clone());
    let id = device.add("Box", &home.name("http")).await;
    let refused = async |shown: &str| {
        let refused = device.servers.confirm(id, shown).await;
        assert!(matches!(refused, Err(Refused::Changed)), "{refused:?}");
    };
    refused("").await;
    let shown = device.only().await.confirmable().unwrap();

    *home.card.lock().unwrap() = Some("card b".into());
    refused(&shown).await;
    device.only().await;
    refused(&shown).await;
    *home.card.lock().unwrap() = Some("card a".into());

    server.answer("/api/tags", 500, "");
    refused(&shown).await;
    let cloud = [("mine:latest".to_owned(), false)];
    assert_eq!(local(&device.only().await), cloud);
    refused(&shown).await;
}

/// Attack: a server that answers like three kinds, then stops being the one
/// that says which models run elsewhere.
#[tokio::test]
async fn a_server_of_several_kinds_is_confirmed_as_just_those() {
    let server = FakeModelServer::start().await;
    let mut elsewhere = ollama_model("mine", 262_144);
    elsewhere["remote_host"] = json!("https://ollama.com:443");
    server.ollama(&json!([elsewhere]), &json!([]));
    studio(&server);
    server.answer_json("/props", &json!({"build_info": "b1"}));
    server.answer_json(
        "/v1/models",
        &json!({"data": [{"id": "mine", "owned_by": "llamacpp"}]}),
    );
    let device = Device::here();
    let id = device.add("", &server.address()).await;
    device.only().await;
    device.confirm(id).await.unwrap();
    let listed = device.only().await;
    assert_eq!(listed.trust(), Some(Trust::Confirmed));
    assert_eq!(local(&listed), [("mine".to_owned(), false)]);
    server.answer("/api/tags", 500, "");
    assert_eq!(local(&device.only().await), [("mine".to_owned(), false)]);
}

/// Attack: lists as long as an answer may be, which are compared.
#[tokio::test]
async fn long_lists_dont_hold_the_core_up() {
    let server = FakeModelServer::start().await;
    let name = |i: usize| format!("m{i}");
    let tags: Vec<_> = (0..60_000)
        .map(|i| json!({"name": name(i), "remote_host": "x"}))
        .collect();
    let running: Vec<_> = (0..60_000)
        .map(|i| json!({"name": name(i + 60_000)}))
        .collect();
    server.ollama(&json!(tags), &json!(running));
    studio(&server);
    let plain: Vec<_> = (60_000..120_000).map(name).collect();
    server.plain(&plain.iter().map(String::as_str).collect::<Vec<_>>());
    let device = Device::here();
    device.add("", &server.address()).await;
    let started = std::time::Instant::now();
    let listed = device.only().await;
    // Compared one by one, it takes minutes.
    assert!(started.elapsed() < std::time::Duration::from_secs(20));
    assert_eq!(models(&listed).len(), 500);
}

/// `ollama_reports_…` again, in a process that is told
/// to use a proxy: nothing may go there.
#[tokio::test]
async fn a_proxy_in_the_environment_isnt_used() {
    let proxy = FakeModelServer::start().await;
    let mut run = tokio::process::Command::new(std::env::current_exe().unwrap());
    run.args([
        "--exact",
        "ollama_reports_its_models_and_the_context_it_really_uses",
    ])
    .env_remove("NO_PROXY")
    .env_remove("no_proxy");
    for name in ["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"] {
        run.env(name, proxy.address());
    }
    let run = run.kill_on_drop(true).output().await.unwrap();
    assert!(run.status.success(), "{run:?}");
    assert!(String::from_utf8_lossy(&run.stdout).contains("1 passed"));
    assert!(proxy.asked().is_empty(), "{:?}", proxy.asked());
}

/// Only an Ollama on this device is this device's own: one that a name or an
/// address leads to elsewhere never adds itself.
#[tokio::test]
async fn an_ollama_elsewhere_is_never_found_as_this_devices_own() {
    let server = FakeModelServer::start().await;
    server.ollama(&json!([]), &json!([]));
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(StoreConfig {
        path: dir.path().join("core.sqlite"),
        clock: ManualClock::new(),
        ids: Arc::new(RandomIds),
        readers: 1,
    })
    .unwrap();
    let home = Home::new(&server);
    let elsewhere = ServerAddress::parse(&home.name("http")).unwrap();
    let away = ModelServers::new(store.clone(), home);
    assert!(!away.finds_ollama(&elsewhere).await);
    let here = ServerAddress::parse(&server.address()).unwrap();
    let own = ModelServers::new(store, Arc::new(SystemNetwork));
    assert!(own.finds_ollama(&here).await);
}

fn shown(server: &FakeModelServer) -> usize {
    let asked = server.asked();
    asked.iter().filter(|one| *one == "POST /api/show").count()
}

/// Ollama's list has no size for some models: each is asked once.
#[tokio::test]
async fn a_size_the_list_leaves_out_is_asked_for_and_kept() {
    let server = FakeModelServer::start().await;
    let list = |digest: &str| {
        json!([
            ollama_model("known:4b", 262_144),
            sizeless("mlx:4b", digest),
            sizeless("tiny:1b", "t"),
            sizeless("far:cloud", "c"),
        ])
    };
    server.ollama(&list("one"), &json!([]));
    server.shows("mlx:4b", 131_072);
    server.shows("tiny:1b", 8_192);
    server.shows("far:cloud", 262_144);
    let device = Device::here();
    device.add("", &server.address()).await;
    let listed = device.only().await;
    let found = models(&listed);
    let sizes: Vec<_> = found.iter().map(|m| m.max_context_tokens).collect();
    let expected = [Some(262_144), Some(131_072), Some(8_192), None];
    assert_eq!(sizes, expected);
    assert_eq!(found[1].context_tokens, None, "that is known once it runs");
    let fits: Vec<_> = found.iter().map(Model::coding).collect();
    let expected = [
        Coding::WhenRunning,
        Coding::WhenRunning,
        Coding::TooSmall,
        Coding::Unknown,
    ];
    assert_eq!(fits, expected);
    // Nobody asks about a cloud model: that could go over the internet.
    assert_eq!(shown(&server), 2);

    assert_eq!(models(&device.only().await), found);
    assert_eq!(shown(&server), 2, "kept");
    // Another model under the same name.
    server.ollama(&list("two"), &json!([]));
    server.shows("mlx:4b", 65_536);
    let listed = device.only().await;
    assert_eq!(models(&listed)[1].max_context_tokens, Some(65_536));
    assert_eq!(shown(&server), 3);
}

/// One model without an answer, and answers with nothing in them, leave the
/// others and the list alone.
#[tokio::test]
async fn a_model_that_doesnt_say_its_size_holds_up_no_other() {
    let server = FakeModelServer::start().await;
    let odd = [
        ("text:4b", 200, "not json"),
        ("gone:4b", 404, "{}"),
        ("none:4b", 200, r#"{"model_info": {}}"#),
        (
            "words:4b",
            200,
            r#"{"model_info": {"general.architecture": "a", "a.context_length": "many"}}"#,
        ),
        (
            "huge:4b",
            200,
            r#"{"model_info": {"general.architecture": "a", "a.context_length": 9000000000000}}"#,
        ),
        (
            "other:4b",
            200,
            r#"{"model_info": {"general.architecture": "a", "b.context_length": 65536}}"#,
        ),
    ];
    let mut list = vec![sizeless("never:4b", "n"), sizeless("good:4b", "g")];
    server.shows_never("never:4b");
    server.shows("good:4b", 65_536);
    for (name, status, body) in odd {
        list.push(sizeless(name, name));
        server.shows_answer(name, status, body);
    }
    server.ollama(&json!(list), &json!([]));
    let device = Device::here();
    device.add("", &server.address()).await;
    let listed = device.only().await;
    let found = models(&listed);
    assert_eq!(found.len(), 8);
    for model in found {
        let known = (model.id == "good:4b").then_some(65_536);
        assert_eq!(model.max_context_tokens, known, "{}", model.id);
    }
    assert_eq!(found[0].coding(), Coding::Unknown);
    // Not asked again at once, so the next list isn't slow either.
    let asked = shown(&server);
    device.only().await;
    assert_eq!(shown(&server), asked);
}
