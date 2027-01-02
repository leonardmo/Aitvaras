//! Subscription usage limits, as an agent CLI reports them.

use serde::{Deserialize, Serialize};

const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;
/// The two windows every subscription had so far, in seconds.
pub const FIVE_HOURS: u64 = 5 * HOUR;
pub const WEEK: u64 = 7 * DAY;

/// How long a name from a CLI may be, in characters.
const NAME: usize = 40;
const SHORT_NAME: usize = 12;
/// From here on, a limit can be the one a turn stopped at although newer
/// figures don't say it is used up.
const NEARLY_FULL: u8 = 90;
/// More limits than any subscription has.
pub const MOST_LIMITS: usize = 20;

/// Outside text as one plain line of at most `most` characters: no control
/// characters, nothing invisible, nothing that turns the text around.
/// `None` when nothing is left.
pub fn plain_name(text: &str, most: usize) -> Option<String> {
    let mut out = String::new();
    let mut space = false;
    for c in text.chars() {
        if c.is_whitespace() || c.is_control() {
            space = true;
        } else if !invisible(c) {
            if space && !out.is_empty() {
                out.push(' ');
            }
            space = false;
            out.push(c);
        }
    }
    (!out.is_empty()).then(|| cut(&out, most))
}

fn invisible(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{61c}'
            | '\u{115f}'..='\u{1160}'
            | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{3164}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}'
            | '\u{ffa0}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{e0000}'..='\u{e0fff}'
    )
}

fn cut(text: &str, most: usize) -> String {
    if text.chars().count() <= most {
        return text.to_owned();
    }
    let kept: String = text.chars().take(most.saturating_sub(1)).collect();
    format!("{}…", kept.trim_end())
}

/// Whether the limit called `name` counts for `model`: its words are in the
/// model's id or name, one after the other.
pub fn names_model(name: &str, model: &str) -> bool {
    let words = |text: &str| -> Vec<String> {
        text.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let (name, model) = (words(name), words(model));
    !name.is_empty() && model.windows(name.len()).any(|part| part == name)
}

/// One limit of an account and how much of it is used.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageLimit {
    /// Stays the same from one report to the next.
    pub id: String,
    /// The CLI's name for a limit that is neither a window of the whole
    /// account nor a model's. Plain text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// What a limit for a part of the account is for, a model as a rule, by
    /// the CLI's name for it. Plain text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// 0 to 100.
    pub used_percent: u8,
    /// Unix seconds.
    #[serde(default)]
    pub resets_at: Option<u64>,
    /// How long the window is, in seconds; `None` when the CLI didn't say.
    #[serde(default)]
    pub length: Option<u64>,
}

impl UsageLimit {
    fn new(id: String, percent: f64, resets_at: Option<u64>, length: Option<u64>) -> Option<Self> {
        percent.is_finite().then(|| UsageLimit {
            id,
            name: None,
            model: None,
            used_percent: percent.round().clamp(0.0, 100.0) as u8,
            resets_at,
            length,
        })
    }

    /// A window of the whole account, `length` seconds long. `None` when
    /// `percent` is not a number.
    pub fn window(length: u64, percent: f64, resets_at: Option<u64>) -> Option<Self> {
        if length == 0 {
            return None;
        }
        Self::new(format!("window:{length}"), percent, resets_at, Some(length))
    }

    /// The own limit of what the CLI calls `model`.
    pub fn of_model(
        model: &str,
        percent: f64,
        resets_at: Option<u64>,
        length: Option<u64>,
    ) -> Option<Self> {
        let model = plain_name(model, NAME)?;
        let length = length.filter(|length| *length > 0);
        let mut id = format!("model:{}", model.to_lowercase());
        if let Some(length) = length {
            id = format!("{id}:{length}");
        }
        let limit = Self::new(id, percent, resets_at, length)?;
        Some(UsageLimit {
            model: Some(model),
            ..limit
        })
    }

    /// A limit Aitvaras doesn't know, under the CLI's name for it.
    pub fn named(name: &str, percent: f64, resets_at: Option<u64>) -> Option<Self> {
        let name = plain_name(name, NAME)?;
        let limit = Self::new(
            format!("named:{}", name.to_lowercase()),
            percent,
            resets_at,
            None,
        )?;
        Some(UsageLimit {
            name: Some(name),
            ..limit
        })
    }

    /// Whether it limits `model`, or all of the account.
    fn counts_for(&self, model: Option<&str>) -> bool {
        match (&self.model, model) {
            (Some(name), Some(model)) => names_model(name, model),
            _ => true,
        }
    }

    /// Whether it hasn't reset at `now` (Unix seconds).
    fn runs(&self, now: u64) -> bool {
        self.resets_at.is_none_or(|resets| resets > now)
    }

    /// Whether it is a window of the whole account.
    pub fn is_account_window(&self) -> bool {
        self.name.is_none() && self.model.is_none()
    }

    /// "5 hours", "Week", "Opus, week".
    pub fn title(&self) -> String {
        let length = self.length.map(|length| match length {
            WEEK => "Week".to_owned(),
            other => {
                let (count, unit) = count(other);
                format!("{count} {unit}{}", if count == 1 { "" } else { "s" })
            }
        });
        match (self.model.as_ref().or(self.name.as_ref()), length) {
            (Some(name), Some(length)) => format!("{name}, {}", length.to_lowercase()),
            (Some(name), None) => name.clone(),
            (None, Some(length)) => length,
            (None, None) => "Limit".to_owned(),
        }
    }

    /// "5h", "W", "3 days", "Opus".
    pub fn short(&self) -> String {
        if let Some(name) = self.model.as_ref().or(self.name.as_ref()) {
            return cut(name, SHORT_NAME);
        }
        match self.length {
            Some(WEEK) => "W".to_owned(),
            Some(length) => match count(length) {
                (count, "day") if count != 1 => format!("{count} days"),
                (count, "day") => format!("{count} day"),
                (count, "hour") => format!("{count}h"),
                (count, _) => format!("{count} min"),
            },
            None => "Limit".to_owned(),
        }
    }

    /// What a turn that stopped at it says: "5-hour limit", "Weekly limit",
    /// "Opus limit".
    pub fn stop_name(&self) -> String {
        if let Some(name) = self.model.as_ref().or(self.name.as_ref()) {
            return format!("{name} limit");
        }
        match self.length {
            Some(WEEK) => "Weekly limit".to_owned(),
            Some(length) => {
                let (count, unit) = count(length);
                format!("{count}-{unit} limit")
            }
            None => "Usage limit".to_owned(),
        }
    }
}

/// A length in the largest unit that fits it exactly.
fn count(length: u64) -> (u64, &'static str) {
    if length >= DAY && length.is_multiple_of(DAY) {
        (length / DAY, "day")
    } else if length >= HOUR && length.is_multiple_of(HOUR) {
        (length / HOUR, "hour")
    } else {
        ((length / 60).max(1), "minute")
    }
}

/// The limits of one account, the account's own windows first, shortest
/// first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Stored")]
pub struct UsageLimits {
    pub limits: Vec<UsageLimit>,
    /// The CLI listed every limit there is, so one that is missing is gone.
    /// Otherwise it told only some of them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub complete: bool,
}

/// What is stored, also from before the list.
#[derive(Deserialize)]
struct Stored {
    #[serde(default)]
    limits: Vec<UsageLimit>,
    #[serde(default)]
    complete: bool,
    five_hour: Option<OldWindow>,
    weekly: Option<OldWindow>,
}

#[derive(Deserialize)]
struct OldWindow {
    used_percent: u8,
    resets_at: Option<u64>,
}

impl From<Stored> for UsageLimits {
    fn from(stored: Stored) -> Self {
        let mut limits = stored.limits;
        if limits.is_empty() {
            limits = [(FIVE_HOURS, stored.five_hour), (WEEK, stored.weekly)]
                .into_iter()
                .filter_map(|(length, window)| {
                    let window = window?;
                    UsageLimit::window(length, window.used_percent.into(), window.resets_at)
                })
                .collect();
        }
        UsageLimits {
            limits,
            complete: stored.complete,
        }
    }
}

impl FromIterator<UsageLimit> for UsageLimits {
    /// Some of an account's limits. Two with the same id both stay.
    fn from_iter<I: IntoIterator<Item = UsageLimit>>(limits: I) -> Self {
        let mut all: Vec<UsageLimit> = Vec::new();
        for mut limit in limits.into_iter().take(MOST_LIMITS) {
            let base = limit.id.clone();
            let mut next = 2;
            while all.iter().any(|known| known.id == limit.id) {
                limit.id = format!("{base}#{next}");
                next += 1;
            }
            all.push(limit);
        }
        sort(&mut all);
        UsageLimits {
            limits: all,
            complete: false,
        }
    }
}

fn sort(limits: &mut [UsageLimit]) {
    limits.sort_by_key(|limit| {
        let rank = match (&limit.name, &limit.model) {
            (None, None) => 0,
            (Some(_), _) => 1,
            (None, Some(_)) => 2,
        };
        (rank, limit.length.unwrap_or(u64::MAX))
    });
}

impl UsageLimits {
    pub fn is_empty(&self) -> bool {
        self.limits.is_empty()
    }

    /// The account's window of `length` seconds.
    pub fn window(&self, length: u64) -> Option<&UsageLimit> {
        self.limits
            .iter()
            .find(|limit| limit.is_account_window() && limit.length == Some(length))
    }

    /// These limits with what `newer` says. One it doesn't mention stays as
    /// it was, unless `newer` is the whole list or `now` (Unix seconds) is
    /// past the reset of one that isn't a window of the account: nothing
    /// says whether that one still exists. The same for a window of the
    /// account that wasn't renewed for its whole length while others were.
    pub fn updated(self, newer: UsageLimits, now: u64) -> UsageLimits {
        if newer.complete && !newer.is_empty() {
            return UsageLimits {
                complete: false,
                ..newer
            };
        }
        let mut limits = self.limits;
        let others = newer.limits.iter().any(UsageLimit::is_account_window);
        limits.retain(|limit| {
            let spare = match limit.length {
                Some(length) if limit.is_account_window() && others => length,
                _ if limit.is_account_window() => return true,
                _ => 0,
            };
            limit
                .resets_at
                .is_none_or(|resets| resets.saturating_add(spare) > now)
        });
        for limit in newer.limits {
            let known = limits.iter().position(|known| known.id == limit.id);
            match known {
                Some(at) => limits[at] = limit,
                None if limits.len() < MOST_LIMITS => limits.push(limit),
                None => {}
            }
        }
        sort(&mut limits);
        UsageLimits {
            limits,
            complete: false,
        }
    }

    /// The limit a turn stopped at: the one that resets at `resets_at`, or
    /// without that the only one that is used up at `now` (Unix seconds), of
    /// the account's and those for `model`.
    pub fn reached(
        &self,
        resets_at: Option<u64>,
        model: Option<&str>,
        now: u64,
    ) -> Option<&UsageLimit> {
        let mut found = self.limits.iter().filter(|limit| match resets_at {
            Some(at) => limit.resets_at == Some(at),
            None => limit.used_percent >= 100 && limit.counts_for(model) && limit.runs(now),
        });
        found.next().filter(|_| found.next().is_none())
    }

    /// The limit called `name` ([`UsageLimit::stop_name`]) that hasn't reset
    /// at `now` (Unix seconds).
    pub fn called(&self, name: &str, now: u64) -> Option<&UsageLimit> {
        self.limits
            .iter()
            .find(|limit| limit.stop_name() == name && limit.runs(now))
    }

    /// The limit a turn most likely stopped at when nobody says which: the
    /// fullest of those for `model` that haven't reset at `now` (Unix
    /// seconds). Of several that are used up it is the last to reset, because
    /// nothing goes on before. Of others that are as full it is the first.
    pub fn fullest(&self, model: Option<&str>, now: u64) -> Option<&UsageLimit> {
        let counting = || {
            self.limits
                .iter()
                .filter(|limit| limit.counts_for(model) && limit.runs(now))
        };
        let most = counting().map(|limit| limit.used_percent).max()?;
        let mut of_these = counting().filter(|limit| limit.used_percent == most);
        let first = of_these.next()?;
        Some(of_these.fold(first, |best, limit| {
            let later = limit.resets_at > best.resets_at;
            if later == (most >= 100) { limit } else { best }
        }))
    }

    /// The limit a turn stopped at without saying when it resets: the one
    /// it named, or else the fullest, if that is as good as used up. A wrong
    /// guess could mean days.
    pub fn stopped_at(
        &self,
        named: Option<&str>,
        model: Option<&str>,
        now: u64,
    ) -> Option<&UsageLimit> {
        match named {
            Some(name) => self.called(name, now),
            None => self
                .fullest(model, now)
                .filter(|limit| limit.used_percent >= NEARLY_FULL),
        }
    }

    /// The limit a chat that waits for the one called `planned` waits for by
    /// these newer figures, if they say anything about it. Another or a
    /// later one counts only when it is used up, or a right plan would turn
    /// into days: after a reset the figures start from nothing and say
    /// nothing about the stop.
    pub fn replanned(
        &self,
        planned: Option<&str>,
        timed: bool,
        model: Option<&str>,
        now: u64,
    ) -> Option<&UsageLimit> {
        let nearly_full = |limit: &&UsageLimit| limit.used_percent >= NEARLY_FULL;
        let limit = self.fullest(model, now).filter(nearly_full)?;
        // Another model's limit, for all anyone knows.
        let unsure = model.is_none() && !limit.is_account_window();
        let known = planned.and_then(|name| self.called(name, now));
        if limit.used_percent >= 100 && !(unsure && (timed || planned.is_some())) {
            return Some(limit);
        }
        if !timed {
            return match planned {
                Some(_) => known.filter(nearly_full),
                None => Some(limit),
            };
        }
        known
            .is_some_and(|planned| !nearly_full(&planned) && limit.resets_at < planned.resets_at)
            .then_some(limit)
            .filter(|_| !unsure)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(length: u64, percent: f64) -> UsageLimit {
        UsageLimit::window(length, percent, Some(5)).unwrap()
    }

    #[test]
    fn a_window_is_named_by_its_length() {
        for (length, title, short, stop) in [
            (FIVE_HOURS, "5 hours", "5h", "5-hour limit"),
            (WEEK, "Week", "W", "Weekly limit"),
            (3 * DAY, "3 days", "3 days", "3-day limit"),
            (DAY, "1 day", "1 day", "1-day limit"),
            (90 * 60, "90 minutes", "90 min", "90-minute limit"),
        ] {
            let limit = window(length, 1.0);
            assert_eq!(limit.title(), title);
            assert_eq!(limit.short(), short);
            assert_eq!(limit.stop_name(), stop);
        }
        let opus = UsageLimit::of_model("Opus", 1.0, None, Some(WEEK)).unwrap();
        assert_eq!(opus.title(), "Opus, week");
        assert_eq!(opus.short(), "Opus");
        assert_eq!(opus.stop_name(), "Opus limit");
        assert!(UsageLimit::window(0, 1.0, None).is_none());
        assert!(UsageLimit::window(WEEK, f64::NAN, None).is_none());
    }

    #[test]
    fn a_name_from_outside_is_one_plain_line() {
        let name = |text: &str| UsageLimit::named(text, 1.0, None).and_then(|l| l.name);
        assert_eq!(
            name(" Two\n\tlines\u{202e} of\u{200b} text\u{7} ").as_deref(),
            Some("Two lines of text")
        );
        assert_eq!(name("\u{200b}\n "), None);
        let long = name(&"ab ".repeat(100)).unwrap();
        assert!(
            long.chars().count() <= NAME && long.ends_with('…'),
            "{long}"
        );
        let short = UsageLimit::of_model("A very long model name", 1.0, None, None)
            .unwrap()
            .short();
        assert_eq!(short, "A very long…");
    }

    #[test]
    fn part_of_the_limits_updates_and_all_of_them_replace() {
        let opus = UsageLimit::of_model("Opus", 10.0, Some(100), None).unwrap();
        let known: UsageLimits = [opus.clone(), window(WEEK, 40.0), window(FIVE_HOURS, 12.0)]
            .into_iter()
            .collect();
        let some: UsageLimits = [window(FIVE_HOURS, 88.0)].into_iter().collect();
        let after = known.clone().updated(some.clone(), 50);
        assert_eq!(
            after.limits,
            [window(FIVE_HOURS, 88.0), window(WEEK, 40.0), opus]
        );
        // The model's limit may be gone; the account's windows stay.
        let later = known.clone().updated(some.clone(), 100);
        assert_eq!(later.limits, [window(FIVE_HOURS, 88.0), window(WEEK, 40.0)]);
        let all = UsageLimits {
            complete: true,
            ..some.clone()
        };
        assert_eq!(known.clone().updated(all, 50), some);
        let nothing = UsageLimits {
            complete: true,
            ..Default::default()
        };
        assert_eq!(known.clone().updated(nothing, 50), known);
    }

    #[test]
    fn two_limits_with_one_name_both_stay() {
        let opus = |percent| UsageLimit::of_model("Opus", percent, None, None).unwrap();
        let both: UsageLimits = [opus(1.0), opus(2.0)].into_iter().collect();
        assert_eq!(both.limits.len(), 2);
        assert_ne!(both.limits[0].id, both.limits[1].id);
    }

    /// The plan has another window now. One that is only between two uses
    /// stays, and so does one while nothing else is heard of.
    #[test]
    fn a_window_of_the_account_that_is_gone_goes() {
        let month = 30 * DAY;
        let at = 1_000;
        let known: UsageLimits = UsageLimit::window(month, 80.0, Some(at))
            .into_iter()
            .collect();
        let after = |newer: &UsageLimits, now| known.clone().updated(newer.clone(), now).limits;
        let week: UsageLimits = [window(WEEK, 1.0)].into_iter().collect();
        assert_eq!(after(&week, at + month - 1).len(), 2);
        assert_eq!(after(&week, at + month), week.limits);
        let opus: UsageLimits = UsageLimit::of_model("Opus", 1.0, None, None)
            .into_iter()
            .collect();
        assert_eq!(after(&opus, at + month).len(), 2);
    }

    #[test]
    fn what_was_stored_before_the_list_still_reads() {
        let old = r#"{"five_hour":{"used_percent":7,"resets_at":null},"weekly":null}"#;
        let limits: UsageLimits = serde_json::from_str(old).unwrap();
        assert_eq!(limits.limits.len(), 1);
        assert_eq!(limits.window(FIVE_HOURS).unwrap().used_percent, 7);
        let stored = serde_json::to_string(&limits).unwrap();
        assert_eq!(
            serde_json::from_str::<UsageLimits>(&stored).unwrap(),
            limits
        );
    }

    #[test]
    fn without_a_name_it_is_the_fullest_limit_for_the_model() {
        let of = |five_hours: f64, week: f64| -> UsageLimits {
            [
                UsageLimit::window(FIVE_HOURS, five_hours, Some(50)).unwrap(),
                UsageLimit::window(WEEK, week, Some(900)).unwrap(),
                UsageLimit::of_model("Spark", 99.0, Some(700), None).unwrap(),
            ]
            .into_iter()
            .collect()
        };
        let name = |limits: UsageLimits, now| {
            limits
                .fullest(Some("gpt-6.2-sol"), now)
                .map(UsageLimit::stop_name)
        };
        assert_eq!(name(of(98.0, 15.0), 1).unwrap(), "5-hour limit");
        assert_eq!(name(of(20.0, 97.0), 1).unwrap(), "Weekly limit");
        assert_eq!(name(of(100.0, 100.0), 1).unwrap(), "Weekly limit");
        assert_eq!(name(of(97.0, 97.0), 1).unwrap(), "5-hour limit");
        assert_eq!(name(of(98.0, 15.0), 50).unwrap(), "Weekly limit");
        assert_eq!(name(of(98.0, 15.0), 900), None, "all have reset");
        let spark = of(98.0, 15.0);
        let spark = spark.fullest(Some("gpt-5.3-spark"), 1).unwrap();
        assert_eq!(spark.stop_name(), "Spark limit");
    }

    #[test]
    fn newer_figures_change_a_plan_only_when_they_say_something_about_it() {
        let of = |five_hours: f64, week: f64| -> UsageLimits {
            [(FIVE_HOURS, five_hours, 50), (WEEK, week, 900)]
                .into_iter()
                .filter_map(|(length, used, resets)| UsageLimit::window(length, used, Some(resets)))
                .collect()
        };
        let to = |limits: UsageLimits, planned, timed| {
            limits
                .replanned(planned, timed, None, 1)
                .map(UsageLimit::stop_name)
        };
        let (five, week) = ("5-hour limit", "Weekly limit");
        assert_eq!(to(of(99.0, 80.0), Some(week), true).unwrap(), five);
        assert_eq!(to(of(100.0, 15.0), Some("Opus limit"), true).unwrap(), five);
        assert_eq!(to(of(100.0, 100.0), Some(five), true).unwrap(), week);
        assert_eq!(to(of(98.0, 15.0), None, false).unwrap(), five);
        assert_eq!(to(of(20.0, 60.0), None, false), None, "no guess");
        assert_eq!(to(of(2.0, 95.0), Some(five), false), None, "not that one");
        assert_eq!(to(of(95.0, 97.0), Some(five), false).unwrap(), five);
        assert_eq!(to(of(2.0, 100.0), Some(five), false).unwrap(), week);
        assert_eq!(to(of(2.0, 15.0), Some(five), true), None, "reset early");
        assert_eq!(to(of(95.0, 15.0), Some("Opus limit"), true), None);
        assert_eq!(to(of(2.0, 92.0), Some(five), true), None, "reset, week on");
        assert_eq!(to(of(94.0, 96.0), Some(five), true), None, "older figures");
        // Nobody knows which model the chat runs on.
        let mut limits = of(100.0, 15.0).limits;
        limits.extend(UsageLimit::of_model("Opus", 100.0, Some(900), None));
        let all: UsageLimits = limits.into_iter().collect();
        assert_eq!(to(all.clone(), Some(five), true), None);
        assert_eq!(to(all, None, true), None, "the agent said when");
        let mut limits = of(5.0, 20.0).limits;
        limits.extend(UsageLimit::of_model("Opus", 95.0, Some(20), None));
        let all: UsageLimits = limits.into_iter().collect();
        assert_eq!(to(all, Some(week), true), None);
    }

    #[test]
    fn the_limit_a_turn_stopped_at() {
        let weekly = UsageLimit::window(WEEK, 100.0, Some(9)).unwrap();
        let limits: UsageLimits = [window(FIVE_HOURS, 30.0), weekly.clone()]
            .into_iter()
            .collect();
        assert_eq!(limits.reached(None, None, 1), Some(&weekly));
        assert_eq!(limits.reached(Some(9), None, 1), Some(&weekly));
        assert_eq!(limits.reached(Some(10), None, 1), None);
        assert_eq!(limits.reached(None, None, 9), None, "reset since");
        let both: UsageLimits = [window(FIVE_HOURS, 100.0), weekly].into_iter().collect();
        assert_eq!(both.reached(None, None, 1), None, "either could be it");
        let spark = UsageLimit::of_model("Spark", 100.0, Some(5), None).unwrap();
        let own: UsageLimits = [spark.clone()].into_iter().collect();
        assert_eq!(own.reached(None, Some("gpt-5.3-spark"), 1), Some(&spark));
        assert_eq!(own.reached(None, Some("gpt-6.2-sol"), 1), None);
    }
}
