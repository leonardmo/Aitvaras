//! What a card for a server says (`docs/features/areas.md`, "The card"), from
//! what Aitvaras looked up. Every app shows these words.

use aitvaras_model::{ASK_SERVER_TOOL, SERVER_TOOL};
use serde_json::Value;

/// A card for a server, or for one command there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerCard {
    pub title: String,
    /// Which machine, and as whom.
    pub place: String,
    /// What each answer means. The label may be empty.
    pub lines: Vec<(String, String)>,
    /// What the command does, as Aitvaras's rules read it.
    pub warnings: Vec<String>,
    /// The agent's own words, only on a card for a server.
    pub reason: Option<String>,
    pub command: Option<String>,
    /// The server's keys, as `ssh` shows them.
    pub keys: Vec<String>,
    /// It has two kinds of yes: only look, and look and change.
    pub chooses: bool,
}

/// The card for a call of `tool` with `input`, as the approval stores them.
/// `None` for any other tool: only Aitvaras's own have these exact names.
pub fn server_card(tool: &str, input: &str) -> Option<ServerCard> {
    let input: Value = serde_json::from_str(input).ok()?;
    let text = |key: &str| input[key].as_str().map(str::to_owned);
    let texts = |key: &str| -> Vec<String> {
        let list = input[key].as_array().into_iter().flatten();
        list.filter_map(|text| text.as_str().map(str::to_owned))
            .collect()
    };
    let server = text("server")?;
    let line = |label: &str, text: &str| (label.to_owned(), text.to_owned());
    match tool {
        ASK_SERVER_TOOL => {
            let more = input["may_look"] == true;
            Some(ServerCard {
                title: if more {
                    format!("Change things on your server “{server}”?")
                } else {
                    format!("Work on your server “{server}”?")
                },
                place: text("place")?,
                lines: vec![
                    line(
                        "Only look",
                        if more {
                            "As it may already."
                        } else {
                            "Runs a short list of commands that only read, also with admin \
                             rights. It can see almost everything there, private files included."
                        },
                    ),
                    line(
                        "Look and change",
                        "Can change everything there, also with admin rights. Deleting, \
                         restarting, passwords and a few other things still ask.",
                    ),
                    line(
                        "",
                        "Nothing on this computer can be changed from there. It ends with this \
                         chat, or when you end it.",
                    ),
                ],
                warnings: Vec::new(),
                reason: text("reason"),
                command: None,
                keys: texts("keys"),
                chooses: true,
            })
        }
        SERVER_TOOL => {
            let mut warnings = texts("does");
            warnings.extend(text("asks_because"));
            Some(ServerCard {
                title: format!("Run this on “{server}”?"),
                place: text("place").unwrap_or_default(),
                lines: Vec::new(),
                warnings,
                reason: None,
                command: Some(text("command")?),
                keys: Vec::new(),
                chooses: false,
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The cases every app's card is tested with.
    #[test]
    fn the_cards_read_as_designed() {
        let cases: Value =
            serde_json::from_str(include_str!("../../../../../design/turns.json")).unwrap();
        let cases = cases["servers"].as_array().unwrap();
        assert!(!cases.is_empty());
        for case in cases {
            let tool = case["tool"].as_str().unwrap();
            let card = server_card(tool, &case["input"].to_string()).unwrap();
            let or_empty = |key: &str| match &case[key] {
                Value::Null => json!([]),
                list => list.clone(),
            };
            let lines: Vec<_> = card.lines.iter().map(|(a, b)| [a, b]).collect();
            assert_eq!(json!(card.title), case["title"]);
            assert_eq!(json!(card.place), case["place"]);
            assert_eq!(json!(lines), or_empty("lines"));
            assert_eq!(json!(card.warnings), or_empty("warnings"));
            assert_eq!(json!(card.keys), or_empty("keys"));
            assert_eq!(json!(card.reason), case["reason"]);
            assert_eq!(json!(card.command), case["command"]);
            assert_eq!(card.chooses, case["buttons"].as_array().unwrap().len() == 3);
        }
    }

    #[test]
    fn only_the_own_tools_get_it() {
        let input = json!({ "server": "home", "place": "a@b", "command": "x" }).to_string();
        for tool in ["x__aitvaras_server", "claude.aitvaras_server", "Bash"] {
            assert_eq!(server_card(tool, &input), None, "{tool}");
        }
    }
}
