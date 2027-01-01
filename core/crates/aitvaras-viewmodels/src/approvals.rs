//! Waiting approval cards. A card leaves this list once it is answered.

use std::collections::HashMap;
use std::sync::Arc;

use aitvaras_model::{
    AllowedCommand, ApprovalCard, CommandWarning, NO_REVIEWER, ProjectId, Provenance,
    TOO_LONG_TO_REVIEW,
};
use aitvaras_store::{Change, Store, StoreError, approvals, ops};
use serde::{Deserialize, Serialize};

use crate::diff::{Edit, keyed_diff};
use crate::subscription::Screen;

/// A post on GitHub or a push (#686), to be shown whole: what stands here is
/// what is sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct PublishView {
    /// Commits go to the remote; otherwise a text is posted.
    pub pushes: bool,
    /// The repository, and that it happens in the user's name.
    pub place: String,
    pub texts: Vec<PublishText>,
}

/// A card for the user's servers, for one command there, or about whose
/// server it is (D42), to be shown whole in place of `detail`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ServerAskView {
    /// Which machine, and as whom. Empty when the card asks for several.
    pub place: String,
    /// What each answer means.
    pub lines: Vec<PublishText>,
    /// Why the agent wants it, in its own words: a claim.
    pub reason: Option<String>,
    pub command: Option<String>,
    /// The keys, as `ssh` shows them; for several servers with their names.
    pub keys: Vec<String>,
    /// The servers it asks for. Each gets its own answer (`approve_servers`):
    /// not, only look, or look and change.
    pub asks: Vec<ServerChoiceView>,
    /// The answers can hold for the project's other chats, too.
    pub can_always: bool,
    /// Whose server it is: "yes" is `approve`, "no" is `deny`.
    pub confirm: Option<ServerConfirmView>,
    /// The agents' key signs in there (D48): each yes needs one check of the
    /// user per entry, on a device with an approval key.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub approvals: Vec<KeyNeedView>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct KeyNeedView {
    /// As the card names it. The check's words come from `prepare_approval`.
    pub server: String,
    /// Passed on unread to `prepare_approval`.
    pub ask: String,
    /// Such as "8 hours".
    pub time: String,
    /// "Only this command" can be offered, too.
    pub only_command: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ServerChoiceView {
    pub server: String,
    pub place: String,
    /// The agent asks to change things there, too. Nothing wider than what it
    /// asks for is selected by itself.
    pub change: bool,
}

/// The two answers to whose server it is, as their buttons say them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ServerConfirmView {
    pub yes: String,
    pub no: String,
    /// Its identity changed: a warning, and "no" is the primary button.
    pub warns: bool,
}

/// One text of it, plain: never rendered and never cut.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct PublishText {
    /// Such as "src/main.rs, line 4"; empty for the main text.
    pub label: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ApprovalCardView {
    pub id: String,
    /// The tool's title, such as "Write a note".
    pub title: String,
    /// What runs, in one line.
    pub summary: String,
    /// The exact input, for the card's detail block.
    pub detail: String,
    /// What the command deserves a second look for (D30), such as "Deletes
    /// files". Information only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub warnings: Vec<String>,
    pub project_name: Option<String>,
    /// Whether "Always allow in this project" can be offered: not without
    /// a project, and not for a call the reviewer stopped (D33).
    pub can_allow_for_project: bool,
    /// The one command "Always allow" would store, exactly as it is stored
    /// (#543); `None` where it would allow the whole tool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub always_command: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ffi", uniffi(default = false))]
    pub conversation: bool,
    /// The user's answer holds for the whole chat, not for one call: whether
    /// it may use sensitive memories although it has web access.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ffi", uniffi(default = false))]
    pub for_chat: bool,
    /// Why the Auto reviewer stopped this call (D33); `None` for a card
    /// the policy asked for on its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub blocked: Option<String>,
    /// Why the Auto reviewer couldn't judge this call at all, such as one
    /// too long for it. A calm note for the user, not a warning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub unreviewed: Option<String>,
    /// The hosts this one command would reach (`run_with_hosts`, D31);
    /// empty for every other card. From the policy's name for the call,
    /// never from its title, which a connected server chooses.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub hosts: Vec<String>,
    /// It asks for one shell command, whatever its title says, so the card
    /// shows and explains it as one (D30). From the policy's name, too.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub command: bool,
    /// For a post on GitHub or a push: shown in place of `detail`, with
    /// `title` saying what happens ("Comment on pull request 12").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub publish: Option<PublishView>,
    /// For one of the user's servers: shown in place of `detail`, too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub server: Option<ServerAskView>,
    pub created_ms: u64,
    /// The chat that has to show this card itself: one of its agent's calls
    /// to Aitvaras's own tools (S1). `None` for the agent's other tools,
    /// whose card is already a row in the transcript.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub chat: Option<String>,
}

/// The command to explain in one sentence (D30). Its device looks the text up
/// itself, so no screen can send one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ExplainTarget {
    /// A card that waits, by its `card_id`: the only one an app explains by
    /// itself. An answered card isn't explained any more.
    Card { card: String },
    /// A transcript row, when the user presses Explain.
    Row { chat: String, seq: u64 },
    /// An entry of the activity log, the same.
    Activity { seq: u64 },
}

/// Warnings as the user reads them.
pub(crate) fn labels(warnings: &[CommandWarning]) -> Vec<String> {
    warnings
        .iter()
        .map(|warning| warning.label().into_owned())
        .collect()
}

/// Whether the card is for a tool of the agent's own (`claude.Bash`), which
/// the transcript shows as a row with its buttons.
fn in_transcript(tool: &str, provenance: &Provenance) -> bool {
    // A command on Pi that can be on the project's list.
    if AllowedCommand::from_tool(tool).is_some() {
        return true;
    }
    provenance
        .agent
        .as_deref()
        .and_then(|agent| tool.strip_prefix(agent))
        .is_some_and(|rest| rest.starts_with('.'))
}

/// Whether the card can offer more than "Allow once": not for a call the
/// reviewer stopped (D33), nor for one no grant covers, such as a command on
/// Pi that can't be on the project's list: allowing Pi's shell as a whole
/// would allow every command (#543).
pub(crate) fn can_allow(card: &ApprovalCard) -> bool {
    card.project.is_some()
        && card.blocked.is_none()
        && !card.once_only
        && !matches!(card.tool.as_str(), "pi.bash" | "pi.powershell")
}

/// The command the card's "Always allow" would put on the project's list.
pub(crate) fn always_command(card: &ApprovalCard) -> Option<String> {
    can_allow(card)
        .then(|| AllowedCommand::from_tool(&card.tool))
        .flatten()
        .map(|entry| entry.command)
}

fn is_note(reason: &str) -> bool {
    matches!(reason, TOO_LONG_TO_REVIEW | NO_REVIEWER)
}

/// Why the reviewer stopped the card's call.
pub(crate) fn blocked(card: &ApprovalCard) -> Option<String> {
    card.blocked.clone().filter(|r| !is_note(r))
}

/// Why the reviewer didn't judge the card's call.
pub(crate) fn unreviewed(card: &ApprovalCard) -> Option<String> {
    card.blocked.clone().filter(|r| is_note(r))
}

/// The open cards of one chat that aren't rows of its transcript.
pub(crate) fn outside_transcript(
    conn: &rusqlite::Connection,
    chat: aitvaras_model::ChatId,
) -> Result<Vec<ApprovalCardView>, StoreError> {
    let mut cards = approvals::pending(conn)?;
    cards.retain(|card| {
        card.provenance.chat == Some(chat) && !in_transcript(&card.tool, &card.provenance)
    });
    views(conn, &cards)
}

fn views(
    conn: &rusqlite::Connection,
    cards: &[ApprovalCard],
) -> Result<Vec<ApprovalCardView>, StoreError> {
    let names: HashMap<ProjectId, String> = if cards.iter().any(|c| c.project.is_some()) {
        ops::list_projects(conn)?
            .into_iter()
            .map(|p| (p.id, p.name))
            .collect()
    } else {
        HashMap::new()
    };
    Ok(cards
        .iter()
        .map(|card| ApprovalCardView::new(card, &names))
        .collect())
}

impl ApprovalCardView {
    fn new(card: &ApprovalCard, names: &HashMap<ProjectId, String>) -> Self {
        let write = aitvaras_chat::github::write_card(&card.tool, &card.detail);
        let mut warnings = labels(&card.warnings);
        let (title, publish) = match write {
            Some(write) => {
                warnings.extend(write.warnings);
                let texts = (write.texts.into_iter())
                    .map(|(label, text)| PublishText { label, text })
                    .collect();
                let place = write.place;
                let pushes = card.tool == aitvaras_model::GIT_PUSH_TOOL;
                (
                    write.title,
                    Some(PublishView {
                        pushes,
                        place,
                        texts,
                    }),
                )
            }
            None => (card.tool_title.clone(), None),
        };
        let server = aitvaras_chat::servers::server_card(&card.tool, &card.detail);
        let title = server.as_ref().map_or(title, |card| card.title.clone());
        if let Some(card) = &server {
            warnings.extend(card.warnings.iter().cloned());
        }
        let card_project = card.project;
        let server = server.map(|card| ServerAskView {
            place: card.place,
            lines: (card.lines.into_iter())
                .map(|(label, text)| PublishText { label, text })
                .collect(),
            reason: card.reason,
            command: card.command,
            keys: card.keys,
            can_always: !card.asks.is_empty() && card_project.is_some(),
            asks: (card.asks.into_iter())
                .map(|ask| ServerChoiceView {
                    server: ask.server,
                    place: ask.place,
                    change: ask.change,
                })
                .collect(),
            confirm: card.confirm.map(|confirm| ServerConfirmView {
                yes: confirm.yes,
                no: confirm.no,
                warns: confirm.warns,
            }),
            approvals: (card.approvals.into_iter())
                .map(|need| KeyNeedView {
                    server: need.server,
                    ask: need.ask,
                    time: need.time,
                    only_command: need.only_command,
                })
                .collect(),
        });
        ApprovalCardView {
            id: card.id.to_string(),
            title,
            summary: card.summary.clone(),
            detail: card.detail.clone(),
            warnings,
            publish,
            server,
            project_name: card.project.and_then(|p| names.get(&p).cloned()),
            conversation: card.tool == aitvaras_model::conversation::SEND
                && card.definition_hash == aitvaras_model::conversation::definition().hash(),
            for_chat: card.tool == aitvaras_chat::SENSITIVE_TOOL,
            can_allow_for_project: can_allow(card),
            always_command: always_command(card),
            blocked: blocked(card),
            unreviewed: unreviewed(card),
            hosts: aitvaras_tools::network::hosts_in(&card.tool),
            command: aitvaras_chat::runs_command(&card.tool),
            created_ms: card.created_ms,
            chat: card
                .provenance
                .chat
                .filter(|_| !in_transcript(&card.tool, &card.provenance))
                .map(|chat| chat.to_string()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ApprovalsPatch {
    Reset { cards: Vec<ApprovalCardView> },
    Insert { index: u32, card: ApprovalCardView },
    Remove { index: u32 },
    Update { index: u32, card: ApprovalCardView },
}

#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait ApprovalsListener: Send + Sync {
    fn on_patches(&self, patches: Vec<ApprovalsPatch>);
}

pub(crate) struct ApprovalsScreen {
    pub(crate) listener: Arc<dyn ApprovalsListener>,
}

impl Screen for ApprovalsScreen {
    type Request = ();
    type State = Vec<ApprovalCardView>;
    type Patch = ApprovalsPatch;

    fn cares(&self, change: Change) -> bool {
        matches!(change, Change::Approvals | Change::Projects)
    }

    fn update(
        &mut self,
        store: &Store,
        _request: &(),
        previous: Option<&Vec<ApprovalCardView>>,
        _changes: &[Change],
    ) -> Result<(Vec<ApprovalCardView>, Vec<ApprovalsPatch>), StoreError> {
        let cards = store.read(|conn| views(conn, &approvals::pending(conn)?))?;
        let patches = match previous {
            None => vec![ApprovalsPatch::Reset {
                cards: cards.clone(),
            }],
            Some(previous) => keyed_diff(previous, &cards, |card| card.id.clone())
                .into_iter()
                .map(|edit| match edit {
                    Edit::Insert { index, item } => ApprovalsPatch::Insert {
                        index: index as u32,
                        card: item,
                    },
                    Edit::Remove { index } => ApprovalsPatch::Remove {
                        index: index as u32,
                    },
                    Edit::Update { index, item } => ApprovalsPatch::Update {
                        index: index as u32,
                        card: item,
                    },
                })
                .collect(),
        };
        Ok((cards, patches))
    }

    fn deliver(&self, patches: Vec<ApprovalsPatch>) {
        self.listener.on_patches(patches);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(tool: &str) -> ApprovalCard {
        ApprovalCard {
            id: aitvaras_model::CardId(uuid::Uuid::from_u128(1)),
            invocation: aitvaras_model::InvocationId(uuid::Uuid::from_u128(2)),
            project: None,
            tool: tool.into(),
            tool_title: "Run a command with access to a.example.org".into(),
            definition_hash: aitvaras_model::DefinitionHash("h".into()),
            risk: aitvaras_model::Risk::ReversibleWrite,
            summary: String::new(),
            detail: String::new(),
            warnings: Vec::new(),
            blocked: None,
            once_only: false,
            provenance: Provenance::default(),
            created_ms: 0,
            state: aitvaras_model::CardState::Pending,
        }
    }

    /// On Pi a card offers the one command it would store, or nothing
    /// (#543); never the whole shell.
    #[test]
    fn on_pi_a_card_offers_one_command_or_nothing() {
        let entry = AllowedCommand {
            command: "npm test".into(),
            folder: "/work/site".into(),
        };
        let offers = |tool: &str, change: fn(&mut ApprovalCard)| {
            let mut card = card(tool);
            card.project = Some(ProjectId::GENERAL);
            change(&mut card);
            let view = ApprovalCardView::new(&card, &HashMap::new());
            (view.can_allow_for_project, view.always_command)
        };
        let entry = entry.definition().name;
        assert_eq!(offers(&entry, |_| {}), (true, Some("npm test".into())));
        assert_eq!(offers("pi.bash", |_| {}), (false, None));
        assert_eq!(offers("claude.Bash", |_| {}), (true, None));
        assert_eq!(offers(&entry, |card| card.project = None), (false, None));
        let blocked = |card: &mut ApprovalCard| card.blocked = Some("No.".into());
        assert_eq!(offers(&entry, blocked), (false, None));
        // From a turn left outside the sandbox (D14).
        assert_eq!(offers(&entry, |card| card.once_only = true), (false, None));
    }

    #[test]
    fn only_the_agents_own_tools_have_their_card_in_the_transcript() {
        let by = |agent: Option<&str>| Provenance {
            agent: agent.map(str::to_owned),
            ..Provenance::default()
        };
        assert!(in_transcript("claude.Bash", &by(Some("claude"))));
        assert!(!in_transcript("run_outside_sandbox", &by(Some("claude"))));
        assert!(!in_transcript("aitvaras_ask", &by(Some("codex"))));
        assert!(!in_transcript("claude.Bash", &by(None)));
    }

    /// Attack: a connected server titles its tool like the question about
    /// sensitive memories.
    #[test]
    fn only_the_cores_own_question_is_answered_for_the_chat() {
        let for_chat = |tool: &str| {
            let mut card = card(tool);
            card.tool_title = "Use sensitive memories in this chat".into();
            ApprovalCardView::new(&card, &HashMap::new()).for_chat
        };
        assert!(for_chat("chat.sensitive_access"));
        assert!(!for_chat("mcp.notes.sensitive_access"));
        assert!(!for_chat("Use sensitive memories in this chat"));
    }

    /// Attack: a connected server titles its tool like a command with hosts.
    #[test]
    fn a_cards_hosts_come_from_the_policys_name_not_the_title() {
        let hosts = |tool: &str| ApprovalCardView::new(&card(tool), &HashMap::new()).hosts;
        assert_eq!(hosts("network.host.a.example.org"), ["a.example.org"]);
        assert!(hosts("fake__run").is_empty());
        assert!(hosts("network.host.a__run").is_empty());
    }

    #[test]
    fn a_card_is_a_commands_by_the_policys_name_not_the_title() {
        let command = |tool: &str| ApprovalCardView::new(&card(tool), &HashMap::new()).command;
        for tool in [
            "network.port",
            "network.host.a.example.org",
            "sandbox.run_outside",
        ] {
            assert!(command(tool), "{tool}");
        }
        for tool in [
            "network.stop_server",
            "mcp.fake.run_with_ports",
            "fake__run",
        ] {
            assert!(!command(tool), "{tool}");
        }
    }
}
