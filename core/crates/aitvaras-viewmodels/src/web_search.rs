//! The search service on a device's page (#515; local-models.md, "Web
//! access"): which one this device's chats on local models search with.
//!
//! Setting it up is a change on this device, so it passes its policy as
//! [`WEB_SEARCH_SERVICE_TOOL`] and is logged, without the key. Agents never
//! get the tool.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use aitvaras_model::model_server::InvalidAddress;
use aitvaras_model::search::{SearchProvider, SearchService};
use aitvaras_model::settings::id::WEB_ACCESS;
use aitvaras_model::{Risk, Tool, ToolDefinition, ToolError, ToolOutput};
use aitvaras_store::{Store, settings};
use aitvaras_tools::WebSearch;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::CoreError;

/// The policy tool that changes the service.
pub const WEB_SEARCH_SERVICE_TOOL: &str = "search.service";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum SearchServiceKind {
    Searxng,
    Brave,
    Exa,
    Tavily,
}

impl From<SearchProvider> for SearchServiceKind {
    fn from(provider: SearchProvider) -> Self {
        match provider {
            SearchProvider::Searxng => SearchServiceKind::Searxng,
            SearchProvider::Brave => SearchServiceKind::Brave,
            SearchProvider::Exa => SearchServiceKind::Exa,
            SearchProvider::Tavily => SearchServiceKind::Tavily,
        }
    }
}

impl From<SearchServiceKind> for SearchProvider {
    fn from(kind: SearchServiceKind) -> Self {
        match kind {
            SearchServiceKind::Searxng => SearchProvider::Searxng,
            SearchServiceKind::Brave => SearchProvider::Brave,
            SearchServiceKind::Exa => SearchProvider::Exa,
            SearchServiceKind::Tavily => SearchProvider::Tavily,
        }
    }
}

/// A service the user can choose, for the sheet.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct SearchServiceChoice {
    pub kind: SearchServiceKind,
    pub name: String,
    /// It asks for a key; the others for an address.
    pub needs_key: bool,
    /// Where the words go and what happens to them there.
    pub terms: String,
}

#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn search_service_choices() -> Vec<SearchServiceChoice> {
    let choice = |provider: SearchProvider| SearchServiceChoice {
        kind: provider.into(),
        name: provider.name().to_owned(),
        needs_key: provider.needs_key(),
        terms: format!(
            "Searches send their words to this service. {}",
            provider.terms()
        ),
    };
    SearchProvider::ALL.into_iter().map(choice).collect()
}

/// The service set up on a device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct WebSearchService {
    pub kind: SearchServiceKind,
    pub name: String,
    /// A SearXNG's.
    pub address: Option<String>,
    /// Why it can't be used now, in words.
    pub problem: Option<String>,
}

/// The Web search group of a device's page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct WebSearchView {
    /// `None` while none is set up.
    pub service: Option<WebSearchService>,
    /// The "Web access" setting: off means that nothing is searched.
    pub web_access: bool,
}

/// What the user entered in the sheet.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct WebSearchInput {
    pub kind: SearchServiceKind,
    /// A SearXNG's; ignored for the others.
    pub address: String,
    /// The others'; ignored for a SearXNG.
    pub key: String,
}

impl fmt::Debug for WebSearchInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebSearchInput").finish_non_exhaustive()
    }
}

#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait WebSearchListener: Send + Sync {
    fn on_web_search(&self, view: WebSearchView);
}

/// Reads the store and the secret store: call it off the async threads.
pub(crate) fn view(store: &Store, search: &WebSearch) -> Result<WebSearchView, CoreError> {
    let service = search.service()?.map(|service| WebSearchService {
        kind: service.provider.into(),
        name: service.provider.name().to_owned(),
        address: service.address.as_ref().map(ToString::to_string),
        problem: search.problem(&service).map(str::to_owned),
    });
    let web_access = store.read(|conn| Ok(settings::value(conn, WEB_ACCESS, None)? == true))?;
    Ok(WebSearchView {
        service,
        web_access,
    })
}

/// What the tool does, as it is stored in the log.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "camelCase")]
enum Change {
    Set {
        provider: SearchProvider,
        address: Option<String>,
        /// Names the key that waits in [`SearchServiceTool`].
        key: Option<Uuid>,
    },
    Remove,
}

fn address_error(error: InvalidAddress) -> String {
    match error {
        InvalidAddress::Malformed => {
            "Enter an address like http://127.0.0.1:8888, without a login or a path.".to_owned()
        }
        InvalidAddress::Unencrypted => error.to_string(),
    }
}

fn invalid(message: impl Into<String>) -> CoreError {
    CoreError::Invalid {
        message: message.into(),
    }
}

/// A key on its way to the secret store, gone with this if the call never
/// took it.
pub(crate) struct Waiting {
    tool: Arc<SearchServiceTool>,
    id: Option<Uuid>,
    pub(crate) input: serde_json::Value,
}

impl Drop for Waiting {
    fn drop(&mut self) {
        if let Some(id) = self.id {
            self.tool.take(id);
        }
    }
}

pub struct SearchServiceTool {
    pub(crate) search: WebSearch,
    /// Keys the user just entered: the call's input is logged, so it only
    /// names one.
    keys: Mutex<HashMap<Uuid, Zeroizing<String>>>,
    definition: ToolDefinition,
}

impl fmt::Debug for SearchServiceTool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SearchServiceTool")
    }
}

impl SearchServiceTool {
    pub fn new(search: WebSearch) -> Arc<Self> {
        Arc::new(SearchServiceTool {
            search,
            keys: Mutex::default(),
            definition: ToolDefinition {
                name: WEB_SEARCH_SERVICE_TOOL.to_owned(),
                title: "Change this device's search service".to_owned(),
                description: "Sets or removes the service that chats on local models search the \
                              web with."
                    .to_owned(),
                risk: Risk::ReversibleWrite,
                input_schema: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "do": {"enum": ["set", "remove"]},
                        "provider": {"type": "string"},
                        "address": {"type": "string"},
                        "key": {"type": "string"}
                    },
                    "required": ["do"]
                }),
                annotations: None,
                always_asks: false,
            },
        })
    }

    fn take(&self, id: Uuid) -> Option<Zeroizing<String>> {
        self.keys
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&id)
    }

    /// Reads what the user entered and searches once with it, so nothing
    /// that doesn't work is saved. Returns the call to make.
    pub(crate) async fn checked(
        self: &Arc<Self>,
        id: Uuid,
        input: WebSearchInput,
    ) -> Result<Waiting, CoreError> {
        let typed = Zeroizing::new(input.key);
        let service = SearchService::new(input.kind.into(), &input.address)
            .map_err(|error| invalid(address_error(error)))?;
        let key = service
            .provider
            .needs_key()
            .then(|| aitvaras_tools::search::checked_key(&typed))
            .transpose()
            .map_err(invalid)?;
        self.search
            .try_out(&service, key.as_ref().map(|key| key.as_str()))
            .await
            .map_err(invalid)?;
        let id = key.is_some().then_some(id);
        let change = Change::Set {
            provider: service.provider,
            address: service.address.map(|address| address.to_string()),
            key: id,
        };
        if let (Some(id), Some(key)) = (id, key) {
            self.keys
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(id, key);
        }
        Ok(Waiting {
            tool: self.clone(),
            id,
            input: serde_json::to_value(change).map_err(|error| invalid(error.to_string()))?,
        })
    }

    pub(crate) fn removal() -> serde_json::Value {
        serde_json::json!({ "do": "remove" })
    }
}

#[async_trait]
impl Tool for SearchServiceTool {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, input: &serde_json::Value) -> String {
        match serde_json::from_value::<Change>(input.clone()) {
            Ok(Change::Set {
                provider, address, ..
            }) => match address {
                Some(address) => format!("Search the web with {} at {address}", provider.name()),
                None => format!("Search the web with {}", provider.name()),
            },
            Ok(Change::Remove) => "Remove the search service".to_owned(),
            Err(_) => self.definition.title.clone(),
        }
    }

    async fn run(&self, input: serde_json::Value) -> Result<ToolOutput, ToolError> {
        let change: Change =
            serde_json::from_value(input).map_err(|e| ToolError::InvalidInput(e.to_string()))?;
        let summary = match change {
            Change::Set {
                provider,
                address,
                key,
            } => {
                let service = SearchService::new(provider, &address.unwrap_or_default())
                    .map_err(|error| ToolError::Failed(address_error(error)))?;
                let key = key.and_then(|id| self.take(id));
                if provider.needs_key() && key.is_none() {
                    return Err(ToolError::Failed("Enter your key again.".to_owned()));
                }
                self.search
                    .set(Some(service), key)
                    .await
                    .map_err(ToolError::Failed)?;
                format!("Local models search the web with {}", provider.name())
            }
            Change::Remove => {
                self.search
                    .set(None, None)
                    .await
                    .map_err(ToolError::Failed)?;
                "Removed the search service".to_owned()
            }
        };
        Ok(ToolOutput {
            summary,
            detail: None,
        })
    }
}
