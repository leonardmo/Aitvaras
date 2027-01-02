//! Transcript rows from the live event stream (D11, #95).
//!
//! A pure reducer: the chat layer records what the user sent, feeds every
//! [`AgentEvent`] in order, and gets the rows the chat shows. It never
//! reads native session files. It also remembers which rows changed, so the
//! chat layer stores only those ([`Transcript::take_changed`]).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use aitvaras_model::{
    CONFIGURATION_PROPOSAL_TOOL, CommandWarning, RESULT_NOTE, history_call,
    is_configuration_proposal_call, is_memory_call, suggested,
};
use uuid::Uuid;

use crate::event::{
    AgentEvent, CompactTrigger, InputId, PlanStep, RequestId, RequestKind, Role, ToolStatus,
    TurnOrigin, TurnOutcome, WakeReason,
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolState {
    Running,
    WaitingForApproval,
    Succeeded,
    Failed,
    Denied { reason: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Marker {
    /// A turn the agent started itself.
    Autonomous(WakeReason),
    Compacted(CompactTrigger),
    /// The turn ended without completing.
    Stopped(TurnOutcome),
    /// The turn was cut off by a lost connection, and a new one went on.
    Reconnected,
    /// The turn ended after a tool call without an answer.
    StoppedWithoutAnswer,
    /// A message from Aitvaras itself, such as a setup problem ("Claude Code
    /// isn't installed").
    Notice(String),
    /// A concurrent native edit in a shared folder.
    Overlap(String),
    /// A catch-up handover went out with the next message after the agent
    /// was switched (#282): how many messages it covers, how it was made,
    /// the exact text and the transcript file it names.
    CaughtUp {
        count: u64,
        how: Handover,
        text: String,
        file: String,
    },
}

/// How a catch-up handover was made.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Handover {
    Full,
    Shortened,
    /// Summarized by the agent named.
    Summarized(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "row")]
pub enum Row {
    Conversation {
        message: aitvaras_model::conversation::Message,
    },
    User {
        input: InputId,
        text: String,
        accepted: bool,
        /// Left out when empty, so rows from before attachments (and
        /// their mirrors' signatures) stay as they were.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<crate::AttachmentRef>,
        /// Sent into the turn that ran, and read there.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        into_turn: bool,
    },
    Assistant {
        item: String,
        text: String,
        commentary: bool,
        /// Next messages for the user, cut out of `text`
        /// ([`aitvaras_model::suggested`]).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        suggestions: Vec<String>,
    },
    Tool {
        call: String,
        name: String,
        input: Value,
        state: ToolState,
        output: String,
        /// What a command deserves a second look for (D30).
        #[serde(
            default,
            skip_serializing_if = "Vec::is_empty",
            deserialize_with = "CommandWarning::read_list"
        )]
        warnings: Vec<CommandWarning>,
        /// Why the Auto reviewer would have stopped the call, when it ran
        /// in Full access (D33). Information only: the call already ran.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        flagged: Option<String>,
    },
    /// A local command with its output attached (#43).
    Command {
        input: Option<InputId>,
        command: String,
        output: String,
    },
    Card {
        request: RequestId,
        call: Option<String>,
        kind: RequestKind,
        answered: bool,
        /// How it was settled; `None` while it waits, and in rows from
        /// before this was kept.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        decision: Option<CardDecision>,
        /// What the command it asks for deserves a second look for (D30).
        #[serde(
            default,
            skip_serializing_if = "Vec::is_empty",
            deserialize_with = "CommandWarning::read_list"
        )]
        warnings: Vec<CommandWarning>,
    },
    Marker(Marker),
}

/// What became of a request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CardDecision {
    pub how: Decided,
    /// The other device the user answered on, by its name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Decided {
    /// The call ran, or the plan was approved.
    Allowed,
    /// The call didn't run, or the plan goes back to the agent.
    Denied,
    /// Questions got their answers.
    Answered,
    /// The agent stopped waiting before anyone decided.
    GivenUp,
}

/// The name of the tool row that keeps the agent's step list. Its input is
/// `{"steps": [PlanStep]}`; each turn has at most one, updated in place.
pub const PLAN_TOOL: &str = "Plan";

/// When a row was first stored and last changed (Unix ms), kept beside it
/// in its JSON as `"at": [started, changed]`. Rows from before that, and
/// markers, have none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowTimes {
    pub started_ms: u64,
    pub changed_ms: u64,
}

impl RowTimes {
    /// The row's JSON with these times.
    pub fn write(self, row: &Row) -> serde_json::Result<String> {
        self.write_with_thinking(row, None)
    }

    /// Keep a displayed reasoning summary beside the row, outside the
    /// message or tool payload that can be replayed to an agent.
    pub fn write_with_thinking(
        self,
        row: &Row,
        thinking: Option<&str>,
    ) -> serde_json::Result<String> {
        let mut json = serde_json::to_value(row)?;
        // A marker's JSON is read as a map with one key besides its tag.
        if !matches!(row, Row::Marker(_))
            && let Value::Object(fields) = &mut json
        {
            if let Some(summary) = thinking {
                fields.insert("thinking".into(), Value::from(summary));
            }
            fields.insert(
                "at".into(),
                Value::from(vec![self.started_ms, self.changed_ms]),
            );
        }
        serde_json::to_string(&json)
    }

    pub fn read(json: &str) -> Option<Self> {
        #[derive(Deserialize)]
        struct At {
            at: (u64, u64),
        }
        let At { at } = serde_json::from_str(json).ok()?;
        Some(RowTimes {
            started_ms: at.0,
            changed_ms: at.1,
        })
    }
}

/// The input a row keeps. A memory tool's row names the memories only, so a
/// memory's text is gone once it is erased (D20).
fn kept_input(tool: &str, input: &Value) -> Value {
    if let Some(name) = history_call(tool, input) {
        return serde_json::json!({"name":name});
    }
    if is_configuration_proposal_call(tool, input) {
        return serde_json::json!({"name": CONFIGURATION_PROPOSAL_TOOL});
    }
    if !is_memory_call(tool, input) {
        return input.clone();
    }
    let mut kept = memory_ids(&input.to_string());
    if let Some(name) = input["name"].as_str().or(input["tool"].as_str())
        && is_memory_call(name, &Value::Null)
    {
        // Through `call_tool`: its result is recognized by this.
        kept["name"] = Value::from(name);
    }
    kept
}

/// The IDs in a memory tool's input or result, and nothing else of it.
fn memory_ids(text: &str) -> Value {
    let mut ids: Vec<String> = Vec::new();
    for word in text.split(|c: char| !c.is_ascii_alphanumeric() && c != '-') {
        if word.len() == 36 && Uuid::try_parse(word).is_ok() && !ids.iter().any(|id| id == word) {
            ids.push(word.to_owned());
        }
    }
    serde_json::json!({ "memories": ids })
}

/// The ID of the proposal a call made; the rest of its answer isn't kept.
fn proposal_id(text: &str) -> String {
    text.rsplit_once("Proposal ID: ")
        .and_then(|(_, id)| Uuid::try_parse(id.trim().get(..36)?).ok())
        .map_or_else(String::new, |id| id.to_string())
}

/// Keep only typed result references. UUIDs in titles, memory text and
/// error strings are not references.
fn memory_result(text: &str) -> Value {
    let Ok(result) = serde_json::from_str::<Value>(text) else {
        return Value::Null;
    };
    let id = |value: &Value| value.as_str().and_then(|id| Uuid::try_parse(id).ok());
    if let Some(receipt) = id(&result["receipt"]) {
        return serde_json::json!({ "receipt": receipt });
    }
    let mut ids = Vec::new();
    if let Some(memories) = result["memories"].as_array() {
        ids.extend(memories.iter().filter_map(|memory| id(&memory["id"])));
    } else {
        ids.extend(
            ["saved", "changed", "trashed"]
                .iter()
                .find_map(|key| id(&result[key])),
        );
    }
    serde_json::json!({ "memories": ids, "change": id(&result["change"]) })
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Transcript {
    rows: Vec<Row>,
    /// Text streaming in before its message completes.
    streaming: String,
    /// The current turn's step list, by row.
    #[serde(skip)]
    plan: Option<usize>,
    /// Indices of rows added or changed since the last `take_changed`.
    #[serde(skip)]
    changed: BTreeSet<usize>,
}

impl Transcript {
    /// Replaces the opaque tool acknowledgement with the refs kept by
    /// this launch. Neither the acknowledgement nor arbitrary tool text
    /// is retained in the transcript.
    pub fn resolve_memory_receipt(
        &mut self,
        call: &str,
        lookup: impl FnOnce(aitvaras_model::InvocationId) -> Option<aitvaras_model::MemoryReceipt>,
    ) {
        let Some(index) = self.tool(call) else { return };
        let Row::Tool {
            name,
            input,
            output,
            state,
            ..
        } = &mut self.rows[index]
        else {
            return;
        };
        if *state != ToolState::Succeeded || !is_memory_call(name, input) {
            return;
        }
        let receipt = serde_json::from_str::<Value>(output)
            .ok()
            .and_then(|value| value["receipt"].as_str()?.parse().ok());
        let Some(receipt) = receipt else { return };
        let expected = input["name"].as_str().unwrap_or(name);
        let suffix = |tool: &str| {
            tool.rsplit_once(aitvaras_model::MEMORY_TOOLS)
                .map(|(_, suffix)| suffix.to_owned())
        };
        let resolved = lookup(receipt).filter(|receipt| suffix(expected) == suffix(&receipt.tool));
        *output = if let Some(resolved) = resolved
            && let Some((primary, replacements)) = resolved.effects.split_first()
        {
            serde_json::json!({
                "memories": [primary.memory],
                "change": primary.change,
                "approved": resolved.approved,
                "replacements": replacements,
            })
            .to_string()
        } else {
            serde_json::json!({ "memories": [] }).to_string()
        };
        self.changed.insert(index);
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// The current turn's plan is updated in place.
    pub fn plan_index(&self) -> Option<usize> {
        self.plan
    }

    /// The text that streams in, without suggestions for the user.
    pub fn streaming(&self) -> &str {
        suggested::so_far(&self.streaming)
    }

    /// Indices of the rows added or changed since the last call, in order.
    pub fn take_changed(&mut self) -> Vec<usize> {
        std::mem::take(&mut self.changed).into_iter().collect()
    }

    /// The user sent this. The row exists before the agent confirms it.
    pub fn user_sent(&mut self, input: InputId, text: impl Into<String>) {
        self.user_sent_with(input, text, Vec::new());
    }

    /// [`Transcript::user_sent`] with attachments.
    pub fn user_sent_with(
        &mut self,
        input: InputId,
        text: impl Into<String>,
        attachments: Vec<crate::AttachmentRef>,
    ) {
        self.push(Row::User {
            input,
            text: text.into(),
            accepted: false,
            attachments,
            into_turn: false,
        });
    }

    /// The agent read a message of the user inside the running turn.
    pub fn user_joined(
        &mut self,
        input: InputId,
        text: impl Into<String>,
        attachments: Vec<crate::AttachmentRef>,
    ) {
        self.flush_streaming();
        self.push(Row::User {
            input,
            text: text.into(),
            accepted: true,
            attachments,
            into_turn: true,
        });
    }

    /// Takes back a message that couldn't be stored, so it never reaches
    /// the agent or gets stored later. Only the last row can be taken back.
    pub fn withdraw(&mut self, id: InputId) -> bool {
        let last = self.rows.len().checked_sub(1);
        match (last, self.rows.last()) {
            (Some(index), Some(Row::User { input, .. })) if *input == id => {
                self.rows.pop();
                self.changed.remove(&index);
                true
            }
            _ => false,
        }
    }

    /// Takes back a notice that couldn't be stored with the turn it
    /// starts. Only the last row can be taken back.
    pub fn withdraw_notice(&mut self, text: &str) -> bool {
        self.withdraw_marker(&Marker::Notice(text.to_owned()))
    }

    /// Takes back the last row if it is `marker` (a turn's opening marker
    /// that couldn't be stored).
    pub fn withdraw_marker(&mut self, marker: &Marker) -> bool {
        let last = self.rows.len().checked_sub(1);
        match (last, self.rows.last()) {
            (Some(index), Some(Row::Marker(last))) if last == marker => {
                self.rows.pop();
                self.changed.remove(&index);
                true
            }
            _ => false,
        }
    }

    /// Adds a marker the event stream doesn't produce (a setup problem, a
    /// crash, the app quitting mid-turn). Streaming text before it is kept.
    pub fn add_marker(&mut self, marker: Marker) {
        self.flush_streaming();
        self.push(Row::Marker(marker));
    }

    /// Adds a marker that comes from beside the turn: text that streams now
    /// goes on below it, in one piece.
    pub fn add_note(&mut self, marker: Marker) {
        self.push(Row::Marker(marker));
    }

    /// Says otherwise how a turn ended. Whether the row at `index` is such an
    /// end.
    pub fn restate_stop(&mut self, index: usize, marker: Marker) -> bool {
        let Some(Row::Marker(stop @ Marker::Stopped(_))) = self.rows.get_mut(index) else {
            return false;
        };
        *stop = marker;
        self.changed.insert(index);
        true
    }

    /// Puts the reviewer's warning on the row of `call`, a call that ran in
    /// Full access (D33). Whether the row is still here: an earlier
    /// session's rows are stored and no longer held.
    pub fn flag(&mut self, call: &str, reason: &str) -> bool {
        let found = self
            .rows
            .iter()
            .rposition(|row| matches!(row, Row::Tool { call: this, .. } if this == call));
        let Some(index) = found else {
            return false;
        };
        if let Row::Tool { flagged, .. } = &mut self.rows[index] {
            *flagged = Some(reason.to_owned());
            self.changed.insert(index);
        }
        true
    }

    /// Notes how the latest card for `id` was settled, the first time.
    pub fn decide(&mut self, id: &RequestId, how: CardDecision) {
        for (index, row) in self.rows.iter_mut().enumerate().rev() {
            if let Row::Card {
                request,
                decision,
                answered,
                ..
            } = row
                && request == id
            {
                if !*answered {
                    *decision = Some(how);
                    self.changed.insert(index);
                }
                return;
            }
        }
    }

    /// Puts a command's warnings (D30) on the rows `event` just made.
    pub fn warn(&mut self, event: &AgentEvent, found: &[CommandWarning]) {
        let (id, for_call) = match event {
            AgentEvent::ToolStarted { call, .. } => (None, Some(call)),
            AgentEvent::Request { id, call, .. } => (Some(id), call.as_ref()),
            _ => return,
        };
        if found.is_empty() {
            return;
        }
        for (index, row) in self.rows.iter_mut().enumerate().rev() {
            match row {
                Row::Tool { call, warnings, .. } if Some(&*call) == for_call => {
                    *warnings = found.to_vec();
                    self.changed.insert(index);
                    // The call's card, if any, comes after it.
                    break;
                }
                Row::Card {
                    request, warnings, ..
                } if Some(&*request) == id => {
                    *warnings = found.to_vec();
                    self.changed.insert(index);
                    if for_call.is_none() {
                        break;
                    }
                }
                _ => {}
            }
        }
    }

    /// Puts `text` in place of a call's output; false for a call without a
    /// row. For output that keeps only its end.
    pub fn replace_output(&mut self, call: &str, text: String) -> bool {
        let Some(index) = self.tool(call) else {
            return false;
        };
        if let Row::Tool { output, .. } = &mut self.rows[index] {
            *output = text;
            self.changed.insert(index);
        }
        true
    }

    pub fn apply(&mut self, event: &AgentEvent) {
        match event {
            AgentEvent::TurnStarted {
                origin: TurnOrigin::User,
            } => self.plan = None,
            AgentEvent::TurnStarted {
                origin: TurnOrigin::Autonomous(reason),
            } => {
                self.plan = None;
                self.push(Row::Marker(Marker::Autonomous(*reason)));
            }
            AgentEvent::InputAccepted { input } => self.accept(*input),
            AgentEvent::TextDelta { text, .. } => self.streaming.push_str(text),
            AgentEvent::Message {
                item,
                role: Role::Assistant,
                text,
                commentary,
                ..
            } => {
                self.streaming.clear();
                let (text, suggestions) = suggested::split(text);
                self.push(Row::Assistant {
                    item: item.clone(),
                    text: text.to_owned(),
                    commentary: *commentary,
                    suggestions,
                });
            }
            AgentEvent::Message {
                role: Role::User,
                input: Some(input),
                ..
            } => self.accept(*input),
            AgentEvent::Message {
                role: Role::User,
                input: None,
                ..
            } => {}
            AgentEvent::PlanUpdated { steps } => self.plan_updated(steps),
            // Claude's step list: PlanUpdated has it.
            AgentEvent::ToolStarted { name, input, .. }
                if name == "TodoWrite" && input["todos"].is_array() => {}
            AgentEvent::ToolStarted { name, .. } if crate::steps::is_call(name) => {}
            AgentEvent::ToolStarted { call, name, input } => {
                if self.tool(call).is_none() {
                    self.flush_streaming();
                    self.push(Row::Tool {
                        call: call.clone(),
                        name: name.clone(),
                        input: kept_input(name, input),
                        state: ToolState::Running,
                        output: String::new(),
                        warnings: Vec::new(),
                        flagged: None,
                    });
                }
            }
            AgentEvent::ToolOutput { call, text } => {
                if let Some(index) = self.tool(call)
                    && let Row::Tool {
                        name,
                        input,
                        output,
                        ..
                    } = &mut self.rows[index]
                    && history_call(name, input).is_none()
                    && !is_memory_call(name, input)
                    && !is_configuration_proposal_call(name, input)
                {
                    output.push_str(text);
                    self.changed.insert(index);
                }
            }
            AgentEvent::ToolFinished {
                call,
                status,
                output,
            } => {
                let state = match status {
                    ToolStatus::Succeeded => ToolState::Succeeded,
                    ToolStatus::Failed => ToolState::Failed,
                    ToolStatus::Denied { reason } => ToolState::Denied {
                        reason: reason.clone(),
                    },
                };
                if let Some(index) = self.tool(call)
                    && let Row::Tool {
                        name,
                        input,
                        state: current,
                        output: shown,
                        ..
                    } = &mut self.rows[index]
                {
                    *current = state;
                    // The final output is complete; live output can miss
                    // chunks (Codex doesn't stream the first one).
                    if let Some(text) = output_text(output) {
                        *shown = if is_memory_call(name, input) {
                            memory_result(&text).to_string()
                        } else if is_configuration_proposal_call(name, input) {
                            proposal_id(&text)
                        } else if history_call(name, input).is_some() {
                            String::new()
                        } else {
                            text
                        };
                    }
                    self.changed.insert(index);
                }
            }
            AgentEvent::Request { id, call, kind } => {
                if let (Some(call), RequestKind::Approval { tool, input }) = (call, kind) {
                    match self.tool(call) {
                        Some(index) => {
                            if let Row::Tool { state, .. } = &mut self.rows[index] {
                                *state = ToolState::WaitingForApproval;
                                self.changed.insert(index);
                            }
                        }
                        None => self.push(Row::Tool {
                            call: call.clone(),
                            name: tool.clone(),
                            input: kept_input(tool, input),
                            state: ToolState::WaitingForApproval,
                            output: String::new(),
                            warnings: Vec::new(),
                            flagged: None,
                        }),
                    }
                }
                self.push(Row::Card {
                    request: id.clone(),
                    call: call.clone(),
                    kind: match kind {
                        RequestKind::Approval { tool, input } => RequestKind::Approval {
                            tool: tool.clone(),
                            input: kept_input(tool, input),
                        },
                        other => other.clone(),
                    },
                    answered: false,
                    decision: None,
                    warnings: Vec::new(),
                });
            }
            AgentEvent::RequestResolved { id } => {
                // The tool row stays and runs on (#57); only the card closes.
                // An agent that starts again uses its IDs again: the newest
                // card is the one it means, as in `decide`.
                let mut call = None;
                for (index, row) in self.rows.iter_mut().enumerate().rev() {
                    if let Row::Card {
                        request,
                        call: card_call,
                        answered,
                        ..
                    } = row
                        && request == id
                    {
                        *answered = true;
                        call = card_call.clone();
                        self.changed.insert(index);
                        break;
                    }
                }
                if let Some(call) = call
                    && let Some(index) = self.tool(&call)
                    && let Row::Tool { state, .. } = &mut self.rows[index]
                    && *state == ToolState::WaitingForApproval
                {
                    *state = ToolState::Running;
                    self.changed.insert(index);
                }
            }
            AgentEvent::CommandOutput {
                input,
                command,
                output,
            } => self.command(*input, command, output),
            AgentEvent::Compacted { trigger, .. } => {
                self.push(Row::Marker(Marker::Compacted(*trigger)))
            }
            AgentEvent::TurnEnded {
                outcome,
                without_answer,
                ..
            } => {
                self.flush_streaming();
                if *outcome != TurnOutcome::Completed {
                    self.push(Row::Marker(Marker::Stopped(outcome.clone())));
                } else if *without_answer {
                    self.push(Row::Marker(Marker::StoppedWithoutAnswer));
                }
            }
            AgentEvent::SessionStarted { .. }
            | AgentEvent::Setup(_)
            | AgentEvent::ThinkingDelta { .. }
            | AgentEvent::Usage(_)
            | AgentEvent::ContextAdded { .. }
            | AgentEvent::InputsCarried { .. }
            | AgentEvent::RateLimit(_)
            | AgentEvent::Retrying { .. }
            | AgentEvent::CallGivenUp { .. }
            | AgentEvent::TurnUnread { .. }
            | AgentEvent::Compacting { .. }
            | AgentEvent::Exited { .. } => {}
        }
    }

    fn plan_updated(&mut self, steps: &[PlanStep]) {
        let row = Row::Tool {
            call: String::new(),
            name: PLAN_TOOL.into(),
            input: serde_json::json!({ "steps": steps }),
            state: ToolState::Succeeded,
            output: String::new(),
            warnings: Vec::new(),
            flagged: None,
        };
        match self.plan {
            Some(index) if index < self.rows.len() => {
                if self.rows[index] != row {
                    self.rows[index] = row;
                    self.changed.insert(index);
                }
            }
            _ => {
                self.flush_streaming();
                self.plan = Some(self.rows.len());
                self.push(row);
            }
        }
    }

    /// Reserve a slot for a conversation row already committed by the writer.
    pub fn stored_message(&mut self, message: aitvaras_model::conversation::Message) {
        self.rows.push(Row::Conversation { message });
    }

    fn push(&mut self, row: Row) {
        self.changed.insert(self.rows.len());
        self.rows.push(row);
    }

    fn accept(&mut self, id: InputId) {
        for (index, row) in self.rows.iter_mut().enumerate() {
            if let Row::User {
                input, accepted, ..
            } = row
                && *input == id
                && !*accepted
            {
                *accepted = true;
                self.changed.insert(index);
            }
        }
    }

    fn tool(&self, id: &str) -> Option<usize> {
        self.rows
            .iter()
            .rposition(|row| matches!(row, Row::Tool { call, .. } if call == id))
    }

    fn command(&mut self, input: Option<InputId>, command: &str, output: &str) {
        let existing = self.rows.iter().position(|row| match (row, input) {
            (Row::Command { input: Some(a), .. }, Some(b)) => *a == b,
            (Row::User { input: a, .. }, Some(b)) => *a == b,
            _ => false,
        });
        let row = Row::Command {
            input,
            command: command.to_owned(),
            output: output.to_owned(),
        };
        match existing {
            Some(index) => {
                self.rows[index] = row;
                self.changed.insert(index);
            }
            None => self.push(row),
        }
    }

    /// Partial text from an interrupted or failed stream is kept, never cut.
    fn flush_streaming(&mut self) {
        if !self.streaming.trim().is_empty() {
            let text = std::mem::take(&mut self.streaming);
            self.push(Row::Assistant {
                item: String::new(),
                text: suggested::split(suggested::so_far(&text)).0.to_owned(),
                commentary: true,
                suggestions: Vec::new(),
            });
        }
        self.streaming.clear();
    }
}

/// A tool's final output as text: a string, or the text blocks of a
/// content array. Without the gateway's note, which is for the model.
fn output_text(output: &Value) -> Option<String> {
    match output {
        Value::String(text) => {
            let noted = text.strip_prefix(RESULT_NOTE);
            Some(without_note(noted.map_or(text.as_str(), str::trim_start)))
        }
        Value::Array(blocks) => {
            let noted = blocks
                .first()
                .is_some_and(|block| block["text"] == RESULT_NOTE);
            let texts: Vec<&str> = blocks
                .iter()
                .skip(usize::from(noted))
                .filter(|block| block["type"] == "text")
                .filter_map(|block| block["text"].as_str())
                .collect();
            let joined = texts.join("\n");
            // Aitvaras's own search has it before its results.
            let shown = joined.strip_prefix(RESULT_NOTE).filter(|_| !noted);
            (!texts.is_empty()).then(|| without_note(shown.map_or(&joined, str::trim_start)))
        }
        _ => None,
    }
}

/// Aitvaras's own tools answer with an object whose first field is the note.
fn without_note(text: &str) -> String {
    let field = format!("{{\"note\":{},", Value::from(RESULT_NOTE));
    match text.strip_prefix(&field) {
        Some(rest) => format!("{{{rest}"),
        None => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{InputId, ToolStatus};

    /// An agent that starts again counts its requests from the first once
    /// more. Nobody answered the card its crash left behind.
    #[test]
    fn a_request_id_used_again_leaves_the_first_card_alone() {
        let mut transcript = Transcript::default();
        let id = RequestId("0".into());
        for command in ["rm -rf build", "npm test"] {
            transcript.apply(&AgentEvent::Request {
                id: id.clone(),
                call: None,
                kind: RequestKind::Approval {
                    tool: "Bash".into(),
                    input: serde_json::json!({ "command": command }),
                },
            });
        }
        let answered = |transcript: &Transcript| {
            let cards = transcript.rows().iter().filter_map(|row| match row {
                Row::Card { answered, .. } => Some(*answered),
                _ => None,
            });
            cards.collect::<Vec<_>>()
        };
        // Said twice, as an agent may: still only the one it is about.
        for _ in 0..2 {
            transcript.apply(&AgentEvent::RequestResolved { id: id.clone() });
            assert_eq!(answered(&transcript), [false, true]);
        }
    }

    /// The gateway's note is for the model; the user sees the answer alone.
    #[test]
    fn the_note_before_a_result_isnt_shown() {
        let block = |text: &str| serde_json::json!({"type": "text", "text": text});
        let shown = |output: Value| output_text(&output);
        let noted = serde_json::json!([block(RESULT_NOTE), block("milk")]);
        assert_eq!(shown(noted).as_deref(), Some("milk"));
        let joined = format!("{RESULT_NOTE}\nmilk");
        assert_eq!(shown(joined.into()).as_deref(), Some("milk"));
        // Only the gateway's own: a second one came with the result.
        let twice = serde_json::json!([block(RESULT_NOTE), block(RESULT_NOTE)]);
        assert_eq!(shown(twice).as_deref(), Some(RESULT_NOTE));
        // The web search has it in the same block as its results.
        let search = serde_json::json!([block(&format!("{RESULT_NOTE}\n\nResults"))]);
        assert_eq!(shown(search).as_deref(), Some("Results"));
        // Aitvaras's own tools have it in their answer.
        let own = serde_json::json!({"note": RESULT_NOTE, "source": "x"}).to_string();
        assert_eq!(
            shown(own.clone().into()).as_deref(),
            Some(r#"{"source":"x"}"#)
        );
        let own = serde_json::json!([block(&own)]);
        assert_eq!(shown(own).as_deref(), Some(r#"{"source":"x"}"#));
        // Only where the gateway puts it.
        let later = serde_json::json!([block("milk"), block(RESULT_NOTE)]);
        assert!(shown(later).unwrap().contains(RESULT_NOTE));
        assert_eq!(shown(" milk".into()).as_deref(), Some(" milk"));
    }

    #[test]
    fn history_reads_never_copy_the_other_chats_text_into_transcripts() {
        for name in [
            "mcp__aitvaras__aitvaras_project_chats",
            "mcp__aitvaras__aitvaras_read_project_chat",
            "mcp__aitvaras__call_tool",
        ] {
            let mut t = Transcript::default();
            let input =
                serde_json::json!({"name":"aitvaras_search_project_chats","query":"needle"});
            t.apply(&AgentEvent::ToolStarted {
                call: "read".into(),
                name: name.into(),
                input,
            });
            t.apply(&AgentEvent::ToolOutput {
                call: "read".into(),
                text: "needle".into(),
            });
            t.apply(&AgentEvent::ToolFinished {
                call: "read".into(),
                status: ToolStatus::Succeeded,
                output: Value::from("needle"),
            });
            assert!(!format!("{:?}", t.rows()).contains("needle"));
        }
    }

    #[test]
    fn a_rejected_configuration_arguments_value_isnt_kept() {
        let input = serde_json::json!({
            "name": CONFIGURATION_PROPOSAL_TOOL,
            "arguments": {"changes": [{"public_value": "fixture-only"}]}
        });
        let tool = "mcp__aitvaras__call_tool";
        let redacted = kept_input(tool, &input);
        assert!(is_configuration_proposal_call(tool, &redacted));
        assert!(!redacted.to_string().contains("fixture-only"));
    }

    #[test]
    fn a_turns_step_list_is_one_row() {
        let mut t = Transcript::default();
        let turn = AgentEvent::TurnStarted {
            origin: TurnOrigin::User,
        };
        let plan = |status| AgentEvent::PlanUpdated {
            steps: vec![PlanStep {
                text: "Read".into(),
                status,
            }],
        };
        t.apply(&turn);
        t.apply(&plan(crate::event::StepStatus::Pending));
        t.apply(&AgentEvent::ToolStarted {
            call: "c1".into(),
            name: "TodoWrite".into(),
            input: serde_json::json!({ "todos": [] }),
        });
        t.apply(&plan(crate::event::StepStatus::Completed));
        assert_eq!(t.rows().len(), 1);
        t.apply(&turn);
        t.apply(&plan(crate::event::StepStatus::Pending));
        assert_eq!(t.rows().len(), 2);
    }

    #[test]
    fn times_travel_beside_every_kind_of_row() {
        let times = RowTimes {
            started_ms: 1,
            changed_ms: 2,
        };
        let row = Row::Assistant {
            item: "m".into(),
            text: "hi".into(),
            commentary: false,
            suggestions: Vec::new(),
        };
        let json = times.write(&row).unwrap_or_default();
        assert_eq!(serde_json::from_str::<Row>(&json).ok(), Some(row));
        assert_eq!(RowTimes::read(&json), Some(times));
        for marker in [Marker::StoppedWithoutAnswer, Marker::Notice("x".into())] {
            let json = times
                .write(&Row::Marker(marker.clone()))
                .unwrap_or_default();
            assert_eq!(
                serde_json::from_str::<Row>(&json).ok(),
                Some(Row::Marker(marker))
            );
        }
        assert_eq!(RowTimes::read("{}"), None);
    }

    #[test]
    fn changes_name_new_and_changed_rows_once() {
        let mut t = Transcript::default();
        let input = InputId(uuid::Uuid::nil());
        t.user_sent(input, "hi");
        t.apply(&AgentEvent::ToolStarted {
            call: "c1".into(),
            name: "Bash".into(),
            input: Value::Null,
        });
        assert_eq!(t.take_changed(), [0, 1]);
        assert!(t.take_changed().is_empty());

        t.apply(&AgentEvent::InputAccepted { input });
        t.apply(&AgentEvent::ToolOutput {
            call: "c1".into(),
            text: "x".into(),
        });
        t.apply(&AgentEvent::ToolFinished {
            call: "c1".into(),
            status: ToolStatus::Succeeded,
            output: Value::String("done".into()),
        });
        assert_eq!(t.take_changed(), [0, 1]);
        // Accepting twice changes nothing.
        t.apply(&AgentEvent::InputAccepted { input });
        assert!(t.take_changed().is_empty());
    }

    #[test]
    fn memory_acknowledgements_keep_only_verified_references() {
        let receipt = Uuid::from_u128(1);
        let memory = Uuid::from_u128(2);
        for known in [false, true] {
            let mut t = Transcript::default();
            t.apply(&AgentEvent::ToolStarted {
                call: "save".into(),
                name: "aitvaras_memory_save".into(),
                input: Value::Null,
            });
            t.apply(&AgentEvent::ToolFinished {
                call: "save".into(),
                status: ToolStatus::Succeeded,
                output: Value::String(
                    serde_json::json!({
                        "saved": true, "receipt": receipt, "note": "erased private text",
                    })
                    .to_string(),
                ),
            });
            t.resolve_memory_receipt("save", |id| {
                assert_eq!(id.to_string(), receipt.to_string());
                known.then(|| aitvaras_model::MemoryReceipt {
                    tool: "aitvaras_memory_save".into(),
                    effects: vec![aitvaras_model::MemoryEffect {
                        memory,
                        change: None,
                    }],
                    approved: true,
                })
            });
            let Row::Tool { output, .. } = &t.rows()[0] else {
                panic!("no tool row")
            };
            assert!(!output.contains("private text") && !output.contains(&receipt.to_string()));
            assert_eq!(output.contains(&memory.to_string()), known);
        }
    }

    #[test]
    fn a_memory_calls_text_is_never_kept() {
        let id = "01890a5d-ac96-774b-bcce-b302099a8057";
        for (name, input) in [
            (
                "mcp__aitvaras__aitvaras_memory_update",
                serde_json::json!({"id": id, "text": "a secret"}),
            ),
            (
                "mcp__aitvaras__call_tool",
                serde_json::json!({
                    "name": "aitvaras_memory_update",
                    "arguments": {"id": id, "text": "a secret"}
                }),
            ),
        ] {
            let mut t = Transcript::default();
            t.apply(&AgentEvent::ToolStarted {
                call: "c1".into(),
                name: name.into(),
                input: input.clone(),
            });
            t.apply(&AgentEvent::Request {
                id: RequestId("r1".into()),
                call: Some("c1".into()),
                kind: RequestKind::Approval {
                    tool: name.into(),
                    input,
                },
            });
            t.apply(&AgentEvent::ToolOutput {
                call: "c1".into(),
                text: "a secret".into(),
            });
            t.apply(&AgentEvent::ToolFinished {
                call: "c1".into(),
                status: ToolStatus::Succeeded,
                output: Value::String(format!("{{\"changed\": \"{id}\", \"text\": \"a secret\"}}")),
            });
            let stored = serde_json::to_string(&t).unwrap_or_default();
            assert!(!stored.contains("secret"), "{stored}");
            assert!(stored.matches(id).count() >= 2, "{stored}");
        }
    }
}
