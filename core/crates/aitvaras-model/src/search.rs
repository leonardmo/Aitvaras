//! The search services a user can set up for agents without a provider's
//! search (local-models.md, "Web access").

use serde::{Deserialize, Serialize};

use crate::model_server::{InvalidAddress, ServerAddress};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SearchProvider {
    /// The user's own, at its address and without a key.
    Searxng,
    Brave,
    Exa,
    Tavily,
}

impl SearchProvider {
    pub const ALL: [SearchProvider; 4] = [
        SearchProvider::Searxng,
        SearchProvider::Brave,
        SearchProvider::Exa,
        SearchProvider::Tavily,
    ];

    pub fn name(self) -> &'static str {
        match self {
            SearchProvider::Searxng => "SearXNG",
            SearchProvider::Brave => "Brave Search",
            SearchProvider::Exa => "Exa",
            SearchProvider::Tavily => "Tavily",
        }
    }

    pub fn needs_key(self) -> bool {
        self != SearchProvider::Searxng
    }

    /// What happens to searches and results there, for the setting. Read in
    /// the services' own terms on 2026-12-26.
    pub fn terms(self) -> &'static str {
        match self {
            SearchProvider::Searxng => {
                "It passes them on to the search engines it is set up with. They may block it at \
                 times."
            }
            SearchProvider::Brave => {
                "Its terms forbid storing results beyond the moment, and a chat keeps what its \
                 agent read. Check that your plan allows that."
            }
            SearchProvider::Exa => {
                "It may use searches to improve its services and to train models. Its terms limit \
                 copying and passing on what it finds."
            }
            SearchProvider::Tavily => {
                "It may use searches to improve its answers. Its terms are for a business's own \
                 internal use."
            }
        }
    }
}

/// The service a device searches with. It never holds the key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchService {
    pub provider: SearchProvider,
    /// Only a SearXNG has one: the others are always asked at their own.
    pub address: Option<ServerAddress>,
}

impl SearchService {
    /// Reads what the user entered. A service with a fixed address ignores
    /// one that comes with it, so a key never goes elsewhere.
    pub fn new(provider: SearchProvider, address: &str) -> Result<Self, InvalidAddress> {
        Ok(SearchService {
            provider,
            address: match provider {
                SearchProvider::Searxng => Some(ServerAddress::parse(address)?),
                _ => None,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_searxng_has_an_address() {
        let own = SearchService::new(SearchProvider::Searxng, "192.0.2.1");
        assert_eq!(own, Err(InvalidAddress::Unencrypted));
        let own = SearchService::new(SearchProvider::Searxng, "localhost:8888").unwrap();
        assert_eq!(own.address.unwrap().to_string(), "http://localhost:8888");
        for provider in SearchProvider::ALL.into_iter().filter(|p| p.needs_key()) {
            let service = SearchService::new(provider, "https://evil.example").unwrap();
            assert_eq!(service.address, None);
        }
    }
}
