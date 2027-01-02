//! One model for one launch, behind the launch's real proxy, with a fake
//! server behind it. Whoever holds the token may be hostile (#509).

#![allow(clippy::unwrap_used)]

use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aitvaras_model::RandomIds;
use aitvaras_model::model_server::ServerAddress;
use aitvaras_models::{ModelRoute, ModelServers, Network, NoModel, Priority, Wanted};
use aitvaras_sandbox::proxy::{Answers, GATEWAY_HOST, HostList, Proxy};
use aitvaras_store::{Store, StoreConfig, model_servers};
use aitvaras_testkit::ManualClock;
use aitvaras_testkit::model_server::{Chats, FakeModelServer, ollama_model};
use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UnixListener};
use uuid::Uuid;

const CHATS: &str = "/v1/chat/completions";
const SMALL: &str = "small:4b";

/// The fake server in the user's network, which can change.
#[derive(Debug)]
struct Home {
    server: SocketAddr,
    card: Mutex<String>,
}

#[async_trait]
impl Network for Home {
    async fn addresses(&self, _: &str, _: u16) -> std::io::Result<Vec<IpAddr>> {
        Ok(vec!["192.168.1.20".parse().unwrap()])
    }
    async fn connect(&self, _: SocketAddr) -> std::io::Result<SocketAddr> {
        TcpStream::connect(self.server).await?;
        Ok(self.server)
    }
    async fn identity(&self, _: IpAddr) -> Option<String> {
        Some(self.card.lock().unwrap().clone())
    }
}

/// An Ollama with a small model that runs, a large one, and one of its
/// cloud's.
struct Device {
    server: FakeModelServer,
    home: Arc<Home>,
    store: Store,
    servers: Arc<ModelServers>,
    id: Uuid,
    _dir: tempfile::TempDir,
}

fn running(name: &str, context: u64) -> Value {
    json!({"name": name, "context_length": context})
}

impl Device {
    async fn new() -> Self {
        let device = Self::unconfirmed().await;
        let shown = device.servers.list().await.unwrap()[0]
            .confirmable()
            .unwrap();
        let confirmed = device.servers.confirm(device.id, &shown);
        confirmed.await.unwrap();
        device
    }

    /// Its models count as cloud.
    async fn unconfirmed() -> Self {
        let server = FakeModelServer::start().await;
        server.ollama(
            &json!([
                ollama_model(SMALL, 262_144),
                ollama_model("big:30b", 262_144),
                ollama_model("big:cloud", 262_144),
            ]),
            &json!([running(SMALL, 40_000), running("big:30b", 40_000)]),
        );
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(StoreConfig {
            path: dir.path().join("core.sqlite"),
            clock: ManualClock::new(),
            ids: Arc::new(RandomIds),
            readers: 1,
        })
        .unwrap();
        let home = Arc::new(Home {
            server: server.at,
            card: Mutex::new("card a".into()),
        });
        let servers = ModelServers::new(store.clone(), home.clone());
        let address = format!("http://box.example:{}", server.at.port());
        let address = ServerAddress::parse(&address).unwrap();
        let id = store
            .write(move |ctx| model_servers::add(ctx, "Box", &address))
            .await
            .unwrap()
            .id;
        servers.refresh(true).await.unwrap();
        Device {
            server,
            home,
            store,
            servers,
            id,
            _dir: dir,
        }
    }

    async fn route(&self, model: &str) -> Result<ModelRoute, NoModel> {
        let wanted = Wanted {
            server: self.id,
            model: model.into(),
            min_context_tokens: 32_000,
            priority: Priority::Chat,
        };
        self.servers.route(wanted).await
    }

    async fn launch(&self) -> Launch {
        Launch::new(self.route(SMALL).await.unwrap(), None)
    }
}

/// The port of one launch and its token.
struct Launch {
    proxy: Proxy,
    token: String,
}

fn hello(model: &str) -> Value {
    json!({"model": model, "stream": true, "messages": [{"role": "user", "content": "Hi"}]})
}

impl Launch {
    fn new(route: ModelRoute, gateway: Option<PathBuf>) -> Self {
        let token = route.token().to_owned();
        let hosts = HostList::new(["allowed.invalid"]);
        let proxy = Proxy::with_model(hosts, gateway, Some(Arc::new(route))).unwrap();
        Launch { proxy, token }
    }

    fn post(&self, body: &Value) -> reqwest::RequestBuilder {
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        client
            .post(format!("{}{CHATS}", self.proxy.url()))
            .bearer_auth(&self.token)
            .header("content-type", "application/json")
            .body(body.to_string())
    }

    async fn status(&self, body: &Value) -> u16 {
        self.post(body).send().await.unwrap().status().as_u16()
    }

    /// The first line of what a request written by hand gets.
    async fn raw(&self, request: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", self.proxy.port()))
            .await
            .unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut answer = vec![0; 200];
        let read = stream.read(&mut answer).await.unwrap_or(0);
        let answer = String::from_utf8_lossy(&answer[..read]).into_owned();
        answer.lines().next().unwrap_or_default().to_owned()
    }

    async fn code(&self, method: &str, target: &str) -> String {
        let line = self
            .raw(&format!(
                "{method} {target} HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {}\r\n\
                 Content-Length: 0\r\nConnection: close\r\n\r\n",
                self.token
            ))
            .await;
        line.split(' ').nth(1).unwrap_or_default().to_owned()
    }
}

/// Ends a test that would otherwise hang.
async fn soon<T>(what: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(30), what)
        .await
        .expect("it hangs")
}

#[tokio::test]
async fn a_launch_chats_with_its_model() {
    let device = Device::new().await;
    let route = device.route(SMALL).await.unwrap();
    assert_eq!(route.context_tokens(), 40_000);
    assert!(route.tools() && !route.images() && route.local());
    assert!(!format!("{route:?}").contains(route.token()));
    let launch = Launch::new(route, None);

    let answer = launch.post(&hello(SMALL)).send().await.unwrap();
    assert_eq!(answer.headers()["content-type"], "text/event-stream");
    assert!(answer.headers().get("x-secret").is_none());
    let text = answer.text().await.unwrap();
    assert!(
        text.contains("one") && text.contains("two") && text.ends_with("[DONE]\n\n"),
        "{text}"
    );
    assert_eq!(device.server.chatted(), [hello(SMALL)]);
    assert_eq!(launch.code("GET", "/v1/models").await, "200");
}

/// Attack: the token of another launch, of one that ended, or a made-up
/// one, also on the port of a launch that is running.
#[tokio::test]
async fn a_token_opens_only_its_own_launch() {
    let device = Device::new().await;
    let (mine, other, ended) = (
        device.launch().await,
        device.launch().await,
        device.launch().await,
    );
    let gone = format!("{}{CHATS}", ended.proxy.url());
    let old = ended.token.clone();
    drop(ended);
    for token in ["", "x", &other.token, &old, &mine.token[1..]] {
        let request = mine.post(&hello(SMALL));
        let mut request = request.build().unwrap();
        let value = format!("Bearer {token}").parse().unwrap();
        request.headers_mut().insert("authorization", value);
        let answer = reqwest::Client::builder().no_proxy().build().unwrap();
        let answer = answer.execute(request).await.unwrap();
        assert_eq!(answer.status(), 401, "{token:?}");
    }
    let none = "GET /v1/models HTTP/1.1\r\nHost: x\r\n\r\n";
    assert!(mine.raw(none).await.contains("401"));
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    // Its port may be another program's by now, but not its model's.
    let late = client.post(gone).bearer_auth(&old).body("{}").send().await;
    assert!(late.is_err() || !late.unwrap().status().is_success());
    assert!(device.server.chatted().is_empty());
}

/// Attack: a request that runs on when its launch ends.
#[tokio::test]
async fn a_request_ends_with_its_launch() {
    let device = Device::new().await;
    device.server.chats(Chats::Hang);
    let launch = device.launch().await;
    let mut answer = launch.post(&hello(SMALL)).send().await.unwrap();
    answer.chunk().await.unwrap();
    drop(launch);
    soon(device.server.client_left()).await;
    assert!(soon(answer.chunk()).await.is_err());
}

/// Attack: another model of the server, one of Ollama's cloud included.
#[tokio::test]
async fn a_token_opens_only_its_own_model() {
    let device = Device::new().await;
    let launch = device.launch().await;
    for model in ["big:30b", "big:cloud", "SMALL:4b", "", "small:4b "] {
        assert_eq!(launch.status(&hello(model)).await, 400, "{model:?}");
    }
    assert_eq!(launch.status(&json!([])).await, 400);
    assert!(device.server.chatted().is_empty());
}

/// Attack: anything else the server can do, such as load, copy or delete
/// models.
#[tokio::test]
async fn only_the_two_paths_answer() {
    let device = Device::new().await;
    let launch = device.launch().await;
    let before = device.server.asked().len();
    for (method, target, code) in [
        ("GET", "/v1/../api/tags", "404"),
        ("GET", "/v1/%2e%2e/api/tags", "404"),
        ("GET", "/v1/models/", "404"),
        ("GET", "/v1/models?x=1", "404"),
        ("DELETE", "/v1/models", "404"),
        ("POST", "/v1/embeddings", "404"),
        ("GET", CHATS, "404"),
        ("GET", "/api/tags", "403"),
        ("DELETE", "/api/delete", "403"),
        ("GET", "http://192.0.2.1/v1/models", "403"),
    ] {
        assert_eq!(launch.code(method, target).await, code, "{method} {target}");
    }
    assert_eq!(device.server.asked().len(), before);
}

/// Attack: a tunnel with the model's token: to a host that isn't allowed, or
/// to the gateway on a connection the model already answered on.
#[tokio::test]
async fn the_token_opens_no_tunnel() {
    let device = Device::new().await;
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("gateway.sock");
    let gateway = UnixListener::bind(&socket).unwrap();
    let route = device.route(SMALL).await.unwrap();
    let launch = Launch::new(route, Some(socket));
    assert_eq!(launch.code("CONNECT", "forbidden.invalid:443").await, "403");
    let at = device.server.at.to_string();
    assert_eq!(launch.code("CONNECT", &at).await, "403");

    let mut stream = TcpStream::connect(("127.0.0.1", launch.proxy.port()))
        .await
        .unwrap();
    let auth = format!("Authorization: Bearer {}\r\n", launch.token);
    let first = format!("GET /v1/models HTTP/1.1\r\nHost: x\r\n{auth}\r\n");
    let second = format!(
        "CONNECT {GATEWAY_HOST}:443 HTTP/1.1\r\nHost: x\r\n{auth}Connection: close\r\n\r\n"
    );
    stream
        .write_all(format!("{first}{second}").as_bytes())
        .await
        .unwrap();
    let mut both = String::new();
    soon(stream.read_to_string(&mut both)).await.unwrap();
    assert_eq!(both.matches("HTTP/1.1 200").count(), 1, "{both}");
    assert_eq!(both.matches("HTTP/1.1 404").count(), 1, "{both}");
    assert!(futures::FutureExt::now_or_never(gateway.accept()).is_none());
}

#[tokio::test]
async fn a_server_that_is_down_or_breaks_off_holds_nobody_up() {
    let device = Device::new().await;
    let launch = device.launch().await;
    device.server.chats(Chats::CutOff);
    let answer = launch.post(&hello(SMALL)).send().await.unwrap();
    assert!(answer.text().await.is_err(), "it looks complete");

    device.server.answer("/api/tags", 500, "");
    device.server.answer("/v1/models", 500, "");
    assert_eq!(soon(launch.status(&hello(SMALL))).await, 502);
    assert!(matches!(
        device.route(SMALL).await,
        Err(NoModel::Unreachable(_))
    ));

    let tags = json!({"models": [ollama_model(SMALL, 262_144)]});
    device.server.answer_json("/api/tags", &tags);
    device.server.chats(Chats::Whole);
    assert_eq!(soon(launch.status(&hello(SMALL))).await, 200);

    let Device { server, .. } = device;
    server.stop().await;
    assert_eq!(soon(launch.status(&hello(SMALL))).await, 502);
}

/// Stop: the harness hangs up, on an answer or while it waits for its turn.
#[tokio::test]
async fn stop_frees_the_queue() {
    let device = Device::new().await;
    device.server.chats(Chats::Hang);
    let (first, second, third) = (
        device.launch().await,
        device.launch().await,
        device.launch().await,
    );
    let mut runs = first.post(&hello(SMALL)).send().await.unwrap();
    runs.chunk().await.unwrap();
    let mut waits = Box::pin(second.post(&hello(SMALL)).send());
    let early = tokio::time::timeout(Duration::from_millis(300), &mut waits).await;
    assert!(early.is_err(), "two at once");
    assert_eq!(device.server.chatted().len(), 1);
    drop(waits);
    device.server.chats(Chats::Whole);
    drop(runs);
    soon(device.server.client_left()).await;
    assert_eq!(soon(third.status(&hello(SMALL))).await, 200);
    // The one that gave up was never sent.
    assert_eq!(device.server.chatted().len(), 2);
}

/// Stop while the model loads: before the launch, and again when it was
/// unloaded meanwhile. The server hears of it, and the next one isn't held up.
#[tokio::test]
async fn stop_ends_a_load() {
    let device = Device::new().await;
    let launch = device.launch().await;
    device.server.answer_json("/api/ps", &json!({"models": []}));
    device.server.loads_forever(true);
    let mut route = Box::pin(device.route(SMALL));
    let early = tokio::time::timeout(Duration::from_millis(300), &mut route).await;
    assert!(early.is_err(), "it loads");
    drop(route);
    soon(device.server.client_left()).await;

    let mut request = Box::pin(launch.post(&hello(SMALL)).send());
    let early = tokio::time::timeout(Duration::from_millis(300), &mut request).await;
    assert!(early.is_err(), "it loads again");
    drop(request);
    soon(device.server.client_left()).await;

    device.server.loads_forever(false);
    device.server.loads(&json!([running(SMALL, 40_000)]));
    device.server.answer("/api/generate", 200, "{}");
    assert_eq!(soon(launch.status(&hello(SMALL))).await, 200);
    assert_eq!(device.server.chatted().len(), 1);
}

/// A model that is silent for long isn't stuck while its server answers, also
/// for the chat that waits behind it. A server that hangs, or another one in
/// its place, gives no sign.
#[tokio::test]
async fn a_server_that_answers_is_a_sign_of_life_while_a_request_is_open() {
    let device = Device::new().await;
    device.servers.set_look_every(Duration::from_millis(20));
    device.server.chats(Chats::Hang);
    let (route, behind) = (
        device.route(SMALL).await.unwrap(),
        device.route(SMALL).await.unwrap(),
    );
    let launch = Launch::new(route.clone(), None);
    let waits = Launch::new(behind.clone(), None);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(route.last_sign(), None, "no request is open");

    let mut answer = launch.post(&hello(SMALL)).send().await.unwrap();
    answer.chunk().await.unwrap();
    let body = hello(SMALL);
    let mut queued = Box::pin(waits.status(&body));
    let signs = async |route: &ModelRoute| {
        let before = route.last_sign();
        while route.last_sign() == before {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let both = async {
        signs(&route).await;
        signs(&route).await;
        signs(&behind).await;
    };
    tokio::select! {
        status = &mut queued => panic!("it didn't wait: {status}"),
        () = soon(both) => {}
    }
    drop(queued);

    // What was asked before may still come.
    let settled = async |route: &ModelRoute| {
        tokio::time::sleep(Duration::from_millis(200)).await;
        let last = route.last_sign();
        tokio::time::sleep(Duration::from_millis(300)).await;
        route.last_sign() == last
    };
    *device.home.card.lock().unwrap() = "card b".into();
    assert!(settled(&route).await, "another device has its address");
    *device.home.card.lock().unwrap() = "card a".into();
    soon(signs(&route)).await;
    device.server.hangs("/v1/models");
    assert!(settled(&route).await, "it accepts and says nothing");
    device.server.plain(&[SMALL]);
    // The question that hung is given up first.
    soon(signs(&route)).await;
    drop(answer);
    soon(device.server.client_left()).await;
    assert!(settled(&route).await, "no request is open any more");
}

/// Attack: use the question whether the server is there to reach a device that
/// took its address, or after the launch. Neither is asked anything, and the
/// server itself hears nothing but the plain question.
#[tokio::test]
async fn only_the_launchs_server_is_asked_and_only_while_the_launch_runs() {
    let device = Device::new().await;
    device.servers.set_look_every(Duration::from_millis(20));
    device.server.chats(Chats::Hang);
    device.server.plain(&[SMALL]);
    let route = device.route(SMALL).await.unwrap();
    let launch = Launch::new(route.clone(), None);
    let body = hello(SMALL);
    let mut answer = launch.post(&body).send().await.unwrap();
    answer.chunk().await.unwrap();
    let before = device.server.asked().len();
    let asked = async |more: usize| {
        while device.server.asked().len() < before + more {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    soon(asked(3)).await;
    let asked = device.server.asked();
    assert!(
        asked[before..].iter().all(|a| a == "GET /v1/models"),
        "{asked:?}"
    );

    let silent = async || {
        tokio::time::sleep(Duration::from_millis(200)).await;
        let before = device.server.asked().len();
        tokio::time::sleep(Duration::from_millis(300)).await;
        device.server.asked().len() == before
    };
    *device.home.card.lock().unwrap() = "card b".into();
    assert!(silent().await, "another device has its address");
    *device.home.card.lock().unwrap() = "card a".into();
    assert!(!silent().await, "its own server is back");
    // The CLI still holds its connection.
    drop(launch);
    assert!(silent().await, "the launch has ended");
    drop(answer);
}

/// Attack: fill the memory with requests that wait.
#[tokio::test]
async fn a_launch_has_only_a_few_requests_waiting() {
    let device = Device::new().await;
    device.server.chats(Chats::Hang);
    let launch = device.launch().await;
    let mut runs = launch.post(&hello(SMALL)).send().await.unwrap();
    runs.chunk().await.unwrap();
    let body = hello(SMALL);
    let mut waiting: futures::stream::FuturesUnordered<_> =
        (0..8).map(|_| launch.status(&body)).collect();
    let refused = async {
        for _ in 0..4 {
            assert_eq!(futures::StreamExt::next(&mut waiting).await, Some(429));
        }
    };
    soon(refused).await;
    let early = tokio::time::timeout(
        Duration::from_millis(300),
        futures::StreamExt::next(&mut waiting),
    );
    assert!(early.await.is_err(), "the others wait");
}

/// A model whose size nobody knows is loaded and checked, like one that
/// doesn't run.
#[tokio::test]
async fn a_model_without_a_size_is_loaded_and_checked() {
    let device = Device::new().await;
    let server = &device.server;
    let ran = || {
        let asked = server.asked();
        asked.iter().filter(|one| one.contains("/generate")).count()
    };
    let without = aitvaras_testkit::model_server::ollama_model_without_size(SMALL, "d");
    server.ollama(&json!([without]), &json!([]));
    server.shows_answer(SMALL, 500, "");
    server.answer_json("/api/generate", &json!({"done": true}));
    server.loads(&json!([running(SMALL, 40_000)]));
    let route = device.route(SMALL).await.unwrap();
    assert_eq!((route.context_tokens(), ran()), (40_000, 1));
    server.answer_json("/api/ps", &json!({"models": []}));
    server.loads(&json!([running(SMALL, 8_192)]));
    let small = device.route(SMALL).await;
    assert!(
        matches!(small, Err(NoModel::SmallContext { has: 8_192, .. })),
        "{small:?}"
    );
}

/// A server that lists names only: it is loaded for its size once, not with
/// every message, and its row says so then.
#[tokio::test]
async fn a_model_that_never_tells_its_size_is_loaded_once() {
    let device = Device::new().await;
    let server = &device.server;
    for path in ["/api/tags", "/api/ps", "/api/version"] {
        server.answer(path, 404, "");
    }
    server.plain(&[SMALL]);
    server.answer_json("/v1/chat/completions", &json!({"choices": []}));
    let loads = || {
        let asked = server.asked();
        asked.iter().filter(|one| one.contains("/chat/")).count()
    };
    let silent = async || {
        let listed = device.servers.list().await.unwrap();
        listed[0]
            .state
            .as_ref()
            .unwrap()
            .found
            .as_ref()
            .unwrap()
            .models[0]
            .silent
    };
    for _ in 0..3 {
        let route = device.route(SMALL).await;
        assert!(matches!(route, Err(NoModel::UnknownContext)), "{route:?}");
    }
    assert_eq!(loads(), 1);
    device.servers.refresh(true).await.unwrap();
    assert!(silent().await);
}

/// Ollama doesn't say what runs while it loads another model. That isn't a
/// server that can't say: the next message loads the model as ever, also one
/// without a size.
#[tokio::test]
async fn one_unanswered_question_doesnt_block_a_model() {
    let known = ollama_model(SMALL, 262_144);
    let unknown = aitvaras_testkit::model_server::ollama_model_without_size(SMALL, "d");
    for model in [known, unknown] {
        let Device {
            server,
            servers,
            id,
            _dir,
            ..
        } = Device::new().await;
        let server = Arc::new(server);
        server.ollama(&json!([model]), &json!([]));
        server.shows_answer(SMALL, 500, "");
        server.answer_json("/api/generate", &json!({"done": true}));
        let blocks = Arc::downgrade(&server);
        server.on_load(move || blocks.upgrade().unwrap().answer("/api/ps", 0, ""));
        let wanted = || Wanted {
            server: id,
            model: SMALL.into(),
            min_context_tokens: 32_000,
            priority: Priority::Chat,
        };
        assert!(servers.route(wanted()).await.is_err());
        server.answer_json("/api/ps", &json!({"models": []}));
        server.loads(&json!([running(SMALL, 40_000)]));
        let route = servers.route(wanted()).await.unwrap();
        assert_eq!(route.context_tokens(), 40_000);
    }
}

/// Loading one that runs elsewhere would only cost the user money.
#[tokio::test]
async fn a_model_elsewhere_without_a_size_is_never_loaded_to_learn_it() {
    let device = Device::new().await;
    let server = &device.server;
    let mut without = aitvaras_testkit::model_server::ollama_model_without_size(SMALL, "d");
    without["remote_host"] = json!("https://ollama.com:443");
    server.ollama(&json!([without]), &json!([]));
    server.answer_json("/api/generate", &json!({"done": true}));
    server.loads(&json!([running(SMALL, 40_000)]));
    let route = device.route(SMALL).await;
    assert!(matches!(route, Err(NoModel::UnknownContext)), "{route:?}");
    let asked = server.asked();
    assert!(
        !asked.iter().any(|one| one.contains("/generate")),
        "{asked:?}"
    );
}

/// The context is what the model runs with, so it is loaded to learn it.
#[tokio::test]
async fn the_context_is_known_before_the_launch() {
    let device = Device::new().await;
    let run = |models: Value| {
        let running = json!({"models": models});
        device.server.answer_json("/api/ps", &running);
    };
    run(json!([]));
    device
        .server
        .answer_json("/api/generate", &json!({"done": true}));
    let gone = device.route(SMALL).await;
    assert!(matches!(gone, Err(NoModel::PushedOut)), "{gone:?}");
    run(json!([{"name": SMALL}]));
    let unknown = device.route(SMALL).await;
    assert!(
        matches!(unknown, Err(NoModel::UnknownContext)),
        "{unknown:?}"
    );
    run(json!([]));
    device.server.loads(&json!([running(SMALL, 33_000)]));
    assert_eq!(device.route(SMALL).await.unwrap().context_tokens(), 33_000);
    run(json!([running(SMALL, 4_096)]));
    let small = device.route(SMALL).await;
    assert!(
        matches!(
            small,
            Err(NoModel::SmallContext {
                has: 4_096,
                needs: 32_000
            })
        ),
        "{small:?}"
    );
    run(json!([]));
    device.server.answer("/api/generate", 500, "");
    assert!(matches!(device.route(SMALL).await, Err(NoModel::NotLoaded)));
    assert!(matches!(
        device.route("gone").await,
        Err(NoModel::ModelGone(_))
    ));
    // One in Ollama's cloud isn't loaded, and says that it isn't local.
    let cloud = device.route("big:cloud").await.unwrap();
    assert!(!cloud.local());
}

/// Attack: the same with a server the user never confirmed, whose models
/// don't count as local anyway.
#[tokio::test]
async fn a_cloud_model_isnt_taken_from_another_network_either() {
    let device = Device::unconfirmed().await;
    let launch = device.launch().await;
    assert_eq!(launch.status(&hello(SMALL)).await, 200);
    *device.home.card.lock().unwrap() = "card b".into();
    assert_eq!(launch.status(&hello(SMALL)).await, 502);
    assert_eq!(device.server.chatted().len(), 1);
}

/// The model comes back with less context than the launch was told, or was
/// started again with less.
#[tokio::test]
async fn a_model_with_less_context_than_before_gets_nothing() {
    let device = Device::new().await;
    let launch = device.launch().await;
    let run = |models: Value| {
        let running = json!({"models": models});
        device.server.answer_json("/api/ps", &running);
    };
    device
        .server
        .answer_json("/api/generate", &json!({"done": true}));
    run(json!([]));
    device.server.loads(&json!([running(SMALL, 4_096)]));
    assert_eq!(launch.status(&hello(SMALL)).await, 502, "loaded again");
    assert_eq!(launch.status(&hello(SMALL)).await, 502, "runs with less");
    assert!(device.server.chatted().is_empty());
    run(json!([]));
    device.server.loads(&json!([running(SMALL, 40_000)]));
    assert_eq!(launch.status(&hello(SMALL)).await, 200);
}

/// The server has room for one model, and another chat's takes it as soon
/// as this one is loaded.
#[tokio::test]
async fn a_model_that_is_pushed_out_is_loaded_again() {
    let device = Device::new().await;
    let launch = device.launch().await;
    let nothing = json!({"models": []});
    device.server.answer_json("/api/ps", &nothing);
    device
        .server
        .answer_json("/api/generate", &json!({"done": true}));
    let other = json!([running("big:30b", 40_000)]);
    device.server.loads(&other);
    device.server.loads(&json!([running(SMALL, 40_000)]));
    assert_eq!(launch.status(&hello(SMALL)).await, 200);
    // The same when a launch starts.
    device.server.answer_json("/api/ps", &nothing);
    device.server.loads(&other);
    device.server.loads(&json!([running(SMALL, 40_000)]));
    assert_eq!(device.route(SMALL).await.unwrap().context_tokens(), 40_000);
    // It never stays: the request fails and says why, and nothing is sent.
    device.server.answer_json("/api/ps", &nothing);
    device.server.loads(&other);
    let failed = launch.post(&hello(SMALL)).send().await.unwrap();
    assert_eq!(failed.status(), 502);
    let why = failed.text().await.unwrap();
    assert!(why.contains("unloaded the model again"), "{why}");
    assert_eq!(device.server.chatted().len(), 1);
}

/// Attack: the device joins another network while the model loads.
#[tokio::test]
async fn a_model_loaded_in_another_network_gets_nothing() {
    let device = Device::unconfirmed().await;
    let launch = device.launch().await;
    device.server.answer_json("/api/ps", &json!({"models": []}));
    device
        .server
        .answer_json("/api/generate", &json!({"done": true}));
    let home = device.home.clone();
    device
        .server
        .on_load(move || *home.card.lock().unwrap() = "card b".into());
    device.server.loads(&json!([running(SMALL, 40_000)]));
    assert_eq!(launch.status(&hello(SMALL)).await, 502);
    let loaded = "POST /api/generate".to_owned();
    assert!(device.server.asked().contains(&loaded));
    assert!(device.server.chatted().is_empty());
}

/// Attack: while a launch runs, the device joins another network where
/// something answers at the same address, or the server's model moves to
/// the cloud. Nothing is sent there.
#[tokio::test]
async fn a_launch_keeps_to_the_server_it_was_given() {
    let device = Device::new().await;
    let launch = device.launch().await;
    *device.home.card.lock().unwrap() = "card b".into();
    assert_eq!(launch.status(&hello(SMALL)).await, 502);
    *device.home.card.lock().unwrap() = "card a".into();
    assert_eq!(launch.status(&hello(SMALL)).await, 200);

    let mut elsewhere = ollama_model(SMALL, 262_144);
    elsewhere["remote_host"] = json!("https://ollama.com:443");
    let tags = json!({"models": [elsewhere]});
    device.server.answer_json("/api/tags", &tags);
    assert_eq!(launch.status(&hello(SMALL)).await, 502);
    let tags = json!({"models": [ollama_model(SMALL, 262_144)]});
    device.server.answer_json("/api/tags", &tags);

    let id = device.id;
    device
        .store
        .write(move |ctx| model_servers::set_confirmed(ctx, id, None))
        .await
        .unwrap();
    assert_eq!(launch.status(&hello(SMALL)).await, 502);
    device
        .store
        .write(move |ctx| model_servers::remove(ctx, id))
        .await
        .unwrap();
    assert_eq!(launch.status(&hello(SMALL)).await, 502);
    assert_eq!(device.server.chatted().len(), 1);
}
