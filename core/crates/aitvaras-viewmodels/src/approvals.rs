//! Waiting approval cards. A card leaves this list once it is answered.

use std::collections::HashMap;
use std::sync::Arc;

use aitvaras_model::{ApprovalCard, CommandWarning, ProjectId, Provenance, TOO_LONG_TO_REVIEW};
use aitvaras_store::{Change, Store, StoreError, approvals, ops};
use serde::{Deserialize, Serialize};

use crate::diff::{Edit, keyed_diff};
use crate::subscription::Screen;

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
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ffi", uniffi(default = false))]
    pub conversation: bool,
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
    pub created_ms: u64,
    /// The chat that has to show this card itself: one of its agent's calls
    /// to Aitvaras's own tools (S1). `None` for the agent's other tools,
    /// whose card is already a row in the transcript.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub chat: Option<String>,
}

/// Warnings as the user reads them.
pub(crate) fn labels(warnings: &[CommandWarning]) -> Vec<String> {
    warnings
        .iter()
        .map(|warning| warning.label().to_owned())
        .collect()
}

/// Whether the card is for a tool of the agent's own (`claude.Bash`), which
/// the transcript shows as a row with its buttons.
fn in_transcript(tool: &str, provenance: &Provenance) -> bool {
    provenance
        .agent
        .as_deref()
        .and_then(|agent| tool.strip_prefix(agent))
        .is_some_and(|rest| rest.starts_with('.'))
}

/// Whether the card offers "Always allow in this project": not for a call
/// the reviewer stopped (D33), nor for one no grant covers.
pub(crate) fn can_allow_for_project(card: &ApprovalCard) -> bool {
    card.project.is_some() && card.blocked.is_none() && !card.once_only
}

/// Why the reviewer stopped the card's call.
pub(crate) fn blocked(card: &ApprovalCard) -> Option<String> {
    card.blocked.clone().filter(|r| r != TOO_LONG_TO_REVIEW)
}

/// Why the reviewer didn't judge the card's call.
pub(crate) fn unreviewed(card: &ApprovalCard) -> Option<String> {
    card.blocked.clone().filter(|r| r == TOO_LONG_TO_REVIEW)
}

impl ApprovalCardView {
    fn new(card: &ApprovalCard, names: &HashMap<ProjectId, String>) -> Self {
        ApprovalCardView {
            id: card.id.to_string(),
            title: card.tool_title.clone(),
            summary: card.summary.clone(),
            detail: card.detail.clone(),
            warnings: labels(&card.warnings),
            project_name: card.project.and_then(|p| names.get(&p).cloned()),
            conversation: card.tool == aitvaras_model::conversation::SEND
                && card.definition_hash == aitvaras_model::conversation::definition().hash(),
            can_allow_for_project: can_allow_for_project(card),
            blocked: blocked(card),
            unreviewed: unreviewed(card),
            hosts: aitvaras_tools::network::hosts_in(&card.tool),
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
        let cards = store.read(|conn| {
            let cards = approvals::pending(conn)?;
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
                .collect::<Vec<_>>())
        })?;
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

    /// Attack: a connected server titles its tool like a command with hosts.
    #[test]
    fn a_cards_hosts_come_from_the_policys_name_not_the_title() {
        let hosts = |tool: &str| {
            let card = ApprovalCard {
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
            };
            ApprovalCardView::new(&card, &HashMap::new()).hosts
        };
        assert_eq!(hosts("network.host.a.example.org"), ["a.example.org"]);
        assert!(hosts("fake__run").is_empty());
        assert!(hosts("network.host.a__run").is_empty());
    }
}
