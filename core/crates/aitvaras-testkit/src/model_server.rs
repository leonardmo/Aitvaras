//! A model server for tests: answers like Ollama, LM Studio, llama.cpp or
//! anything else, on a loopback port of its own.

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::{JoinHandle, JoinSet};

type Routes = Arc<Mutex<HashMap<String, (u16, String)>>>;

/// How the server answers chats.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Chats {
    /// Two pieces and `[DONE]`.
    #[default]
    Whole,
    /// One piece, then the connection breaks.
    CutOff,
    /// One piece, then nothing until the client is gone.
    Hang,
}

struct OnLoad(Box<dyn FnOnce() + Send>);

impl std::fmt::Debug for OnLoad {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OnLoad")
    }
}

#[derive(Debug, Default)]
struct Chatting {
    how: Mutex<Chats>,
    /// Every chat request's body.
    bodies: Mutex<Vec<Value>>,
    /// Chats and loads that hung and whose client is gone.
    left: Left,
    /// What runs after each model that is loaded.
    loads: Mutex<VecDeque<Value>>,
    on_load: Mutex<Option<OnLoad>>,
    /// A model never finishes loading.
    loads_forever: AtomicBool,
}

#[derive(Debug)]
struct Left(tokio::sync::Semaphore);

impl Default for Left {
    fn default() -> Self {
        Left(tokio::sync::Semaphore::new(0))
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Serves what [`FakeModelServer::answer`] was given; 404 for the rest. It
/// stops when dropped.
#[derive(Debug)]
pub struct FakeModelServer {
    pub at: SocketAddr,
    routes: Routes,
    asked: Arc<Mutex<Vec<String>>>,
    chats: Arc<Chatting>,
    task: JoinHandle<()>,
}

impl FakeModelServer {
    pub async fn start() -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("a loopback port");
        let at = listener.local_addr().expect("its address");
        let routes = Routes::default();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let chats = Arc::new(Chatting::default());
        let task = tokio::spawn(serve(
            listener,
            routes.clone(),
            asked.clone(),
            chats.clone(),
        ));
        FakeModelServer {
            at,
            routes,
            asked,
            chats,
            task,
        }
    }

    /// Stops it, and returns once its port is closed.
    pub async fn stop(mut self) {
        self.task.abort();
        let _ = (&mut self.task).await;
    }

    pub fn address(&self) -> String {
        format!("http://{}", self.at)
    }

    /// What `path` answers from now on.
    pub fn answer(&self, path: &str, status: u16, body: impl Into<String>) {
        let mut routes = self.routes.lock().unwrap_or_else(PoisonError::into_inner);
        routes.insert(path.to_owned(), (status, body.into()));
    }

    /// `path` is asked and never answers from now on.
    pub fn hangs(&self, path: &str) {
        self.answer(path, NEVER, "");
    }

    pub fn answer_json(&self, path: &str, body: &Value) {
        self.answer(path, 200, body.to_string());
    }

    /// Each request so far, as `GET /path`.
    pub fn asked(&self) -> Vec<String> {
        self.asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Returns once every request that was on its way is answered or gone,
    /// so that [`FakeModelServer::asked`] knows them all.
    pub async fn settled(&self) {
        let mut stream = TcpStream::connect(self.at).await.expect("it listens");
        let head = format!("GET {SETTLED} HTTP/1.1\r\n\r\n");
        stream.write_all(head.as_bytes()).await.expect("it reads");
        // It hangs up when the others are done.
        let _ = stream.read(&mut [0u8; 1]).await;
    }

    /// Once a model is loaded as Ollama does it, `running` runs. Called
    /// again, it is for the load after that.
    pub fn loads(&self, running: &Value) {
        lock(&self.chats.loads).push_back(running.clone());
    }

    /// Runs when the next model is loaded.
    pub fn on_load(&self, then: impl FnOnce() + Send + 'static) {
        *lock(&self.chats.on_load) = Some(OnLoad(Box::new(then)));
    }

    /// Whether loading a model takes until its client is gone.
    pub fn loads_forever(&self, forever: bool) {
        self.chats.loads_forever.store(forever, Ordering::SeqCst);
    }

    /// How chats go from now on.
    pub fn chats(&self, how: Chats) {
        *lock(&self.chats.how) = how;
    }

    /// What each chat request so far asked for.
    pub fn chatted(&self) -> Vec<Value> {
        lock(&self.chats.bodies).clone()
    }

    /// Waits until the client of one hanging chat or load has left.
    pub async fn client_left(&self) {
        if let Ok(permit) = self.chats.left.0.acquire().await {
            permit.forget();
        }
    }

    /// Answers like Ollama. `tags` is its model list, `running` what runs.
    pub fn ollama(&self, tags: &Value, running: &Value) {
        self.answer_json("/api/version", &json!({"version": "0.40.18"}));
        self.answer_json("/api/tags", &json!({ "models": tags }));
        self.answer_json("/api/ps", &json!({ "models": running }));
        self.plain(&["ignored"]);
    }

    /// What Ollama says about one model: its context under its architecture's
    /// name, as for the models whose size its list leaves out.
    pub fn shows(&self, model: &str, max_context: u64) {
        let info = json!({
            "general.architecture": "fake3", "fake3.context_length": max_context,
            "fake3.vision.context_length": 77
        });
        self.shows_answer(model, 200, json!({ "model_info": info }).to_string());
    }

    /// Any other answer about one model.
    pub fn shows_answer(&self, model: &str, status: u16, body: impl Into<String>) {
        self.answer(&show(model), status, body);
    }

    /// The question about one model is never answered.
    pub fn shows_never(&self, model: &str) {
        self.answer(&show(model), NEVER, "");
    }

    /// Answers with nothing but an OpenAI-compatible list.
    pub fn plain(&self, models: &[&str]) {
        let data: Vec<Value> = models
            .iter()
            .map(|id| json!({"id": id, "object": "model", "owned_by": "library"}))
            .collect();
        self.answer_json("/v1/models", &json!({"object": "list", "data": data}));
    }
}

impl Drop for FakeModelServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Where the answer about one model of Ollama's is kept.
fn show(model: &str) -> String {
    format!("/api/show {model}")
}

/// Not a status: the client waits until it gives up.
const NEVER: u16 = 0;

/// One in the format whose context size Ollama's list leaves out.
pub fn ollama_model_without_size(name: &str, digest: &str) -> Value {
    let mut model = ollama_model(name, 0);
    model["digest"] = json!(digest);
    model["details"] = json!({"parent_model": "", "format": "safetensors"});
    model
}

/// One model in Ollama's list, able to chat and to call tools.
pub fn ollama_model(name: &str, max_context: u64) -> Value {
    json!({
        "name": name, "model": name, "size": 1,
        "details": {"parent_model": "", "format": "gguf", "context_length": max_context},
        "capabilities": ["completion", "tools", "thinking"]
    })
}

async fn serve(
    listener: TcpListener,
    routes: Routes,
    asked: Arc<Mutex<Vec<String>>>,
    chats: Arc<Chatting>,
) {
    let mut open = JoinSet::new();
    let others = Arc::new(watch::Sender::new(0usize));
    loop {
        while open.try_join_next().is_some() {}
        let Ok((stream, _)) = listener.accept().await else {
            continue;
        };
        // Counted in the order they came, before any is read.
        others.send_modify(|open| *open += 1);
        let one = Open(others.clone());
        let answer = answer(stream, routes.clone(), asked.clone(), chats.clone(), one);
        open.spawn(answer);
    }
}

/// What [`FakeModelServer::settled`] asks for. Not in the list.
const SETTLED: &str = "/settled";

/// One open connection.
struct Open(Arc<watch::Sender<usize>>);

impl Drop for Open {
    fn drop(&mut self) {
        self.0.send_modify(|open| *open -= 1);
    }
}

async fn answer(
    mut stream: TcpStream,
    routes: Routes,
    asked: Arc<Mutex<Vec<String>>>,
    chats: Arc<Chatting>,
    open: Open,
) -> std::io::Result<()> {
    let mut head = Vec::new();
    let mut chunk = [0u8; 1024];
    let end = loop {
        if let Some(at) = head.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            return Ok(());
        }
        head.extend_from_slice(&chunk[..read]);
    };
    let mut body = head.split_off(end);
    let head = String::from_utf8_lossy(&head).into_owned();
    let mut line = head.split(' ');
    let (method, path) = (
        line.next().unwrap_or_default(),
        line.next().unwrap_or_default(),
    );
    if path == SETTLED {
        let _ = open.0.subscribe().wait_for(|open| *open == 1).await;
        return Ok(());
    }
    asked
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(format!("{method} {path}"));
    if method == "POST" {
        let length = head.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            let length = name.eq_ignore_ascii_case("content-length");
            length.then(|| value.trim().parse::<usize>().ok())?
        });
        while body.len() < length.unwrap_or(0) {
            let read = stream.read(&mut chunk).await?;
            if read == 0 {
                return Ok(());
            }
            body.extend_from_slice(&chunk[..read]);
        }
    }
    if (method, path) == ("POST", "/v1/chat/completions") {
        return chat(stream, &body, &chats).await;
    }
    if path == "/api/generate" {
        if chats.loads_forever.load(Ordering::SeqCst) {
            let _ = stream.read(&mut [0u8; 1]).await;
            chats.left.0.add_permits(1);
            return Ok(());
        }
        if let Some(OnLoad(then)) = lock(&chats.on_load).take() {
            then();
        }
        if let Some(running) = lock(&chats.loads).pop_front() {
            let running = json!({ "models": running }).to_string();
            lock(&routes).insert("/api/ps".to_owned(), (200, running));
        }
    }
    let route = if (method, path) == ("POST", "/api/show") {
        let asked: Value = serde_json::from_slice(&body).unwrap_or_default();
        show(asked["model"].as_str().unwrap_or_default())
    } else {
        path.to_owned()
    };
    let (status, body) = routes
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&route)
        .cloned()
        .unwrap_or((404, "404 page not found".into()));
    if status == NEVER {
        let _ = stream.read(&mut [0u8; 1]).await;
        return Ok(());
    }
    // A redirect leads where its body says.
    let location = if (300..400).contains(&status) {
        format!("Location: {body}\r\n")
    } else {
        String::new()
    };
    let reply = format!(
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n{location}\
         Connection: close\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(reply.as_bytes()).await?;
    stream.shutdown().await
}

async fn chat(mut stream: TcpStream, body: &[u8], chats: &Chatting) -> std::io::Result<()> {
    let body = serde_json::from_slice(body).unwrap_or(Value::Null);
    lock(&chats.bodies).push(body);
    let how = *lock(&chats.how);
    let piece = |text: &str| {
        let data = json!({"choices": [{"index": 0, "delta": {"content": text}}]});
        let data = format!("data: {data}\n\n");
        format!("{:x}\r\n{data}\r\n", data.len())
    };
    let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\
                Transfer-Encoding: chunked\r\nX-Secret: inside\r\n\r\n";
    stream
        .write_all(format!("{head}{}", piece("one")).as_bytes())
        .await?;
    match how {
        Chats::CutOff => return Ok(()),
        Chats::Hang => {
            // Reads nothing, or an error, once the client is gone.
            let _ = stream.read(&mut [0u8; 1]).await;
            chats.left.0.add_permits(1);
            return Ok(());
        }
        Chats::Whole => {}
    }
    let end = format!("{}e\r\ndata: [DONE]\n\n\r\n0\r\n\r\n", piece("two"));
    stream.write_all(end.as_bytes()).await?;
    stream.shutdown().await
}
