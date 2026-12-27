//! Rollups for each turn: the commands it ran (D30) and its successful
//! native edits.

use std::collections::{BTreeMap, BTreeSet};

use aitvaras_agents::transcript::{Row, ToolState};
use aitvaras_agents::{AgentKind, RequestKind};
use aitvaras_model::{
    ChatId, CommandWarning, DecidedBy, InvocationId, Mode, Outcome, ProjectId, Provenance, Risk,
    Trigger,
};
use aitvaras_store::activity::{self, NewActivity};
use aitvaras_store::{StoreError, WriteCtx, chats};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::bridge::{agent_name, agent_title, edited_paths, is_command, runs_outside, summarize};

/// Commands with warnings listed in an entry's detail.
const MAX_FLAGGED: usize = 50;

/// Stored at the start of a turn so a restart can roll up changes from
/// the transcript even if the agent never reported that the turn ended.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct EditAudit {
    pub(crate) first_seq: u64,
    /// The entry for its edits.
    pub(crate) invocation: InvocationId,
    /// The entry for its commands. Missing in turns an older version
    /// started.
    #[serde(default)]
    pub(crate) commands: Option<InvocationId>,
    pub(crate) mode: Mode,
    pub(crate) input: String,
    pub(crate) trigger: Trigger,
    /// It goes on with the turn before it, or repeats it.
    #[serde(default)]
    pub(crate) goes_on: bool,
}

impl EditAudit {
    /// The turn's entries: the commands it ran, then the files it edited.
    /// Calls with a card have an entry of their own already.
    pub(crate) fn entries(
        &self,
        rows: &[Row],
        chat: ChatId,
        project: ProjectId,
        kind: AgentKind,
        device: String,
    ) -> Vec<NewActivity> {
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
        let entry = |invocation, tool: &str, summary| NewActivity {
            invocation,
            project: Some(project),
            tool: format!("{}.{tool}", agent_name(kind)),
            risk: Risk::ReversibleWrite,
            summary,
            detail: None,
            warnings: Vec::new(),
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
                device: Some(device.clone()),
                trigger: self.trigger,
            },
        };
        let mut entries = Vec::new();

        let mut commands = 0;
        let mut counts: BTreeMap<CommandWarning, usize> = BTreeMap::new();
        let mut flagged = Vec::new();
        for row in rows {
            let Row::Tool {
                call,
                name,
                input,
                // One that was stopped or failed still ran.
                state: ToolState::Succeeded | ToolState::Failed | ToolState::Running,
                warnings,
                ..
            } = row
            else {
                continue;
            };
            if !is_command(kind, name) || runs_outside(name) || approvals.contains(call.as_str()) {
                continue;
            }
            commands += 1;
            for warning in warnings {
                *counts.entry(warning.kind()).or_default() += 1;
            }
            if !warnings.is_empty() {
                let labels: Vec<_> = warnings.iter().map(|w| w.label()).collect();
                flagged.push(format!("{}: {}", labels.join(", "), one_line(name, input)));
            }
        }
        if let (1.., Some(invocation)) = (commands, self.commands) {
            let noun = if commands == 1 { "command" } else { "commands" };
            let mut entry = entry(
                invocation,
                "commands",
                format!("Ran {commands} {noun} ({})", agent_title(kind)),
            );
            entry.warnings = counts
                .into_iter()
                .map(|(warning, count)| format!("{count} {}", warning.past()))
                .collect();
            let more = flagged.len().saturating_sub(MAX_FLAGGED);
            flagged.truncate(MAX_FLAGGED);
            if more > 0 {
                flagged.push(format!("and {more} more"));
            }
            entry.detail = (!flagged.is_empty()).then(|| flagged.join("\n"));
            entries.push(entry);
        }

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
        if !paths.is_empty() {
            let count = paths.len();
            let files = if count == 1 { "file" } else { "files" };
            let mut entry = entry(
                self.invocation,
                "edits",
                format!("Edited {count} {files} ({})", agent_title(kind)),
            );
            entry.detail = Some(paths.into_iter().collect::<Vec<_>>().join("\n"));
            entries.push(entry);
        }
        entries
    }
}

/// The command without the tool's name in front.
fn one_line(tool: &str, input: &Value) -> String {
    let line = summarize(tool, input);
    match line.strip_prefix(tool).and_then(|l| l.strip_prefix(": ")) {
        Some(rest) => rest.to_owned(),
        None => line,
    }
}

/// Stores the rollups once and clears the active reference in the same commit.
/// A cancelled writer future may already have committed its transaction.
pub(crate) fn finish(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    entries: Vec<NewActivity>,
) -> Result<(), StoreError> {
    for entry in entries {
        if activity::by_invocation(ctx.conn(), entry.invocation)?.is_none() {
            activity::append(ctx, entry)?;
        }
    }
    chats::set_edit_audit(ctx, chat, None)
}
