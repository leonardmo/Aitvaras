//! A model server for tests: answers like Ollama, LM Studio, llama.cpp or
//! anything else, on a loopback port of its own.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{JoinHandle, JoinSet};

type Routes = Arc<Mutex<HashMap<String, (u16, String)>>>;

/// Serves what [`FakeModelServer::answer`] was given; 404 for the rest. It
/// stops when dropped.
#[derive(Debug)]
pub struct FakeModelServer {
    pub at: SocketAddr,
    routes: Routes,
    asked: Arc<Mutex<Vec<String>>>,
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
        let task = tokio::spawn(serve(listener, routes.clone(), asked.clone()));
        FakeModelServer {
            at,
            routes,
            asked,
            task,
        }
    }

    pub fn address(&self) -> String {
        format!("http://{}", self.at)
    }

    /// What `path` answers from now on.
    pub fn answer(&self, path: &str, status: u16, body: impl Into<String>) {
        let mut routes = self.routes.lock().unwrap_or_else(PoisonError::into_inner);
        routes.insert(path.to_owned(), (status, body.into()));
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

    /// Answers like Ollama. `tags` is its model list, `running` what runs.
    pub fn ollama(&self, tags: &Value, running: &Value) {
        self.answer_json("/api/version", &json!({"version": "0.40.18"}));
        self.answer_json("/api/tags", &json!({ "models": tags }));
        self.answer_json("/api/ps", &json!({ "models": running }));
        self.plain(&["ignored"]);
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

/// One model in Ollama's list, able to chat and to call tools.
pub fn ollama_model(name: &str, max_context: u64) -> Value {
    json!({
        "name": name, "model": name, "size": 1,
        "details": {"parent_model": "", "format": "gguf", "context_length": max_context},
        "capabilities": ["completion", "tools", "thinking"]
    })
}

async fn serve(listener: TcpListener, routes: Routes, asked: Arc<Mutex<Vec<String>>>) {
    let mut open = JoinSet::new();
    loop {
        while open.try_join_next().is_some() {}
        let Ok((stream, _)) = listener.accept().await else {
            continue;
        };
        open.spawn(answer(stream, routes.clone(), asked.clone()));
    }
}

async fn answer(
    mut stream: TcpStream,
    routes: Routes,
    asked: Arc<Mutex<Vec<String>>>,
) -> std::io::Result<()> {
    let mut head = Vec::new();
    let mut chunk = [0u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            return Ok(());
        }
        head.extend_from_slice(&chunk[..read]);
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let mut line = head.split(' ');
    let (method, path) = (
        line.next().unwrap_or_default(),
        line.next().unwrap_or_default(),
    );
    asked
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(format!("{method} {path}"));
    let (status, body) = routes
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(path)
        .cloned()
        .unwrap_or((404, "404 page not found".into()));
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
