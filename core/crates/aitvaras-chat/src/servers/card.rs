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
    /// What each answer means, or what the command does. The label may be
    /// empty.
    pub lines: Vec<(String, String)>,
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
                reason: text("reason"),
                command: None,
                keys: texts("keys"),
                chooses: true,
            })
        }
        SERVER_TOOL => {
            let mut lines: Vec<_> = (texts("does").iter()).map(|does| line("", does)).collect();
            lines.extend(text("asks_because").map(|why| (String::new(), why)));
            Some(ServerCard {
                title: format!("Run this on “{server}”?"),
                place: text("place").unwrap_or_default(),
                lines,
                reason: None,
                command: Some(text("command")?),
                keys: Vec::new(),
                chooses: false,
            })
        }
        _ => None,
    }
}
