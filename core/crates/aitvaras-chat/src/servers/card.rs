//! What a card for a server says (`docs/features/areas.md`, "The cards"), from
//! what Aitvaras looked up. Every app shows these words.

use aitvaras_model::{ASK_SERVER_TOOL, ApprovalScope, SERVER_TOOL};
use serde_json::Value;

use super::agents::key_asks;

/// A card for servers, for one command there, or about whose server it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerCard {
    pub title: String,
    /// Which machine, and as whom. Empty when the card asks for several.
    pub place: String,
    /// What each answer means. The label may be empty.
    pub lines: Vec<(String, String)>,
    /// What the command does, as Aitvaras's rules read it.
    pub warnings: Vec<String>,
    /// The agent's own words, only on a card for servers.
    pub reason: Option<String>,
    pub command: Option<String>,
    /// The keys, as `ssh` shows them; for several servers with their names.
    pub keys: Vec<String>,
    /// The servers it asks for, each with an answer of its own
    /// ([`answer_scope`]).
    pub asks: Vec<ServerAsk>,
    /// It asks whose server it is.
    pub confirm: Option<ServerConfirm>,
    /// The approvals of the agents' key that a yes needs (D48), one check
    /// each.
    pub approvals: Vec<KeyNeed>,
}

/// What one check of the user is for. The device that signs looks the server
/// up by `ask` and never goes by the name here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyNeed {
    /// As the card names it.
    pub server: String,
    /// The [`super::KeyAsk`], for [`super::prepare`].
    pub ask: String,
    /// Such as "8 hours".
    pub time: String,
    /// It can be for this one command alone.
    pub only_command: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerAsk {
    pub server: String,
    pub place: String,
    /// The agent asks to change things there too. An app selects no more than
    /// this by itself.
    pub change: bool,
}

/// The two answers to whose server it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerConfirm {
    pub yes: String,
    pub no: String,
    /// It showed another identity than before: a warning, and "no" is the
    /// answer the card leads to.
    pub warns: bool,
}

const CHANGES: &str = "Can change everything there, also with admin rights. Deleting data, \
                       restarting the machine, passwords and a few other things still ask.";
const LOOKS: &str = "Runs a short list of commands that only read, also with admin rights. It can \
                     see almost everything there, private files included.";
const ENDS: &str = "Nothing on this computer can be changed from there. It ends with this chat, or \
                    when you end it.";

fn line(label: &str, text: &str) -> (String, String) {
    (label.to_owned(), text.to_owned())
}

fn text(input: &Value, key: &str) -> Option<String> {
    input[key].as_str().map(str::to_owned)
}

fn texts(input: &Value, key: &str) -> Vec<String> {
    let list = input[key].as_array().into_iter().flatten();
    list.filter_map(|text| text.as_str().map(str::to_owned))
        .collect()
}

/// "8 hours", as the card and the check say it.
pub fn time_words(seconds: u64) -> String {
    let (count, unit) = match seconds {
        86_400.. if seconds.is_multiple_of(86_400) => (seconds / 86_400, "day"),
        3_600.. if seconds.is_multiple_of(3_600) => (seconds / 3_600, "hour"),
        _ => (seconds.div_ceil(60), "minute"),
    };
    format!("{count} {unit}{}", if count == 1 { "" } else { "s" })
}

/// Adds what the card needs of the agents' key: one more line, and a card
/// about the key alone where nothing else is asked.
fn with_approvals(mut card: ServerCard, input: &Value) -> ServerCard {
    let servers = input["servers"].as_array();
    card.approvals = (key_asks(&input.to_string()).into_iter())
        .filter_map(|(at, ask)| {
            let named = match servers {
                Some(servers) => servers.get(usize::try_from(at).ok()?)?,
                None => input,
            };
            Some(KeyNeed {
                server: text(named, "server")?,
                time: time_words(ask.seconds()),
                only_command: ask.is_for_a_command(),
                ask: serde_json::to_string(&ask).ok()?,
            })
        })
        .collect();
    let times = match &card.approvals[..] {
        [] => return card,
        [one] if card.asks.len() < 2 => format!("For {}", one.time),
        several => {
            let each = several.iter();
            each.map(|one| format!("“{}” for {}", one.server, one.time))
                .collect::<Vec<_>>()
                .join(", ")
        }
    };
    card.lines
        .push(line("Agents' key", &format!("{times}, in this chat.")));
    if let (true, [one]) = (
        card.asks.is_empty() && card.warnings.is_empty(),
        &card.approvals[..],
    ) {
        card.title = format!("Use the agents' key for “{}”?", one.server);
    }
    card
}

/// The card for a call of `tool` with `input`, as the approval stores them.
/// `None` for any other tool: only Aitvaras's own have these exact names.
pub fn server_card(tool: &str, input: &str) -> Option<ServerCard> {
    let input: Value = serde_json::from_str(input).ok()?;
    match tool {
        ASK_SERVER_TOOL if input["identity"].is_string() => identity(&input),
        ASK_SERVER_TOOL => Some(with_approvals(ask(&input)?, &input)),
        SERVER_TOOL => {
            let card = ServerCard {
                title: format!("Run this on “{}”?", text(&input, "server")?),
                place: text(&input, "place").unwrap_or_default(),
                lines: Vec::new(),
                warnings: texts(&input, "does"),
                reason: None,
                command: Some(text(&input, "command")?),
                keys: Vec::new(),
                asks: Vec::new(),
                confirm: None,
                approvals: Vec::new(),
            };
            Some(with_approvals(card, &input))
        }
        _ => None,
    }
}

fn ask(input: &Value) -> Option<ServerCard> {
    let servers = input["servers"].as_array()?;
    let asks: Vec<_> = servers
        .iter()
        .map(|ask| {
            Some(ServerAsk {
                server: text(ask, "server")?,
                place: text(ask, "place")?,
                change: ask["access"] == "change",
            })
        })
        .collect::<Option<_>>()?;
    let mut card = ServerCard {
        title: "Work on these servers?".into(),
        place: String::new(),
        lines: vec![
            line("Only look", LOOKS),
            line("Look and change", CHANGES),
            line("", ENDS),
        ],
        warnings: Vec::new(),
        reason: text(input, "reason"),
        command: None,
        keys: Vec::new(),
        asks,
        confirm: None,
        approvals: Vec::new(),
    };
    if let [only] = &card.asks[..] {
        let more = servers[0]["may_look"] == true;
        card.title = if more {
            format!("Change things on your server “{}”?", only.server)
        } else {
            format!("Work on your server “{}”?", only.server)
        };
        if more {
            card.lines[0].1 = "As it may already.".into();
        }
        (card.place, card.keys) = (only.place.clone(), texts(&servers[0], "keys"));
    } else {
        for (ask, server) in card.asks.iter().zip(servers) {
            let keys = texts(server, "keys").into_iter();
            card.keys
                .extend(keys.map(|key| format!("{}: {key}", ask.server)));
        }
    }
    (!card.asks.is_empty()).then_some(card)
}

fn identity(input: &Value) -> Option<ServerCard> {
    let server = text(input, "server")?;
    let keys = texts(input, "keys");
    let (title, yes, lines) = match input["identity"].as_str()? {
        "stranger" => (
            format!("Contact “{server}” for the first time?"),
            "Contact it",
            vec![line(
                "",
                "It isn't in your SSH settings, and the device this chat runs on has never \
                 connected to it. The agent gave this name. Aitvaras would only ask it who it is, \
                 and then show you that.",
            )],
        ),
        "new" => {
            let kind = keys.first().and_then(|key| key.split(' ').next());
            let file = match kind.unwrap_or_default() {
                "ssh-rsa" => "rsa",
                kind if kind.starts_with("ecdsa") => "ecdsa",
                _ => "ed25519",
            };
            let mut lines = vec![
                line(
                    "",
                    "The device this chat runs on has never connected to it. Is this really your \
                     server?",
                ),
                line(
                    "To check it",
                    &format!(
                        "On the server itself, or in your provider's console, run ssh-keygen -lf \
                         /etc/ssh/ssh_host_{file}_key.pub and compare it with the key below."
                    ),
                ),
            ];
            if let Some(also) = text(input, "also") {
                let same = format!("That device already knows this same server as “{also}”.");
                lines.push(line("", &same));
            }
            (
                format!("Is “{server}” your server?"),
                "Yes, it's mine",
                lines,
            )
        }
        "changed" => (
            format!("The identity of “{server}” has changed"),
            "Connect anyway",
            vec![
                line(
                    "",
                    "It shows another key than when you last connected. That's normal after a \
                     reinstall, but it can also mean that someone is in between. If you don't \
                     know why it changed, don't connect.",
                ),
                line(
                    "",
                    "Everything you allowed for this server has ended, in every chat and project.",
                ),
                line("The key before", &texts(input, "old_keys").join("\n")),
            ],
        ),
        _ => return None,
    };
    Some(ServerCard {
        title,
        place: text(input, "place")?,
        lines,
        warnings: Vec::new(),
        reason: None,
        command: None,
        keys,
        asks: Vec::new(),
        confirm: Some(ServerConfirm {
            yes: yes.into(),
            no: "Don't connect".into(),
            warns: input["identity"] == "changed",
        }),
        approvals: Vec::new(),
    })
}

/// The user's answer to a card for servers: those it may only look at and
/// those it may change, by name. `None` when the card doesn't ask for one of
/// them, when one has two answers and when there is none.
pub fn answer_scope(
    tool: &str,
    input: &str,
    look: &[String],
    change: &[String],
    always: bool,
) -> Option<ApprovalScope> {
    let card = server_card(tool, input)?;
    let mask = |names: &[String]| {
        names.iter().try_fold(0u16, |mask, name| {
            let at = card.asks.iter().position(|ask| ask.server == *name)?;
            Some(mask | 1u16.checked_shl(u32::try_from(at).ok()?)?)
        })
    };
    let (look, change) = (mask(look)?, mask(change)?);
    (look & change == 0 && look | change != 0).then_some(ApprovalScope::Servers {
        look,
        change,
        always,
    })
}

/// What the user answered on a card for servers: "“home” look and change,
/// “nas” not allowed". `None` for any other card.
pub fn answer_words(tool: &str, input: &str, scope: ApprovalScope) -> Option<String> {
    let card = server_card(tool, input).filter(|card| !card.asks.is_empty())?;
    let (look, change, always) = match scope {
        ApprovalScope::Servers {
            look,
            change,
            always,
        } => (look, change, always),
        // A plain yes is only to look, at all of them.
        ApprovalScope::Once => (u16::MAX, 0, false),
        _ => return None,
    };
    let said = card.asks.iter().enumerate().map(|(at, ask)| {
        let has = |mask: u16| {
            u32::try_from(at).is_ok_and(|at| mask.checked_shr(at).unwrap_or(0) & 1 == 1)
        };
        let may = match (has(change), has(look)) {
            (true, _) => "look and change",
            (_, true) => "only look",
            _ => "not allowed",
        };
        format!("“{}” {may}", ask.server)
    });
    let mut words = said.collect::<Vec<_>>().join(", ");
    if always {
        words.push_str(", always in this project");
    }
    Some(words)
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
            let asks: Vec<_> = (card.asks.iter())
                .map(|ask| {
                    json!([
                        ask.server,
                        ask.place,
                        if ask.change { "change" } else { "look" }
                    ])
                })
                .collect();
            assert_eq!(json!(asks), or_empty("asks"));
            let approvals: Vec<_> = (card.approvals.iter())
                .map(|need| json!([need.server, need.time, need.only_command]))
                .collect();
            assert_eq!(json!(approvals), or_empty("approvals"));
            let warns = card.confirm.as_ref().is_some_and(|confirm| confirm.warns);
            assert_eq!(json!(warns), json!(case["warns"] == true));
            if let Some(confirm) = &card.confirm {
                // As they stand on the card: the primary one last.
                let buttons = if confirm.warns {
                    [&confirm.yes, &confirm.no]
                } else {
                    [&confirm.no, &confirm.yes]
                };
                assert_eq!(json!(buttons), case["buttons"]);
            }
        }
    }

    #[test]
    fn a_time_reads_as_one() {
        for (seconds, words) in [
            (60, "1 minute"),
            (3_600, "1 hour"),
            (28_800, "8 hours"),
            (86_400, "1 day"),
            (604_800, "7 days"),
            (5_400, "90 minutes"),
        ] {
            assert_eq!(time_words(seconds), words);
        }
    }

    #[test]
    fn only_the_own_tools_get_it() {
        let input = json!({ "server": "home", "place": "a@b", "command": "x", "identity": "new",
            "servers": [{ "server": "home", "place": "a@b" }] })
        .to_string();
        for tool in ["x__aitvaras_server", "claude.aitvaras_server", "Bash"] {
            assert_eq!(server_card(tool, &input), None, "{tool}");
        }
    }

    #[test]
    fn an_answer_reads_as_it_was_given() {
        let server = |name: &str| json!({ "server": name, "access": "change", "place": "a@b" });
        let input = json!({ "servers": [server("home"), server("nas"), server("old")] });
        let words = |scope| answer_words(ASK_SERVER_TOOL, &input.to_string(), scope);
        let scope = |always| ApprovalScope::Servers {
            look: 2,
            change: 1,
            always,
        };
        let said = "“home” look and change, “nas” only look, “old” not allowed";
        assert_eq!(words(scope(false)).as_deref(), Some(said));
        assert_eq!(
            words(scope(true)),
            Some(format!("{said}, always in this project"))
        );
        assert_eq!(
            words(ApprovalScope::Once).as_deref(),
            Some("“home” only look, “nas” only look, “old” only look")
        );
        let identity = json!({ "identity": "new", "server": "home", "place": "a@b" });
        for (tool, input) in [(ASK_SERVER_TOOL, identity), (SERVER_TOOL, input.clone())] {
            let input = input.to_string();
            assert_eq!(answer_words(tool, &input, scope(false)), None);
        }
        assert_eq!(answer_words(ASK_SERVER_TOOL, "", scope(false)), None);
    }

    /// An answer names servers of its own card, once each.
    #[test]
    fn an_answer_is_for_the_servers_on_the_card() {
        let server = |name: &str| json!({ "server": name, "access": "look", "place": "a@b" });
        let input = json!({ "servers": [server("a"), server("b"), server("c")] }).to_string();
        let answer = |look: &[&str], change: &[&str]| {
            let names = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
            answer_scope(ASK_SERVER_TOOL, &input, &names(look), &names(change), true)
        };
        assert_eq!(
            answer(&["c"], &["a"]),
            Some(ApprovalScope::Servers {
                look: 4,
                change: 1,
                always: true
            })
        );
        assert_eq!(answer(&[], &[]), None);
        assert_eq!(answer(&["a"], &["a"]), None);
        assert_eq!(answer(&["a", "d"], &[]), None);
        // Whose server it is has no such answer.
        let identity = json!({ "identity": "changed", "server": "a", "place": "a@b",
            "servers": [server("a")] })
        .to_string();
        let a = ["a".to_owned()];
        assert_eq!(
            answer_scope(ASK_SERVER_TOOL, &identity, &a, &[], false),
            None
        );
        assert_eq!(answer_scope(SERVER_TOOL, &input, &a, &[], false), None);
    }
}
