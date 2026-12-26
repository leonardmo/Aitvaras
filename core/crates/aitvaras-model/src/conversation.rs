//! D34. Addresses and permissions follow chat identities across a Move.
use crate::{ChatId, Grant, ProjectId, Risk, ToolDefinition};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

pub const SEND: &str = "aitvaras_message_chat";
pub const TITLE: &str = "Connect project chats";
/// In [`Message::permission`]: between a chat and its subchat, which need no
/// grant as long as one stands under the other (#595).
pub const UNDER: &str = "subchat";
/// The longest text of a message an agent sends, in bytes.
pub const TEXT_LIMIT: usize = 4096;
/// The longest text of what the app writes about a subchat: 8 KB of its
/// answer and the lines around it.
pub const TOPIC_LIMIT: usize = 12 * 1024;

pub fn definition() -> ToolDefinition {
    ToolDefinition {
        name: SEND.into(),
        title: TITLE.into(),
        description: "Queue quoted data for another chat in this project. The first message needs permission. Reply with the original message ID in replyTo. Info waits. Requests and replies wake idle chats. End your turn to wait for a reply. Set wakeOnReceipt for a turn on agent receipt or failure.".into(),
        input_schema: json!({"type":"object","additionalProperties":false,"required":["chat","kind","text"],"properties":{
            "chat":{"type":"string"},"kind":{"enum":["info","request","reply"],"type":"string"},
            "wakeOnReceipt":{"type":"boolean"},"text":{"type":"string","maxLength":4096},"replyTo":{"type":"string"}
        }}),
        risk: Risk::Confirmable, always_asks:true, annotations:None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Info,
    Request,
    Reply,
}

/// What became of a subchat (chat.md, "Subchats").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Outcome {
    Finished,
    Failed,
    /// Nothing came from its agent for two minutes.
    Silent,
    UsageLimit,
    Stopped,
    Archived,
    Deleted,
}

/// What a message is about that the app wrote for a subchat. An agent can't
/// send one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Topic {
    Report {
        outcome: Outcome,
    },
    /// The subchat's agent asks; the parent answers it or passes it on.
    Question {
        ask: Uuid,
    },
    /// A configuration proposal the parent can turn down or pass on.
    Proposal {
        ask: Uuid,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Draft {
    pub chat: ChatId,
    pub kind: Kind,
    pub text: String,
    pub reply_to: Option<Uuid>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wake_on_receipt: bool,
    /// Set by the app alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<Topic>,
}
impl Draft {
    pub fn valid(&self, source: ChatId) -> bool {
        self.chat != source
            && !self.text.trim().is_empty()
            && self.text.len()
                <= match self.topic {
                    Some(_) => TOPIC_LIMIT,
                    None => TEXT_LIMIT,
                }
            && (self.kind == Kind::Reply) == self.reply_to.is_some()
    }
}

pub fn grants(project: ProjectId, a: ChatId, b: ChatId) -> [Grant; 2] {
    let all = Grant {
        project,
        tool: SEND.into(),
        definition_hash: definition().hash(),
    };
    let pair = Grant {
        tool: format!("{SEND}/{}/{}", a.min(b), a.max(b)),
        ..all.clone()
    };
    [pair, all]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Queued,
    Delivered,
    Received,
    Cancelled,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub id: Uuid,
    pub project: ProjectId,
    pub source: ChatId,
    pub draft: Draft,
    /// The exact active register. Re-approval cannot revive old messages.
    pub permission: String,
    pub status: Status,
    pub reported: bool,
    pub dispatched: bool,
}
