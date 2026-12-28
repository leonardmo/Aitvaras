//! A model that says what the test tells it: an OpenAI-compatible server on
//! a loopback port, for agents that run on local models.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use aitvaras_agents::{Prepared, ProcessSpec, ProcessTransport, TransportError};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UnixStream};
use tokio::sync::Notify;
use tokio::task::{JoinHandle, JoinSet};

/// The one model in its list.
const MODEL: &str = "scripted:1b";

/// One answer of the model. With none left it says "done".
#[derive(Clone, Debug)]
pub enum Reply {
    Text(String),
    /// The same after a silence, before anything of the answer.
    Late(Duration, String),
    /// Tool calls: the name and the arguments. Arguments that are a string
    /// go out as they are, so they can be broken JSON.
    Calls(Vec<(String, Value)>),
    /// The start of an answer that never ends.
    Hang(String),
    /// An HTTP error.
    Status(u16),
}

impl Reply {
    pub fn text(text: &str) -> Self {
        Reply::Text(text.to_owned())
    }

    pub fn call(tool: &str, input: Value) -> Self {
        Reply::Calls(vec![(tool.to_owned(), input)])
    }
}

#[derive(Debug, Default)]
struct Shared {
    script: Mutex<VecDeque<Reply>>,
    asked: Mutex<Vec<Value>>,
    came: Notify,
    gateway: Option<PathBuf>,
}

/// Stops when dropped.
#[derive(Debug)]
pub struct ScriptedModel {
    pub port: u16,
    shared: Arc<Shared>,
    task: JoinHandle<()>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ScriptedModel {
    pub async fn start(script: impl IntoIterator<Item = Reply>) -> Self {
        Self::at(0, None, script).await
    }

    /// On a certain port, once it is free. It takes the place of a launch's
    /// proxy there: tunnels go to the socket `gateway`, any other is
    /// refused.
    pub async fn at(
        port: u16,
        gateway: Option<PathBuf>,
        script: impl IntoIterator<Item = Reply>,
    ) -> Self {
        let listener = loop {
            match TcpListener::bind(("127.0.0.1", port)).await {
                Ok(listener) => break listener,
                Err(_) => tokio::task::yield_now().await,
            }
        };
        let port = listener.local_addr().map_or(port, |at| at.port());
        let shared = Arc::new(Shared {
            script: Mutex::new(script.into_iter().collect()),
            gateway,
            ..Shared::default()
        });
        let task = tokio::spawn(serve(listener, Arc::clone(&shared)));
        ScriptedModel { port, shared, task }
    }

    /// Starts Pi as a chat does, in its sandbox if `spec` has one, with
    /// this model in the place of the launch's proxy: the only address the
    /// sandbox lets it reach. Tunnels go to the MCP gateway.
    pub async fn start_pi(
        spec: &ProcessSpec,
        script: impl IntoIterator<Item = Reply>,
    ) -> Result<(ProcessTransport, Self), TransportError> {
        Self::start_prepared(spec, Prepared::new(spec)?, script).await
    }

    /// [`Self::start_pi`] once the launch's folders are written, for a test
    /// that changes something in them first.
    pub async fn start_prepared(
        spec: &ProcessSpec,
        mut prepared: Prepared,
        script: impl IntoIterator<Item = Reply>,
    ) -> Result<(ProcessTransport, Self), TransportError> {
        let port = prepared.proxy.take().map_or(0, |proxy| proxy.port());
        let gateway = spec.sandbox.as_ref().and_then(|s| s.gateway.clone());
        let model = Self::at(port, gateway, script).await;
        Ok((ProcessTransport::start(prepared)?, model))
    }

    /// What it hasn't said yet.
    pub fn rest(&self) -> Vec<Reply> {
        lock(&self.shared.script).drain(..).collect()
    }

    /// Adds answers to the script.
    pub fn say(&self, replies: impl IntoIterator<Item = Reply>) {
        lock(&self.shared.script).extend(replies);
    }

    /// The request bodies so far, each with its `authorization` header.
    pub fn asked(&self) -> Vec<Value> {
        lock(&self.shared.asked).clone()
    }

    /// Waits until it has been asked `count` times.
    pub async fn asked_times(&self, count: usize) {
        loop {
            let came = self.shared.came.notified();
            tokio::pin!(came);
            came.as_mut().enable();
            if lock(&self.shared.asked).len() >= count {
                return;
            }
            came.await;
        }
    }
}

impl Drop for ScriptedModel {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve(listener: TcpListener, shared: Arc<Shared>) {
    let mut open = JoinSet::new();
    loop {
        while open.try_join_next().is_some() {}
        if let Ok((client, _)) = listener.accept().await {
            let shared = Arc::clone(&shared);
            open.spawn(async move {
                let _ = answer(client, &shared).await;
            });
        }
    }
}

async fn answer(mut client: TcpStream, shared: &Shared) -> std::io::Result<()> {
    let mut data = Vec::new();
    let mut chunk = [0u8; 8192];
    let head = loop {
        if let Some(at) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
        let read = client.read(&mut chunk).await?;
        if read == 0 {
            return Ok(());
        }
        data.extend_from_slice(&chunk[..read]);
    };
    let text = String::from_utf8_lossy(&data[..head]).into_owned();
    let header = |name: &str| {
        text.lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.trim().to_owned())
    };
    if text.starts_with("CONNECT ") {
        let ours = text.starts_with(&format!(
            "CONNECT {}:",
            aitvaras_sandbox::proxy::GATEWAY_HOST
        ));
        let Some(gateway) = shared.gateway.as_ref().filter(|_| ours) else {
            return client
                .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")
                .await;
        };
        let mut upstream = UnixStream::connect(gateway).await?;
        client.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await?;
        upstream.write_all(&data[head..]).await?;
        tokio::io::copy_bidirectional(&mut client, &mut upstream).await?;
        return Ok(());
    }
    // What Aitvaras asks a model server before a chat: nothing of the script.
    if text.starts_with("GET ") {
        let (status, body) = if text.starts_with("GET /v1/models ") {
            let list = json!({ "object": "list", "data": [{ "id": MODEL, "object": "model", "context_length": 65_536 }] });
            ("200 OK", list.to_string())
        } else {
            ("404 Not Found", String::new())
        };
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        client.write_all(head.as_bytes()).await?;
        return client.write_all(body.as_bytes()).await;
    }
    let length: usize = header("content-length")
        .and_then(|length| length.parse().ok())
        .unwrap_or(0);
    while data.len() < head + length {
        let read = client.read(&mut chunk).await?;
        if read == 0 {
            return Ok(());
        }
        data.extend_from_slice(&chunk[..read]);
    }
    let mut body: Value = serde_json::from_slice(&data[head..]).unwrap_or(Value::Null);
    if let Some(body) = body.as_object_mut() {
        let authorization = header("authorization").unwrap_or_default();
        body.insert("authorization".to_owned(), authorization.into());
    }
    let count = {
        let mut asked = lock(&shared.asked);
        asked.push(body);
        asked.len()
    };
    shared.came.notify_waiters();
    let reply = lock(&shared.script).pop_front();
    let reply = reply.unwrap_or_else(|| Reply::text("done"));
    if let Reply::Late(silence, _) = &reply {
        tokio::time::sleep(*silence).await;
    }
    let (delta, finish) = match &reply {
        Reply::Status(status) => {
            let body = r#"{"error":{"message":"refused by the test"}}"#;
            let head = format!(
                "HTTP/1.1 {status} Error\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            client.write_all(head.as_bytes()).await?;
            return client.write_all(body.as_bytes()).await;
        }
        Reply::Text(text) | Reply::Late(_, text) => (json!({ "content": text }), Some("stop")),
        Reply::Hang(text) => (json!({ "content": text }), None),
        Reply::Calls(calls) => {
            let calls: Vec<Value> = calls
                .iter()
                .enumerate()
                .map(|(index, (name, input))| {
                    let arguments = match input {
                        Value::String(raw) => raw.clone(),
                        other => other.to_string(),
                    };
                    json!({
                        "index": index,
                        "id": format!("call-{count}-{index}"),
                        "type": "function",
                        "function": { "name": name, "arguments": arguments },
                    })
                })
                .collect();
            (json!({ "tool_calls": calls }), Some("tool_calls"))
        }
    };
    client
        .write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
        )
        .await?;
    client
        .write_all(chunk_line(&delta, None).as_bytes())
        .await?;
    client.flush().await?;
    if finish.is_none() {
        // Until the client gives up.
        while client.read(&mut chunk).await? > 0 {}
        return Ok(());
    }
    let end = chunk_line(&json!({}), finish) + "data: [DONE]\n\n";
    client.write_all(end.as_bytes()).await
}

fn chunk_line(delta: &Value, finish: Option<&str>) -> String {
    let chunk = json!({
        "id": "answer",
        "object": "chat.completion.chunk",
        "created": 1,
        "model": "scripted",
        "choices": [{ "index": 0, "delta": delta, "finish_reason": finish }],
        "usage": { "prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15 },
    });
    format!("data: {chunk}\n\n")
}
