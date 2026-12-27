//! A fake MCP server and its fake sign-in service on this device (#123):
//! what the tests of the browser sign-in talk to, and `aitvaras-fake-tracker`
//! for trying it in the real app. A test changes [`Behaviour`] to misbehave.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use url::Url;
use uuid::Uuid;

// ---- A small web server ---------------------------------------------------

#[derive(Clone, Debug)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub headers: HashMap<String, String>,
    pub body: String,
}

impl Request {
    pub fn bearer(&self) -> Option<&str> {
        self.headers.get("authorization")?.strip_prefix("Bearer ")
    }

    pub fn form(&self) -> HashMap<String, String> {
        Url::parse(&format!("http://form.invalid/?{}", self.body))
            .unwrap()
            .query_pairs()
            .into_owned()
            .collect()
    }
}

#[derive(Debug)]
pub struct Response {
    pub status: &'static str,
    pub headers: Vec<(&'static str, String)>,
    pub body: String,
    /// How long the client waits for it, after everything has happened.
    pub delay: Duration,
}

impl Response {
    pub fn json(body: Value) -> Self {
        Self {
            status: "200 OK",
            headers: vec![("Content-Type", "application/json".into())],
            body: body.to_string(),
            delay: Duration::ZERO,
        }
    }

    pub fn empty(status: &'static str) -> Self {
        Self {
            status,
            headers: vec![],
            body: String::new(),
            delay: Duration::ZERO,
        }
    }

    pub fn with(mut self, name: &'static str, value: String) -> Self {
        self.headers.push((name, value));
        self
    }
}

pub type Handler = Arc<dyn Fn(&Request) -> Response + Send + Sync>;

/// A web server on this device that keeps every request it got.
#[derive(Debug)]
pub struct Site {
    pub address: String,
    pub seen: Arc<Mutex<Vec<Request>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Site {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Site {
    pub async fn start(handler: impl FnOnce(&str) -> Handler) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let handler = handler(&address);
        let seen: Arc<Mutex<Vec<Request>>> = Arc::default();
        let log = seen.clone();
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serve(stream, handler.clone(), log.clone()));
            }
        });
        Self {
            address,
            seen,
            task,
        }
    }

    pub fn seen(&self, path: &str) -> Vec<Request> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|request| request.path == path)
            .cloned()
            .collect()
    }

    pub fn all(&self) -> Vec<Request> {
        self.seen.lock().unwrap().clone()
    }
}

async fn serve(stream: TcpStream, handler: Handler, log: Arc<Mutex<Vec<Request>>>) -> Option<()> {
    let mut stream = BufReader::new(stream);
    let mut line = String::new();
    stream.read_line(&mut line).await.ok()?;
    let mut first = line.split(' ');
    let method = first.next()?.to_owned();
    let path = first.next()?.to_owned();
    let mut headers = HashMap::new();
    loop {
        line.clear();
        stream.read_line(&mut line).await.ok()?;
        let Some((name, value)) = line.split_once(':') else {
            break;
        };
        headers.insert(name.to_ascii_lowercase(), value.trim().to_owned());
    }
    let length = headers
        .get("content-length")
        .map_or(0, |length| length.parse().unwrap());
    let mut body = vec![0; length];
    stream.read_exact(&mut body).await.ok()?;
    let request = Request {
        method,
        path,
        headers,
        body: String::from_utf8(body).unwrap(),
    };
    log.lock().unwrap().push(request.clone());
    let response = handler(&request);
    tokio::time::sleep(response.delay).await;
    let mut head = format!(
        "HTTP/1.1 {}\r\nConnection: close\r\nContent-Length: {}\r\n",
        response.status,
        response.body.len()
    );
    for (name, value) in &response.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    let answer = format!("{head}\r\n{}", response.body);
    stream.get_mut().write_all(answer.as_bytes()).await.ok()
}

// ---- The fake sign-in service and MCP server ------------------------------

/// What the MCP server answers one method with instead. `{token}` in the body
/// becomes the token it got.
#[derive(Clone, Debug)]
pub struct Instead {
    pub method: &'static str,
    pub status: &'static str,
    pub kind: &'static str,
    pub body: &'static str,
    pub delay: Duration,
}

impl Instead {
    pub fn status(method: &'static str, status: &'static str) -> Self {
        Self {
            method,
            status,
            kind: "text/plain",
            body: "",
            delay: Duration::ZERO,
        }
    }
}

/// What the fakes do; a test changes a field to misbehave.
#[derive(Clone, Debug)]
pub struct Behaviour {
    /// Overrides fields of the sign-in service's metadata; `null` removes.
    pub metadata: Value,
    /// The sign-in services the server names instead of the real one.
    pub services: Option<Vec<String>>,
    /// The `resource` the server names instead of its own address.
    pub resource: Option<String>,
    /// No sign-in service at all, only 401.
    pub no_metadata: bool,
    /// Its 401 doesn't say what it wants (no `WWW-Authenticate`).
    pub silent: bool,
    /// What the service answers a new app instead of taking it.
    pub register_status: Option<&'static str>,
    /// Tokens the MCP server takes.
    pub valid: Vec<String>,
    /// `expires_in` of new tokens.
    pub lifetime: u64,
    pub refresh_refused: bool,
    /// The service no longer knows the app, so it renews nothing.
    pub client_dropped: bool,
    /// How long a token's answer takes.
    pub token_delay: Duration,
    /// Offers a second tool, `slow`, whose answer takes this long.
    pub slow_tool: Option<Duration>,
    /// This many more tools, 100 on a page.
    pub more_tools: usize,
    /// Its list always names another page, with this many tools on it.
    pub endless: Option<usize>,
    /// This many zeros come before its cursors.
    pub long_cursors: usize,
    /// The text of each tool: this many bytes, or the token it got.
    pub long_tools: usize,
    pub token_in_list: bool,
    /// Its tool says nothing about being safe, so the user is asked.
    pub asks_first: bool,
    /// Names its metadata only in the 401 of a POST, at an address of its
    /// own.
    pub hidden_metadata: bool,
    /// Where `/mcp` and `/token` send the client instead of answering.
    pub redirect_mcp: Option<String>,
    pub redirect_token: Option<String>,
    /// A key instead of a sign-in: this `Authorization` header is taken.
    pub client_secret: Option<String>,
    /// The tool gives back the token it got.
    pub echo_token: bool,
    /// Its tool says it destroys things, not that it only reads.
    pub destructive: bool,
    /// Anyone may connect and list the tools, but not call them.
    pub calls_need_sign_in: bool,
    /// The scope the server wants for the call (403 without it).
    pub wants_scope: Option<String>,
    /// One method fails, for a request that is allowed in.
    pub instead: Option<Instead>,
    /// PKCE challenges by code, as the sign-in page saw them.
    pub codes: HashMap<String, String>,
    pub issued: u32,
}

impl Default for Behaviour {
    fn default() -> Self {
        Self {
            metadata: json!({}),
            services: None,
            resource: None,
            no_metadata: false,
            silent: false,
            register_status: None,
            valid: vec![],
            lifetime: 3600,
            refresh_refused: false,
            client_dropped: false,
            token_delay: Duration::ZERO,
            slow_tool: None,
            more_tools: 0,
            endless: None,
            long_cursors: 0,
            long_tools: 0,
            token_in_list: false,
            asks_first: false,
            hidden_metadata: false,
            redirect_mcp: None,
            redirect_token: None,
            client_secret: None,
            echo_token: false,
            destructive: false,
            calls_need_sign_in: false,
            wants_scope: None,
            instead: None,
            codes: HashMap::new(),
            issued: 0,
        }
    }
}

pub type Shared = Arc<Mutex<Behaviour>>;

/// A server and its sign-in service, each on an address of its own.
#[derive(Debug)]
pub struct World {
    pub mcp: Site,
    pub service: Site,
    pub behaviour: Shared,
}

impl World {
    pub async fn start() -> Self {
        let behaviour: Shared = Arc::default();
        let shared = behaviour.clone();
        let service = Site::start(|address| {
            let base = format!("http://{address}");
            Arc::new(move |request| sign_in_service(&base, &shared, request))
        })
        .await;
        let shared = behaviour.clone();
        let named = format!("http://{}", service.address);
        let mcp = Site::start(|address| {
            let base = format!("http://{address}");
            Arc::new(move |request| mcp_server(&base, &named, &shared, request))
        })
        .await;
        Self {
            mcp,
            service,
            behaviour,
        }
    }

    pub fn url(&self) -> String {
        format!("http://{}/mcp", self.mcp.address)
    }

    pub fn change(&self, edit: impl FnOnce(&mut Behaviour)) {
        edit(&mut self.behaviour.lock().unwrap());
    }

    /// The user signs in on the page: the address the browser is sent to.
    pub fn sign_in_on(&self, page: &str) -> Url {
        let page = Url::parse(page).unwrap();
        let query: HashMap<_, _> = page.query_pairs().into_owned().collect();
        assert_eq!(query["response_type"], "code");
        assert_eq!(query["code_challenge_method"], "S256");
        assert_eq!(query["resource"], self.url());
        let code = format!("code-{}", Uuid::new_v4());
        self.change(|b| {
            b.codes
                .insert(code.clone(), query["code_challenge"].clone());
        });
        let mut callback = Url::parse(&query["redirect_uri"]).unwrap();
        callback
            .query_pairs_mut()
            .append_pair("code", &code)
            .append_pair("state", &query["state"]);
        callback
    }
}

fn overlay(mut base: Value, changes: &Value) -> Value {
    for (name, value) in changes.as_object().unwrap() {
        if value.is_null() {
            base.as_object_mut().unwrap().remove(name);
        } else {
            base[name] = value.clone();
        }
    }
    base
}

fn challenge_of(verifier: &str) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier))
}

fn sign_in_service(base: &str, shared: &Shared, request: &Request) -> Response {
    let mut b = shared.lock().unwrap();
    match request.path.as_str() {
        "/.well-known/oauth-authorization-server" => Response::json(overlay(
            json!({
                "issuer": base,
                "authorization_endpoint": format!("{base}/authorize"),
                "token_endpoint": format!("{base}/token"),
                "registration_endpoint": format!("{base}/register"),
                "code_challenge_methods_supported": ["S256"],
                "response_types_supported": ["code"],
            }),
            &b.metadata,
        )),
        "/register" if b.register_status.is_some() => {
            Response::empty(b.register_status.unwrap_or_default())
        }
        "/register" => {
            let asked: Value = serde_json::from_str(&request.body).unwrap();
            let mut client = json!({
                "client_id": "client-1",
                "redirect_uris": asked["redirect_uris"],
                "client_name": asked["client_name"],
            });
            if let Some(secret) = &b.client_secret {
                client["client_secret"] = json!(secret);
            }
            Response {
                status: "201 Created",
                ..Response::json(client)
            }
        }
        // The page, for a person with a browser.
        path if path.starts_with("/authorize?") => {
            let page = Url::parse(&format!("{base}{path}")).unwrap();
            let query: HashMap<_, _> = page.query_pairs().into_owned().collect();
            let code = format!("code-{}", Uuid::new_v4());
            b.codes
                .insert(code.clone(), query["code_challenge"].clone());
            let mut back = Url::parse(&query["redirect_uri"]).unwrap();
            back.query_pairs_mut()
                .append_pair("code", &code)
                .append_pair("state", &query["state"]);
            let mut no = Url::parse(&query["redirect_uri"]).unwrap();
            no.query_pairs_mut()
                .append_pair("error", "access_denied")
                .append_pair("state", &query["state"]);
            let html = |url: &Url| url.as_str().replace('&', "&amp;");
            Response {
                status: "200 OK",
                headers: vec![("Content-Type", "text/html".into())],
                body: format!(
                    "<h1>Example Tracker</h1><p><a id=yes href=\"{}\">Sign in</a> \
                     <a id=no href=\"{}\">Decline</a>",
                    html(&back),
                    html(&no)
                ),
                delay: Duration::ZERO,
            }
        }
        "/token" => {
            if let Some(to) = &b.redirect_token {
                return Response::empty("307 Temporary Redirect").with("Location", to.clone());
            }
            let form = request.form();
            let fine = match form["grant_type"].as_str() {
                // A code works once, and only with its verifier.
                "authorization_code" => {
                    b.codes.remove(&form["code"]) == Some(challenge_of(&form["code_verifier"]))
                }
                // A refresh token works once.
                _ => {
                    !b.refresh_refused
                        && form["refresh_token"] == format!("refresh-token-{}", b.issued)
                }
            };
            if b.client_dropped && form["grant_type"] == "refresh_token" {
                return Response {
                    status: "401 Unauthorized",
                    ..Response::json(json!({"error": "invalid_client"}))
                };
            }
            if !fine || !form.contains_key("resource") {
                return Response {
                    status: "400 Bad Request",
                    ..Response::json(json!({"error": "invalid_grant"}))
                };
            }
            b.issued += 1;
            let access = format!("access-token-{}", b.issued);
            b.valid = vec![access.clone()];
            Response {
                delay: b.token_delay,
                ..Response::json(json!({
                    "access_token": access,
                    "refresh_token": format!("refresh-token-{}", b.issued),
                    "token_type": "Bearer",
                    "expires_in": b.lifetime,
                }))
            }
        }
        _ => Response::empty("404 Not Found"),
    }
}

fn mcp_server(base: &str, service: &str, shared: &Shared, request: &Request) -> Response {
    let b = shared.lock().unwrap();
    let place = if b.hidden_metadata {
        "/about-sign-in"
    } else {
        "/.well-known/oauth-protected-resource"
    };
    let named = format!("{base}{place}/mcp");
    if request.path.starts_with(place) {
        if b.no_metadata {
            return Response::empty("404 Not Found");
        }
        let services = b
            .services
            .clone()
            .unwrap_or_else(|| vec![service.to_owned()]);
        let resource = b.resource.clone().unwrap_or(format!("{base}/mcp"));
        return Response::json(json!({
            "resource": resource,
            "authorization_servers": services,
            "scopes_supported": ["read"],
        }));
    }
    if request.path != "/mcp" {
        return Response::empty("404 Not Found");
    }
    if let Some(to) = &b.redirect_mcp {
        return Response::empty("307 Temporary Redirect").with("Location", to.clone());
    }
    if b.hidden_metadata && request.method != "POST" {
        return Response::empty("405 Method Not Allowed");
    }
    let token = request.bearer().unwrap_or_default().to_owned();
    if !b.valid.contains(&token) {
        if b.silent {
            return Response::empty("401 Unauthorized");
        }
        let challenge = if b.no_metadata {
            "Bearer".to_owned()
        } else {
            format!("Bearer resource_metadata=\"{named}\"")
        };
        return Response::empty("401 Unauthorized").with("WWW-Authenticate", challenge);
    }
    if request.method != "POST" {
        return Response::empty("405 Method Not Allowed");
    }
    let asked: Value = serde_json::from_str(&request.body).unwrap();
    if let Some(instead) = &b.instead
        && asked["method"] == instead.method
    {
        return Response {
            status: instead.status,
            headers: vec![("Content-Type", instead.kind.into())],
            body: instead.body.replace("{token}", &token),
            delay: instead.delay,
        };
    }
    if asked["id"].is_null() {
        return Response::empty("202 Accepted");
    }
    let mut delay = Duration::ZERO;
    let result = match asked["method"].as_str().unwrap() {
        "initialize" => json!({
            "protocolVersion": asked["params"]["protocolVersion"],
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "tracker", "version": "1"},
        }),
        "tools/list" => {
            let text = if b.token_in_list {
                token.clone()
            } else {
                "x".repeat(b.long_tools)
            };
            let tool = |name: &str| {
                json!({
                    "name": name,
                    "description": text,
                    "inputSchema": {"type": "object"},
                    "annotations": {
                        "readOnlyHint": !b.asks_first && !b.destructive,
                        "destructiveHint": b.destructive,
                    },
                })
            };
            let mut tools = vec![tool("check")];
            tools.extend(b.slow_tool.map(|_| tool("slow")));
            let from: usize = asked["params"]["cursor"]
                .as_str()
                .map_or(0, |cursor| cursor.parse().unwrap());
            if from > 0 {
                tools.clear();
            }
            let page = b.endless.unwrap_or(100);
            let end = if b.endless.is_some() {
                usize::MAX
            } else {
                b.more_tools
            };
            let to = end.min(from + page);
            // As long as a name can be.
            tools.extend((from..to).map(|n| tool(&format!("more_{n:0>99}"))));
            if to < end {
                // Empty pages have different cursors, too.
                json!({ "tools": tools, "nextCursor": format!("{}{}", "0".repeat(b.long_cursors), to.max(from + 1)) })
            } else {
                json!({ "tools": tools })
            }
        }
        "tools/call" if asked["params"]["name"] == "slow" => {
            delay = b.slow_tool.unwrap_or_default();
            json!({"content": [{"type": "text", "text": "slow but done"}]})
        }
        "tools/call" if b.calls_need_sign_in && token.is_empty() => {
            return Response::empty("401 Unauthorized").with(
                "WWW-Authenticate",
                format!("Bearer resource_metadata=\"{named}\""),
            );
        }
        "tools/call" => {
            if let Some(scope) = &b.wants_scope {
                return Response::empty("403 Forbidden").with(
                    "WWW-Authenticate",
                    format!(
                        "Bearer error=\"insufficient_scope\", scope=\"{scope}\", \
                         resource_metadata=\"{named}\""
                    ),
                );
            }
            let text = if b.echo_token {
                token
            } else {
                "reachable".into()
            };
            json!({"content": [{"type": "text", "text": text}]})
        }
        other => panic!("unexpected method: {other}"),
    };
    Response {
        delay,
        ..Response::json(json!({"jsonrpc": "2.0", "id": asked["id"], "result": result}))
    }
}
