//! Which models a server has, in its own words.
//!
//! A server is asked in every known way at once, each time anew: another
//! program may have taken its port since. If it answers like two of them,
//! only its plain list counts, and what either says runs elsewhere.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::time::Duration;

use aitvaras_model::model_server::ServerAddress;
use futures::StreamExt;
use reqwest::header::CONTENT_TYPE;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::place::Reached;
use crate::sizes::{self, Ask, Sizes, Which};

/// For one request, its body included.
const TIMEOUT: Duration = Duration::from_secs(8);
const CONNECT: Duration = Duration::from_secs(2);
/// The largest answer that is read, in bytes.
const MAX_BODY: usize = 4 * 1024 * 1024;
/// The most models of one server that are listed.
const MAX_MODELS: usize = 500;
/// The longest model name, in bytes.
const MAX_ID: usize = 200;
/// A larger context is no context.
const MAX_CONTEXT: u64 = 1_000_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerKind {
    Ollama,
    LlamaCpp,
    LmStudio,
    /// Anything else with an OpenAI-compatible model list.
    Other,
    /// It answers like more than one of the known kinds: these.
    Several {
        ollama: bool,
        llama_cpp: bool,
        lm_studio: bool,
    },
}

impl ServerKind {
    /// Whether the server itself says which of its models run elsewhere.
    /// For LM Studio we don't know how it marks them.
    pub fn says_where(self) -> bool {
        matches!(self, ServerKind::Ollama | ServerKind::LlamaCpp)
    }

    /// Its name in the store, which never changes.
    pub(crate) fn key(self) -> String {
        match self {
            ServerKind::Ollama => "ollama".into(),
            ServerKind::LlamaCpp => "llama.cpp".into(),
            ServerKind::LmStudio => "lm studio".into(),
            ServerKind::Other => "other".into(),
            ServerKind::Several {
                ollama,
                llama_cpp,
                lm_studio,
            } => [
                (ollama, ServerKind::Ollama),
                (llama_cpp, ServerKind::LlamaCpp),
                (lm_studio, ServerKind::LmStudio),
            ]
            .into_iter()
            .filter(|(is, _)| *is)
            .map(|(_, kind)| kind.key())
            .collect::<Vec<_>>()
            .join("+"),
        }
    }
}

/// One model of a server. What the server doesn't say is `None`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    /// The name requests use.
    pub id: String,
    /// The context one request can use as the server runs the model now.
    pub context_tokens: Option<u64>,
    /// The most the model could have. The server may run it with much less.
    pub max_context_tokens: Option<u64>,
    pub images: Option<bool>,
    pub tools: Option<bool>,
    pub running: Option<bool>,
    /// The server says that it runs somewhere else.
    pub remote: bool,
    /// Loading it didn't tell its size either.
    pub silent: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub kind: ServerKind,
    pub models: Vec<Model>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProbeError {
    #[error("Something answers there, but not with a list of models.")]
    NoList,
    #[error("The server wants a key, which isn't supported yet.")]
    WantsKey,
    /// Ollama does this for a name it doesn't know as its own.
    #[error("The server refuses requests from here.")]
    Refuses,
}

/// A client whose requests go to the address that was checked, and only
/// there: no proxy, no redirect. `silence` is how long the server may send
/// nothing.
///
/// Making one reads the system's certificates, which takes tens of
/// milliseconds. It happens off the async threads: a round that is stopped
/// meanwhile would send its requests before it noticed.
pub(crate) async fn client(
    address: &ServerAddress,
    reached: &Reached,
    silence: Duration,
) -> reqwest::Result<reqwest::Client> {
    let name = address.ip().is_none().then(|| address.host().to_owned());
    let at = reached.at;
    let build = move || {
        let mut builder = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT)
            .read_timeout(silence);
        if let Some(name) = &name {
            builder = builder.resolve(name, at);
        }
        builder.build()
    };
    match tokio::task::spawn_blocking(build.clone()).await {
        Ok(client) => client,
        Err(_) => build(),
    }
}

/// What one request came to.
enum Answer<T> {
    Read(T),
    Denied(ProbeError),
    /// Nothing, or nothing that fits.
    No,
}

struct Asker<'a> {
    client: reqwest::Client,
    address: &'a ServerAddress,
}

impl Asker<'_> {
    async fn get<T: DeserializeOwned>(&self, path: &str) -> Answer<T> {
        self.read(self.client.get(self.address.at(path))).await
    }

    async fn post<T: DeserializeOwned>(&self, path: &str, body: &Value) -> Answer<T> {
        let request = self.client.post(self.address.at(path));
        let request = request.header(CONTENT_TYPE, "application/json");
        self.read(request.body(body.to_string())).await
    }

    async fn read<T: DeserializeOwned>(&self, request: reqwest::RequestBuilder) -> Answer<T> {
        let reading = async {
            let mut response = request.send().await.ok()?;
            match response.status().as_u16() {
                401 => return Some(Answer::Denied(ProbeError::WantsKey)),
                403 => return Some(Answer::Denied(ProbeError::Refuses)),
                _ => {}
            }
            if !response.status().is_success() {
                return None;
            }
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await.ok()? {
                if body.len() + chunk.len() > MAX_BODY {
                    return None;
                }
                body.extend_from_slice(&chunk);
            }
            serde_json::from_slice(&body).ok().map(Answer::Read)
        };
        match tokio::time::timeout(TIMEOUT, reading).await {
            Ok(Some(answer)) => answer,
            _ => Answer::No,
        }
    }
}

impl<T> Answer<T> {
    fn ok(self) -> Option<T> {
        match self {
            Answer::Read(value) => Some(value),
            Answer::Denied(_) | Answer::No => None,
        }
    }
}

/// Asks the server which models it has. `sizes` says which are asked for a
/// size their list leaves out.
pub(crate) async fn probe(
    address: &ServerAddress,
    reached: &Reached,
    sizes: Ask<'_>,
) -> Result<Found, ProbeError> {
    let mut found = listed(address, reached, sizes).await?;
    for model in &mut found.models {
        let kept = sizes.sizes(&model.id);
        model.silent = kept.is_some_and(|sizes| sizes.is_silent(reached.at, &model.id));
    }
    Ok(found)
}

async fn listed(
    address: &ServerAddress,
    reached: &Reached,
    sizes: Ask<'_>,
) -> Result<Found, ProbeError> {
    let client = client(address, reached, TIMEOUT)
        .await
        .map_err(|_| ProbeError::NoList)?;
    let ask = Asker { client, address };
    let (ollama, llama, studio, plain) = tokio::join!(
        ollama(&ask, reached.at, sizes),
        llama_cpp(&ask),
        lm_studio(&ask),
        ask.get::<PlainList>("/v1/models"),
    );
    let (ollama, elsewhere) = ollama.unzip();
    let elsewhere = elsewhere.unwrap_or_default();
    let mut known: Vec<Found> = [ollama, llama, studio].into_iter().flatten().collect();
    if known.len() == 1 {
        return Ok(tidy(known.remove(0)));
    }
    let model = |model: PlainModel| Model {
        remote: elsewhere.contains(&model.id),
        ..model.model()
    };
    match plain {
        Answer::Read(list) => Ok(tidy(Found {
            kind: if known.is_empty() {
                ServerKind::Other
            } else {
                ServerKind::Several {
                    ollama: known.iter().any(|is| is.kind == ServerKind::Ollama),
                    llama_cpp: known.iter().any(|is| is.kind == ServerKind::LlamaCpp),
                    lm_studio: known.iter().any(|is| is.kind == ServerKind::LmStudio),
                }
            },
            models: list.data.into_iter().map(model).collect(),
        })),
        Answer::Denied(error) => Err(error),
        Answer::No => Err(ProbeError::NoList),
    }
}

/// Leaves out what can't be a model, and repeats.
fn tidy(mut found: Found) -> Found {
    let mut seen = HashSet::new();
    found.models.retain(|model| {
        let id = &model.id;
        // A name reaches a harness as a value and a screen as text.
        let plain = !id.is_empty()
            && id.len() <= MAX_ID
            && !id.starts_with('-')
            && id.chars().all(|c| c.is_ascii_graphic());
        plain && seen.insert(id.clone())
    });
    found.models.truncate(MAX_MODELS);
    for model in &mut found.models {
        let real = |tokens: Option<u64>| tokens.filter(|n| (1..=MAX_CONTEXT).contains(n));
        model.max_context_tokens = real(model.max_context_tokens);
        // A server set to more than the model has can't use the rest.
        model.context_tokens = real(model.context_tokens)
            .map(|usable| usable.min(model.max_context_tokens.unwrap_or(usable)));
    }
    found
}

// Ollama: https://github.com/ollama/ollama/blob/main/docs/api.md

#[derive(Deserialize)]
struct OllamaVersion {
    #[serde(rename = "version")]
    _version: String,
}

#[derive(Deserialize)]
struct OllamaTags {
    models: Vec<OllamaModel>,
}

#[derive(Deserialize)]
struct OllamaModel {
    name: String,
    #[serde(default)]
    remote_model: Option<String>,
    #[serde(default)]
    remote_host: Option<String>,
    #[serde(default)]
    details: OllamaDetails,
    capabilities: Option<Vec<String>>,
    digest: Option<String>,
}

/// `/api/show`. The size is named after the model's architecture:
/// `"general.architecture": "llama", "llama.context_length": 8192`.
#[derive(Deserialize)]
struct OllamaShow {
    model_info: HashMap<String, Value>,
}

impl OllamaShow {
    fn context_length(&self) -> Option<u64> {
        let architecture = self.model_info.get("general.architecture")?.as_str()?;
        let key = format!("{architecture}.context_length");
        self.model_info.get(&key)?.as_u64()
    }
}

#[derive(Default, Deserialize)]
struct OllamaDetails {
    #[serde(default)]
    parent_model: String,
    context_length: Option<u64>,
}

#[derive(Deserialize)]
struct OllamaRunning {
    models: Vec<OllamaProcess>,
}

#[derive(Deserialize)]
struct OllamaProcess {
    name: String,
    context_length: Option<u64>,
}

impl OllamaModel {
    fn runs_elsewhere(&self) -> bool {
        let said = |text: &Option<String>| text.as_ref().is_some_and(|text| !text.is_empty());
        said(&self.remote_model)
            || said(&self.remote_host)
            || crate::trust::named_cloud(&self.details.parent_model)
    }
}

/// Its chat models, and the names of all its models that run elsewhere.
async fn ollama(
    ask: &Asker<'_>,
    at: SocketAddr,
    sizes: Ask<'_>,
) -> Option<(Found, HashSet<String>)> {
    let (version, tags, running) = tokio::join!(
        ask.get::<OllamaVersion>("/api/version"),
        ask.get::<OllamaTags>("/api/tags"),
        ask.get::<OllamaRunning>("/api/ps"),
    );
    version.ok()?;
    let tags = tags.ok()?;
    let running: Option<HashMap<String, Option<u64>>> = running.ok().map(|running| {
        let models = running.models.into_iter();
        models
            .map(|model| (model.name, model.context_length))
            .collect()
    });
    let elsewhere = tags.models.iter().filter(|model| model.runs_elsewhere());
    let elsewhere = elsewhere.map(|model| model.name.clone()).collect();
    let digests: HashMap<String, Option<String>> = tags
        .models
        .iter()
        .map(|model| (model.name.clone(), model.digest.clone()))
        .collect();
    let models = tags.models.into_iter().filter_map(|model| {
        let can = |what: &str| {
            let known = model.capabilities.as_ref()?;
            Some(known.iter().any(|can| can == what))
        };
        // An embedding model answers no chat.
        if can("completion") == Some(false) {
            return None;
        }
        let process = running.as_ref().map(|all| all.get(&model.name));
        Some(Model {
            context_tokens: process.flatten().copied().flatten(),
            max_context_tokens: model.details.context_length,
            images: can("vision"),
            tools: can("tools"),
            running: process.map(|process| process.is_some()),
            remote: model.runs_elsewhere(),
            silent: false,
            id: model.name,
        })
    });
    let mut models: Vec<Model> = models.collect();
    let which = |id: &str| (at, id.to_owned(), digests.get(id).cloned().flatten());
    if let Ask::Every(all) = sizes {
        all.only(at, |kept| digests.get(&kept.1) == Some(&kept.2));
    }
    missing_sizes(ask, &mut models, which, sizes).await;
    let found = Found {
        kind: ServerKind::Ollama,
        models,
    };
    Some((found, elsewhere))
}

/// Asks for each size the list left out. One that takes too long, or doesn't
/// say, stays unknown and holds up nothing else.
async fn missing_sizes(
    ask: &Asker<'_>,
    models: &mut [Model],
    which: impl Fn(&str) -> Which,
    sizes: Ask<'_>,
) {
    // One that runs elsewhere could be asked for over the internet.
    let missing =
        |model: &Model| model.max_context_tokens.is_none_or(|n| n == 0) && !model.elsewhere();
    let mut asking = Vec::new();
    for model in models.iter().filter(|model| missing(model)) {
        if let Some(kept) = sizes.sizes(&model.id) {
            let which = which(&model.id);
            if kept.known(&which).is_none() {
                asking.push(size(ask, kept, which));
            }
        }
    }
    let all = futures::stream::iter(asking)
        .buffer_unordered(sizes::AT_ONCE)
        .collect::<Vec<()>>();
    let _ = tokio::time::timeout(sizes::TOGETHER, all).await;
    for model in models.iter_mut().filter(|model| missing(model)) {
        let kept = sizes.sizes(&model.id);
        model.max_context_tokens = kept.and_then(|kept| kept.known(&which(&model.id))?);
    }
}

async fn size(ask: &Asker<'_>, kept: &Sizes, which: Which) {
    kept.keep(which.clone(), None);
    let body = json!({"model": which.1});
    let answer = ask.post::<OllamaShow>("/api/show", &body).await.ok();
    let tokens = answer.and_then(|show| show.context_length());
    kept.keep(which, tokens.filter(|n| (1..=MAX_CONTEXT).contains(n)));
}

// llama.cpp's server, with one model or as a router:
// https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md

#[derive(Deserialize)]
struct LlamaProps {
    build_info: String,
    #[serde(default)]
    default_generation_settings: LlamaSettings,
    #[serde(default)]
    modalities: Option<LlamaModalities>,
    #[serde(default)]
    chat_template_caps: LlamaTemplate,
}

#[derive(Default, Deserialize)]
struct LlamaSettings {
    n_ctx: Option<u64>,
}

#[derive(Deserialize)]
struct LlamaModalities {
    vision: Option<bool>,
}

#[derive(Default, Deserialize)]
struct LlamaTemplate {
    supports_tools: Option<bool>,
}

#[derive(Deserialize)]
struct LlamaList {
    data: Vec<LlamaModel>,
}

#[derive(Deserialize)]
struct LlamaModel {
    id: String,
    owned_by: String,
    meta: Option<LlamaMeta>,
    /// Only a router has it.
    status: Option<LlamaStatus>,
    context_length: Option<u64>,
    architecture: Option<LlamaArchitecture>,
}

#[derive(Deserialize)]
struct LlamaMeta {
    n_ctx: Option<u64>,
    n_ctx_train: Option<u64>,
}

#[derive(Deserialize)]
struct LlamaStatus {
    value: String,
}

#[derive(Deserialize)]
struct LlamaArchitecture {
    #[serde(default)]
    input_modalities: Vec<String>,
    #[serde(default)]
    output_modalities: Vec<String>,
}

async fn llama_cpp(ask: &Asker<'_>) -> Option<Found> {
    let (props, list) = tokio::join!(
        ask.get::<LlamaProps>("/props"),
        ask.get::<LlamaList>("/v1/models"),
    );
    let (props, list) = (props.ok()?, list.ok()?);
    let ours = |model: &LlamaModel| model.owned_by == "llamacpp";
    if props.build_info.is_empty() || !list.data.iter().all(ours) {
        return None;
    }
    let models = list.data.into_iter().filter_map(|model| {
        let kinds = model.architecture.as_ref();
        if kinds.is_some_and(|kinds| {
            !kinds.output_modalities.is_empty()
                && !kinds.output_modalities.iter().any(|kind| kind == "text")
        }) {
            return None;
        }
        let meta = model.meta.as_ref();
        // `/props` is about the one model a server without a router has.
        let only = model.status.is_none();
        let props_context = props.default_generation_settings.n_ctx.filter(|_| only);
        Some(Model {
            context_tokens: meta
                .and_then(|meta| meta.n_ctx)
                .or(model.context_length)
                .or(props_context),
            max_context_tokens: meta.and_then(|meta| meta.n_ctx_train),
            images: kinds
                .filter(|kinds| !kinds.input_modalities.is_empty())
                .map(|kinds| kinds.input_modalities.iter().any(|kind| kind == "image"))
                .or_else(|| props.modalities.as_ref().filter(|_| only)?.vision),
            tools: props.chat_template_caps.supports_tools.filter(|_| only),
            running: Some(
                model
                    .status
                    .is_none_or(|status| matches!(status.value.as_str(), "loaded" | "sleeping")),
            ),
            remote: false,
            silent: false,
            id: model.id,
        })
    });
    Some(Found {
        kind: ServerKind::LlamaCpp,
        models: models.collect(),
    })
}

// LM Studio: https://lmstudio.ai/docs/developer/rest/list

#[derive(Deserialize)]
struct StudioList {
    models: Vec<StudioModel>,
}

#[derive(Deserialize)]
struct StudioModel {
    #[serde(rename = "type")]
    kind: String,
    key: String,
    loaded_instances: Vec<StudioInstance>,
    max_context_length: Option<u64>,
    capabilities: Option<StudioCapabilities>,
}

#[derive(Deserialize)]
struct StudioInstance {
    config: StudioConfig,
}

#[derive(Deserialize)]
struct StudioConfig {
    context_length: Option<u64>,
}

#[derive(Deserialize)]
struct StudioCapabilities {
    vision: Option<bool>,
    trained_for_tool_use: Option<bool>,
}

/// Before 0.4: no list of loaded instances.
#[derive(Deserialize)]
struct OldStudioList {
    data: Vec<OldStudioModel>,
}

#[derive(Deserialize)]
struct OldStudioModel {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    state: String,
    max_context_length: Option<u64>,
}

async fn lm_studio(ask: &Asker<'_>) -> Option<Found> {
    let models = match ask.get::<StudioList>("/api/v1/models").await {
        Answer::Read(list) => list
            .models
            .into_iter()
            .filter(|model| model.kind == "llm")
            .map(|model| Model {
                // Several copies may run; any of them may answer.
                context_tokens: model
                    .loaded_instances
                    .iter()
                    .map(|instance| instance.config.context_length)
                    .min()
                    .flatten(),
                max_context_tokens: model.max_context_length,
                images: model.capabilities.as_ref().and_then(|can| can.vision),
                tools: model
                    .capabilities
                    .as_ref()
                    .and_then(|can| can.trained_for_tool_use),
                running: Some(!model.loaded_instances.is_empty()),
                remote: false,
                silent: false,
                id: model.key,
            })
            .collect(),
        Answer::Denied(_) | Answer::No => ask
            .get::<OldStudioList>("/api/v0/models")
            .await
            .ok()?
            .data
            .into_iter()
            .filter(|model| matches!(model.kind.as_str(), "llm" | "vlm"))
            .map(|model| Model {
                context_tokens: None,
                max_context_tokens: model.max_context_length,
                images: Some(model.kind == "vlm"),
                tools: None,
                running: Some(model.state == "loaded"),
                remote: false,
                silent: false,
                id: model.id,
            })
            .collect(),
    };
    Some(Found {
        kind: ServerKind::LmStudio,
        models,
    })
}

#[derive(Deserialize)]
struct PlainList {
    data: Vec<PlainModel>,
}

#[derive(Deserialize)]
struct PlainModel {
    id: String,
    /// vLLM's name for the context it runs with.
    max_model_len: Option<u64>,
    context_length: Option<u64>,
}

impl PlainModel {
    fn model(self) -> Model {
        Model {
            id: self.id,
            context_tokens: self.max_model_len.or(self.context_length),
            max_context_tokens: None,
            images: None,
            tools: None,
            running: None,
            remote: false,
            silent: false,
        }
    }
}
