//! The MCP servers a project's own `.mcp.json` lists (agents.md, "MCP
//! gateway"). The file is untrusted input: reading it only makes an offer.
//! What the user picks becomes ordinary proposals, each with its own card.

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::Path;

use aitvaras_model::ProjectId;
use aitvaras_store::proposals::{ChangeRequest, Field, RunsOn, Scope, Transport, check_server};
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
        (None | Some("stdio"), Some(command), None) => {
            if !std::iter::once(&command)
                .chain(&entry.args)
                .all(|text| harmless(text))
            {
                return None;
            }
            Transport::Stdio {
                command,
                args: entry.args,
                environment: fields(entry.env),
            }
        }
        (Some("http" | "streamable-http"), None, Some(url)) => {
            // Every value the file sets is a secret here, and those need
            // HTTPS.
            if !bare(&url) || !(entry.headers.is_empty() || url.starts_with("https://")) {
                return None;
            }
            Transport::Http {
                url,
                headers: fields(entry.headers),
            }
        }
        // Among them SSE, which the gateway doesn't speak.
        _ => return None,
    };
    check_server(&name, &mut transport).ok()?;
    let listed = Listed { name, transport };
    listed.definition_is_valid().then_some(listed)
}

/// An address without a place for a secret: no login, query or variable, and
/// no part that looks like a key.
fn bare(url: &str) -> bool {
    !url.contains(['@', '?', '#', '$']) && !url.split('/').any(random)
}

/// Whether a card and the database may hold this part of a command. A secret
/// has no fixed look, so everything that may carry one is refused, along with
/// what the user can't judge by reading: variables, which Aitvaras doesn't
/// fill in, and letters that look like others.
fn harmless(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let (flag, value) = lower.split_once('=').unwrap_or((&lower, ""));
    let names_a_secret = if flag.starts_with('-') {
        ["key", "token", "secret", "pass", "auth", "cred", "header", "cookie", "env"]
            .iter()
            .any(|word| flag.contains(word))
            // Short forms for a header, a password, a login or a variable.
            || (!flag.starts_with("--") && flag.contains(['h', 'p', 'u', 'e', 'k']))
            || flag == "--pat"
            || flag == "--user"
    } else {
        // `NAME=value`, as `docker -e` takes it.
        lower.contains('=')
    };
    text.is_ascii()
        && !names_a_secret
        && !lower.contains("bearer")
        && !text.contains(['$', '?'])
        && !text.contains(": ")
        && !value.contains('=')
        && !login(text)
        && !text.split(['/', '=', ':', ',', '@', ' ']).any(random)
}

/// `https://user:password@…`
fn login(text: &str) -> bool {
    text.split_once("://").is_some_and(|(_, rest)| {
        let host = rest.split(['/', '#']).next();
        host.is_some_and(|host| host.contains('@'))
    })
}

/// Long and with digits in between, as generated keys are.
fn random(part: &str) -> bool {
    let digits = part.chars().filter(char::is_ascii_digit).count();
    part.len() >= 16 && digits >= 2
}

/// The names only. What the file sets for them stays there: the user enters
/// it, so it only ever reaches the secret store. Telling secrets from other
/// values by their names would miss some.
fn fields(values: BTreeMap<String, Value>) -> Vec<Field> {
    let field = |name| Field {
        name,
        public_value: None,
    };
    values.into_keys().map(field).collect()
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
                      "env": {"REGION": "eu", "PGPASSWORD": "abc", "N": 3}},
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
        // No value is taken from the file, whatever its name.
        for (fields, names) in [
            (&environment[..], &["N", "PGPASSWORD", "REGION"][..]),
            (found[1].transport.fields(), &["Authorization", "X-Region"]),
        ] {
            assert!(fields.iter().all(|f| f.public_value.is_none()));
            let found: Vec<_> = fields.iter().map(|f| f.name.as_str()).collect();
            assert_eq!(found, names);
        }
        // Ordinary commands and addresses pass.
        let ordinary = json!({
            "a": {"command": "npx", "args": ["-y", "@example/server-files@2025.11.25", "."]},
            "b": {"command": "uvx", "args": ["example-mcp-server-v2", "--read-only", "--port=8080"]},
            "c": {"type": "http", "url": "http://localhost:3000/mcp"},
            "d": {"type": "http", "url": "https://mcp.example.com/v1/projects/website"},
        });
        assert_eq!(names(ordinary), ["a", "b", "c", "d"]);
    }

    /// The database keeps a proposal, also a rejected one.
    #[test]
    fn a_server_with_a_secret_in_plain_sight_is_left_out() {
        for args in [
            json!(["--header", "X: abc"]),
            json!(["-H", "abc"]),
            json!(["X-Example: abc"]),
            json!(["Bearer abc"]),
            json!(["--apiKey", "abc"]),
            json!(["--accessToken=abc"]),
            json!(["--token", "-abc"]),
            json!(["--api-key=abc"]),
            json!(["-pabc"]),
            json!(["-u", "user:abc"]),
            json!(["-e", "ANY=abc"]),
            json!(["ANY=abc"]),
            json!(["--url=https://mcp.example.com/?a=b"]),
            json!(["db://user:abc@db.example.com/x"]),
            json!(["ex_0a1b2c3d4e5f6a7b8c9d"]),
            json!(["${EXAMPLE}"]),
            json!(["$EXAMPLE"]),
        ] {
            let entry = json!({"a": {"command": "example-mcp", "args": args}});
            assert!(names(entry).is_empty(), "{args}");
        }
        for url in [
            "https://user:abc@mcp.example.com/",
            "https://mcp.example.com/?exampleApiKey=abc",
            "https://mcp.example.com/?abc",
            "https://mcp.example.com/#abc",
            "https://mcp.example.com/s/0a1b2c3d4e5f6a7b8c9d/mcp",
        ] {
            let entry = json!({"a": {"type": "http", "url": url}});
            assert!(names(entry).is_empty(), "{url}");
        }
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
                "lookalike": run(json!(["--registry=https://registry.ex\u{430}mple.com"])),
                "unsafe": {"type": "http", "url": "http://localhost:3000/mcp", "headers": {"X-Region": "eu"}},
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
