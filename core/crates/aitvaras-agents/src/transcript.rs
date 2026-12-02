//! Transcript rows from the live event stream (D11, #95).
//!
//! A pure reducer: the chat layer records what the user sent, feeds every
//! [`AgentEvent`] in order, and gets the rows the chat shows. It never
//! reads native session files. It lives here until `aitvaras-chat` exists.

use serde::Serialize;
use serde_json::Value;

use crate::event::{
    AgentEvent, CompactTrigger, InputId, RequestId, RequestKind, Role, ToolStatus, TurnOrigin,
    TurnOutcome, WakeReason,
};

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolState {
    Running,
    WaitingForApproval,
    Succeeded,
    Failed,
    Denied { reason: String },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Marker {
    /// A turn the agent started itself.
    Autonomous(WakeReason),
    Compacted(CompactTrigger),
    /// The turn ended without completing.
    Stopped(TurnOutcome),
    /// The turn ended after a tool call without an answer.
    StoppedWithoutAnswer,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "row")]
pub enum Row {
    User {
        input: InputId,
        text: String,
        accepted: bool,
    },
    Assistant {
        item: String,
        text: String,
        commentary: bool,
    },
    Tool {
        call: String,
        name: String,
        input: Value,
        state: ToolState,
        output: String,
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
    },
    Marker(Marker),
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Transcript {
    rows: Vec<Row>,
    /// Text streaming in before its message completes.
    streaming: String,
}

impl Transcript {
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn streaming(&self) -> &str {
        &self.streaming
    }

    /// The user sent this. The row exists before the agent confirms it.
    pub fn user_sent(&mut self, input: InputId, text: impl Into<String>) {
        self.rows.push(Row::User {
            input,
            text: text.into(),
            accepted: false,
        });
    }

    pub fn apply(&mut self, event: &AgentEvent) {
        match event {
            AgentEvent::TurnStarted {
                origin: TurnOrigin::Autonomous(reason),
            } => {
                self.rows.push(Row::Marker(Marker::Autonomous(*reason)));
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
                self.rows.push(Row::Assistant {
                    item: item.clone(),
                    text: text.clone(),
                    commentary: *commentary,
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
            AgentEvent::ToolStarted { call, name, input } => {
                if self.tool(call).is_none() {
                    self.flush_streaming();
                    self.rows.push(Row::Tool {
                        call: call.clone(),
                        name: name.clone(),
                        input: input.clone(),
                        state: ToolState::Running,
                        output: String::new(),
                    });
                }
            }
            AgentEvent::ToolOutput { call, text } => {
                if let Some(Row::Tool { output, .. }) = self.tool(call) {
                    output.push_str(text);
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
                if let Some(Row::Tool {
                    state: current,
                    output: shown,
                    ..
                }) = self.tool(call)
                {
                    *current = state;
                    // The final output is complete; live output can miss
                    // chunks (Codex doesn't stream the first one).
                    if let Some(text) = output_text(output) {
                        *shown = text;
                    }
                }
            }
            AgentEvent::Request { id, call, kind } => {
                if let (Some(call), RequestKind::Approval { tool, input }) = (call, kind) {
                    match self.tool(call) {
                        Some(Row::Tool { state, .. }) => *state = ToolState::WaitingForApproval,
                        None => self.rows.push(Row::Tool {
                            call: call.clone(),
                            name: tool.clone(),
                            input: input.clone(),
                            state: ToolState::WaitingForApproval,
                            output: String::new(),
                        }),
                        Some(_) => {}
                    }
                }
                self.rows.push(Row::Card {
                    request: id.clone(),
                    call: call.clone(),
                    kind: kind.clone(),
                    answered: false,
                });
            }
            AgentEvent::RequestResolved { id } => {
                // The tool row stays and runs on (#57); only the card closes.
                let mut call = None;
                for row in &mut self.rows {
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
                    }
                }
                if let Some(call) = call
                    && let Some(Row::Tool { state, .. }) = self.tool(&call)
                    && *state == ToolState::WaitingForApproval
                {
                    *state = ToolState::Running;
                }
            }
            AgentEvent::CommandOutput {
                input,
                command,
                output,
            } => self.command(*input, command, output),
            AgentEvent::Compacted { trigger, .. } => {
                self.rows.push(Row::Marker(Marker::Compacted(*trigger)))
            }
            AgentEvent::TurnEnded {
                outcome,
                without_answer,
                ..
            } => {
                self.flush_streaming();
                if *outcome != TurnOutcome::Completed {
                    self.rows
                        .push(Row::Marker(Marker::Stopped(outcome.clone())));
                } else if *without_answer {
                    self.rows.push(Row::Marker(Marker::StoppedWithoutAnswer));
                }
            }
            AgentEvent::SessionStarted { .. }
            | AgentEvent::Setup(_)
            | AgentEvent::TurnStarted {
                origin: TurnOrigin::User,
            }
            | AgentEvent::ThinkingDelta { .. }
            | AgentEvent::PlanUpdated { .. }
            | AgentEvent::Usage(_)
            | AgentEvent::RateLimit(_)
            | AgentEvent::Exited { .. } => {}
        }
    }

    fn accept(&mut self, id: InputId) {
        for row in &mut self.rows {
            if let Row::User {
                input, accepted, ..
            } = row
                && *input == id
            {
                *accepted = true;
            }
        }
    }

    fn tool(&mut self, id: &str) -> Option<&mut Row> {
        self.rows
            .iter_mut()
            .find(|row| matches!(row, Row::Tool { call, .. } if call == id))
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
            Some(index) => self.rows[index] = row,
            None => self.rows.push(row),
        }
    }

    /// Partial text from an interrupted or failed stream is kept, never cut.
    fn flush_streaming(&mut self) {
        if !self.streaming.trim().is_empty() {
            let text = std::mem::take(&mut self.streaming);
            self.rows.push(Row::Assistant {
                item: String::new(),
                text,
                commentary: true,
            });
        }
        self.streaming.clear();
    }
}

/// A tool's final output as text: a string, or the text blocks of a
/// content array.
fn output_text(output: &Value) -> Option<String> {
    match output {
        Value::String(text) => Some(text.clone()),
        Value::Array(blocks) => {
            let texts: Vec<&str> = blocks
                .iter()
                .filter(|block| block["type"] == "text")
                .filter_map(|block| block["text"].as_str())
                .collect();
            (!texts.is_empty()).then(|| texts.join("\n"))
        }
        _ => None,
    }
}
