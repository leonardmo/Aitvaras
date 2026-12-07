//! One rollup of successful native edits for each turn.

use std::collections::BTreeSet;

use aitvaras_agents::transcript::{Row, ToolState};
use aitvaras_agents::{AgentKind, RequestKind};
use aitvaras_model::{
    ChatId, DecidedBy, InvocationId, Mode, Outcome, ProjectId, Provenance, Risk, Trigger,
};
use aitvaras_store::activity::{self, NewActivity};
use aitvaras_store::{StoreError, WriteCtx, chats};
use serde::{Deserialize, Serialize};

use crate::bridge::{agent_name, agent_title, edited_paths};

/// Stored at the start of a turn so a restart can roll up changes from
/// the transcript even if the agent never reported that the turn ended.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct EditAudit {
    pub(crate) first_seq: u64,
    pub(crate) invocation: InvocationId,
    pub(crate) mode: Mode,
    pub(crate) input: String,
    pub(crate) trigger: Trigger,
}

impl EditAudit {
    pub(crate) fn entry(
        &self,
        rows: &[Row],
        chat: ChatId,
        project: ProjectId,
        kind: AgentKind,
        device: String,
    ) -> Option<NewActivity> {
        let approvals: BTreeSet<&str> = rows
            .iter()
            .filter_map(|row| match row {
                Row::Card {
                    call: Some(call),
                    kind: RequestKind::Approval { .. },
                    ..
                } => Some(call.as_str()),
                _ => None,
            })
            .collect();
        let paths: BTreeSet<&str> = rows
            .iter()
            .filter_map(|row| match row {
                Row::Tool {
                    call,
                    name,
                    input,
                    state: ToolState::Succeeded,
                    ..
                } if !approvals.contains(call.as_str()) => Some(edited_paths(kind, name, input)),
                _ => None,
            })
            .flatten()
            .collect();
        if paths.is_empty() {
            return None;
        }
        let count = paths.len();
        let files = if count == 1 { "file" } else { "files" };
        Some(NewActivity {
            invocation: self.invocation,
            project: Some(project),
            tool: format!("{}.edits", agent_name(kind)),
            risk: Risk::ReversibleWrite,
            summary: format!("Edited {count} {files} ({})", agent_title(kind)),
            detail: Some(paths.into_iter().collect::<Vec<_>>().join("\n")),
            outcome: Outcome::Succeeded {
                decided_by: if self.mode == Mode::FullAccess {
                    DecidedBy::FullAccess
                } else {
                    DecidedBy::Policy
                },
            },
            provenance: Provenance {
                chat: Some(chat),
                agent: Some(agent_name(kind).to_owned()),
                input: Some(self.input.clone()),
                device: Some(device),
                trigger: self.trigger,
            },
        })
    }
}

/// Stores the rollup once and clears the active reference in the same commit.
/// A cancelled writer future may already have committed its transaction.
pub(crate) fn finish(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    entry: Option<NewActivity>,
) -> Result<(), StoreError> {
    if let Some(entry) = entry
        && activity::by_invocation(ctx.conn(), entry.invocation)?.is_none()
    {
        activity::append(ctx, entry)?;
    }
    chats::set_edit_audit(ctx, chat, None)
}
