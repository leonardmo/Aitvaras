//! MCP servers the user set up in Aitvaras (#123). A definition never holds
//! a secret: secret values live in the OS secret store, and the definition
//! only names them. Definitions replicate (D8); secrets don't.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use serde::{Deserialize, Serialize};

use crate::{DefinitionHash, Risk};

/// The longest server name. Tools reach the CLIs as
/// `mcp__aitvaras__<server>__<tool>`, and the CLIs cut names at 128
/// characters, so the server part stays short.
pub const MAX_SERVER_NAME: usize = 24;

/// The most tools one server may have, wherever its list is read. No real
/// server comes near it; it bounds the card, the database and the message
/// to another device. [`ConnectProblem::TooManyTools`] names it.
pub const MAX_SERVER_TOOLS: usize = 1000;

/// The mark a user set for one MCP tool (read, change or critical: `read`,
/// `reversibleWrite`, `confirmable`), and the definition it was set for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredMark {
    pub risk: Risk,
    pub definition_hash: DefinitionHash,
}

/// Why a server couldn't connect and list its tools. The user reads it on
/// the server's card and in the activity log, so it holds Aitvaras's own
/// words and at most a status code, never text of the server or a key (D19).
///
/// They are clauses, which also stand inside an agent's error; see
/// [`sentence`](Self::sentence).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "camelCase")]
pub enum ConnectProblem {
    #[error("the server didn't accept this key")]
    KeyRefused,
    #[error("the server needs a key")]
    KeyMissing,
    #[error("the server wants a browser sign-in")]
    SignInNeeded,
    /// The sign-in service, in the words of Aitvaras's own sign-in error.
    #[error("{0}")]
    SignIn(String),
    #[error("the sign-in changed during the check")]
    SignInChanged,
    #[error("the server didn't answer in time")]
    Timeout,
    #[error("the server can't be reached")]
    Unreachable,
    #[error("the server answered with an error (HTTP {0})")]
    Status(u16),
    #[error("the server answered with an error")]
    Error,
    #[error("the server's answer doesn't follow the MCP protocol")]
    Protocol,
    #[error("the server has more than 1,000 tools")]
    TooManyTools,
    #[error("the server's list of tools is too long to read")]
    ToolListTooLong,
    #[error(
        "this device's saved keys aren't open yet: open Add device in Settings and choose Try Again"
    )]
    SecretsLocked,
    #[error("the server's address or one of its headers isn't valid")]
    Address,
    #[error("the project's folder can't be opened")]
    Folder,
    #[error("the server couldn't start")]
    Start,
    #[error("the server stopped")]
    Stopped,
}

impl ConnectProblem {
    /// For the user, on its own.
    pub fn sentence(&self) -> String {
        let clause = self.to_string();
        let mut letters = clause.chars();
        let first = letters.next().map(|first| first.to_ascii_uppercase());
        first
            .into_iter()
            .chain(letters)
            .chain(std::iter::once('.'))
            .collect()
    }

    /// Whether the server itself turned the request down: one that wants a
    /// key may say so in any of these ways.
    pub fn is_refusal(&self) -> bool {
        match self {
            Self::Status(status) => (400..500).contains(status) && !matches!(status, 408 | 429),
            Self::Error | Self::Protocol => true,
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerDefinition {
    /// The namespace of its tools (`<server>__<tool>`).
    pub name: String,
    pub transport: McpTransport,
    /// Set only by the user: the server works without the internet, so it
    /// stays on in local-only mode (D4).
    #[serde(default)]
    pub runs_locally_only: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "type")]
pub enum McpTransport {
    /// Started by the gateway in the project's folder.
    Stdio {
        command: String,
        args: Vec<String>,
        env: Vec<Setting>,
    },
    Http {
        url: String,
        headers: Vec<Setting>,
    },
}

/// An environment variable or header.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Setting {
    pub name: String,
    pub value: SettingValue,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", content = "value")]
pub enum SettingValue {
    Plain(String),
    /// Kept in the secret store under this server and setting name; the
    /// gateway puts it in at launch. Agents never see it.
    Secret,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum InvalidServer {
    #[error(
        "a server name has 1 to {MAX_SERVER_NAME} lowercase letters, digits, '-' or single '_'"
    )]
    Name,
    #[error("a stdio server needs a command")]
    Command,
    #[error("the URL must start with https://, or http:// for this device or the home network")]
    Url,
    #[error("setting names can't be empty or repeat")]
    SettingName,
}

impl McpServerDefinition {
    pub fn validate(&self) -> Result<(), InvalidServer> {
        valid_name(&self.name)?;
        let settings = match &self.transport {
            McpTransport::Stdio { command, env, .. } => {
                if command.trim().is_empty() {
                    return Err(InvalidServer::Command);
                }
                env
            }
            McpTransport::Http { url, headers } => {
                url_security(url).ok_or(InvalidServer::Url)?;
                headers
            }
        };
        let mut names: Vec<String> = settings.iter().map(|s| s.name.to_lowercase()).collect();
        names.sort();
        let before = names.len();
        names.dedup();
        if names.len() != before
            || names.iter().any(|n| {
                n.trim().is_empty() || n.contains([':', '=']) || n.contains(char::is_control)
            })
        {
            return Err(InvalidServer::SettingName);
        }
        Ok(())
    }

    /// Whether an HTTP server's traffic is unencrypted (plain HTTP on this
    /// device or the home network), for the "unencrypted" label.
    pub fn is_unencrypted(&self) -> bool {
        matches!(&self.transport, McpTransport::Http { url, .. }
            if url_security(url) == Some(UrlSecurity::PlainPrivate))
    }
}

fn valid_name(name: &str) -> Result<(), InvalidServer> {
    let ok = (1..=MAX_SERVER_NAME).contains(&name.len())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        && !name.contains("__")
        && !name.starts_with('_')
        && !name.ends_with('_');
    ok.then_some(()).ok_or(InvalidServer::Name)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UrlSecurity {
    Https,
    PlainPrivate,
}

/// `https://` anywhere; `http://` only for loopback and private-network
/// addresses. Names other than `localhost` count as public: a name can
/// resolve anywhere.
fn url_security(url: &str) -> Option<UrlSecurity> {
    if let Some(rest) = url.strip_prefix("https://") {
        return (!host(rest)?.is_empty()).then_some(UrlSecurity::Https);
    }
    let host = host(url.strip_prefix("http://")?)?;
    if host.eq_ignore_ascii_case("localhost") {
        return Some(UrlSecurity::PlainPrivate);
    }
    let ip: IpAddr = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse()
        .ok()?;
    is_private(ip).then_some(UrlSecurity::PlainPrivate)
}

/// Whether two valid server addresses lead to the same place: a key for one
/// may go to the other. Only the path may differ. It compares the text, so
/// what a parser could read in two ways counts as another place.
pub fn same_host(a: &str, b: &str) -> bool {
    let place = |url: &str| {
        let (scheme, rest) = url.split_once("://")?;
        let authority = rest.split(['/', '?', '#', '\\']).next()?;
        (!authority.is_empty()).then(|| format!("{scheme}://{authority}").to_ascii_lowercase())
    };
    place(a).is_some_and(|place_a| Some(place_a) == place(b))
}

/// The host of `rest` (a URL after its scheme), without port or path.
fn host(rest: &str) -> Option<&str> {
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.contains('@') {
        return None;
    }
    if let Some(end) = authority.find(']') {
        return Some(&authority[..=end]);
    }
    Some(authority.split(':').next().unwrap_or(authority))
}

/// Whether `ip` is this device or in a private network. Anything else,
/// reserved addresses included, counts as public.
pub fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local() || is_cgnat(v4),
        IpAddr::V6(v6) => v6.is_loopback() || is_unique_local(v6) || is_v6_link_local(v6),
    }
}

fn is_cgnat(v4: Ipv4Addr) -> bool {
    let [a, b, ..] = v4.octets();
    a == 100 && (64..128).contains(&b)
}

fn is_unique_local(v6: Ipv6Addr) -> bool {
    v6.segments()[0] & 0xfe00 == 0xfc00
}

fn is_v6_link_local(v6: Ipv6Addr) -> bool {
    v6.segments()[0] & 0xffc0 == 0xfe80
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Attack: an address that only looks like the old one must not get its
    /// key.
    #[test]
    fn only_the_path_may_change_under_a_key() {
        let old = "https://mcp.example.com/a";
        for same in [
            "https://mcp.example.com/b",
            "https://MCP.example.com",
            "https://mcp.example.com?x",
            "https://mcp.example.com\\@evil.example.net/a",
        ] {
            assert!(same_host(old, same), "{same}");
            let read = url::Url::parse(same).unwrap();
            assert_eq!(read.host_str(), Some("mcp.example.com"), "{same}");
        }
        for other in [
            "http://mcp.example.com/a",
            "https://mcp.example.com:8443/a",
            "https://mcp.example.com.evil.example.net/a",
            "https://mcp.example.com@evil.example.net/a",
            "https://mcp.example.com:x@evil.example.net/a",
            "https://user@mcp.example.com/a",
            "https://mcp.example.com\t.evil.example.net/a",
            "https://m\u{441}p.example.com/a",
            "https:///evil.example.net/a",
            "https:evil.example.net/a",
            "",
        ] {
            assert!(!same_host(old, other), "{other}");
        }
        assert!(!same_host("", ""));
    }

    fn http(url: &str) -> McpServerDefinition {
        McpServerDefinition {
            name: "tracker".into(),
            transport: McpTransport::Http {
                url: url.into(),
                headers: vec![],
            },
            runs_locally_only: false,
        }
    }

    #[test]
    fn names_stay_short_and_unambiguous() {
        for good in ["tracker", "a", "my-notes", "db_2", "x".repeat(24).as_str()] {
            assert_eq!(valid_name(good), Ok(()), "{good}");
        }
        for bad in [
            "",
            "Tracker",
            "my server",
            "a__b",
            "_a",
            "a_",
            "x".repeat(25).as_str(),
            "dé",
        ] {
            assert_eq!(valid_name(bad), Err(InvalidServer::Name), "{bad}");
        }
    }

    #[test]
    fn plain_http_only_on_this_device_or_the_home_network() {
        for ok in [
            "https://mcp.example.com/mcp",
            "http://localhost:8080/mcp",
            "http://127.0.0.1:9/mcp",
            "http://192.168.1.20/mcp",
            "http://10.0.0.5:3000",
            "http://172.16.0.1",
            "http://100.64.1.1/mcp",
            "http://[::1]:8080/mcp",
            "http://[fd00::1]/mcp",
        ] {
            assert_eq!(http(ok).validate(), Ok(()), "{ok}");
        }
        for bad in [
            "http://mcp.example.com/mcp",
            "http://8.8.8.8/mcp",
            "http://172.32.0.1",
            "http://user@127.0.0.1/mcp",
            "ftp://127.0.0.1",
            "https://",
            "mcp.example.com",
        ] {
            assert_eq!(http(bad).validate(), Err(InvalidServer::Url), "{bad}");
        }
        assert!(http("http://192.168.1.20/mcp").is_unencrypted());
        assert!(!http("https://mcp.example.com/mcp").is_unencrypted());
    }

    #[test]
    fn settings_need_distinct_names_and_secrets_carry_no_value() {
        let mut server = http("https://mcp.example.com");
        server.transport = McpTransport::Http {
            url: "https://mcp.example.com".into(),
            headers: vec![
                Setting {
                    name: "Authorization".into(),
                    value: SettingValue::Secret,
                },
                Setting {
                    name: "authorization".into(),
                    value: SettingValue::Plain("x".into()),
                },
            ],
        };
        assert_eq!(server.validate(), Err(InvalidServer::SettingName));
        let json = serde_json::to_value(SettingValue::Secret).unwrap_or_default();
        assert_eq!(json, serde_json::json!({ "kind": "secret" }));
    }
}
