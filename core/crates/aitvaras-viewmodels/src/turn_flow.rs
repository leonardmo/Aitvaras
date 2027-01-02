//! How turns flow in a chat, as the chat screen shows it (chat.md:
//! "Queue", "Stopped turns", "Usage limits", "Wake-ups and schedules";
//! #202): the queue pinned above the composer, what the stopped row
//! offers, and the next wake-up. Part of [`crate::TranscriptLive`].

use aitvaras_agents::TurnOutcome;
use aitvaras_agents::transcript::{Marker, Row};
use aitvaras_chat::{HandoverAnswer, parse_agent};
use aitvaras_model::handed;
use aitvaras_store::StoreError;
use aitvaras_store::chats::{self, ChatRecord, ChatStatus};
use aitvaras_store::turns::{self, TriggerKind};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::chats::ChatAgent;
use crate::core::Core;
use crate::error::CoreError;

/// Auto-continue waits this long past the reset (as the chat service does).
const RESET_MARGIN_MS: u64 = 30_000;

/// What a message does while a turn runs; without one, it starts a turn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum SendTiming {
    /// The agent gets it at its next step, without stopping. One that can't
    /// gets it after the turn. The default only on the wire, where it is
    /// left out; the apps send [`SendTiming::AfterTurn`].
    #[default]
    IntoTurn,
    /// Waits for the turn's end, as every message does unless the user
    /// chooses otherwise.
    AfterTurn,
    /// The turn stops for it. Kept for a device that is offline, it stops nothing
    /// once it arrives.
    StopTurn,
}

impl SendTiming {
    pub(crate) fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl From<SendTiming> for aitvaras_chat::SendTiming {
    fn from(timing: SendTiming) -> Self {
        match timing {
            SendTiming::IntoTurn => Self::IntoTurn,
            SendTiming::AfterTurn => Self::AfterTurn,
            SendTiming::StopTurn => Self::StopTurn,
        }
    }
}

/// A message waiting for its turn.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct QueuedMessage {
    pub id: String,
    pub text: String,
    /// Being edited: it and everything behind it wait.
    pub held: bool,
    /// Kept on this device while the device that runs the chat is offline:
    /// that device's name ("Queued, delivers when ‹device› is online").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_on: Option<String>,
    /// Kept on this device, but it won't go out any more: the device that
    /// runs the chat answered that the chat's project was deleted. Only
    /// Delete works on it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub undelivered: bool,
    /// For the running turn: the agent gets it at its next step.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub into_turn: bool,
    /// The running turn can take it: "Send in between". Not once it is
    /// `into_turn`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub fits_turn: bool,
    /// How many files go with it. 0 from an older peer.
    #[serde(default, skip_serializing_if = "no_files")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub files: u32,
}

fn no_files(files: &u32) -> bool {
    *files == 0
}

/// What the stopped row offers. Present only while the chat's last row is
/// a stop that wasn't continued yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct StopActions {
    /// The stopped row; every action on it names it.
    pub after_seq: u64,
    /// Retry has a message to send again.
    pub can_retry: bool,
    /// Set when the stop was a usage limit.
    pub usage_limit: Option<UsageLimitOptions>,
    /// Why it stopped, such as "Stopped by you". Empty from an older peer.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[cfg_attr(feature = "ffi", uniffi(default = ""))]
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct UsageLimitOptions {
    /// "Auto-continue when the limit resets" is on.
    pub auto_continue: bool,
    /// When it continues (Unix ms). Missing when the agent didn't say when
    /// the limit resets: auto-continue can't fire then.
    pub continues_at_ms: Option<u64>,
    /// "Keep this Mac awake until it continues" is on.
    pub keep_awake: bool,
    /// The other agents "Continue with…" offers.
    pub continue_with: Vec<ChatAgent>,
}

/// How to send a handover that is over the new agent's budget (#282).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum HandoverChoice {
    Shorten,
    Everything,
    Summarize,
    Cancel,
}

/// A message Cancel on the handover card gave back, for the editor: its
/// text and its attachments, staged again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ReturnedMessage {
    pub text: String,
    pub attachments: Vec<crate::AttachmentView>,
}

/// One action on a chat's turn flow.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum TurnAction {
    Resume,
    /// Ends a turn that gives no sign of life, with its process, and goes
    /// on in the same session.
    StopAndContinue,
    /// Sends exactly "Continue where you stopped." to the same session.
    Continue {
        after_seq: u64,
    },
    /// Sends the last message again.
    Retry {
        after_seq: u64,
    },
    /// Switches the chat to another agent from now on and continues there,
    /// with the catch-up.
    ContinueWith {
        after_seq: u64,
        agent: ChatAgent,
    },
    AutoContinue {
        on: bool,
    },
    KeepAwake {
        on: bool,
    },
    /// The user starts editing a queued message.
    HoldQueued {
        id: String,
    },
    /// The edit was cancelled.
    ReleaseQueued {
        id: String,
    },
    /// The edit was saved.
    SaveQueued {
        id: String,
        text: String,
    },
    /// The user's answer to the over-budget handover card (#282). Cancel
    /// takes the waiting message out of the queue; the app puts its text
    /// back into the editor.
    Handover {
        choice: HandoverChoice,
    },
    DeleteQueued {
        id: String,
    },
    /// Stops a running turn and sends this message.
    SendQueuedNow {
        id: String,
    },
    /// Ends a server the agent started ([`crate::ServerView`]).
    StopServer {
        id: u64,
    },
    /// Gives this message to the running turn, without stopping it.
    SendQueuedIntoTurn {
        id: String,
    },
    /// Another agent looks at what the chat changed (chat.md, "Review with
    /// fresh eyes"). The click is the user's yes.
    StartReview,
    /// Passes the review's findings on to the chat's agent.
    FixReview,
    /// Takes the review's card away.
    DismissReview,
}

/// The chat's queue, stop actions and next wake-up.
#[derive(Default)]
pub(crate) struct Loaded {
    pub(crate) queue: Vec<QueuedMessage>,
    pub(crate) queue_paused: bool,
    pub(crate) stop: Option<StopActions>,
    pub(crate) next_wakeup_ms: Option<u64>,
}

/// `service`: says what the running turn can take; without it, nothing.
pub(crate) fn load(
    conn: &Connection,
    record: Option<&ChatRecord>,
    service: Option<&aitvaras_chat::ChatService>,
) -> Result<Loaded, StoreError> {
    let Some(record) = record else {
        return Ok(Loaded::default());
    };
    let chat = record.id;
    let takes = |text: &str| service.is_some_and(|service| service.takes(record, text));
    let queue = turns::queue(conn, chat)?
        .into_iter()
        .map(|q| QueuedMessage {
            fits_turn: !q.into_turn && takes(&q.text),
            id: q.id.to_string(),
            // Without what Aitvaras tells the agent; an edit keeps that.
            text: match handed::read(&q.text) {
                Some(message) if !message.text.is_empty() => message.text.to_owned(),
                _ => q.text.clone(),
            },
            held: q.held,
            waiting_on: None,
            undelivered: false,
            into_turn: q.into_turn && takes(""),
            files: u32::try_from(q.attachments.len()).unwrap_or(u32::MAX),
        })
        .collect();
    // Stopped or failed, or a turn there that the agent started, or Continue
    // after the user's Stop, also once it is done: none sends the queue.
    let queue_paused = match record.status {
        ChatStatus::Stopped | ChatStatus::Failed => true,
        ChatStatus::Idle => turns::queue_paused(conn, chat)?,
        status if status.is_active() => {
            record.automation_paused || turns::queue_paused(conn, chat)?
        }
        _ => false,
    };
    let triggers = turns::chat_triggers(conn, chat)?;
    let next_wakeup = triggers
        .iter()
        .filter(|t| matches!(t.kind, TriggerKind::Wakeup { .. }))
        .find_map(|t| t.due_ms);
    let stop = stop_actions(conn, record, &triggers)?;
    Ok(Loaded {
        queue,
        queue_paused,
        stop,
        next_wakeup_ms: next_wakeup,
    })
}

fn stop_actions(
    conn: &Connection,
    record: &ChatRecord,
    triggers: &[turns::ChatTrigger],
) -> Result<Option<StopActions>, StoreError> {
    let chat = record.id;
    if record.rows == 0 || record.status.is_active() || record.status == ChatStatus::Moving {
        return Ok(None);
    }
    let seq = aitvaras_store::conversation::last_turn_row(conn, chat)?;
    if seq == 0 || turns::attempt(conn, chat, seq)?.is_some() {
        return Ok(None);
    }
    let Some(stored) = chats::range(conn, chat, seq, seq)?.pop() else {
        return Ok(None);
    };
    let Ok(row) = serde_json::from_str::<Row>(&stored.json) else {
        return Ok(None);
    };
    let mut reason = match &row {
        Row::Marker(marker @ (Marker::Stopped(_) | Marker::StoppedWithoutAnswer)) => {
            crate::transcript::describe(marker).0
        }
        _ => "Stopped".into(),
    };
    let stopped = matches!(record.status, ChatStatus::Stopped | ChatStatus::Failed);
    let usage_limit = match row {
        Row::Marker(Marker::Stopped(TurnOutcome::UsageLimit { resets_at, .. })) => {
            let auto = triggers.iter().find(
                |t| matches!(t.kind, TriggerKind::AutoContinue { after_seq } if after_seq == seq),
            );
            // Newer figures may have named another limit since the stop.
            if let Some(limit) = auto.and_then(|t| t.limit.as_deref()) {
                reason = crate::transcript::limit_reached(Some(limit));
            }
            let current = parse_agent(&record.agent).ok();
            Some(UsageLimitOptions {
                auto_continue: auto.is_some(),
                continues_at_ms: auto.and_then(|t| t.due_ms).or_else(|| {
                    resets_at.map(|s| s.saturating_mul(1000).saturating_add(RESET_MARGIN_MS))
                }),
                keep_awake: auto.is_some_and(|t| t.keep_awake),
                continue_with: [ChatAgent::ClaudeCode, ChatAgent::Codex]
                    .into_iter()
                    .filter(|agent| Some(agent.kind()) != current)
                    .collect(),
            })
        }
        Row::Marker(Marker::Stopped(_) | Marker::StoppedWithoutAnswer) => None,
        // A note from Aitvaras ends a turn only in a stopped or failed chat
        // (the agent didn't start, the app quit).
        Row::Marker(Marker::Notice(_)) if stopped => None,
        _ => return Ok(None),
    };
    Ok(Some(StopActions {
        after_seq: seq,
        can_retry: turns::last_input(conn, chat)?.is_some(),
        usage_limit,
        reason,
    }))
}

pub(crate) fn queued_id(id: &str) -> Result<uuid::Uuid, CoreError> {
    id.parse()
        .map_err(|_| CoreError::not_found("queued message"))
}

impl Core {
    /// Answers the over-budget handover card (#282). Cancel returns the
    /// waiting message, with its attachments staged again.
    pub async fn answer_handover(
        &self,
        chat: &str,
        choice: HandoverChoice,
    ) -> Result<Option<ReturnedMessage>, CoreError> {
        use aitvaras_chat::handover::Choice;
        let answer = match choice {
            HandoverChoice::Shorten => HandoverAnswer::Send(Choice::Shorten),
            HandoverChoice::Everything => HandoverAnswer::Send(Choice::Everything),
            HandoverChoice::Summarize => HandoverAnswer::Send(Choice::Summarize),
            HandoverChoice::Cancel => HandoverAnswer::Cancel,
        };
        let returned = self
            .chats()
            .answer_handover(crate::core::chat_id(chat)?, answer)
            .await?;
        Ok(returned.map(|returned| ReturnedMessage {
            attachments: returned
                .attachments
                .iter()
                .map(|staged| self.staged_view(staged))
                .collect(),
            text: returned.text,
        }))
    }

    /// Does one action on the chat's turn flow (chat.md, #202).
    pub async fn turn_action(&self, chat: &str, action: TurnAction) -> Result<(), CoreError> {
        let chat = crate::core::chat_id(chat)?;
        let service = self.chats();
        match action {
            TurnAction::Resume => service.resume(chat).await?,
            TurnAction::StopServer { id } => service.stop_server(chat, id).await?,
            TurnAction::StopAndContinue => service.stop_and_continue(chat).await?,
            TurnAction::Continue { after_seq } => service.continue_turn(chat, after_seq).await?,
            TurnAction::Retry { after_seq } => service.retry(chat, after_seq).await?,
            TurnAction::ContinueWith { after_seq, agent } => {
                service.continue_with(chat, after_seq, agent.kind()).await?;
            }
            TurnAction::AutoContinue { on } => service.set_auto_continue(chat, on).await?,
            TurnAction::KeepAwake { on } => service.set_keep_awake(chat, on).await?,
            TurnAction::HoldQueued { id } => service.hold_queued(chat, queued_id(&id)?).await?,
            TurnAction::ReleaseQueued { id } => {
                service.release_queued(chat, queued_id(&id)?).await?;
            }
            TurnAction::SaveQueued { id, text } => {
                service.save_queued(chat, queued_id(&id)?, &text).await?;
            }
            TurnAction::DeleteQueued { id } => {
                service.delete_queued(chat, queued_id(&id)?).await?;
            }
            TurnAction::Handover { choice } => {
                // From another device: its editor gets the text from the
                // queue it shows; attachments stay staged here.
                self.answer_handover(&chat.to_string(), choice).await?;
            }
            TurnAction::SendQueuedNow { id } => {
                service.send_queued_now(chat, queued_id(&id)?).await?;
            }
            TurnAction::SendQueuedIntoTurn { id } => {
                service.send_queued_into_turn(chat, queued_id(&id)?).await?;
            }
            TurnAction::StartReview => {
                service.start_review(chat, false).await?;
            }
            TurnAction::FixReview => service.fix_review(chat).await?,
            TurnAction::DismissReview => service.dismiss_review(chat).await?,
        }
        Ok(())
    }
}
