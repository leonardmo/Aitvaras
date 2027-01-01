//! Recorded CLI sessions.
//!
//! A fixture is JSON Lines:
//! - the first line is `{"meta": {...}}`: CLI, version, model, scenario,
//!   and whether it was `recorded` or `hand-written`;
//! - `{"send": <frame>}` is a frame Aitvaras wrote to the CLI;
//! - `{"recv": <frame>}` is a frame the CLI wrote back.
//!
//! Replaying releases each `recv` only after every `send` before it was
//! matched. A `send` matches when every field it lists is equal in the
//! client's frame (extra fields are fine); the string `"$any"` matches any
//! value.

use std::path::{Path, PathBuf};

use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    Send(Value),
    Recv(Value),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Fixture {
    pub meta: Value,
    pub entries: Vec<Entry>,
}

#[derive(Debug)]
pub struct FixtureError(pub String);

impl std::fmt::Display for FixtureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for FixtureError {}

impl Fixture {
    pub fn parse(text: &str) -> Result<Self, FixtureError> {
        let mut meta = None;
        let mut entries = Vec::new();
        for (number, line) in text
            .lines()
            .enumerate()
            .filter(|(_, line)| !line.trim().is_empty())
        {
            let value: Value = serde_json::from_str(line)
                .map_err(|error| FixtureError(format!("line {}: {error}", number + 1)))?;
            if let Some(m) = value.get("meta") {
                meta = Some(m.clone());
            } else if let Some(frame) = value.get("send") {
                entries.push(Entry::Send(frame.clone()));
            } else if let Some(frame) = value.get("recv") {
                entries.push(Entry::Recv(frame.clone()));
            } else {
                return Err(FixtureError(format!(
                    "line {}: expected meta, send or recv",
                    number + 1
                )));
            }
        }
        let meta = meta.ok_or_else(|| FixtureError("no meta line".into()))?;
        Ok(Self { meta, entries })
    }

    pub fn load(path: &Path) -> Result<Self, FixtureError> {
        let text = std::fs::read_to_string(path)
            .map_err(|error| FixtureError(format!("{}: {error}", path.display())))?;
        Self::parse(&text)
    }

    /// `fixtures/<agent>/<name>.jsonl` in this crate.
    pub fn named(agent: &str, name: &str) -> Self {
        let path = fixtures_dir().join(agent).join(format!("{name}.jsonl"));
        match Self::load(&path) {
            Ok(fixture) => fixture,
            Err(error) => panic!("fixture {}: {error}", path.display()),
        }
    }

    pub fn to_jsonl(&self) -> String {
        let mut out = serde_json::json!({ "meta": self.meta }).to_string();
        out.push('\n');
        for entry in &self.entries {
            let line = match entry {
                Entry::Send(frame) => serde_json::json!({ "send": frame }),
                Entry::Recv(frame) => serde_json::json!({ "recv": frame }),
            };
            out.push_str(&line.to_string());
            out.push('\n');
        }
        out
    }
}

pub fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures")
}

/// Claude Code's question for the usage limits, or its answer. It is asked
/// on the side, by the clock, and the answer is about the account, so
/// recordings leave both out and a replay leaves the question open.
pub fn is_aside(frame: &Value) -> bool {
    let answered = &frame["response"]["request_id"];
    frame["request"]["subtype"] == "get_usage"
        || frame["method"] == "account/rateLimits/read"
        || answered
            .as_str()
            .is_some_and(|id| id.starts_with("aitvaras-usage-"))
}

/// Whether `actual` contains everything `expected` lists. On a mismatch,
/// the path of the first differing field.
pub fn matches(expected: &Value, actual: &Value) -> Result<(), String> {
    fn walk(expected: &Value, actual: &Value, path: &mut String) -> Result<(), String> {
        match (expected, actual) {
            (Value::String(any), _) if any == "$any" => Ok(()),
            (Value::Object(expected), Value::Object(actual)) => {
                for (key, value) in expected {
                    let len = path.len();
                    path.push('.');
                    path.push_str(key);
                    match actual.get(key) {
                        Some(found) => walk(value, found, path)?,
                        None => return Err(format!("{path}: missing")),
                    }
                    path.truncate(len);
                }
                Ok(())
            }
            (Value::Array(expected), Value::Array(actual)) => {
                if expected.len() != actual.len() {
                    return Err(format!(
                        "{path}: {} items expected, {} sent",
                        expected.len(),
                        actual.len()
                    ));
                }
                for (index, (e, a)) in expected.iter().zip(actual).enumerate() {
                    let len = path.len();
                    path.push_str(&format!("[{index}]"));
                    walk(e, a, path)?;
                    path.truncate(len);
                }
                Ok(())
            }
            (e, a) if e == a => Ok(()),
            (e, a) => Err(format!("{path}: expected {e}, sent {a}")),
        }
    }
    walk(expected, actual, &mut String::from("$"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn subset_matching() {
        assert!(matches(&json!({"a": 1}), &json!({"a": 1, "b": 2})).is_ok());
        assert!(matches(&json!({"a": "$any"}), &json!({"a": [1, 2]})).is_ok());
        assert_eq!(
            matches(&json!({"a": 1}), &json!({"a": 2})),
            Err("$.a: expected 1, sent 2".into())
        );
        assert_eq!(
            matches(&json!({"a": {"b": 1}}), &json!({"a": {}})),
            Err("$.a.b: missing".into())
        );
        assert!(matches(&json!([1, 2]), &json!([1])).is_err());
    }

    #[test]
    fn parse_requires_meta_and_known_lines() {
        assert!(Fixture::parse("{\"send\":{}}").is_err());
        assert!(Fixture::parse("{\"meta\":{}}\n{\"other\":1}").is_err());
        assert!(Fixture::parse("{\"meta\":{}}\nnot json").is_err());
        let fixture =
            Fixture::parse("{\"meta\":{}}\n{\"send\":{\"a\":1}}\n{\"recv\":{\"b\":2}}").unwrap();
        assert_eq!(fixture.entries.len(), 2);
        assert_eq!(Fixture::parse(&fixture.to_jsonl()).unwrap(), fixture);
    }
}
