//! `aitvaras_web_search`: the web through the service the user set up on
//! this device (#515; local-models.md, "Web access").
//!
//! For chats on Pi only: the other CLIs bring their provider's search. It
//! belongs to no model provider, so it stays on in local-only mode (D4). The
//! "Web access" setting and a restricted chat take it away.

mod service;

pub use service::TOTAL as SEARCH_WITHIN;

use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use aitvaras_model::search::{SearchProvider, SearchService};
use aitvaras_model::{
    RESULT_NOTE, Risk, Screening, Tool, ToolDefinition, ToolError, ToolOutput, WEB_SEARCH_TOOL,
};
use aitvaras_store::{Store, StoreError, web_search};
use async_trait::async_trait;
use serde_json::{Value, json};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::launch::LaunchContext;
use crate::own::AitvarasTool;
use crate::secrets::McpSecrets;
use crate::tool::shorten;

/// Where the keys are in the secret store, one per service.
const KEYS: Uuid = Uuid::from_u128(0x5ea6_c4e5_0000_4000_8000_0000_0000_0515);
/// The longest search, in characters: Brave takes no longer one.
const MAX_QUERY: usize = 400;
const MAX_KEY: usize = 500;
/// What setting a service up searches for.
const TRIAL: &str = "weather";

/// This device's search service: what is set up, its key, and asking it.
#[derive(Clone)]
pub struct WebSearch {
    store: Store,
    secrets: Arc<dyn McpSecrets>,
    /// Tests: where the services with a fixed address are.
    at: Option<Arc<str>>,
    /// One change at a time: each decides which key to delete.
    changing: Arc<Mutex<()>>,
}

impl fmt::Debug for WebSearch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("WebSearch")
    }
}

fn slot(provider: SearchProvider) -> &'static str {
    match provider {
        SearchProvider::Searxng => "search.searxng",
        SearchProvider::Brave => "search.brave",
        SearchProvider::Exa => "search.exa",
        SearchProvider::Tavily => "search.tavily",
    }
}

/// The key as the services write it, or what is wrong with it.
pub fn checked_key(key: &str) -> Result<Zeroizing<String>, &'static str> {
    let key = key.trim();
    if key.is_empty() {
        return Err("Enter your key.");
    }
    if key.len() > MAX_KEY || !key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("This doesn't look like a key.");
    }
    Ok(Zeroizing::new(key.to_owned()))
}

impl WebSearch {
    pub fn new(store: Store, secrets: Arc<dyn McpSecrets>) -> Self {
        WebSearch {
            store,
            secrets,
            at: None,
            changing: Arc::default(),
        }
    }

    /// For tests: a fake service in place of the ones on the internet.
    pub fn asking(mut self, at: Option<&str>) -> Self {
        self.at = at.map(Into::into);
        self
    }

    pub fn service(&self) -> Result<Option<SearchService>, StoreError> {
        self.store.read(web_search::get)
    }

    fn key(&self, provider: SearchProvider) -> Option<Zeroizing<String>> {
        self.secrets
            .get(KEYS, slot(provider))
            // The app's store can't delete, so a deleted key is an empty one.
            .filter(|key| !key.is_empty())
    }

    /// Why the service can't be used although it is set up. Reads the
    /// secret store, so call it off the async threads.
    pub fn problem(&self, service: &SearchService) -> Option<&'static str> {
        if !service.provider.needs_key() || self.key(service.provider).is_some() {
            None
        } else if self.secrets.locked() {
            Some("The key can't be read yet: this device's secret store is locked.")
        } else {
            Some("The key is missing. Enter it again.")
        }
    }

    /// Searches once, for the user who is setting it up.
    pub async fn try_out(&self, service: &SearchService, key: Option<&str>) -> Result<(), String> {
        service::ask(service, key, TRIAL, self.at.as_deref())
            .await
            .map(drop)
    }

    /// Makes `service` the one that is asked. The key of another one is
    /// deleted before that, so none is left behind.
    pub async fn set(
        &self,
        service: Option<SearchService>,
        key: Option<Zeroizing<String>>,
    ) -> Result<(), String> {
        let this = self.clone();
        tokio::task::spawn_blocking(move || {
            let _one = this.changing.lock().unwrap_or_else(PoisonError::into_inner);
            let failed = |error: StoreError| error.to_string();
            let before = this.service().ok().flatten().map(|before| before.provider);
            if let (Some(service), Some(key)) = (&service, &key) {
                this.secrets
                    .save(KEYS, slot(service.provider), key)
                    .map_err(|_| "The key can't be saved in this device's secret store.")?;
            }
            let old = before.filter(|old| Some(*old) != service.as_ref().map(|s| s.provider));
            // Also when none can be read: the store may only be locked.
            if let Some(old) = old.filter(|old| old.needs_key()) {
                this.secrets.save(KEYS, slot(old), "").map_err(|_| {
                    format!(
                        "The key for {} can't be deleted from this device's secret store.",
                        old.name()
                    )
                })?;
            }
            this.store
                .write_blocking(move |ctx| web_search::set(ctx, service.as_ref()))
                .map_err(failed)
        })
        .await
        .map_err(|error| error.to_string())?
    }
}

/// The tool, for [`crate::Gateway::add_tool`].
#[derive(Debug)]
pub struct SearchTool(pub WebSearch);

impl AitvarasTool for SearchTool {
    fn for_launch(&self, launch: &LaunchContext) -> Option<Arc<dyn Tool>> {
        let chat = launch.chat?;
        if launch.agent != "pi" || !crate::network::web_access(&self.0.store, Some(chat)) {
            return None;
        }
        self.0.service().ok()??;
        Some(Arc::new(Search {
            definition: definition(),
            search: self.0.clone(),
        }))
    }
}

fn definition() -> ToolDefinition {
    ToolDefinition {
        name: WEB_SEARCH_TOOL.into(),
        title: "Search the web".into(),
        description: "Searches the web and returns the best results with title, address and a \
                      short text. Use a few precise words. To read a result in full, open its \
                      address with aitvaras_open_page."
            .into(),
        risk: Risk::ReversibleWrite,
        input_schema: json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "What to search for"
                }
            },
            "required": ["query"]
        }),
        annotations: None,
        always_asks: false,
    }
}

#[derive(Debug)]
struct Search {
    definition: ToolDefinition,
    search: WebSearch,
}

fn query(input: &Value) -> Result<&str, String> {
    match input["query"].as_str().map(str::trim) {
        None | Some("") => Err("`query` must be what to search for.".to_owned()),
        Some(query) if query.chars().count() > MAX_QUERY => Err(format!(
            "The search is too long. Use at most {MAX_QUERY} characters."
        )),
        Some(query) => Ok(query),
    }
}

#[async_trait]
impl Tool for Search {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, input: &Value) -> String {
        match input["query"].as_str() {
            Some(query) => format!("Search the web for {}", shorten(query, 300)),
            None => self.definition.title.clone(),
        }
    }

    fn screen(&self, input: &Value) -> Screening {
        match query(input) {
            Ok(_) => Screening::Ordinary,
            Err(reason) => Screening::Refused(reason),
        }
    }

    async fn run(&self, input: Value) -> Result<ToolOutput, ToolError> {
        let query = query(&input).map_err(ToolError::InvalidInput)?;
        let search = self.search.clone();
        // A secret store may take its time.
        let (service, key) = tokio::task::spawn_blocking(move || {
            let service = search
                .service()
                .ok()
                .flatten()
                .ok_or("No search service is set up any more.")?;
            match search.problem(&service) {
                Some(problem) => Err(problem),
                None => {
                    let key = search.key(service.provider);
                    Ok((service, key))
                }
            }
        })
        .await
        .map_err(|_| ToolError::Failed("The search failed.".into()))?
        .map_err(|problem| ToolError::Failed(problem.into()))?;
        let key = key.as_ref().map(|key| key.as_str());
        let found = service::ask(&service, key, query, self.search.at.as_deref())
            .await
            .map_err(ToolError::Failed)?;
        Ok(ToolOutput {
            summary: answer(&found, service.provider),
            detail: None,
        })
    }
}

/// What the agent gets: that it is data (D19), then the results.
fn answer(found: &[service::Found], provider: SearchProvider) -> String {
    let mut out = format!("{RESULT_NOTE}\n\nResults from {}:", provider.name());
    if found.is_empty() {
        out.push_str("\n\n[Nothing was found. Try other words.]");
    }
    for (number, result) in (1..).zip(found) {
        out.push_str(&format!("\n\n{number}. {}\n{}", result.title, result.url));
        if !result.text.is_empty() {
            out.push_str(&format!("\n{}", result.text));
        }
    }
    out
}
