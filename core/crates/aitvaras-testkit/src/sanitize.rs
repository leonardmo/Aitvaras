//! Make a recording safe to publish.
//!
//! The recording profile already keeps private data out (its own CLI homes
//! with no MCP servers, plugins or instructions; a throwaway project). This
//! is the second line: it replaces paths, identities and native IDs, and
//! the privacy check runs after it.

use std::collections::HashMap;

use serde_json::{Map, Value};

use crate::scenario::{INPUT_PREFIX, PROJECT};

/// Replacements for one recording.
#[derive(Debug, Default)]
pub struct Sanitizer {
    /// Literal strings and what replaces them, longest first.
    literals: Vec<(String, String)>,
    ids: HashMap<String, String>,
}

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
    ("account_uuid", "account-example"),
    ("chatgptAccountId", "account-example"),
    ("organization_uuid", "org-example"),
    ("subscriptionType", "subscription"),
    ("planType", "subscription"),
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

    pub fn value(&mut self, value: &Value) -> Value {
        match value {
            Value::String(text) => Value::String(self.text(text)),
            Value::Array(items) => {
                Value::Array(items.iter().map(|item| self.value(item)).collect())
            }
            Value::Object(map) => {
                let mut out = Map::new();
                for (key, item) in map {
                    let replaced = IDENTITY_KEYS
                        .iter()
                        .find(|(identity, _)| identity == key)
                        .filter(|_| !item.is_null())
                        .map(|(_, placeholder)| Value::String((*placeholder).to_owned()));
                    out.insert(key.clone(), replaced.unwrap_or_else(|| self.value(item)));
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
        out = replace_emails(&out);
        self.replace_ids(&out)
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
