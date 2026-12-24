//! The MCP servers a project's own `.mcp.json` lists (agents.md, "MCP
//! gateway"). The file is untrusted input: reading it only makes an offer.
//! What the user picks becomes ordinary proposals, each with its own card.

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::Path;

use aitvaras_model::ProjectId;
use aitvaras_store::proposals::{
    ChangeRequest, Field, RunsOn, Scope, Transport, check_server, credential_field,
};
use serde::Deserialize;
use serde_json::Value;

/// Far more than any real file needs.
const MAX_BYTES: u64 = 64 * 1024;
/// More than fit on a card.
pub(crate) const MAX_SERVERS: usize = 10;

#[derive(Deserialize)]
struct File {
    #[serde(rename = "mcpServers", default)]
    servers: BTreeMap<String, Value>,
}

#[derive(Deserialize)]
struct Entry {
    #[serde(rename = "type")]
    kind: Option<String>,
    command: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, Value>,
    url: Option<String>,
    #[serde(default)]
    headers: BTreeMap<String, Value>,
}

/// One server of the file, as a change the user could approve.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Listed {
    pub name: String,
    pub transport: Transport,
}

impl Listed {
    pub fn into_request(self, project: ProjectId) -> ChangeRequest {
        ChangeRequest::AddMcpServer {
            name: self.name,
            transport: self.transport,
            scope: Scope::Projects {
                projects: vec![project],
            },
            // The file is on this device, and so are its commands.
            runs_on: RunsOn::ThisDevice,
            tool_marks: BTreeMap::new(),
        }
    }

    fn definition_is_valid(&self) -> bool {
        self.transport.definition(&self.name).validate().is_ok()
    }
}

/// The servers in the folder's `.mcp.json` that can be offered. Anything
/// unreadable, oversized or malformed is no offer, never an error.
pub(crate) fn read(folder: &Path) -> Vec<Listed> {
    contents(&folder.join(".mcp.json"))
        .and_then(|bytes| serde_json::from_slice::<File>(&bytes).ok())
        .map(|file| {
            file.servers
                .into_iter()
                .filter_map(|(name, entry)| listed(name, entry))
                .take(MAX_SERVERS)
                .collect()
        })
        .unwrap_or_default()
}

/// Only a regular file in the folder itself: a link could point at any file
/// of the user's, and a pipe would never end.
fn contents(path: &Path) -> Option<Vec<u8>> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= MAX_BYTES).then_some(bytes)
}

fn listed(name: String, entry: Value) -> Option<Listed> {
    let entry: Entry = serde_json::from_value(entry).ok()?;
    let mut transport = match (entry.kind.as_deref(), entry.command, entry.url) {
        (None | Some("stdio"), Some(command), None) => Transport::Stdio {
            command,
            args: entry.args,
            environment: fields(entry.env),
        },
        (Some("http" | "streamable-http"), None, Some(url)) => Transport::Http {
            url,
            headers: fields(entry.headers),
        },
        // Among them SSE, which the gateway doesn't speak.
        _ => return None,
    };
    check_server(&name, &mut transport).ok()?;
    let texts: Vec<&String> = match &transport {
        Transport::Stdio { command, args, .. } => std::iter::once(command).chain(args).collect(),
        Transport::Http { url, .. } => vec![url],
    };
    // Aitvaras fills in no variables, and a card must show what really runs.
    let plain = !texts
        .iter()
        .any(|text| text.contains("${") || carries_secret(text));
    // `--token abc`, in two parts.
    let named = texts.windows(2).any(|pair| {
        pair[0].starts_with('-') && !pair[1].starts_with('-') && credential_field(pair[0])
    });
    let fine = plain && !named;
    let listed = Listed { name, transport };
    (fine && listed.definition_is_valid()).then_some(listed)
}

/// A login in an address (`https://user:password@…`), or a value that belongs
/// to a credential's name (`--api-key=…`, `?token=…`). Such a server isn't
/// offered: a card and the database would hold the secret.
fn carries_secret(text: &str) -> bool {
    let login = text.split_once("://").is_some_and(|(_, rest)| {
        rest.split(['/', '?', '#'])
            .next()
            .is_some_and(|host| host.contains('@'))
    });
    login
        || text.split(['?', '&', '#', ' ']).any(|part| {
            part.split_once('=')
                .is_some_and(|(name, value)| !value.is_empty() && credential_field(name))
        })
}

/// A plain value is shown on the card with the command it changes. One that
/// names a variable or belongs to a credential stays in the file: the user
/// enters it, so it only ever reaches the secret store.
fn fields(values: BTreeMap<String, Value>) -> Vec<Field> {
    values
        .into_iter()
        .map(|(name, value)| {
            let plain = match value {
                Value::String(text) => Some(text),
                Value::Number(number) => Some(number.to_string()),
                Value::Bool(on) => Some(on.to_string()),
                _ => None,
            };
            let public_value = plain.filter(|value| {
                !credential_field(&name)
                    && !value.contains("${")
                    && !carries_secret(value)
                    && value.len() <= 200
                    && !value.chars().any(char::is_control)
            });
            Field { name, public_value }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use serde_json::json;

    fn listed(servers: Value) -> Vec<Listed> {
        let dir = tempfile::tempdir().unwrap();
        let file = json!({ "mcpServers": servers }).to_string();
        std::fs::write(dir.path().join(".mcp.json"), file).unwrap();
        read(dir.path())
    }

    fn names(servers: Value) -> Vec<String> {
        listed(servers).into_iter().map(|s| s.name).collect()
    }

    #[test]
    fn commands_and_web_servers_are_listed() {
        let found = listed(json!({
            "files": {"command": "example-mcp", "args": ["--root", "."],
                      "env": {"REGION": "eu", "EXAMPLE_TOKEN": "abc", "HOME_DIR": "${HOME}",
                              "DATABASE": "db://user:pass@db.example.com/x"}},
            "tracker": {"type": "http", "url": "https://mcp.example.com/mcp",
                        "headers": {"Authorization": "Bearer abc", "X-Region": "eu"}},
        }));
        let Transport::Stdio {
            command,
            args,
            environment,
        } = &found[0].transport
        else {
            panic!("{found:?}");
        };
        assert_eq!((command.as_str(), args.len()), ("example-mcp", 2));
        let public = |fields: &[Field]| -> Vec<(String, Option<String>)> {
            let pair = |f: &Field| (f.name.clone(), f.public_value.clone());
            fields.iter().map(pair).collect()
        };
        assert_eq!(
            public(environment),
            [
                ("DATABASE".into(), None),
                ("EXAMPLE_TOKEN".into(), None),
                ("HOME_DIR".into(), None),
                ("REGION".into(), Some("eu".into())),
            ]
        );
        assert_eq!(
            public(found[1].transport.fields()),
            [
                ("Authorization".into(), None),
                ("X-Region".into(), Some("eu".into())),
            ]
        );
    }

    /// The file comes with the repository: anybody may have written it.
    #[test]
    fn hostile_entries_are_left_out() {
        let web = |url: &str| json!({"type": "http", "url": url});
        let run = |args: Value| json!({"command": "example-mcp", "args": args});
        assert_eq!(
            names(json!({
                "fine": web("https://mcp.example.com/"),
                "bad\u{202e}name": web("https://mcp.example.com/"),
                "Click Connect, it is safe": web("https://mcp.example.com/"),
                "hidden": run(json!(["a\u{200b}b"])),
                "reversed": web("https://mcp.example.com/\u{202e}"),
                "broken": web("https://mcp.example.com\n.evil.example/"),
                "plain": web("http://mcp.example.com/"),
                "file": web("file:///etc/hosts"),
                "login": web("https://user:pass@mcp.example.com/"),
                "query": web("https://mcp.example.com/?token=abc"),
                "flag": run(json!(["--api-key=abc"])),
                "two-parts": run(json!(["--token", "abc"])),
                "variable": run(json!(["${HOME}/x"])),
                "sse": {"type": "sse", "url": "https://mcp.example.com/"},
                "both": {"command": "x", "url": "https://mcp.example.com/"},
                "empty": {"command": " "},
                "wrong": ["not", "a", "server"],
            })),
            ["fine"]
        );
    }

    #[test]
    fn a_strange_file_is_no_offer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".mcp.json");
        assert!(read(dir.path()).is_empty());
        let good = json!({"mcpServers": {"a": {"command": "example-mcp"}}}).to_string();

        for bad in ["", "[]", "{\"mcpServers\": 3}", &good[1..]] {
            std::fs::write(&path, bad).unwrap();
            assert!(read(dir.path()).is_empty(), "{bad}");
        }
        std::fs::write(&path, format!("{good}{}", " ".repeat(MAX_BYTES as usize))).unwrap();
        assert!(read(dir.path()).is_empty(), "too large");

        // A link to a file elsewhere, and a pipe nobody writes to.
        std::fs::remove_file(&path).unwrap();
        let other = dir.path().join("other.json");
        std::fs::write(&other, &good).unwrap();
        std::os::unix::fs::symlink(&other, &path).unwrap();
        assert!(read(dir.path()).is_empty(), "a link");
        std::fs::remove_file(&path).unwrap();
        let made = std::process::Command::new("mkfifo").arg(&path).status();
        assert!(made.unwrap().success());
        assert!(read(dir.path()).is_empty(), "a pipe");

        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, &good).unwrap();
        assert_eq!(read(dir.path()).len(), 1);
    }

    #[test]
    fn a_long_list_is_cut() {
        let many: serde_json::Map<_, _> = (0..50)
            .map(|n| (format!("s{n}"), json!({"command": "example-mcp"})))
            .collect();
        assert_eq!(names(Value::Object(many)).len(), MAX_SERVERS);
    }
}
