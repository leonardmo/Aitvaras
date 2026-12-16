//! D34. Addresses and permissions follow chat identities across a Move.
use crate::{ChatId, Grant, ProjectId, Risk, ToolDefinition};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

pub const SEND: &str = "aitvaras_message_chat";
pub const TITLE: &str = "Connect project chats";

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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Draft {
    pub chat: ChatId,
    pub kind: Kind,
    pub text: String,
    pub reply_to: Option<Uuid>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wake_on_receipt: bool,
}
impl Draft {
    pub fn valid(&self, source: ChatId) -> bool {
        self.chat != source
            && !self.text.trim().is_empty()
            && self.text.len() <= 4096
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
