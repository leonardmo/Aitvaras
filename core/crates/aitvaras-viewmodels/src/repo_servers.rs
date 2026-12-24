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
        (None | Some("stdio"), Some(command), None) => {
            if !plain(&command) || !plain_args(&entry.args, &entry.env) {
                return None;
            }
            Transport::Stdio {
                command,
                args: entry.args,
                environment: fields(entry.env),
            }
        }
        (Some("http" | "streamable-http"), None, Some(url)) => {
            // Credentials need HTTPS. Any other header would be missing
            // without a word, since its value isn't taken either.
            let headers = entry.headers.is_empty()
                || (url.starts_with("https://")
                    && entry.headers.keys().all(|name| credential_field(name)));
            if !headers || !plain_address(&url) {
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

/// Words in the name of something secret. Harmless texts with one of them
/// ("keyboard") are refused too.
const SECRET_WORDS: [&str; 16] = [
    "key",
    "token",
    "secret",
    "pass",
    "pwd",
    "passwd",
    "auth",
    "cred",
    "login",
    "bearer",
    "cookie",
    "jwt",
    "dsn",
    "session",
    "signature",
    "private",
];

/// A card and the database show addresses and arguments in full, so a server
/// is offered only if all of them are plain. A secret has no fixed look: this
/// asks for a harmless shape instead of searching for bad ones. It leaves out
/// scripts, JSON, variables, header lines and letters that look like others.
fn plain(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    // `user:password@host`, with or without a scheme.
    let login = text
        .rsplit_once('@')
        .is_some_and(|(before, _)| before.contains(':'));
    text.chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_./:@=,+~".contains(c))
        && !SECRET_WORDS.iter().any(|word| lower.contains(word))
        && !login
        && !text.split(['/', ',', '=', '@', ':']).any(generated)
}

fn plain_args(args: &[String], env: &BTreeMap<String, Value>) -> bool {
    let mut before = "";
    args.iter().all(|arg| {
        let flag = std::mem::replace(&mut before, arg);
        // `docker run -e NAME` passes on a variable the file sets. Only the
        // name is in the argument.
        (matches!(flag, "-e" | "--env") && env.contains_key(arg) && !arg.contains('='))
            || (plain(arg) && !sets_something_unknown(arg))
    }) && !args
        .windows(2)
        .any(|pair| matches!(pair[0].as_str(), "-e" | "--env") && !env.contains_key(&pair[1]))
}

/// Arguments that often carry a login, a header or a variable, and
/// `NAME=value` without a flag. A pinned version (`name==1.2`) is fine.
fn sets_something_unknown(arg: &str) -> bool {
    let (name, value) = arg.split_once('=').unwrap_or((arg, ""));
    if let Some(name) = name.strip_prefix("--") {
        let refused = ["header", "user", "username", "pat", "pw", "env-file"];
        refused.contains(&name.to_ascii_lowercase().as_str()) || name == "env" && arg != "--env"
    } else if name.starts_with('-') {
        // `-p`, `-u`, `-t`, `-H`, `-k`, also with the value attached.
        arg != "-e"
            && name
                .to_ascii_lowercase()
                .contains(['h', 'p', 'u', 't', 'k', 'e'])
    } else {
        let version = value.strip_prefix('=').is_some_and(|version| {
            version.starts_with(|c: char| c.is_ascii_digit())
                && version.chars().all(|c| c.is_ascii_digit() || c == '.')
        });
        arg.contains('=') && !version
    }
}

/// The host can have a port and digits; the path has to be plain. No login,
/// query or fragment.
fn plain_address(url: &str) -> bool {
    let Some((_, rest)) = url.split_once("://") else {
        return false;
    };
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    !host.contains(['@', '?', '#', '$'])
        && !host.split(['.', ':']).any(generated)
        && plain(path)
        && !path.contains(['=', '@'])
}

/// Whether a part looks like a generated key: a long run of letters with
/// digits or changing case, or several short mixed ones, as in a UUID.
fn generated(part: &str) -> bool {
    let mixed = |run: &str| {
        let has = |test: fn(&char) -> bool| run.chars().any(|c| test(&c));
        let letters = has(char::is_ascii_alphabetic);
        (letters && has(char::is_ascii_digit), {
            // Not the first letter: "Documents" is a word.
            let rest = run.get(1..).unwrap_or("");
            has(char::is_ascii_lowercase) && rest.chars().any(|c| c.is_ascii_uppercase())
        })
    };
    let runs: Vec<&str> = part.split(|c: char| !c.is_ascii_alphanumeric()).collect();
    let long = runs.iter().any(|run| {
        let (digits, cases) = mixed(run);
        let number = run.chars().all(|c| c.is_ascii_digit());
        run.len() >= 12 && (digits || cases || number)
    });
    long || runs.iter().filter(|run| mixed(run).0).count() >= 3
}

/// The names only. What the file sets for them stays there: the user enters
/// it, so it only ever reaches the secret store. Telling secrets from other
/// values by their names would miss some.
fn fields(values: BTreeMap<String, Value>) -> Vec<Field> {
    let field = |(name, value)| Field {
        name,
        // Nothing to enter, and nothing to hide.
        public_value: (value == "").then(String::new),
    };
    values.into_iter().map(field).collect()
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
                      "env": {"REGION": "eu", "PGPASSWORD": "abc", "N": 3, "EXTRA": ""}},
            "tracker": {"type": "http", "url": "https://mcp.example.com/mcp",
                        "headers": {"Authorization": "Bearer abc", "X-Api-Key": "abc"}},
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
            (
                &environment[..],
                &["EXTRA", "N", "PGPASSWORD", "REGION"][..],
            ),
            (found[1].transport.fields(), &["Authorization", "X-Api-Key"]),
        ] {
            assert!(
                fields
                    .iter()
                    .all(|f| f.public_value.is_none() == (f.name != "EXTRA"))
            );
            let found: Vec<_> = fields.iter().map(|f| f.name.as_str()).collect();
            assert_eq!(found, names);
        }
        // Ordinary commands and addresses pass.
        for args in [
            json!(["-y", "@example/server-files@2025.11.25", "."]),
            json!(["example-mcp-server-v2", "--read-only", "--port=8080"]),
            json!(["example-mcp-server==1.2.3"]),
            json!([
                "/srv/2025-website-2026",
                "--url",
                "http://localhost:3000/v1"
            ]),
            json!([
                "run",
                "-i",
                "--rm",
                "-e",
                "EXAMPLE_TOKEN",
                "example/mcp:1.2"
            ]),
        ] {
            let env = json!({"EXAMPLE_TOKEN": "abc"});
            let entry = json!({"a": {"command": "example-mcp", "args": args, "env": env}});
            assert_eq!(names(entry), ["a"], "{args}");
        }
        for url in [
            "http://localhost:3000/mcp",
            "http://192.168.1.10:8080/mcp",
            "https://mcp.example.com:8443/mcp",
            "https://mcp2.eu1.example.com/v1/projects/website",
        ] {
            let entry = json!({"a": {"type": "http", "url": url}});
            assert_eq!(names(entry), ["a"], "{url}");
        }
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
            json!(["-c", "example-mcp --password hunter2"]),
            json!(["--config", "{\"dbPassword\":\"hunter2\"}"]),
            json!(["--pwd", "hunter2"]),
            json!(["--pw=hunter2"]),
            json!(["--login", "admin:hunter2"]),
            json!(["--jwt", "hunter2"]),
            json!(["-t", "hunter2"]),
            json!(["--env", "hunter2"]),
            json!(["-e", "hunter2"]),
            json!(["--env=hunter2"]),
            json!(["root:hunter2@tcp(localhost:3306)/app"]),
            json!(["root:hunter2@localhost/app"]),
            json!(["db://user:pa/ss@db.example.com/x"]),
            json!(["AbcdEfghIjklMnopQrst"]),
            json!(["0a1b2c3d-1a2b-3c4d-5e6f-7a8b9c0d1e2f"]),
            json!(["AB12C-DE34F-GH56I"]),
        ] {
            let entry = json!({"a": {"command": "example-mcp", "args": args}});
            assert!(names(entry).is_empty(), "{args}");
        }
        let command = json!({"a": {"command": "/opt/token/hunter2"}});
        assert!(names(command).is_empty());
        for url in [
            "https://user:abc@mcp.example.com/",
            "https://mcp.example.com/?exampleApiKey=abc",
            "https://mcp.example.com/?abc",
            "https://mcp.example.com/#abc",
            "https://mcp.example.com/s/0a1b2c3d4e5f6a7b8c9d/mcp",
            "https://0a1b2c3d4e5f6a7b8c9d.example.com/mcp",
            "https://mcp.example.com/token/hunter2",
            "https://mcp.example.com/x=hunter2/mcp",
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
                "unsafe": {"type": "http", "url": "http://localhost:3000/mcp", "headers": {"X-Api-Key": "abc"}},
                "setting": {"type": "http", "url": "https://mcp.example.com/", "headers": {"X-Example-Readonly": "true"}},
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
