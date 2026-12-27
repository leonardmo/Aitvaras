//! Reads the usage limits Claude Code reports: its answer to `get_usage`,
//! and the `rate_limit_event`s it sends by itself.
//!
//! `get_usage` is marked experimental. Whatever is missing or unknown in its
//! answer is skipped, and an answer without any limit counts as none, so the
//! events go on being used.

use std::time::Duration;

use aitvaras_model::{FIVE_HOURS, UsageLimit, UsageLimits, WEEK};
use serde_json::{Value, json};
use tokio::time::Instant;

/// How long the figures stay as they are, however many turns end.
const PAUSE: Duration = Duration::from_secs(60);
/// Unanswered or useless questions before this process isn't asked again.
const TRIES: u32 = 3;
/// Two sources give the same reset within this many seconds.
const SAME_RESET: u64 = 60;

/// The questions to one process of the CLI.
#[derive(Debug, Default)]
pub(crate) struct Asking {
    count: u64,
    open: Option<String>,
    last: Option<Instant>,
    failed: u32,
    /// It listed every limit, so while it answers, an event has nothing to
    /// add but the account's own windows.
    answered: bool,
}

impl Asking {
    /// The frame that asks, unless it was asked just now or doesn't answer.
    pub fn question(&mut self) -> Option<Value> {
        if self.failed >= TRIES || self.last.is_some_and(|last| last.elapsed() < PAUSE) {
            return None;
        }
        if self.open.is_some() {
            self.failed += 1;
        }
        self.count += 1;
        let id = format!("aitvaras-usage-{}", self.count);
        self.open = Some(id.clone());
        self.last = Some(Instant::now());
        // Without `skip_behaviors` it reads every transcript on the disk.
        Some(json!({ "type": "control_request", "request_id": id,
            "request": { "subtype": "get_usage", "skip_behaviors": true } }))
    }

    /// Whether `id` is an open question, which this answers. `Some(None)`
    /// for an answer that says nothing.
    pub fn answer(&mut self, id: &str, response: &Value) -> Option<Option<UsageLimits>> {
        self.open.take_if(|open| open == id)?;
        let limits = (response["subtype"] == "success")
            .then(|| all(&response["response"]))
            .flatten();
        if limits.is_some() {
            self.answered = true;
            self.failed = 0;
        } else {
            self.failed += 1;
        }
        Some(limits)
    }

    /// The limits in a `rate_limit_event`'s info.
    pub fn in_event(&self, info: &Value) -> UsageLimits {
        let answers = self.answered && self.failed < TRIES;
        info["unifiedWindows"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(key, window)| {
                // Claude Code reports a share here, 0 to 1.
                let percent = window["utilization"].as_f64()? * 100.0;
                by_key(key, percent, window["resetsAt"].as_u64())
            })
            .filter(|limit| !answers || limit.is_account_window())
            .collect()
    }
}

/// The limit behind a name such as `five_hour` or `seven_day_opus`.
pub(crate) fn by_key(key: &str, percent: f64, resets_at: Option<u64>) -> Option<UsageLimit> {
    for (window, length) in [("five_hour", FIVE_HOURS), ("seven_day", WEEK)] {
        match key.strip_prefix(window) {
            Some("") => return UsageLimit::window(length, percent, resets_at),
            Some(rest) if rest.starts_with('_') => {
                return UsageLimit::of_model(&words(rest), percent, resets_at, Some(length));
            }
            _ => {}
        }
    }
    UsageLimit::named(&words(key), percent, resets_at)
}

/// "Weekly scoped" for `weekly_scoped`.
fn words(key: &str) -> String {
    let text = key.replace(['_', '-'], " ");
    let mut chars = text.trim().chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// Every limit in an answer to `get_usage`; `None` when it has none.
fn all(answer: &Value) -> Option<UsageLimits> {
    if answer["rate_limits_available"] == false {
        return None;
    }
    let from = &answer["rate_limits"];
    let mut found: Vec<UsageLimit> = Vec::new();
    for row in from["limits"].as_array().into_iter().flatten() {
        found.extend(listed(row));
    }
    let listed = !found.is_empty();
    for (key, value) in from.as_object().into_iter().flatten() {
        let known = |length| {
            found
                .iter()
                .any(|limit| limit.is_account_window() && limit.length == Some(length))
        };
        let wanted = match key.as_str() {
            "five_hour" => !known(FIVE_HOURS),
            "seven_day" => !known(WEEK),
            // The list has them all, under better names.
            other => {
                !listed && (other.starts_with("seven_day_") || other.starts_with("five_hour_"))
            }
        };
        if wanted && let Some(percent) = value["utilization"].as_f64() {
            found.extend(by_key(key, percent, time(&value["resets_at"])));
        }
    }
    for row in from["model_scoped"].as_array().into_iter().flatten() {
        let (Some(name), Some(percent)) =
            (row["display_name"].as_str(), row["utilization"].as_f64())
        else {
            continue;
        };
        let resets_at = time(&row["resets_at"]);
        let Some(limit) = UsageLimit::of_model(name, percent, resets_at, None) else {
            continue;
        };
        if !found.iter().any(|known| same(known, &limit)) {
            found.push(limit);
        }
    }
    (!found.is_empty()).then(|| UsageLimits {
        complete: true,
        ..found.into_iter().collect()
    })
}

/// One row of `limits`. Its `kind` says what it is, never its label.
fn listed(row: &Value) -> Option<UsageLimit> {
    let kind = row["kind"].as_str()?;
    let percent = row["percent"]
        .as_f64()
        .or_else(|| row["percent_precise"].as_f64())?;
    let resets_at = time(&row["resets_at"]);
    let length = if kind.starts_with("session") {
        Some(FIVE_HOURS)
    } else if kind.starts_with("weekly") {
        Some(WEEK)
    } else {
        None
    };
    let scope = &row["scope"];
    if let Some(limit) =
        name(scope).and_then(|name| UsageLimit::of_model(name, percent, resets_at, length))
    {
        return Some(limit);
    }
    match (kind, length) {
        // One for a part of the account that it doesn't name in a way
        // Aitvaras reads is never shown as the account's.
        ("session" | "weekly_all", Some(length)) if scope.is_null() => {
            UsageLimit::window(length, percent, resets_at)
        }
        _ => UsageLimit::named(&words(kind), percent, resets_at),
    }
}

/// The name in a scope: a text, or an object with one. What else a scope can
/// be isn't known.
fn name(scope: &Value) -> Option<&str> {
    scope
        .as_str()
        .or_else(|| scope["display_name"].as_str())
        .or_else(|| scope["name"].as_str())
        .or_else(|| scope["model"].as_str())
        .or_else(|| scope["model"]["display_name"].as_str())
        .or_else(|| scope["model"]["name"].as_str())
        .filter(|name| !name.trim().is_empty())
}

/// Whether two sources mean the same limit of a model: `model_scoped` has
/// neither an id nor a length.
fn same(one: &UsageLimit, other: &UsageLimit) -> bool {
    let name = |limit: &UsageLimit| limit.model.as_ref().map(|name| name.to_lowercase());
    name(one) == name(other)
        && match (one.resets_at, other.resets_at) {
            (Some(one), Some(other)) => one.abs_diff(other) <= SAME_RESET,
            _ => true,
        }
}

/// Unix seconds, from a date as text or from a number.
fn time(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| {
        let at: jiff::Timestamp = value.as_str()?.parse().ok()?;
        u64::try_from(at.as_second()).ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const RESET: &str = "2027-01-04T09:00:00.123456+00:00";
    const RESET_S: u64 = 1_799_053_200;

    fn row(kind: &str, percent: u64, scope: Value) -> Value {
        json!({ "kind": kind, "group": "weekly", "percent": percent, "severity": "normal",
            "resets_at": RESET, "scope": scope, "is_active": true })
    }

    fn answer(limits: Value, model_scoped: Value) -> Value {
        json!({ "rate_limits_available": true, "rate_limits": {
            "five_hour": { "utilization": 12, "resets_at": RESET },
            "seven_day": { "utilization": 40, "resets_at": RESET },
            "seven_day_opus": null,
            "limits": limits,
            "model_scoped": model_scoped,
        } })
    }

    fn shown(answer: &Value) -> Vec<(String, u8)> {
        all(answer)
            .unwrap_or_default()
            .limits
            .iter()
            .map(|limit| (limit.title(), limit.used_percent))
            .collect()
    }

    fn titles(answer: &Value) -> Vec<String> {
        shown(answer).into_iter().map(|(title, _)| title).collect()
    }

    /// As a real account answers today: no model has its own limit.
    #[test]
    fn without_a_models_limit_nothing_is_added() {
        let answer = answer(
            json!([
                row("session", 13, Value::Null),
                row("weekly_all", 41, Value::Null)
            ]),
            json!([]),
        );
        assert_eq!(
            shown(&answer),
            [("5 hours".into(), 13), ("Week".into(), 41)]
        );
        let limits = all(&answer).unwrap();
        assert!(limits.complete);
        assert_eq!(limits.limits[0].resets_at, Some(RESET_S));
    }

    #[test]
    fn models_have_limits_of_their_own_once() {
        let scoped = |name: &str, percent: u64, resets: &str| json!({ "display_name": name, "utilization": percent, "resets_at": resets });
        let answer = answer(
            json!([
                row("session", 13, Value::Null),
                row("weekly_all", 41, Value::Null),
                row("weekly_scoped", 88, json!("Opus")),
                row("weekly_scoped", 5, json!({ "display_name": "Sonnet" })),
            ]),
            json!([
                scoped("opus", 88, "2027-01-04T09:00:01Z"),
                scoped("Sonnet", 6, "2027-01-20T09:00:00Z"),
                scoped("Haiku", 7, RESET),
            ]),
        );
        assert_eq!(
            shown(&answer),
            [
                ("5 hours".into(), 13),
                ("Week".into(), 41),
                ("Opus, week".into(), 88),
                ("Sonnet, week".into(), 5),
                // Another reset time, so another limit.
                ("Sonnet".into(), 6),
                ("Haiku".into(), 7),
            ]
        );
    }

    #[test]
    fn an_unknown_limit_is_shown_under_a_plain_name() {
        let answer = answer(
            json!([
                row("weekly_scoped", 50, json!({ "tier": [1, 2] })),
                row("weekly_all", 60, json!({ "tier": 3 })),
                row("monthly\u{202e}_thing\n", 70, Value::Null),
                row("weekly_scoped", 80, Value::Null),
                { "percent": 90 },
                "garbage",
            ]),
            json!([{ "display_name": 3, "utilization": 1 }, null]),
        );
        assert_eq!(
            shown(&answer),
            [
                // Neither row was the account's weekly limit.
                ("5 hours".into(), 12),
                ("Week".into(), 40),
                ("Weekly scoped".into(), 50),
                ("Weekly all".into(), 60),
                ("Monthly thing".into(), 70),
                ("Weekly scoped".into(), 80),
            ]
        );
    }

    #[test]
    fn without_the_list_the_older_fields_count() {
        let mut old = answer(Value::Null, Value::Null);
        assert_eq!(titles(&old), ["5 hours", "Week"]);
        old["rate_limits"]["seven_day_opus"] = json!({ "utilization": 9, "resets_at": 17 });
        assert_eq!(titles(&old), ["5 hours", "Week", "Opus, week"]);
        old["rate_limits_available"] = json!(false);
        assert!(all(&old).is_none());
        for garbage in [
            Value::Null,
            json!([]),
            json!({ "rate_limits": "soon" }),
            json!({ "rate_limits": { "limits": { "a": 1 }, "five_hour": 3 } }),
        ] {
            assert!(all(&garbage).is_none(), "{garbage}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn it_asks_seldom_and_gives_up() {
        let mut asking = Asking::default();
        let id = |frame: Option<Value>| frame.unwrap()["request_id"].as_str().unwrap().to_owned();
        let first = id(asking.question());
        assert!(asking.question().is_none(), "just asked");
        assert!(asking.answer("other", &json!({})).is_none());
        let good = json!({ "subtype": "success",
            "response": answer(json!([row("weekly_scoped", 5, json!("Opus"))]), json!([])) });
        assert!(asking.answer(&first, &good).unwrap().is_some());
        assert!(asking.answer(&first, &good).is_none(), "answered already");

        let refused = json!({ "subtype": "error", "error": "unknown subtype" });
        for _ in 0..TRIES {
            tokio::time::advance(PAUSE).await;
            let id = id(asking.question());
            assert!(asking.answer(&id, &refused).unwrap().is_none());
        }
        tokio::time::advance(PAUSE).await;
        assert!(asking.question().is_none());
        // So the events count again, with the limits of single models.
        let info = json!({ "unifiedWindows": { "seven_day_opus": { "utilization": 0.97 } } });
        assert_eq!(asking.in_event(&info).limits.len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn silence_counts_as_a_refusal() {
        let mut asking = Asking::default();
        for _ in 0..=TRIES {
            assert!(asking.question().is_some());
            tokio::time::advance(PAUSE).await;
        }
        assert!(asking.question().is_none());
    }

    #[test]
    fn an_event_adds_no_second_limit_for_a_model() {
        let info = json!({ "unifiedWindows": {
            "five_hour": { "utilization": 0.29, "resetsAt": 1000 },
            "seven_day_opus": { "utilization": 0.5, "resetsAt": 2000 },
            "overage": { "utilization": 0.1 },
            "seven_day": { "utilization": "much" },
        } });
        let titles = |asking: &Asking| -> Vec<String> {
            let limits = asking.in_event(&info);
            assert!(!limits.complete);
            limits.limits.iter().map(UsageLimit::title).collect()
        };
        let mut asking = Asking::default();
        assert_eq!(titles(&asking), ["5 hours", "Overage", "Opus, week"]);
        asking.answered = true;
        assert_eq!(titles(&asking), ["5 hours"]);
    }
}
