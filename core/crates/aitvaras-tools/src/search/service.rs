//! Asks a search service. What goes wrong is told in Aitvaras's own words:
//! never in the service's, which are untrusted text and could hold the key.

use std::net::SocketAddr;
use std::time::Duration;

use aitvaras_model::mcp::is_private;
use aitvaras_model::model_server::ServerAddress;
use aitvaras_model::search::{SearchProvider, SearchService};
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderValue, USER_AGENT};
use reqwest::{Client, RequestBuilder, Response, StatusCode};
use serde_json::{Value, json};
use url::Url;
use url::form_urlencoded::Serializer;

/// The most results an answer has.
pub(super) const RESULTS: usize = 8;
/// The most of an answer that is read, in bytes.
const MAX_BODY: usize = 2 * 1024 * 1024;
/// The longest title, address and text of a result, in characters: eight of
/// them are about 3,000 tokens.
const TITLE: usize = 150;
const ADDRESS: usize = 500;
const TEXT: usize = 1_000;
const CONNECT: Duration = Duration::from_secs(10);
/// For everything: a SearXNG waits for the engines behind it.
pub const TOTAL: Duration = Duration::from_secs(25);

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Found {
    pub(super) title: String,
    pub(super) url: String,
    pub(super) text: String,
}

/// Where a service is asked. `at` replaces the fixed ones in tests.
fn base(service: &SearchService, at: Option<&str>) -> String {
    match (service.provider, &service.address) {
        (SearchProvider::Searxng, Some(address)) => address.to_string(),
        (provider, _) => at.map_or_else(
            || {
                match provider {
                    SearchProvider::Brave => "https://api.search.brave.com",
                    SearchProvider::Exa => "https://api.exa.ai",
                    // A SearXNG always has its own address.
                    SearchProvider::Tavily | SearchProvider::Searxng => "https://api.tavily.com",
                }
                .to_owned()
            },
            str::to_owned,
        ),
    }
}

/// One search. The error is a sentence for the agent or the user.
pub(super) async fn ask(
    service: &SearchService,
    key: Option<&str>,
    query: &str,
    at: Option<&str>,
) -> Result<Vec<Found>, String> {
    let name = service.provider.name();
    tokio::time::timeout(TOTAL, asked(service, key, query, at))
        .await
        .unwrap_or_else(|_| Err(format!("{name} didn't answer in time.")))
}

async fn asked(
    service: &SearchService,
    key: Option<&str>,
    query: &str,
    at: Option<&str>,
) -> Result<Vec<Found>, String> {
    let provider = service.provider;
    let name = provider.name();
    let client = client(service, &addresses(service).await?)?;
    let request = request(&client, provider, &base(service, at), key, query)?;
    let answer = request
        .send()
        .await
        // The error's own text has the address, and with it the search.
        .map_err(|error| {
            if error.is_timeout() {
                format!("{name} didn't answer in time.")
            } else {
                format!("{name} can't be reached.")
            }
        })?;
    if !answer.status().is_success() {
        return Err(refusal(provider, answer.status()));
    }
    let garbage = || format!("{name} sent an answer that can't be read.");
    let body = body(answer).await.ok_or_else(garbage)?;
    let body: Value = serde_json::from_slice(&body).map_err(|_| garbage())?;
    let list = match provider {
        // Without a match it leaves the list out.
        SearchProvider::Brave if body["type"] == "search" && body["web"].is_null() => {
            return Ok(Vec::new());
        }
        SearchProvider::Brave => &body["web"]["results"],
        _ => &body["results"],
    };
    let list = list.as_array().ok_or_else(garbage)?;
    let found: Vec<Found> = list.iter().filter_map(result).take(RESULTS).collect();
    if found.is_empty() {
        if !list.is_empty() {
            return Err(garbage());
        }
        let blocked = body["unresponsive_engines"].as_array();
        if blocked.is_some_and(|engines| !engines.is_empty()) {
            return Err(format!(
                "The search engines behind {name} didn't answer. They may be blocking it for now."
            ));
        }
    }
    Ok(found)
}

/// Where a name that is asked over plain HTTP leads; empty for the others.
async fn addresses(service: &SearchService) -> Result<Vec<SocketAddr>, String> {
    let unreachable = || format!("{} can't be reached.", service.provider.name());
    let Some(address) = by_plain_name(service) else {
        return Ok(Vec::new());
    };
    let found: Vec<SocketAddr> = tokio::net::lookup_host((address.host(), address.port()))
        .await
        .map_err(|_| unreachable())?
        .collect();
    if found.is_empty() {
        return Err(unreachable());
    }
    Ok(found)
}

/// The address of a service that is asked over plain HTTP by its name. One
/// written as an IP address was checked when it was entered.
fn by_plain_name(service: &SearchService) -> Option<&ServerAddress> {
    let address = service.address.as_ref()?;
    (!address.encrypted() && address.ip().is_none()).then_some(address)
}

/// Without a proxy, cookies or redirects: the key and the words go only to
/// the service. Plain HTTP is only for a server in a private network, and
/// the connection goes to exactly the addresses that were checked: `found`,
/// from [`addresses`].
fn client(service: &SearchService, found: &[SocketAddr]) -> Result<Client, String> {
    let name = service.provider.name();
    let mut client = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .connect_timeout(CONNECT);
    if let Some(address) = by_plain_name(service) {
        if !found.iter().all(|at| is_private(at.ip().to_canonical())) {
            return Err(format!("A {name} on the internet needs https://."));
        }
        client = client.resolve_to_addrs(address.host(), found);
    }
    client
        .build()
        .map_err(|_| "Aitvaras can't search right now.".to_owned())
}

fn request(
    client: &Client,
    provider: SearchProvider,
    base: &str,
    key: Option<&str>,
    query: &str,
) -> Result<RequestBuilder, String> {
    let secret = |value: &str| {
        let mut value = HeaderValue::from_str(value).map_err(|_| wrong_key(provider))?;
        value.set_sensitive(true);
        Ok::<_, String>(value)
    };
    let key = key.unwrap_or_default();
    let post = |path: &str, body: Value| {
        client
            .post(format!("{base}{path}"))
            .header(CONTENT_TYPE, "application/json")
            .body(body.to_string())
    };
    let request = match provider {
        // In the body, so that the words are in no server's log of addresses.
        SearchProvider::Searxng => client
            .post(format!("{base}/search"))
            .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(
                Serializer::new(String::new())
                    .append_pair("q", query)
                    .append_pair("format", "json")
                    .finish(),
            ),
        SearchProvider::Brave => {
            let words = Serializer::new(String::new())
                .append_pair("q", query)
                .append_pair("count", &RESULTS.to_string())
                .append_pair("text_decorations", "false")
                .finish();
            client
                .get(format!("{base}/res/v1/web/search?{words}"))
                .header("X-Subscription-Token", secret(key)?)
        }
        SearchProvider::Exa => post(
            "/search",
            json!({
                "query": query,
                "numResults": RESULTS,
                "contents": { "text": { "maxCharacters": TEXT } }
            }),
        )
        .header("x-api-key", secret(key)?),
        SearchProvider::Tavily => {
            post("/search", json!({ "query": query, "max_results": RESULTS }))
                .header(AUTHORIZATION, secret(&format!("Bearer {key}"))?)
        }
    };
    let us = concat!("Aitvaras/", env!("CARGO_PKG_VERSION"));
    Ok(request
        .header(ACCEPT, "application/json")
        .header(USER_AGENT, us))
}

fn wrong_key(provider: SearchProvider) -> String {
    format!("{} doesn't accept the key.", provider.name())
}

fn refusal(provider: SearchProvider, status: StatusCode) -> String {
    let name = provider.name();
    match status.as_u16() {
        // Its owner has to allow it in `settings.yml`.
        403 if provider == SearchProvider::Searxng => format!(
            "This {name} gives no answers to apps. Add json to search.formats in its settings.yml."
        ),
        401 | 403 if provider.needs_key() => wrong_key(provider),
        // Brave has no documented answer to a wrong key.
        400 | 422 if provider == SearchProvider::Brave => {
            format!("{name} refused the search. The key may be wrong.")
        }
        402 | 429 | 432..=434 => {
            format!("The limit of {name} is reached. Searches work again once it allows more.")
        }
        300..=399 => format!("{name} answered with another address, which isn't followed."),
        500..=599 => format!("{name} has a problem right now."),
        code => format!("{name} refused the search ({code})."),
    }
}

/// The whole body, or `None` when it is too long or breaks off.
async fn body(mut answer: Response) -> Option<Vec<u8>> {
    let mut body = Vec::new();
    while let Some(chunk) = answer.chunk().await.ok()? {
        if body.len() + chunk.len() > MAX_BODY {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    Some(body)
}

/// One result, or `None` for one without an address an agent could open.
fn result(row: &Value) -> Option<Found> {
    let url = Url::parse(row["url"].as_str()?).ok()?;
    if !matches!(url.scheme(), "http" | "https") || url.as_str().len() > ADDRESS {
        return None;
    }
    let text = ["description", "content", "text"]
        .iter()
        .find_map(|key| row[*key].as_str())
        .unwrap_or_default();
    Some(Found {
        title: line(row["title"].as_str().unwrap_or_default(), TITLE),
        url: url.into(),
        text: line(text, TEXT),
    })
}

/// Text from outside on one line, at most `most` characters.
fn line(text: &str, most: usize) -> String {
    let mut out = String::new();
    let mut left = most;
    for word in text.split(|c: char| c.is_whitespace() || c.is_control()) {
        if word.is_empty() {
            continue;
        }
        let length = word.chars().count() + usize::from(!out.is_empty());
        if length > left {
            if out.is_empty() {
                out.extend(word.chars().take(most));
            }
            out.push('…');
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
        left -= length;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_result_is_short_and_on_one_line() {
        let row = json!({
            "title": "A\n\nB\u{7}",
            "url": "https://example.org/a",
            "content": "word ".repeat(1_000)
        });
        let found = result(&row).unwrap();
        assert_eq!(found.title, "A B");
        assert!(found.text.chars().count() <= TEXT + 1 && found.text.ends_with('…'));
        assert_eq!(line(&"x".repeat(5_000), 10), format!("{}…", "x".repeat(10)));
        for url in ["javascript:alert(1)", "file:///etc/passwd", "no address"] {
            assert_eq!(result(&json!({ "title": "A", "url": url })), None);
        }
    }

    /// Attack: a name that leads to the internet, alone or besides a private
    /// address, would send the words there unencrypted.
    #[tokio::test]
    async fn plain_http_stays_in_a_private_network() {
        let service = SearchService::new(SearchProvider::Searxng, "http://localhost:1").unwrap();
        let here = addresses(&service).await.unwrap();
        assert!(client(&service, &here).is_ok());
        let public: SocketAddr = "8.8.8.8:1".parse().unwrap();
        let mapped: SocketAddr = "[::ffff:8.8.8.8]:1".parse().unwrap();
        for found in [vec![public], vec![mapped], [here, vec![public]].concat()] {
            let refused = client(&service, &found).unwrap_err();
            assert!(refused.contains("needs https://"), "{refused}");
        }
        // The fixed ones are encrypted.
        for provider in SearchProvider::ALL.into_iter().filter(|p| p.needs_key()) {
            let service = SearchService::new(provider, "").unwrap();
            assert!(base(&service, None).starts_with("https://"));
        }
    }
}
