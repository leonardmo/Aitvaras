//! The words of "May use this device", the same in every app
//! (design/components/devices-and-sign-in.md).
//!
//! Names come from other devices, so they are only ever quoted or listed as
//! [`plain_name`] leaves them: a name can't end its quotation marks and go
//! on as a part of the card.

use serde::{Deserialize, Serialize};

use super::{AccessAsk, AccessRow};

/// The longest name shown in a sentence, in characters.
const MAX_SHOWN: usize = 40;

const MAY: &str = "Can run chats, change settings and answer questions there.";
const MAY_NOT: &str = "Can sync and read chat copies, but can't run anything.";
const WHY: &str = "So a new or hacked device can't give itself access.";

/// One device's row on the page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct AccessLine {
    pub device: String,
    /// "This Mac", or its name.
    pub label: String,
    /// What it can do now, and where to change that if not here.
    pub hint: String,
    pub allowed: bool,
    /// The switch works here.
    pub can_change: bool,
    /// Below this device's own row, while only others can allow it.
    pub ask: Option<AccessAskLine>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct AccessAskLine {
    pub text: String,
    /// While it waits: what the card shows too.
    pub code: Option<String>,
    /// Sends the request.
    pub button: Option<String>,
    /// To run on a server that no other device can speak for.
    pub command: Option<String>,
}

/// The card of a device that asks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct AccessAskCard {
    pub title: String,
    pub subtitle: String,
    pub code: String,
    pub note: String,
}

/// A device's name as it can stand in a sentence: one line, without
/// quotation marks, shortened.
pub(crate) fn plain_name(name: &str) -> String {
    let quotes = |c: char| {
        matches!(
            c,
            '"' | '\u{201c}'..='\u{201f}' | '\u{ab}' | '\u{bb}' | '\u{300c}'..='\u{300f}'
                | '\u{ff02}' | '\u{2e42}' | '\u{301d}'..='\u{301f}'
        )
    };
    let name: String = aitvaras_store::accepted::clean_name(name)
        .chars()
        .map(|c| if quotes(c) { ' ' } else { c })
        .collect();
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return crate::remote::devices::UNNAMED.to_owned();
    }
    if name.chars().count() <= MAX_SHOWN {
        return name;
    }
    let cut: String = name.chars().take(MAX_SHOWN - 1).collect();
    format!("{}\u{2026}", cut.trim_end())
}

/// What two names have in common that look the same at a glance.
pub(super) fn folded(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// "Mac", "Mac or Phone", "Mac, Phone or Tablet".
fn any_of(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} or {last}", rest.join(", ")),
    }
}

/// The rows of a device's page, this device's own first. `me`: this
/// device's ID; `this_device`: "Mac" or "phone"; `host`: the name of the
/// device whose page it is, `None` for this one.
#[cfg_attr(feature = "ffi", uniffi::export)]
#[must_use]
pub fn access_lines(
    rows: Vec<AccessRow>,
    me: String,
    this_device: String,
    host: Option<String>,
) -> Vec<AccessLine> {
    let mut rows = rows;
    rows.sort_by_key(|row| row.device != me);
    let host = host.map(|host| plain_name(&host));
    rows.iter()
        .map(|row| {
            let own = row.device == me;
            let can_change = row.allowed || row.can_allow;
            let state = if row.allowed { MAY } else { MAY_NOT };
            let elsewhere = (!can_change).then(|| {
                let who = if own {
                    format!("this {this_device}")
                } else {
                    "it".to_owned()
                };
                go_to(row, &who, host.as_deref().unwrap_or("this device"))
            });
            let (hint, ask) = match elsewhere {
                None => (state.to_owned(), None),
                Some(place) if own => (state.to_owned(), Some(ask_line(row, &place))),
                Some(place) => (format!("{state} {}", place.text), None),
            };
            AccessLine {
                device: row.device.clone(),
                label: if own {
                    format!("This {this_device}")
                } else {
                    plain_name(&row.name)
                },
                hint,
                allowed: row.allowed,
                can_change,
                ask,
            }
        })
        .collect()
}

struct GoTo {
    /// Where the user says yes.
    text: String,
    /// "Phone or Tablet", for what was asked.
    on: String,
    button: String,
    command: Option<String>,
}

fn go_to(row: &AccessRow, who: &str, host: &str) -> GoTo {
    let others: Vec<String> = row.allow_on.iter().map(|name| plain_name(name)).collect();
    let itself = format!("{host} itself");
    let mut all = others.clone();
    if row.allow_there {
        all.push(itself.clone());
    }
    let (text, command) = if !others.is_empty() {
        let there = if row.allow_there {
            format!(", or on {itself}")
        } else {
            String::new()
        };
        let on = any_of(&others);
        (
            format!("Allow {who} on {on}: Settings \u{2192} {host}{there}."),
            None,
        )
    } else if row.allow_there {
        (format!("Allow {who} on {itself}, in its Settings."), None)
    } else if row.code.is_empty() {
        // An older version doesn't say who can.
        (
            format!("Allow {who} on {host} or on another device with a screen."),
            None,
        )
    } else {
        (
            if who == "it" {
                format!("Allow it with aitvarasd allow on {host}.")
            } else {
                format!("Allow {who} on {host} with the command below.")
            },
            Some(format!("aitvarasd allow {}", row.device)),
        )
    };
    GoTo {
        text,
        on: any_of(&all),
        button: match all.as_slice() {
            [one] => format!("Ask on {}", one.strip_suffix(" itself").unwrap_or(one)),
            _ => "Ask on My Devices".to_owned(),
        },
        command,
    }
}

fn ask_line(row: &AccessRow, place: &GoTo) -> AccessAskLine {
    let mut line = AccessAskLine {
        text: format!("{} {WHY}", place.text),
        code: None,
        button: None,
        command: place.command.clone(),
    };
    match row.ask {
        Some(AccessAsk::CanAsk) => line.button = Some(place.button.clone()),
        Some(AccessAsk::Waits { .. }) => {
            line.text = format!(
                "Asked on {}. Say yes there if it shows this code.",
                place.on
            );
            line.code = Some(row.code.clone());
        }
        Some(AccessAsk::TurnedDown) => line.text = format!("Turned down. {}", place.text),
        None => {}
    }
    line
}

/// "“Mac” wants to use Home server".
pub(crate) fn wants_to_use(row: &AccessRow, host: Option<&str>) -> String {
    let host = host.map_or_else(|| "this device".to_owned(), plain_name);
    format!(
        "\u{201c}{}\u{201d} wants to use {host}",
        plain_name(&row.name)
    )
}

/// The card for a row whose device waits for an answer. `host` as for
/// [`access_lines`].
#[cfg_attr(feature = "ffi", uniffi::export)]
#[must_use]
pub fn access_ask_card(row: AccessRow, this_device: String, host: Option<String>) -> AccessAskCard {
    let host = host.map_or_else(|| format!("this {this_device}"), |host| plain_name(&host));
    let mut note = "Only if you just asked for this, and it shows this code.".to_owned();
    if row.same_name {
        note.push_str(" Another of your devices has the same name.");
    }
    AccessAskCard {
        title: format!("Let \u{201c}{}\u{201d} use {host}?", plain_name(&row.name)),
        subtitle: "It asks to run chats, change settings and answer questions there.".to_owned(),
        code: row.code,
        note,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(allow_on: &[&str], ask: Option<AccessAsk>) -> AccessRow {
        AccessRow {
            device: "ab".into(),
            name: "Laptop".into(),
            allowed: false,
            can_allow: false,
            code: "7KQM-X4TD".into(),
            same_name: false,
            allow_on: allow_on.iter().map(|&n| n.into()).collect(),
            allow_there: false,
            ask,
        }
    }

    fn line(row: AccessRow) -> AccessLine {
        access_lines(
            vec![row],
            "ab".into(),
            "Mac".into(),
            Some("Home server".into()),
        )
        .remove(0)
    }

    #[test]
    fn a_device_that_may_not_reads_where_to_go_and_why() {
        let one = line(row(&["Phone"], Some(AccessAsk::CanAsk)));
        assert_eq!(one.label, "This Mac");
        assert_eq!(one.hint, MAY_NOT);
        assert!(!one.can_change);
        let ask = one.ask.unwrap();
        assert_eq!(
            ask.text,
            format!("Allow this Mac on Phone: Settings \u{2192} Home server. {WHY}")
        );
        assert_eq!(ask.button.as_deref(), Some("Ask on Phone"));

        let mut used = row(&["Phone", "Tablet"], Some(AccessAsk::CanAsk));
        used.allow_there = true;
        let ask = line(used).ask.unwrap();
        assert!(ask.text.contains(
            "on Phone or Tablet: Settings \u{2192} Home server, or on Home server itself."
        ));
        assert_eq!(ask.button.as_deref(), Some("Ask on My Devices"));
    }

    #[test]
    fn a_server_alone_names_its_command_and_an_older_one_offers_nothing() {
        let ask = line(row(&[], None)).ask.unwrap();
        assert_eq!(ask.command.as_deref(), Some("aitvarasd allow ab"));
        assert_eq!(ask.button, None);
        let mut old = row(&[], None);
        old.code = String::new();
        let ask = line(old).ask.unwrap();
        assert_eq!((ask.button, ask.command), (None, None));
        assert!(ask.text.contains("another device with a screen"));
    }

    #[test]
    fn waiting_shows_the_code_and_a_no_says_what_still_works() {
        let ask = line(row(&["Phone"], Some(AccessAsk::Waits { asked_ms: 1 })))
            .ask
            .unwrap();
        assert_eq!(
            ask.text,
            "Asked on Phone. Say yes there if it shows this code."
        );
        assert_eq!(ask.code.as_deref(), Some("7KQM-X4TD"));
        assert_eq!(ask.button, None);
        let ask = line(row(&["Phone"], Some(AccessAsk::TurnedDown)))
            .ask
            .unwrap();
        assert!(ask.text.starts_with("Turned down. Allow this Mac on Phone"));
        assert_eq!((ask.button, ask.code), (None, None));
    }

    /// The attack: a name that ends its quotation marks and goes on as the
    /// card, over several lines, or hides what follows.
    #[test]
    fn a_name_cant_pose_as_a_part_of_the_card() {
        let mut posing = row(&[], None);
        posing.name =
            "Phone\u{201d} is yours.\nCode 7KQM-X4TD\u{202e} \u{201c}Say yes \u{300d}\"x".into();
        posing.same_name = true;
        let card = access_ask_card(posing.clone(), "Mac".into(), Some("Ho\u{201c}me".into()));
        assert_eq!(
            card.title
                .matches(['\u{201c}', '\u{201d}', '"', '\u{300d}'])
                .count(),
            2
        );
        assert!(card.title.starts_with('L') && card.title.ends_with("\u{201d} use Ho me?"));
        assert!(!card.title.contains(['\n', '\u{202e}']));
        assert_eq!(card.code, "7KQM-X4TD");
        assert!(
            card.note
                .ends_with("Another of your devices has the same name.")
        );
        assert!(wants_to_use(&posing, None).ends_with("\u{201d} wants to use this device"));
        assert!(plain_name(&"x".repeat(500)).chars().count() <= MAX_SHOWN);
        assert_eq!(folded("My  Phone"), folded("my-phone"));
    }
}
