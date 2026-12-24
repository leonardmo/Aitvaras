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

/// Flags whose value may be shown and stored. A list of the bad ones would
/// never be complete, so a server with any other flag and value is left out.
const VALUE_FLAGS: [&str; 34] = [
    "-m",
    "--base-url",
    "--config",
    "--config-file",
    "--dir",
    "--directory",
    "--endpoint",
    "--file",
    "--folder",
    "--format",
    "--from",
    "--host",
    "--language",
    "--log-level",
    "--mode",
    "--module",
    "--name",
    "--network",
    "--output",
    "--package",
    "--path",
    "--port",
    "--project",
    "--python",
    "--region",
    "--root",
    "--server",
    "--timeout",
    "--transport",
    "--url",
    "--version",
    "--with",
    "--workdir",
    "--workspace",
];
/// Flags without a value: what follows them stands on its own.
const SWITCHES: [&str; 17] = [
    "-i",
    "-q",
    "-y",
    "--",
    "--debug",
    "--headless",
    "--init",
    "--interactive",
    "--isolated",
    "--no-cache",
    "--offline",
    "--quiet",
    "--read-only",
    "--readonly",
    "--rm",
    "--stdio",
    "--yes",
];
/// Parts of a name that mean something secret. Harmless texts with one of
/// them ("keyboard") are refused too.
const SECRET_PARTS: [&str; 14] = [
    "key",
    "token",
    "secret",
    "pass",
    "pwd",
    "auth",
    "cred",
    "login",
    "bearer",
    "cookie",
    "jwt",
    "dsn",
    "signature",
    "private",
];
/// The same, too short to look for inside other words.
const SECRET_WORDS: [&str; 5] = ["pw", "pat", "pin", "psk", "otp"];

fn names_a_secret(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    // `dbPw` is two words.
    let mut words = String::new();
    for c in text.chars() {
        if c.is_ascii_uppercase() {
            words.push(' ');
        }
        words.push(c.to_ascii_lowercase());
    }
    let word = |text: &str| {
        text.split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| SECRET_WORDS.contains(&word))
    };
    SECRET_PARTS.iter().any(|part| lower.contains(part)) || word(&lower) || word(&words)
}

/// A card and the database hold the arguments in full, so a server is offered
/// only if each one is a known flag or a plain value.
fn plain_args(args: &[String], env: &BTreeMap<String, Value>) -> bool {
    let mut args = args.iter().map(String::as_str).peekable();
    while let Some(arg) = args.next() {
        let fine = if matches!(arg, "-e" | "--env") {
            // `docker run -e NAME` passes on a variable the file sets. Only
            // the name is in the argument.
            args.next()
                .is_some_and(|name| env.contains_key(name) && !name.contains('='))
        } else if let Some((flag, value)) = arg.split_once('=').filter(|_| arg.starts_with('-')) {
            VALUE_FLAGS.contains(&flag) && plain(value)
        } else if arg.starts_with("--") && args.peek().is_none_or(|next| next.starts_with('-')) {
            // Alone it can only be a switch.
            arg.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                && !names_a_secret(arg)
                && !generated(arg)
        } else if arg.starts_with('-') {
            SWITCHES.contains(&arg) || VALUE_FLAGS.contains(&arg)
        } else {
            plain(arg)
        };
        if !fine {
            return false;
        }
    }
    true
}

/// A path, a word, a package or image with its version, or a web address.
/// Anything else, such as a script, JSON, a variable, a header line, a login
/// or letters that look like others, could hold a secret or mislead.
fn plain(text: &str) -> bool {
    let (address, version) = split_version(text);
    match address.split_once("://") {
        Some(_) => {
            // `http://name:1234@5` isn't a version.
            let versioned = !version || address.matches('/').count() > 2;
            versioned && plain_address(address.strip_prefix("git+").unwrap_or(address))
        }
        // An image's `name:1.2`; `name:1234` could be a login.
        None => match address.split_once(':') {
            Some((name, tag)) => {
                !version
                    && plain_path(name)
                    && (tag == "latest" || (tag.contains('.') && is_version(tag)))
            }
            // `@example/server@1.2`, but not `name/1234@5`.
            None => match address.strip_prefix('@') {
                Some(package) => plain_path(package),
                None => !(version && address.contains('/')) && plain_path(address),
            },
        },
    }
}

/// Without `@1.2` or `==1.2` at the end, and whether there was one.
fn split_version(text: &str) -> (&str, bool) {
    text.rsplit_once("==")
        .or_else(|| text.rsplit_once('@'))
        .filter(|(name, version)| !name.is_empty() && is_version(version))
        .map_or((text, false), |(name, _)| (name, true))
}

/// Not four numbers, as in a host's address.
fn is_version(text: &str) -> bool {
    let numbers = text.strip_prefix('v').unwrap_or(text);
    text == "latest"
        || (numbers.starts_with(|c: char| c.is_ascii_digit())
            && numbers.chars().all(|c| c.is_ascii_digit() || c == '.')
            && numbers.matches('.').count() < 3)
}

fn plain_path(path: &str) -> bool {
    path.chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_./+~".contains(c))
        && !names_a_secret(path)
        && !path.split('/').any(generated)
}

/// `https://host:port/path`: no login, query or fragment.
fn plain_address(url: &str) -> bool {
    let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    else {
        return false;
    };
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let (host, port) = host.split_once(':').unwrap_or((host, ""));
    host.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
        && port.chars().all(|c| c.is_ascii_digit())
        && !names_a_secret(host)
        && !host.split('.').any(generated)
        && plain_path(path)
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
    let field = |(name, value): (String, Value)| Field {
        // An empty one that isn't a secret needs no value from the user.
        public_value: (value == "" && !names_a_secret(&name)).then(String::new),
        name,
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
                      "env": {"REGION": "eu", "PGPASSWORD": "", "EXAMPLE_API_KEY": "", "N": 3, "EXTRA": ""}},
            "tracker": {"type": "http", "url": "https://mcp.example.com/mcp",
                        "headers": {"Authorization": "Bearer abc", "X-Api-Key": ""}},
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
                &["EXAMPLE_API_KEY", "EXTRA", "N", "PGPASSWORD", "REGION"][..],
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
                "--from",
                "git+https://git.example.com/example/repo@v1",
                "example-mcp"
            ]),
            json!([
                "-m",
                "example_mcp",
                "--root",
                "~/Documents",
                "--allow-writes"
            ]),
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
            json!(["--db-pw", "hunter2"]),
            json!(["--dbPw=hunter2"]),
            json!(["--github-pat", "hunter2"]),
            json!(["--pin", "1234"]),
            json!(["--anything", "hunter2"]),
            json!(["--token-hunter2"]),
            json!(["--0a1b2c3d4e5f6a7b8c9d"]),
            json!(["db://db.example.com/x"]),
            json!(["--headers", "X-Example:hunter2"]),
            json!(["dbPw/hunter2"]),
            json!(["--connect", "scott/hunter2@db.example.com:1521/app"]),
            json!(["scott/hunter2@localhost:1521/app"]),
            json!(["scott/1234@5"]),
            json!(["1234@10.0.0.1"]),
            json!(["http://admin:1234@5"]),
            json!(["http://admin:1234@10.0.0.1/"]),
            json!(["person@example.org:hunter2"]),
            json!(["admin:hunter2"]),
            json!(["admin:1234"]),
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
            "https://mcp.example.com\\token\\hunter2",
            "https://token-hunter2.example.com/mcp",
            "https:/mcp.example.com/?apiKey=hunter2&n=http://x.example/",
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
                "lookalike": run(json!(["--url=https://registry.ex\u{430}mple.com"])),
                "lookalike-host": web("https://ex\u{430}mple.com/"),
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
