//! Waiting approval cards. A card leaves this list once it is answered.

use std::collections::HashMap;
use std::sync::Arc;

use aitvaras_model::{ApprovalCard, CommandWarning, ProjectId};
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
    pub created_ms: u64,
    /// The chat whose agent asked, where one did: the card shows in that
    /// chat too, not only on the Activity page (S1).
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
            can_allow_for_project: card.project.is_some() && card.blocked.is_none(),
            blocked: card.blocked.clone(),
            created_ms: card.created_ms,
            chat: card.provenance.chat.map(|chat| chat.to_string()),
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
