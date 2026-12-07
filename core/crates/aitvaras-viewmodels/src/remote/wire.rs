//! App messages between peers (inside `aitvaras_peer::Request::App`).
//!
//! The subscriber picks the subscription numbers; the host keys them by
//! the authenticated sender, so one device can never touch another's.
//! Batches carry a sequence number per subscription, starting at 1: a gap
//! or an `Ended` makes the subscriber subscribe again and get a `Reset`.

use serde::{Deserialize, Serialize};

use crate::activity::WindowRequest;
use crate::chats::{ChatAgent, ChatMode};
use crate::core::QuestionAnswer;
use crate::error::CoreError;
use crate::folders::FolderListing;
use crate::logins::SignInCli;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AppMessage {
    // Subscriber → host.
    Subscribe {
        sub: u64,
        screen: ScreenSpec,
    },
    SetWindow {
        sub: u64,
        window: WindowRequest,
    },
    Unsubscribe {
        sub: u64,
    },
    /// "Do you still serve these?" Unknown ones come back in `Kept`.
    Keep {
        subs: Vec<u64>,
    },
    Action {
        action: Action,
    },
    // Host → subscriber.
    Batch {
        sub: u64,
        seq: u64,
        patches: serde_json::Value,
    },
    Ended {
        sub: u64,
    },
    /// Replicated data changed on the host: sync.
    OpsChanged,
}

/// Which screen a subscription is for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ScreenSpec {
    Projects,
    Chats,
    Approvals,
    Transcript { chat: String, window: WindowRequest },
    Device,
}

/// What a user can do on another device's screens.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Action {
    StartChat {
        project: String,
        agent: ChatAgent,
        text: String,
    },
    StartChatInMode {
        project: String,
        agent: ChatAgent,
        text: String,
        mode: ChatMode,
    },
    SetChatMode {
        chat: String,
        mode: ChatMode,
    },
    SendMessage {
        chat: String,
        text: String,
    },
    StopChat {
        chat: String,
    },
    AnswerPlan {
        chat: String,
        request: String,
        approve: bool,
        feedback: Option<String>,
    },
    AnswerQuestions {
        chat: String,
        request: String,
        answers: Vec<QuestionAnswer>,
    },
    MarkChatSeen {
        chat: String,
    },
    Approve {
        card: String,
        for_project: bool,
    },
    Deny {
        card: String,
        reason: Option<String>,
    },
    SetProjectFolder {
        project: String,
        folder: Option<String>,
    },
    ListFolder {
        path: Option<String>,
        hidden: bool,
    },
    CreateProjectFolder {
        project: String,
    },
    StartLogin {
        cli: SignInCli,
    },
    LoginCallback {
        login: String,
        target: String,
    },
    PasteLoginCode {
        login: String,
        code: String,
    },
    CancelLogin {
        login: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Reply {
    Done,
    /// A new chat, card or login.
    Created {
        id: String,
    },
    /// A login was asked for: its id and the approval card.
    LoginRequested {
        login: String,
        card: String,
    },
    Folder {
        listing: FolderListing,
    },
    Kept {
        unknown: Vec<u64>,
    },
    Failed {
        error: CoreError,
    },
}
