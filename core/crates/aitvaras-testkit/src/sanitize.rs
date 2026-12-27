//! Make a recording safe to publish.
//!
//! The recording profile already keeps private data out (its own CLI homes
//! with no MCP servers, plugins or instructions; a throwaway project). This
//! is the second line: it replaces paths, identities and native IDs, and
//! the privacy check runs after it.

use std::collections::HashMap;

use serde_json::{Map, Value};

use crate::fixture::Entry;
use crate::scenario::{INPUT_PREFIX, PROJECT};

/// Replacements for one recording.
#[derive(Debug, Default)]
pub struct Sanitizer {
    /// Literal strings and what replaces them, longest first.
    literals: Vec<(String, String)>,
    ids: HashMap<String, String>,
}

/// Object keys whose values are a CLI's own opaque IDs in a format the
/// pattern scan doesn't know (Claude Code's background-task `run_id`):
/// each distinct value becomes a synthetic one, so links between frames
/// survive.
const OPAQUE_ID_KEYS: &[(&str, &str)] = &[("run_id", "run_")];

/// Object keys whose values identify a person or an account.
const IDENTITY_KEYS: &[(&str, &str)] = &[
    ("email", "person@example.org"),
    ("organization", "Example Org"),
    ("organizationName", "Example Org"),
    ("organization_name", "Example Org"),
    ("workspaceName", "Example Workspace"),
    ("userId", "user-example"),
    ("user_id", "user-example"),
    ("accountId", "account-example"),
    ("account_id", "account-example"),
    ("account_uuid", "account-example"),
    ("chatgptAccountId", "account-example"),
    ("organization_uuid", "org-example"),
    ("subscriptionType", "subscription"),
    ("subscription_type", "subscription"),
    ("rate_limit_tier", "subscription"),
    ("planType", "subscription"),
    ("plan_type", "subscription"),
];

impl Sanitizer {
    /// `project` is the real temporary project folder, `home` the user's
    /// home, `user` the login name, `host` the machine name.
    pub fn new(project: &str, home: &str, user: &str, host: &str) -> Self {
        let mut literals = Vec::new();
        for path in [project.to_owned(), format!("/private{project}")] {
            // Claude names its per-project folders after the path with `-`
            // for `/`.
            literals.push((path.replace('/', "-"), PROJECT.replace('/', "-")));
            literals.push((path, PROJECT.to_owned()));
        }
        if !home.is_empty() {
            literals.push((home.to_owned(), "/home/user".to_owned()));
            // The folder holding home folders, wherever it appears alone.
            if let Some(parent) = std::path::Path::new(home)
                .parent()
                .filter(|parent| parent.as_os_str().len() > 1)
            {
                literals.push((format!("{}/", parent.display()), "/home/".to_owned()));
            }
        }
        if !host.is_empty() {
            literals.push((host.to_owned(), "host".to_owned()));
        }
        if user.len() >= 3 {
            literals.push((user.to_owned(), "user".to_owned()));
        }
        literals.sort_by_key(|(from, _)| std::cmp::Reverse(from.len()));
        Self {
            literals,
            ids: HashMap::new(),
        }
    }

    /// Hides where the CLI itself is: one that was unpacked for a recording
    /// names its folder.
    #[must_use]
    pub fn with_program(mut self, program: &std::path::Path) -> Self {
        let real = std::fs::canonicalize(program);
        for path in [Some(program), real.as_deref().ok()].into_iter().flatten() {
            if let Some(folder) = path.parent().filter(|f| f.as_os_str().len() > 1) {
                self.literals
                    .push((folder.display().to_string(), "/opt/agent".to_owned()));
            }
        }
        self.literals
            .sort_by_key(|(from, _)| std::cmp::Reverse(from.len()));
        self
    }

    pub fn value(&mut self, value: &Value) -> Value {
        match value {
            Value::String(text) => Value::String(self.text(text)),
            Value::Array(items) => {
                Value::Array(items.iter().map(|item| self.value(item)).collect())
            }
            Value::Object(map) => {
                let mut out = Map::new();
                for (key, item) in map {
                    if key == "signature"
                        && matches!(
                            map.get("type").and_then(Value::as_str),
                            Some("thinking" | "signature_delta")
                        )
                        && let Some(signature) =
                            item.as_str().filter(|signature| !signature.is_empty())
                    {
                        out.insert(
                            key.clone(),
                            Value::String(self.synthetic(signature, Some("signature_"))),
                        );
                        continue;
                    }
                    let clean_key =
                        if native_id_at(key, None).is_some_and(|(_, len)| len == key.len()) {
                            self.replace_ids(key)
                        } else {
                            key.clone()
                        };
                    let opaque = OPAQUE_ID_KEYS
                        .iter()
                        .find(|(id_key, _)| id_key == key)
                        .and_then(|(_, prefix)| Some((prefix, item.as_str()?)));
                    if let Some((prefix, id)) = opaque {
                        out.insert(key.clone(), Value::String(self.synthetic(id, Some(prefix))));
                        continue;
                    }
                    let replaced = IDENTITY_KEYS
                        .iter()
                        .find(|(identity, _)| identity == key)
                        .filter(|_| !item.is_null())
                        .map(|(_, placeholder)| Value::String((*placeholder).to_owned()));
                    out.insert(clean_key, replaced.unwrap_or_else(|| self.value(item)));
                }
                Value::Object(out)
            }
            other => other.clone(),
        }
    }

    pub fn text(&mut self, text: &str) -> String {
        let mut out = text.to_owned();
        for (from, to) in &self.literals {
            out = out.replace(from.as_str(), to);
        }
        out = replace_temp_folders(&out);
        out = replace_launch_folders(&out);
        out = replace_ports(&out);
        out = replace_emails(&out);
        out = replace_trailer(&out);
        out = replace_cookies(&out);
        self.replace_ids(&out)
    }

    /// A whole recording. Streamed text (Claude's `content_block_delta`,
    /// Codex's `…Delta` notifications) is first sanitized per stream: a
    /// path can be split anywhere between two chunks, so the chunks are
    /// joined, the literals replaced, and the text cut back at the old
    /// chunk boundaries (one inside a replaced path moves to its end).
    pub fn entries(&mut self, entries: &[Entry]) -> Vec<Entry> {
        let mut frames: Vec<Value> = entries
            .iter()
            .map(|entry| match entry {
                Entry::Send(frame) | Entry::Recv(frame) => frame.clone(),
            })
            .collect();
        let mut streams: Vec<(String, Vec<(usize, String)>)> = Vec::new();
        for (index, entry) in entries.iter().enumerate() {
            let Entry::Recv(frame) = entry else { continue };
            let Some((key, pointer)) = stream_chunk(frame) else {
                continue;
            };
            match streams.iter_mut().find(|(k, _)| *k == key) {
                Some((_, chunks)) => chunks.push((index, pointer)),
                None => streams.push((key, vec![(index, pointer)])),
            }
        }
        for (_, chunks) in streams {
            let texts: Vec<String> = chunks
                .iter()
                .map(|(index, pointer)| {
                    frames[*index]
                        .pointer(pointer)
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned()
                })
                .collect();
            for ((index, pointer), text) in chunks.iter().zip(self.replace_across(&texts)) {
                if let Some(slot) = frames[*index].pointer_mut(pointer) {
                    *slot = Value::String(text);
                }
            }
        }
        entries
            .iter()
            .zip(frames)
            .map(|(entry, frame)| match entry {
                Entry::Send(_) => Entry::Send(self.value(&frame)),
                Entry::Recv(_) => Entry::Recv(self.value(&frame)),
            })
            .collect()
    }

    /// The literals replaced across chunk boundaries; as many chunks back.
    fn replace_across(&self, chunks: &[String]) -> Vec<String> {
        let joined: String = chunks.concat();
        let mut cuts = Vec::with_capacity(chunks.len());
        let mut end = 0;
        for chunk in chunks {
            end += chunk.len();
            cuts.push(end);
        }
        let mut out = String::with_capacity(joined.len());
        // Where each cut lands in `out`.
        let mut mapped = Vec::with_capacity(cuts.len());
        let mut next_cut = 0;
        let mut pos = 0;
        while pos < joined.len() {
            while next_cut < cuts.len() && cuts[next_cut] <= pos {
                mapped.push(out.len());
                next_cut += 1;
            }
            let found = self
                .literals
                .iter()
                .find(|(from, _)| !from.is_empty() && joined[pos..].starts_with(from.as_str()));
            match found {
                Some((from, to)) => {
                    out.push_str(to);
                    pos += from.len();
                    // A cut inside the match goes to the replacement's end.
                    while next_cut < cuts.len() && cuts[next_cut] < pos {
                        mapped.push(out.len());
                        next_cut += 1;
                    }
                }
                None => {
                    let c = joined[pos..].chars().next().unwrap_or_default();
                    out.push(c);
                    pos += c.len_utf8().max(1);
                }
            }
        }
        while mapped.len() < cuts.len() {
            mapped.push(out.len());
        }
        let mut pieces = Vec::with_capacity(chunks.len());
        let mut start = 0;
        for end in mapped {
            pieces.push(out[start..end].to_owned());
            start = end;
        }
        pieces
    }

    /// UUIDs and native IDs (`toolu_…`, `msg_…`, `req_…`, `call_…`) become
    /// stable synthetic values. Scenario input IDs are kept.
    fn replace_ids(&mut self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while !rest.is_empty() {
            if let Some(len) = uuid_at(rest) {
                let id = &rest[..len];
                if id.starts_with(INPUT_PREFIX) {
                    out.push_str(id);
                } else {
                    out.push_str(&self.synthetic(id, None));
                }
                rest = &rest[len..];
                continue;
            }
            if let Some((prefix, len)) = native_id_at(rest, out.chars().last()) {
                let id = &rest[..len];
                out.push_str(&self.synthetic(id, Some(prefix)));
                rest = &rest[len..];
                continue;
            }
            let Some(c) = rest.chars().next() else { break };
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
        out
    }

    fn synthetic(&mut self, id: &str, prefix: Option<&str>) -> String {
        let next = self.ids.len() + 1;
        self.ids
            .entry(id.to_owned())
            .or_insert_with(|| match prefix {
                None => format!("00000000-0000-4000-8000-{next:012}"),
                Some(prefix) => format!("{prefix}{next:024}"),
            })
            .clone()
    }
}

fn uuid_at(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    if bytes.len() < 36 {
        return None;
    }
    let ok = bytes[..36].iter().enumerate().all(|(i, b)| match i {
        8 | 13 | 18 | 23 => *b == b'-',
        _ => b.is_ascii_hexdigit(),
    });
    let boundary = bytes.get(36).is_none_or(|b| !b.is_ascii_alphanumeric());
    (ok && boundary).then_some(36)
}

const NATIVE_PREFIXES: &[&str] = &[
    "toolu_",
    "msg_",
    "req_",
    "call_",
    "srvtoolu_",
    "rs_",
    "resp_",
];

fn native_id_at(text: &str, previous: Option<char>) -> Option<(&'static str, usize)> {
    if previous.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    let prefix = NATIVE_PREFIXES
        .iter()
        .find(|prefix| text.starts_with(**prefix))?;
    // Native IDs are long and alphanumeric (`toolu_01AbC…`); names such as
    // `msg_queue_v1` stay.
    let rest = &text[prefix.len()..];
    let body = rest.bytes().take_while(u8::is_ascii_alphanumeric).count();
    let next = rest.as_bytes().get(body);
    (body >= 16 && next.is_none_or(|b| *b != b'_')).then_some((prefix, prefix.len() + body))
}

/// Where a frame carries one chunk of streamed text: a key naming its
/// stream, and the JSON pointer to the text.
fn stream_chunk(frame: &Value) -> Option<(String, String)> {
    if frame["type"] == "stream_event" && frame["event"]["type"] == "content_block_delta" {
        let delta = &frame["event"]["delta"];
        let field = ["text", "partial_json", "thinking"]
            .into_iter()
            .find(|f| delta[*f].is_string())?;
        let key = format!("claude/{}/{field}", frame["event"]["index"]);
        return Some((key, format!("/event/delta/{field}")));
    }
    let method = frame["method"].as_str()?;
    if (method.ends_with("Delta") || method.ends_with("/delta"))
        && frame["params"]["delta"].is_string()
    {
        let item = frame["params"]["itemId"].as_str().unwrap_or_default();
        return Some((format!("codex/{method}/{item}"), "/params/delta".to_owned()));
    }
    None
}

/// Cookies a recorded command printed (`curl -I`) carry live session
/// values; their values and request ids are replaced.
fn replace_cookies(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let lower = line.to_ascii_lowercase();
        let header = [
            "set-cookie:",
            "cookie:",
            "x-github-request-id:",
            "x-request-id:",
        ]
        .into_iter()
        .find(|h| lower.trim_start().starts_with(h));
        match header {
            Some(h) => {
                let indent = line.len() - line.trim_start().len();
                let ending = if line.ends_with('\r') { "\r" } else { "" };
                out.push_str(&line[..indent + h.len()]);
                out.push_str(" redacted");
                out.push_str(ending);
            }
            None => out.push_str(line),
        }
    }
    out
}

/// A CLI's own instructions can quote a commit attribution trailer (Claude
/// Code's, in a compaction summary). Its key is replaced, matched in any
/// case, so no recording carries one.
fn replace_trailer(text: &str) -> String {
    const KEY: &str = "co-authored-by";
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut rest = 0;
    for (at, _) in lower.match_indices(KEY) {
        out.push_str(&text[rest..at]);
        out.push_str("Attribution");
        rest = at + KEY.len();
    }
    out.push_str(&text[rest..]);
    out
}

/// macOS gives each account its own temp folder
/// (`/var/folders/<xx>/<id>/T`), whose name identifies the account.
fn replace_temp_folders(text: &str) -> String {
    const START: &str = "/var/folders/";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(START) {
        let before = &rest[..at];
        out.push_str(before.strip_suffix("/private").unwrap_or(before));
        out.push_str("/tmp");
        rest = &rest[at + START.len()..];
        // `<xx>/<id>/T`, as far as it is there.
        for part in 0..3 {
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || "_-+.".contains(c)))
                .unwrap_or(rest.len());
            rest = &rest[end..];
            match rest.strip_prefix('/') {
                Some(after) if part < 2 => rest = after,
                _ => break,
            }
        }
    }
    out.push_str(rest);
    out
}

/// The random or numbered end of a folder made for one recording or launch.
fn replace_launch_folders(text: &str) -> String {
    let mut out = text.to_owned();
    for name in ["aitvaras-rec", "aitvaras-agent"] {
        let start = format!("/{name}-");
        let mut parts = out.split(start.as_str());
        let mut clean = parts.next().unwrap_or_default().to_owned();
        for part in parts {
            clean.push('/');
            clean.push_str(name);
            clean.push_str(
                part.trim_start_matches(|c: char| {
                    c.is_ascii_alphanumeric() || c == '_' || c == '-'
                }),
            );
        }
        out = clean;
    }
    out
}

/// The port a local server had during the recording.
fn replace_ports(text: &str) -> String {
    const START: &str = "127.0.0.1:";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(START) {
        let (before, after) = rest.split_at(at + START.len());
        out.push_str(before);
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        out.push_str(if digits > 0 { "8080" } else { "" });
        rest = &after[digits..];
    }
    out.push_str(rest);
    out
}

fn replace_emails(text: &str) -> String {
    if !text.contains('@') {
        return text.to_owned();
    }
    let local = |c: char| c.is_ascii_alphanumeric() || "._%+-".contains(c);
    let domain = |c: char| c.is_ascii_alphanumeric() || ".-".contains(c);
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('@') {
        let start = rest[..at]
            .char_indices()
            .rev()
            .take_while(|(_, c)| local(*c))
            .last()
            .map_or(at, |(i, _)| i);
        let end = rest[at + 1..]
            .char_indices()
            .take_while(|(_, c)| domain(*c))
            .last()
            .map_or(at + 1, |(i, c)| at + 1 + i + c.len_utf8());
        let host = rest[at + 1..end].trim_end_matches('.');
        if start < at && host.contains('.') && !host.starts_with('.') {
            out.push_str(&rest[..start]);
            out.push_str("person@example.org");
            rest = &rest[at + 1 + host.len()..];
        } else {
            out.push_str(&rest[..=at]);
            rest = &rest[at + 1..];
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn native_id_keys_and_thinking_signatures_are_sanitized() {
        let id = "toolu_exampletoolidentifier";
        let signature = "opaque-example-signature";
        let sanitized = Sanitizer::default().value(&json!({
            "tool_use_id": id,
            "wire_tool_inputs": { (id): {} },
            "blocks": [
                {"type": "thinking", "signature": signature},
                {"type": "signature_delta", "signature": signature}
            ]
        }));
        let mapped = sanitized["tool_use_id"].as_str().unwrap();
        assert_ne!(mapped, id);
        assert!(sanitized["wire_tool_inputs"].get(mapped).is_some());
        assert_ne!(sanitized["blocks"][0]["signature"], signature);
        assert_eq!(
            sanitized["blocks"][0]["signature"],
            sanitized["blocks"][1]["signature"]
        );
    }

    #[test]
    fn opaque_run_ids_become_synthetic_and_stay_linked() {
        let mut s = Sanitizer::new("/tmp/p", "/home/user", "user", "h");
        let first = s.value(&serde_json::json!({ "run_id": "0abcdefgh-12345678", "n": 1 }));
        let again = s.value(&serde_json::json!({ "run_id": "0abcdefgh-12345678" }));
        let other = s.value(&serde_json::json!({ "run_id": "9zzzzzzzz-87654321" }));
        assert!(!first.to_string().contains("0abcdefgh"));
        assert!(first["run_id"].as_str().unwrap().starts_with("run_"));
        assert_eq!(first["run_id"], again["run_id"]);
        assert_ne!(first["run_id"], other["run_id"]);
    }

    #[test]
    fn trailers_and_cookies_are_replaced() {
        let mut s = Sanitizer::new(
            "/tmp/aitvaras-rec-1",
            "/var/homes/someone",
            "someone",
            "box-7",
        );
        assert_eq!(
            s.text("{\"file_path\": \"/var/homes/"),
            "{\"file_path\": \"/home/"
        );
        let trailer = format!(
            "end with: `{}: Model <x>`",
            "CO-AUTHORED-BY".to_ascii_lowercase()
        );
        assert_eq!(s.text(&trailer), "end with: `Attribution: Model <x>`");
        assert_eq!(
            s.text("HTTP/2 200\r\nset-cookie: _sess=abc; path=/\r\nx-github-request-id: 9F:1\r\nvary: X"),
            "HTTP/2 200\r\nset-cookie: redacted\r\nx-github-request-id: redacted\r\nvary: X"
        );
    }

    fn delta(index: u64, text: &str) -> Entry {
        Entry::Recv(json!({
            "type": "stream_event",
            "event": { "type": "content_block_delta", "index": index, "delta": { "type": "text_delta", "text": text } }
        }))
    }

    fn texts(entries: &[Entry]) -> Vec<String> {
        entries
            .iter()
            .filter_map(|e| match e {
                Entry::Recv(f) => f
                    .pointer("/event/delta/text")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                Entry::Send(_) => None,
            })
            .collect()
    }

    /// A path split anywhere across chunks of one stream is replaced, and
    /// other streams and frames in between don't break it.
    #[test]
    fn paths_split_across_stream_chunks_are_replaced() {
        let mut s = Sanitizer::new(
            "/tmp/aitvaras-rec-1",
            "/var/homes/someone",
            "someone",
            "box-7",
        );
        let entries = vec![
            delta(0, "wrote `/private/t"),
            delta(1, "other stream"),
            Entry::Recv(json!({ "type": "system", "note": "between" })),
            delta(0, "mp/aitvaras-re"),
            delta(0, "c-1/hello.txt` and /var/hom"),
            delta(0, "es/some"),
            delta(0, "one/.claude"),
            Entry::Recv(json!({
                "method": "item/agentMessage/delta",
                "params": { "itemId": "i1", "delta": "see /var/homes/so" }
            })),
            Entry::Recv(json!({
                "method": "item/agentMessage/delta",
                "params": { "itemId": "i1", "delta": "meone/x" }
            })),
        ];
        let out = s.entries(&entries);
        let parts = texts(&out);
        let stream: String = parts
            .iter()
            .filter(|p| *p != "other stream")
            .cloned()
            .collect();
        assert_eq!(
            stream, "wrote `/tmp/project/hello.txt` and /home/user/.claude",
            "{parts:?}"
        );
        let all: String = out
            .iter()
            .map(|e| match e {
                Entry::Send(f) | Entry::Recv(f) => f.to_string(),
            })
            .collect();
        for leak in ["aitvaras-rec", "/var/hom", "some", "meone"] {
            assert!(!all.contains(leak), "{leak} in {all}");
        }
        assert!(all.contains("see /home/user"), "{all}");
        assert_eq!(parts.len(), 6, "as many chunks as before");
    }

    #[test]
    fn temp_folders_ports_and_the_programs_folder_are_hidden() {
        let mut s = Sanitizer::new("/var/folders/ab/xyz_1/T/rec", "", "", "")
            .with_program(std::path::Path::new("/srv/unpacked/pi/pi"));
        assert_eq!(
            s.text("in /private/var/folders/ab/xyz_1/T/rec/a"),
            "in /tmp/project/a"
        );
        assert_eq!(
            s.text("a /private/var/folders/ab/xyz_1/T/agent-1/x, /var/folders/ab/xyz_1/T"),
            "a /tmp/agent-1/x, /tmp"
        );
        assert_eq!(s.text("/var/folders/ab"), "/tmp");
        assert_eq!(
            s.text("/tmp/aitvaras-rec-4711/a /var/folders/ab/c/T/aitvaras-agent-Xy_9z/pi"),
            "/tmp/aitvaras-rec/a /tmp/aitvaras-agent/pi"
        );
        assert_eq!(
            s.text("http://127.0.0.1:50813/v1"),
            "http://127.0.0.1:8080/v1"
        );
        assert_eq!(s.text("read /srv/unpacked/pi/docs"), "read /opt/agent/docs");
    }

    /// Every fixture in the repository, whoever recorded it.
    #[test]
    fn no_fixture_names_a_folder_of_the_machine_it_was_recorded_on() {
        let mut folders = vec![crate::fixture::fixtures_dir()];
        let mut seen = 0;
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                for folder in [
                    "/var/folders/",
                    "/private/tmp/",
                    "scratchpad",
                    "aitvaras-rec-",
                    "aitvaras-agent-",
                ] {
                    assert!(!text.contains(folder), "{folder} in {}", path.display());
                }
                seen += 1;
            }
        }
        assert!(seen > 20, "{seen} fixtures");
    }

    #[test]
    fn replaces_paths_identities_and_ids() {
        let mut s = Sanitizer::new(
            "/tmp/aitvaras-rec-1",
            "/var/homes/someone",
            "someone",
            "box-7",
        );
        let input = json!({
            "cwd": "/private/tmp/aitvaras-rec-1",
            "note": "saved to /var/homes/someone/x on box-7 by someone",
            "email": "real@example.com",
            "text": "mail me at a.b@mail.example.net.",
            "session_id": "0f8fad5b-d9cb-469f-a165-70867728950e",
            "again": "0f8fad5b-d9cb-469f-a165-70867728950e",
            "input": "a17a0000-0000-4000-8000-000000000001",
            "tool": "toolu_01ABCdefGHIjklMNOpq",
            "capability": "msg_queue_v1",
            "email_like": "user@localhost",
        });
        let out = s.value(&input);
        assert_eq!(out["cwd"], "/tmp/project");
        assert_eq!(out["note"], "saved to /home/user/x on host by user");
        assert_eq!(out["email"], "person@example.org");
        assert_eq!(out["text"], "mail me at person@example.org.");
        assert_eq!(out["session_id"], out["again"]);
        assert_eq!(out["session_id"], "00000000-0000-4000-8000-000000000001");
        assert_eq!(out["input"], "a17a0000-0000-4000-8000-000000000001");
        assert!(out["tool"].as_str().unwrap().starts_with("toolu_0000"));
        assert_eq!(out["email_like"], "user@localhost");
        assert_eq!(out["capability"], "msg_queue_v1");
    }
}
