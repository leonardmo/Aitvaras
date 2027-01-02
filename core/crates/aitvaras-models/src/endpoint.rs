//! One model for one launch, at an OpenAI-compatible address of its own
//! (#509; local-models.md, "Model access").
//!
//! The launch's proxy hands over the requests for `/v1/` on its port
//! ([`Answers`]). A harness hands the token down to its commands and MCP
//! servers, so whoever has it may be hostile. It opens a list with this one
//! model and chats with it, and nothing else: no other model, no other path
//! of the server, and no way to make the server fetch something.

use std::convert::Infallible;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use aitvaras_sandbox::proxy::Answers;
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Body, Frame, Incoming};
use hyper::header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::sync::Semaphore;
use tokio::task::AbortHandle;
use tokio::time::Instant;
use uuid::Uuid;

use crate::place::{self, Place, Reached};
use crate::probe::{self, Found, Model, ServerKind};
use crate::queue::{Permit, Priority, Queue};
use crate::servers::ModelServers;
use crate::sizes::Ask;
use crate::trust::Trust;
use aitvaras_store::model_servers::ModelServer;

/// The largest request, images included.
const MAX_REQUEST: usize = 64 * 1024 * 1024;
/// How long a server may be silent: a long prompt takes a slow one minutes
/// before its first word.
const SILENCE: Duration = Duration::from_secs(30 * 60);
/// How long a model may take to load.
const LOADING: Duration = Duration::from_secs(10 * 60);
/// How long a server may take to say that it is still there.
const STILL_THERE: Duration = Duration::from_secs(10);
/// How often a model is loaded for one request before it is given up.
const LOADS: usize = 3;
/// How long a request may take to arrive.
const ARRIVING: Duration = Duration::from_secs(60);
/// Requests of one launch at once, waiting ones included: each is held in
/// memory.
const MAX_AT_ONCE: usize = 4;

/// What of a chat request goes on to the server, besides the model, the
/// messages, the tools and the template's switches. Anything else is left out: a server may understand a field we
/// don't know, and some read `Model` as `model`.
const FIELDS: &[&str] = &[
    "enable_thinking",
    "frequency_penalty",
    "max_completion_tokens",
    "max_tokens",
    "min_p",
    "parallel_tool_calls",
    "presence_penalty",
    "reasoning",
    "reasoning_effort",
    "repeat_penalty",
    "response_format",
    "seed",
    "stop",
    "stream",
    "stream_options",
    "temperature",
    "think",
    "tool_choice",
    "top_k",
    "top_p",
];

/// The switches for a model's template: never a template itself.
const TEMPLATE_FIELDS: &[&str] = &["enable_thinking", "preserve_thinking", "thinking"];

/// The same for one message, besides its content.
const MESSAGE_FIELDS: &[&str] = &[
    "name",
    "reasoning",
    "reasoning_content",
    "role",
    "tool_call_id",
    "tool_calls",
];

/// Which model a launch wants.
#[derive(Clone, Debug)]
pub struct Wanted {
    pub server: Uuid,
    pub model: String,
    /// The least context it needs, in tokens
    /// ([`crate::MIN_CODING_TOKENS`] for a coding chat).
    pub min_context_tokens: u64,
    pub priority: Priority,
}

/// Why a launch gets no model, or a request no answer, in words for the
/// user.
#[derive(Debug, thiserror::Error)]
pub enum NoModel {
    #[error("The model server isn't in the list any more.")]
    ServerGone,
    #[error("{0}")]
    Unreachable(String),
    #[error("The model server doesn't have the model {0} any more.")]
    ModelGone(String),
    #[error(
        "The model server doesn't say how much context the model has, so no chat can run on it. Pick another model."
    )]
    UnknownContext,
    #[error("The model server unloaded the model again. It may have no room for it right now.")]
    PushedOut,
    #[error("The model runs with {has} tokens of context, and this needs {needs}.")]
    SmallContext { has: u64, needs: u64 },
    #[error("The model server isn't where it was when this began.")]
    Moved,
    #[error("The model no longer counts as local.")]
    NoLongerLocal,
    #[error("The model didn't load.")]
    NotLoaded,
    #[error(transparent)]
    Store(#[from] aitvaras_store::StoreError),
    #[error("No random numbers: {0}")]
    Random(getrandom::Error),
}

/// One model of one server, as one launch may use it. Clones are the same
/// route; its token ends when the port that answers for it does.
#[derive(Clone)]
pub struct ModelRoute(Arc<Route>);

struct Route {
    servers: Arc<ModelServers>,
    wanted: Wanted,
    token: String,
    /// Where the server was at the start. It answers only from there.
    place: Place,
    local: bool,
    context_tokens: u64,
    images: bool,
    tools: bool,
    queue: Queue,
    at_once: Semaphore,
    /// When the server last answered while a request was open.
    sign: Mutex<Option<Instant>>,
}

/// Looks after the server while one request is open.
struct Looking(AbortHandle);

impl Drop for Looking {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl std::fmt::Debug for ModelRoute {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModelRoute")
            .field("model", &self.0.wanted.model)
            .finish_non_exhaustive()
    }
}

/// A server and its model, checked just now.
struct Checked {
    server: ModelServer,
    reached: Reached,
    kind: ServerKind,
    model: Model,
    local: bool,
}

async fn check(servers: &ModelServers, wanted: &Wanted) -> Result<Checked, NoModel> {
    let server = servers
        .stored()
        .await?
        .into_iter()
        .find(|server| server.id == wanted.server)
        .ok_or(NoModel::ServerGone)?;
    let unreachable = |error: &dyn std::fmt::Display| NoModel::Unreachable(error.to_string());
    let reached = place::reach(servers.network(), &server.address)
        .await
        .map_err(|error| unreachable(&error))?;
    let asked = Ask::One(servers.sizes(), &wanted.model);
    let Found { kind, models } = probe::probe(&server.address, &reached, asked)
        .await
        .map_err(|error| unreachable(&error))?;
    let model = models
        .into_iter()
        .find(|model| model.id == wanted.model)
        .ok_or_else(|| NoModel::ModelGone(wanted.model.clone()))?;
    let trust = Trust::of(&reached.place, kind, server.confirmed.as_deref());
    Ok(Checked {
        local: trust.is_local(kind, &model),
        server,
        reached,
        kind,
        model,
    })
}

impl Checked {
    /// The context a request can use, if the server says. A model that runs
    /// elsewhere is never loaded here, so for one its maximum is all there is.
    fn context(&self) -> Option<u64> {
        self.model.context_tokens.or(self
            .model
            .max_context_tokens
            .filter(|_| self.model.elsewhere()))
    }

    async fn post(
        &self,
        path: &str,
        silence: Duration,
        body: String,
    ) -> reqwest::Result<reqwest::RequestBuilder> {
        Ok(probe::client(&self.server.address, &self.reached, silence)
            .await?
            .post(self.server.address.at(path))
            .header(CONTENT_TYPE, "application/json")
            .body(body))
    }

    /// Loads the model, because only then its server says how it runs it.
    async fn load(&self) -> Result<(), NoModel> {
        let id = &self.model.id;
        let (path, body) = match self.kind {
            ServerKind::Ollama => ("/api/generate", json!({"model": id, "stream": false})),
            _ => (
                "/v1/chat/completions",
                json!({
                    "model": id, "max_tokens": 1, "stream": false,
                    "messages": [{"role": "user", "content": "Hi"}]
                }),
            ),
        };
        let request = self.post(path, LOADING, body.to_string()).await;
        let answer = request.map_err(|_| NoModel::NotLoaded)?.send().await;
        match answer {
            Ok(answer) if answer.status().is_success() => {
                // Read to its end, or the server may take it for given up.
                let _ = answer.bytes().await;
                Ok(())
            }
            _ => Err(NoModel::NotLoaded),
        }
    }
}

/// What a launch was given: where the server was, and whether its model
/// counted as local.
#[derive(Clone, Copy)]
struct Given<'a> {
    place: &'a Place,
    local: bool,
}

/// [`check`], and that nothing a launch was given has changed.
async fn check_same(
    servers: &ModelServers,
    wanted: &Wanted,
    given: Option<Given<'_>>,
) -> Result<Checked, NoModel> {
    let now = check(servers, wanted).await?;
    if let Some(given) = given {
        if now.reached.place != *given.place {
            return Err(NoModel::Moved);
        }
        if given.local && !now.local {
            return Err(NoModel::NoLongerLocal);
        }
    }
    Ok(now)
}

/// Its server lists names and nothing else. One question that wasn't answered
/// in time can look the same, so it counts only before and after a load.
fn names_only(now: &Checked) -> bool {
    let model = &now.model;
    now.kind == ServerKind::Other
        && (model.running, model.max_context_tokens) == (None, None)
        && model.context_tokens.is_none()
}

/// It was loaded before and didn't say, and its server is still such a one.
fn knows_silent(now: &Checked) -> bool {
    now.model.silent && names_only(now)
}

/// The model with the context it runs with, loaded first where only that
/// tells. More than once: another chat's model may take its place at once
/// where the server has room for one. The caller has the model's turn.
async fn running(
    servers: &ModelServers,
    wanted: &Wanted,
    given: Option<Given<'_>>,
) -> Result<(Checked, u64), NoModel> {
    let mut now = check_same(servers, wanted, given).await?;
    let before = names_only(&now);
    for round in 0..LOADS {
        // Where the server doesn't say what runs, loading may still make it
        // tell the size, but not a second time.
        let helps = match now.model.running {
            Some(runs) => !runs,
            None => round == 0,
        };
        if now.context().is_some() || !helps || now.model.elsewhere() || knows_silent(&now) {
            break;
        }
        now.load().await?;
        now = check_same(servers, wanted, given).await?;
    }
    match now.context() {
        Some(has) => Ok((now, has)),
        None if now.model.running == Some(false) && !now.model.elsewhere() => {
            Err(NoModel::PushedOut)
        }
        None => {
            // Neither its list nor loading says: every message would load it
            // again for nothing.
            if before && names_only(&now) && !now.model.elsewhere() && !now.model.silent {
                servers.sizes().told_nothing(now.reached.at, &now.model.id);
            }
            Err(NoModel::UnknownContext)
        }
    }
}

impl ModelServers {
    /// Whether the model counts as local now. `None` while nobody can say,
    /// because its server doesn't answer.
    pub async fn counts_as_local(&self, server: Uuid, model: &str) -> Option<bool> {
        let wanted = Wanted {
            server,
            model: model.to_owned(),
            min_context_tokens: 0,
            priority: Priority::Chat,
        };
        match check(self, &wanted).await {
            Ok(found) => Some(found.local),
            Err(NoModel::Unreachable(_) | NoModel::Store(_)) => None,
            Err(_) => Some(false),
        }
    }

    /// Makes one model ready for one launch, loading it if its context isn't
    /// known otherwise. The caller decides what a model that isn't
    /// [`ModelRoute::local`] may be used for.
    pub async fn route(self: &Arc<Self>, wanted: Wanted) -> Result<ModelRoute, NoModel> {
        let found = check(self, &wanted).await?;
        let queue = self.queue(found.reached.at, &wanted.model);
        let (found, has) = match found.context() {
            Some(has) => (found, has),
            None => {
                let _turn = queue.turn(wanted.priority).await;
                running(self, &wanted, None).await?
            }
        };
        let needs = wanted.min_context_tokens;
        if has < needs {
            return Err(NoModel::SmallContext { has, needs });
        }
        let mut random = [0u8; 32];
        getrandom::fill(&mut random).map_err(NoModel::Random)?;
        Ok(ModelRoute(Arc::new(Route {
            servers: self.clone(),
            token: random.iter().map(|byte| format!("{byte:02x}")).collect(),
            place: found.reached.place,
            local: found.local,
            context_tokens: has,
            images: found.model.images == Some(true),
            // A server that doesn't say is asked with tools and may refuse.
            tools: found.model.tools != Some(false),
            queue,
            at_once: Semaphore::new(MAX_AT_ONCE),
            sign: Mutex::default(),
            wanted,
        })))
    }
}

impl ModelRoute {
    pub fn model(&self) -> &str {
        &self.0.wanted.model
    }

    /// The token itself, for the child's environment only.
    pub fn token(&self) -> &str {
        &self.0.token
    }

    pub fn context_tokens(&self) -> u64 {
        self.0.context_tokens
    }

    pub fn images(&self) -> bool {
        self.0.images
    }

    pub fn tools(&self) -> bool {
        self.0.tools
    }

    /// Counted as local when it was made, and it answers only as long as it
    /// still does.
    pub fn local(&self) -> bool {
        self.0.local
    }

    /// Answers requests on one connection. Dropping it, or the client
    /// hanging up, ends the request at the server and frees the queue.
    async fn connection(self, stream: TcpStream, start: Vec<u8>) {
        let stream = Started { start, stream };
        let service = hyper::service::service_fn(move |request| {
            let route = self.0.clone();
            async move { Ok::<_, Infallible>(route.answer(request).await) }
        });
        // An answer that was cut off ends the connection with an error,
        // which the client sees as one.
        let _ = hyper::server::conn::http1::Builder::new()
            .timer(hyper_util::rt::TokioTimer::new())
            .serve_connection(TokioIo::new(stream), service)
            .await;
    }
}

impl Answers for ModelRoute {
    fn answer(
        &self,
        stream: TcpStream,
        start: Vec<u8>,
    ) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(self.clone().connection(stream, start))
    }

    fn last_sign(&self) -> Option<Instant> {
        *self.0.sign.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

type Reply = Response<ReplyBody>;

fn refused(status: StatusCode, message: &str) -> Reply {
    reply(
        status,
        &json!({"error": {"message": message, "type": "invalid_request_error"}}),
    )
}

fn reply(status: StatusCode, body: &Value) -> Reply {
    let mut reply = Response::new(ReplyBody::Ours(Full::new(body.to_string().into())));
    *reply.status_mut() = status;
    reply
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    reply
}

/// Compares without telling by its time how much was right.
fn same(given: &[u8], token: &[u8]) -> bool {
    given.len() == token.len()
        && given
            .iter()
            .zip(token)
            .fold(0, |differs, (a, b)| differs | (a ^ b))
            == 0
}

impl Route {
    async fn answer(self: Arc<Self>, request: Request<Incoming>) -> Reply {
        let given = request
            .headers()
            .get(AUTHORIZATION)
            .and_then(|value| value.as_bytes().strip_prefix(b"Bearer "));
        if !given.is_some_and(|given| same(given, self.token.as_bytes())) {
            return refused(StatusCode::UNAUTHORIZED, "This needs the launch's token.");
        }
        // Only `/v1/…` itself: no other host and no query.
        let uri = request.uri();
        let path = (uri.authority().is_none() && uri.query().is_none()).then(|| uri.path());
        match (request.method(), path) {
            (&Method::GET, Some("/v1/models")) => reply(
                StatusCode::OK,
                &json!({"object": "list", "data": [
                    {"id": self.wanted.model, "object": "model", "owned_by": "aitvaras"}
                ]}),
            ),
            (&Method::POST, Some("/v1/chat/completions")) => self.chat(request).await,
            _ => refused(
                StatusCode::NOT_FOUND,
                "Aitvaras offers /v1/models and /v1/chat/completions here.",
            ),
        }
    }

    /// A model can be silent for many minutes while it loads or reads a long
    /// chat, and few servers say how far it is. Whether one is still there,
    /// every one can say.
    fn look_after(self: &Arc<Self>) -> Looking {
        let route = Arc::clone(self);
        let task = tokio::spawn(async move {
            loop {
                tokio::time::sleep(route.servers.look_every()).await;
                let asked = Instant::now();
                let there = tokio::time::timeout(STILL_THERE, route.still_there()).await;
                if there == Ok(true) {
                    *route.sign.lock().unwrap_or_else(PoisonError::into_inner) = Some(asked);
                }
            }
        });
        Looking(task.abort_handle())
    }

    /// Whether the server of this launch answers, whatever it says.
    async fn still_there(&self) -> bool {
        let servers = self.servers.stored().await.unwrap_or_default();
        let Some(server) = servers.into_iter().find(|s| s.id == self.wanted.server) else {
            return false;
        };
        let Ok(reached) = place::reach(self.servers.network(), &server.address).await else {
            return false;
        };
        if reached.place != self.place {
            return false;
        }
        match probe::client(&server.address, &reached, STILL_THERE).await {
            Ok(client) => {
                let list = client.get(server.address.at("/v1/models"));
                list.send().await.is_ok()
            }
            Err(_) => false,
        }
    }

    async fn chat(self: &Arc<Self>, request: Request<Incoming>) -> Reply {
        let Ok(_one) = self.at_once.try_acquire() else {
            return refused(
                StatusCode::TOO_MANY_REQUESTS,
                "This launch already has requests waiting.",
            );
        };
        let body = Limited::new(request.into_body(), MAX_REQUEST).collect();
        let Ok(Ok(body)) = tokio::time::timeout(ARRIVING, body).await else {
            return refused(
                StatusCode::PAYLOAD_TOO_LARGE,
                "The request is too large or too slow.",
            );
        };
        let body = match request_for(&self.wanted.model, &body.to_bytes()) {
            Ok(body) => body,
            Err(why) => return refused(StatusCode::BAD_REQUEST, why),
        };
        // Also while it waits behind another chat's request: that one is at the
        // same server.
        let looking = self.look_after();
        let turn = self.queue.turn(self.wanted.priority).await;
        // After the wait: the device may be in another network by now.
        let checked = match self.still().await {
            Ok(checked) => checked,
            Err(error) => return refused(StatusCode::BAD_GATEWAY, &error.to_string()),
        };
        let sent = match checked.post("/v1/chat/completions", SILENCE, body).await {
            Ok(request) => request.send().await,
            Err(error) => Err(error),
        };
        match sent {
            Ok(answer) if !answer.status().is_redirection() => {
                let status = answer.status();
                let kind = answer.headers().get(CONTENT_TYPE).cloned();
                let mut reply = Response::new(ReplyBody::Theirs(answer.into(), (turn, looking)));
                *reply.status_mut() = status;
                if let Some(kind) = kind {
                    reply.headers_mut().insert(CONTENT_TYPE, kind);
                }
                reply
            }
            _ => refused(StatusCode::BAD_GATEWAY, "The model server doesn't answer."),
        }
    }

    /// Whether the server and its model are still what the launch was
    /// given. A model that was unloaded meanwhile is loaded again first: it
    /// may come back with less context.
    async fn still(&self) -> Result<Checked, NoModel> {
        let given = Given {
            place: &self.place,
            local: self.local,
        };
        let (now, has) = running(&self.servers, &self.wanted, Some(given)).await?;
        let needs = self.context_tokens;
        if has < needs {
            return Err(NoModel::SmallContext { has, needs });
        }
        Ok(now)
    }
}

/// The request as it goes on: for this model only, with the fields we know.
fn request_for(model: &str, body: &[u8]) -> Result<String, &'static str> {
    // The last of two fields with one name counts here, and only it goes on.
    let given: std::collections::BTreeMap<String, Box<RawValue>> =
        serde_json::from_slice(body).map_err(|_| "The request isn't a JSON object.")?;
    let read = |name: &str| {
        let raw = given.get(name)?;
        serde_json::from_str::<Value>(raw.get()).ok()
    };
    if read("model").as_ref().and_then(Value::as_str) != Some(model) {
        return Err("This launch can use only the model it was started with.");
    }
    let messages = read("messages");
    let messages = messages.as_ref().and_then(Value::as_array);
    let messages: Vec<Value> = messages
        .ok_or("The request has no messages.")?
        .iter()
        .map(message)
        .collect::<Option<_>>()
        .ok_or("A message can hold text and images, and images only as data.")?;
    let mut on = std::collections::BTreeMap::new();
    for name in FIELDS {
        if let Some(value) = given.get(*name) {
            on.insert(*name, value.clone());
        }
    }
    let mut own = vec![("model", json!(model)), ("messages", json!(messages))];
    if let Some(tools) = given.get("tools").filter(|tools| tools.get() != "null") {
        let tools: Option<Vec<Tool>> = serde_json::from_str(tools.get()).ok();
        let tools = tools
            .filter(|tools| tools.iter().all(Tool::is_function))
            .ok_or("The harness runs the tools, so they can only be functions.")?;
        let tools = serde_json::value::to_raw_value(&tools);
        on.insert("tools", tools.map_err(|_| "The request can't be written.")?);
    }
    if let Some(Value::Object(mut switches)) = read("chat_template_kwargs") {
        switches
            .retain(|name, value| TEMPLATE_FIELDS.contains(&name.as_str()) && value.is_boolean());
        own.push(("chat_template_kwargs", json!(switches)));
    }
    let raw = |value: &Value| serde_json::value::to_raw_value(value);
    let failed = |_| "The request can't be written.";
    for (name, value) in &own {
        on.insert(name, raw(value).map_err(failed)?);
    }
    serde_json::to_string(&on).map_err(failed)
}

/// A tool the harness runs itself. Some servers run others for the model,
/// also at an address the request names. The function goes on as it was
/// written: models fill in its parameters in their order.
#[derive(Deserialize, Serialize)]
struct Tool {
    #[serde(rename = "type")]
    kind: String,
    function: Box<RawValue>,
}

impl Tool {
    fn is_function(&self) -> bool {
        self.kind == "function" && self.function.get().starts_with('{')
    }
}

/// The message as it goes on, if it holds everything itself. Some servers
/// fetch an image from an address, or read it from a file, for whoever
/// asks.
fn message(given: &Value) -> Option<Value> {
    let part = |part: &Value| match part["type"].as_str()? {
        "text" => Some(json!({"type": "text", "text": part["text"].as_str()?})),
        "image_url" => {
            let image = &part["image_url"];
            let url = image.as_str().or_else(|| image["url"].as_str())?;
            url.starts_with("data:image/")
                .then(|| json!({"type": "image_url", "image_url": {"url": url}}))
        }
        _ => None,
    };
    let given = given.as_object()?;
    let mut on = serde_json::Map::new();
    for name in MESSAGE_FIELDS {
        if let Some(value) = given.get(*name) {
            on.insert((*name).to_owned(), value.clone());
        }
    }
    let content = match given.get("content") {
        None => return Some(Value::Object(on)),
        Some(Value::Array(parts)) => parts.iter().map(part).collect::<Option<_>>()?,
        Some(plain @ (Value::Null | Value::String(_))) => plain.clone(),
        Some(_) => return None,
    };
    on.insert("content".to_owned(), content);
    Some(Value::Object(on))
}

/// An answer: ours, or the server's as it comes, which holds the model
/// and looks after the server until it ends.
enum ReplyBody {
    Ours(Full<Bytes>),
    Theirs(reqwest::Body, #[allow(dead_code)] (Permit, Looking)),
}

impl Body for ReplyBody {
    type Data = Bytes;
    type Error = Box<dyn std::error::Error + Send + Sync>;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        match self.get_mut() {
            ReplyBody::Ours(body) => Pin::new(body).poll_frame(cx).map_err(Into::into),
            ReplyBody::Theirs(body, _) => Pin::new(body).poll_frame(cx).map_err(Into::into),
        }
    }
}

/// A connection with what was already read from it.
struct Started {
    start: Vec<u8>,
    stream: TcpStream,
}

impl AsyncRead for Started {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.start.is_empty() {
            return Pin::new(&mut self.stream).poll_read(cx, buf);
        }
        let now = self.start.len().min(buf.remaining());
        buf.put_slice(&self.start[..now]);
        self.start.drain(..now);
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Started {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn sent(body: &Value) -> Result<Value, &'static str> {
        let sent = request_for("small", body.to_string().as_bytes())?;
        Ok(serde_json::from_str(&sent).unwrap())
    }

    #[test]
    fn a_chat_goes_on_as_it_is() {
        let body = json!({
            "model": "small", "stream": true, "stream_options": {"include_usage": true},
            "tools": [{"type": "function", "function": {"name": "read"}}],
            "max_completion_tokens": 100,
            "chat_template_kwargs": {"enable_thinking": false},
            "messages": [
                {"role": "system", "content": "Be brief."},
                {"role": "user", "content": [
                    {"type": "text", "text": "What is this?"},
                    {"type": "image_url", "image_url": {"url": "data:image/png;base64,AA=="}}
                ]},
                {"role": "assistant", "content": null, "reasoning_content": "Hm.",
                 "tool_calls": [{"id": "1", "type": "function",
                                 "function": {"name": "read", "arguments": "{}"}}]},
                {"role": "tool", "tool_call_id": "1", "content": "text"}
            ]
        });
        assert_eq!(sent(&body), Ok(body));
    }

    /// Attack: fields a server may read in its own way.
    #[test]
    fn only_known_fields_go_on() {
        let body = json!({
            "model": "small", "Model": "big:cloud", "models": ["big"], "store": true,
            "messages": [{"role": "user", "content": "Hi", "Content": [], "images": ["/etc/hosts"]}]
        });
        assert_eq!(
            sent(&body),
            Ok(json!({"model": "small", "messages": [{"role": "user", "content": "Hi"}]}))
        );
    }

    /// Attack: a tool the server would run itself, or a template of its own.
    #[test]
    fn the_server_runs_nothing_for_a_launch() {
        let with = |name: &str, value: Value| {
            let mut body = json!({"model": "small", "messages": []});
            body[name] = value;
            sent(&body)
        };
        let mcp = json!([{"type": "mcp", "server_url": "http://192.0.2.1/"}]);
        assert!(with("tools", mcp).is_err());
        let both = json!([{"type": "mcp", "function": {"name": "x"}}]);
        assert!(with("tools", both).is_err());
        let more = json!([{"type": "function", "function": {"name": "x"}, "server_url": "x"}]);
        let on = with("tools", more).unwrap();
        assert_eq!(
            on["tools"],
            json!([{"type": "function", "function": {"name": "x"}}])
        );
        let template = json!({"chat_template": "x", "enable_thinking": true, "thinking": "x"});
        let on = with("chat_template_kwargs", template).unwrap();
        assert_eq!(on["chat_template_kwargs"], json!({"enable_thinking": true}));
    }

    /// A model names the path before it writes the file, if the tool says so.
    #[test]
    fn a_tools_parameters_keep_their_order() {
        let tools = r#"[{"type":"function","function":{"name":"write","parameters":{"properties":{"path":{},"content":{}}}}}]"#;
        let body = format!(r#"{{"model":"small","messages":[],"tools":{tools}}}"#);
        let sent = request_for("small", body.as_bytes()).unwrap();
        assert!(sent.contains(tools), "{sent}");
    }

    /// Attack: a second `model`, which another reader could take instead.
    #[test]
    fn a_field_given_twice_goes_on_once() {
        let twice = r#"{"model":"big","messages":[],"model":"small"}"#;
        assert_eq!(
            request_for("small", twice.as_bytes()).unwrap(),
            r#"{"messages":[],"model":"small"}"#
        );
        let twice = r#"{"model":"small","messages":[],"model":"big"}"#;
        assert!(request_for("small", twice.as_bytes()).is_err());
    }

    /// Attack: make the server fetch an address or read a file.
    #[test]
    fn a_message_brings_everything_itself() {
        for part in [
            json!({"type": "image_url", "image_url": {"url": "http://192.0.2.1/x.png"}}),
            json!({"type": "image_url", "image_url": "file:///etc/hosts"}),
            json!({"type": "input_audio", "input_audio": {}}),
            json!({"type": "video_url", "video_url": {"url": "http://192.0.2.1/x"}}),
            json!({"image_url": {"url": "http://192.0.2.1/x.png"}}),
            json!("text"),
        ] {
            let body = json!({"model": "small", "messages": [{"role": "user", "content": [part]}]});
            assert!(sent(&body).is_err(), "{body}");
        }
        for wrong in [
            json!(null),
            json!([]),
            json!("x"),
            json!({"model": "small"}),
        ] {
            assert!(sent(&wrong).is_err(), "{wrong}");
        }
        // More than its text doesn't go on with a text.
        let text = json!({"type": "text", "text": "Hi", "image_url": "http://192.0.2.1/"});
        let body = json!({"model": "small", "messages": [{"role": "user", "content": [text]}]});
        let on = sent(&body).unwrap();
        assert_eq!(
            on["messages"][0]["content"],
            json!([{"type": "text", "text": "Hi"}])
        );
    }
}
