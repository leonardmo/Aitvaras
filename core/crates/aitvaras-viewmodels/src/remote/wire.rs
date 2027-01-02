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
use crate::turn_flow::SendTiming;
use crate::updates::{AgentCopy, UpdateTo};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AppMessage {
    /// A file for the user of that device (D51). Answered once it's there.
    OfferFile {
        offer: super::files::FileOffer,
    },
    /// A piece of a file this device was offered.
    FileChunk {
        id: uuid::Uuid,
        offset: u64,
    },
    WorkerOptions {
        project: aitvaras_model::ProjectId,
        /// The device that asks knows accounts (D47). An older one gets each
        /// agent's oldest account only, which is what it starts on.
        #[serde(default)]
        accounts: bool,
    },
    OfferWorker {
        offer: crate::core::workers::Offer,
    },
    ClaimWorker {
        offer: crate::core::workers::Offer,
    },
    /// Between the devices of a chat and its subchat (#595).
    Subchat {
        word: crate::core::subchats::Word,
    },
    ChatAddress {
        project: aitvaras_model::ProjectId,
        chat: aitvaras_model::ChatId,
    },
    OfferMail {
        offer: crate::core::conversation::Offer,
        nonce: uuid::Uuid,
    },
    /// From a restricted chat: a peer that doesn't know them must not
    /// fetch the message.
    OfferRestrictedMail {
        offer: crate::core::conversation::Offer,
        nonce: uuid::Uuid,
    },
    FetchMail {
        offer: crate::core::conversation::Offer,
        nonce: uuid::Uuid,
    },
    ProjectHistory {
        project: aitvaras_model::ProjectId,
        caller: aitvaras_model::ChatId,
        request: crate::core::history::Request,
        /// The caller may get text of restricted chats, and is restricted
        /// before it sees any.
        #[serde(default)]
        restricted: bool,
    },
    ProjectPresence {
        project: aitvaras_model::ProjectId,
    },
    /// The sender is about to notify about a chat of this device: is the
    /// user active on another one that shows it (D41)?
    SomeoneThere,
    /// A device whose chats this one shows: is the user active here?
    UserThere,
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
    // A Move between two devices (`crate::moves`). Every device answers
    // these, whether or not it serves screens.
    /// Source → target: can this chat come over, and how do the folders
    /// compare?
    MoveCheck {
        check: MoveCheck,
    },
    /// Source → target: the frozen chat is ready to be fetched.
    MoveOffer {
        offer: Box<MoveOffer>,
    },
    /// A peer that cannot preserve Stop must refuse the Move.
    PausedMoveOffer {
        offer: Box<MoveOffer>,
    },
    /// A peer that doesn't know restricted chats must refuse the Move.
    RestrictedMoveOffer {
        offer: Box<MoveOffer>,
    },
    /// The sender has a git project's folder and can't download its code
    /// itself: may it have it from here ([`crate::code`])? Asked again until
    /// it's packed; the bundle then goes over by [`AppMessage::MoveFetch`].
    CodeWanted {
        project: aitvaras_model::ProjectId,
    },
    /// Target → source: a piece of one of the Move's parts.
    /// Asks for all files of a project that is to live only on the asking
    /// device. Answered like [`AppMessage::CodeWanted`].
    FilesWanted {
        project: aitvaras_model::ProjectId,
        /// List the folder anew: what was listed before may have changed.
        again: bool,
    },
    MoveFetch {
        id: String,
        part: MovePart,
        offset: u64,
    },
    /// Target → source: everything arrived and checked out.
    MoveReady {
        id: String,
        digest: String,
    },
    /// Target → source: the target gave up.
    MoveFailed {
        id: String,
        reason: String,
    },
    /// Target → source: how did the Move end?
    MoveOutcome {
        id: String,
    },
    StagedAttachmentChunk {
        transfer: uuid::Uuid,
        attachment: uuid::Uuid,
        offset: u64,
    },
    ChatAttachment {
        request: AttachmentRequest,
    },
    // Mirrors (`crate::mirrors`). Every device answers these.
    /// The chats this device owns or mirrors, and deleted ones, after the
    /// chat `after` in ID order.
    MirrorHeads {
        after: Option<String>,
        /// The asker keeps the mark of restricted chats. Without this it
        /// gets none of them (local-models.md, "Restricted chats").
        #[serde(default)]
        marks: bool,
    },
    /// Rows of one chat changed after the owner's revision `since`, from
    /// `after_seq` on. `hops` is the copy the asker holds.
    MirrorRows {
        chat: String,
        hops: u32,
        since: u64,
        after_seq: u64,
        /// As in `MirrorHeads`.
        #[serde(default)]
        marks: bool,
    },
    /// Chats changed on the sender: pull its heads.
    MirrorsChanged,
    /// Does this device reach `device` right now? Asked before continuing
    /// a chat whose owner the asker can't reach itself.
    MirrorOwnerOnline {
        device: String,
    },
}

/// One chat as devices announce it to each other (`crate::mirrors`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum MirrorEntry {
    Chat(Box<WireHead>),
    /// The owner deleted it, signed by the owner.
    Deleted {
        chat: String,
        owner: String,
        hops: u32,
        deleted_ms: u64,
        cert: String,
        sig: String,
        #[serde(default)]
        handovers: Vec<WireHandover>,
    },
}

impl MirrorEntry {
    pub fn chat(&self) -> &str {
        match self {
            MirrorEntry::Chat(head) => &head.chat,
            MirrorEntry::Deleted { chat, .. } => chat,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireHead {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_sig: Option<String>,
    /// Whether its text may reach a cloud model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<aitvaras_store::restricted::Mark>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark_sig: Option<String>,
    /// The chat it stands under (#595). Only counts with `parent_sig`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_sig: Option<String>,
    pub chat: String,
    /// The owner's mesh ID (hex).
    pub owner: String,
    pub owner_name: String,
    pub hops: u32,
    pub project: String,
    pub agent: String,
    pub title: String,
    pub status: String,
    pub mode: ChatMode,
    pub created_ms: u64,
    pub updated_ms: u64,
    /// The owner's transcript revision.
    pub rev: u64,
    pub rows: u64,
    pub branch: Option<String>,
    pub continued_from: Option<String>,
    pub continued_owner: Option<String>,
    /// The owner's certificate and signature over the head (base64).
    pub cert: String,
    pub sig: String,
    /// The chat's Moves, which prove the owner's claim.
    #[serde(default)]
    pub handovers: Vec<WireHandover>,
}

/// One Move of a chat, signed by the device that gave it away (`from`).
/// `hops` is the chat's count of Moves after it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireHandover {
    pub from: String,
    pub to: String,
    pub hops: u32,
    pub cert: String,
    pub sig: String,
}

/// One transcript row of a mirror, as the owner stored it (tool outputs
/// shortened) and signed it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireRow {
    pub seq: u64,
    pub rev: u64,
    pub row: String,
    pub sig: String,
}

/// The parts of a Move the target fetches from the source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MovePart {
    Transcript,
    Bundle,
    Fingerprint,
    Attachments,
    AttachmentFile(u32),
}

/// A part's size and SHA-256 (hex).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartInfo {
    pub bytes: u64,
    pub sha256: String,
}

/// What a device says that was asked for a project's code.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "camelCase")]
pub enum CodeAnswer {
    /// It has none.
    None,
    Packing,
    Ready {
        offer: CodeOffer,
    },
}

/// What a device says that was asked for a project's files.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "files", rename_all = "camelCase")]
pub enum FilesAnswer {
    /// It has none.
    None,
    Packing,
    Ready {
        offer: FilesOffer,
    },
    /// They couldn't all be listed; the sentence names the file.
    Failed {
        problem: String,
    },
}

/// A project's folder as one device has it now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilesOffer {
    /// Names it in [`AppMessage::MoveFetch`].
    pub id: String,
    /// The list of files: [`MovePart::Attachments`]. Each file is a
    /// [`MovePart::AttachmentFile`] by its place in the list.
    pub list: PartInfo,
    /// The checked-out branch of a repository, under the same ID.
    pub code: Option<CodeOffer>,
    /// That repository's address. Data: the receiver checks it again.
    pub address: Option<String>,
}

/// A project's branch as one device has it committed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeOffer {
    /// Names it in [`AppMessage::MoveFetch`].
    pub id: String,
    pub branch: String,
    pub tip: String,
    pub bundle: PartInfo,
}

/// A referenced original. A chunk request must carry its read lease.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentRequest {
    pub chat: String,
    pub seq: u64,
    pub attachment: uuid::Uuid,
    pub chunk: Option<AttachmentChunk>,
    pub mirror: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentChunk {
    pub lease: uuid::Uuid,
    pub offset: u64,
}

/// A staged original the sender is offering to the chat's owner.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfferedAttachment {
    pub id: uuid::Uuid,
    pub name: String,
    pub info: PartInfo,
}

/// What the source asks before freezing the chat.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveCheck {
    /// Names the source's fingerprint, fetched as [`MovePart::Fingerprint`].
    pub id: String,
    pub project: String,
    pub storage: crate::projects::ProjectStorage,
    /// A folder the user picked on the target.
    pub folder: Option<String>,
    pub fingerprint: Option<PartInfo>,
}

/// The target's answer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveChecked {
    /// Why the chat can't come over, if it can't.
    pub refused: Option<String>,
    /// The folder the chat would work in there.
    pub folder: Option<String>,
    /// The target has no folder for the project: the user picks one,
    /// starting at this one.
    pub needs_folder: Option<String>,
    pub differences: Option<crate::moves::FolderDifferences>,
    /// Commit IDs already in the target checkout. Older peers send none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub git_have: Vec<String>,
}

/// The chat and how its files come along.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveOffer {
    pub id: String,
    pub chat: String,
    pub project: String,
    pub agent: String,
    pub title: String,
    #[serde(default)]
    pub glyph: String,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub title_pending: bool,
    pub mode: ChatMode,
    pub user_started: bool,
    pub created_ms: u64,
    /// The source's name, for the catch-up.
    pub from_name: String,
    pub transcript: PartInfo,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<PartInfo>,
    pub files: OfferedFiles,
    /// A folder the user picked on the target.
    pub folder: Option<String>,
    /// How often the chat changed owners before this Move (mirrors).
    #[serde(default)]
    pub hops: u32,
    /// The chat this one continues, and its owner (Continue from mirror).
    #[serde(default)]
    pub continued_from: Option<String>,
    #[serde(default)]
    pub continued_owner: Option<String>,
    /// Messages waiting in the chat's queue, in order. Older peers send
    /// none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queue: Vec<String>,
    /// Wake-ups the agent set. Older peers send none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wakeups: Vec<MovedWakeup>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub automation_paused: bool,
    /// The queue's next message would have started on the source now (a
    /// Move that waited for the turn went before it): it starts on the
    /// target. Older peers never say so.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub queue_next: bool,
    /// Whether its text may reach a cloud model.
    #[serde(default)]
    pub mark: aitvaras_store::restricted::Mark,
    /// Its subchats with their devices (#595).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subchats: Vec<(aitvaras_model::ChatId, String)>,
    /// What it runs on; the target takes it if its own CLI offers it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<MovedModel>,
}

/// The model of a moving chat (#637).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MovedModel {
    pub model: String,
    #[serde(default)]
    pub effort: String,
    /// The kind it follows ("opus"); empty for one version.
    #[serde(default)]
    pub kind: String,
}

/// A wake-up that moves with its chat.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MovedWakeup {
    /// Unix ms; `None` when it has no time.
    pub due_ms: Option<u64>,
    pub prompt: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum OfferedFiles {
    /// No files move (General, whose folder is Aitvaras's own per device).
    None,
    Git {
        branch: String,
        tip: String,
        wip: bool,
        remote: Option<String>,
        /// Zero bytes when the target's check already advertised the tip
        /// or one of its descendants.
        bundle: PartInfo,
        left_out: Vec<String>,
        left_out_count: u64,
    },
    Linked {
        /// What differed when the user chose to move anyway.
        differences: Option<crate::moves::FolderDifferences>,
    },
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
    Transcript {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        conversations: bool,
        /// The viewer can run suggested commands there (D43), so it gets
        /// the button. An older one would run them on itself.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        commands: bool,
        /// Whether the app knows messages the user didn't type
        /// (`TranscriptItem::Handed`); an older one gets them as text.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        handed: bool,
        /// Whether the app can ask for a picture there
        /// (`ImageSource::Elsewhere`); an older one can't even read that.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        pictures: bool,
        chat: String,
        window: WindowRequest,
    },
    Device {
        /// The viewer knows GitLab's sign-in. An older one can't read a page
        /// with it (`SignInCli::GitLab`).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        gitlab: bool,
    },
    /// The device's subchats of a chat, wherever that is (#595).
    Subchats {
        parent: String,
    },
    /// The device's chats with a card the user can answer (#700).
    Waiting,
    /// The device's own settings (#232); the others reach it by sync.
    Settings,
    /// The files that device got and those that wait there (D51).
    Files,
    /// The commands the user runs there (D43).
    Commands,
    /// One command's output.
    CommandOutput {
        run: String,
    },
    /// The device's own activity log (D8).
    Activity {
        window: WindowRequest,
    },
}

/// The user's answer in the dialog that asks before a chat is deleted (D46).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Confirmed {
    /// The dialog said that the chat works and stops it first.
    #[serde(default)]
    pub stop: bool,
}

/// What a user can do on another device's screens.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Action {
    /// Deletes a file of that device (D51).
    DeleteFile {
        device: String,
        id: String,
    },
    /// Tries again to send a file that waits there.
    RetryFile {
        id: String,
    },
    /// The user runs a suggested command there (D43).
    Command {
        action: super::commands::CommandAction,
    },
    /// Stops the chat and all of its subchats (#595).
    StopAll {
        chat: String,
    },
    DecideWorker {
        creator: String,
        id: String,
        edit: Option<crate::WorkerEdit>,
    },
    StartChat {
        project: String,
        agent: ChatAgent,
        text: String,
        /// The try it belongs to ([`Action::attempt_mut`]).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attempt: Option<uuid::Uuid>,
    },
    StartChatInMode {
        project: String,
        agent: ChatAgent,
        text: String,
        mode: ChatMode,
        /// The try it belongs to ([`Action::attempt_mut`]).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attempt: Option<uuid::Uuid>,
    },
    /// A new chat with a model and effort from this device's list
    /// (#282). The owner checks them against its own list; a distinct tag
    /// so an older owner refuses instead of starting with its default.
    StartChatWithModel {
        project: String,
        agent: ChatAgent,
        text: String,
        mode: Option<ChatMode>,
        model: Option<String>,
        effort: Option<String>,
        /// The account, when it isn't the agent's first one (#344).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account: Option<String>,
        /// The try it belongs to ([`Action::attempt_mut`]).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attempt: Option<uuid::Uuid>,
    },
    /// A new chat in a worktree of its own, with files, or both. A distinct
    /// tag, so an older owner refuses instead of starting it in the
    /// project's checkout or without the files.
    StartChatWithOptions {
        project: String,
        agent: ChatAgent,
        text: String,
        mode: Option<ChatMode>,
        model: Option<String>,
        effort: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account: Option<String>,
        worktree: bool,
        /// Where the files can be fetched from while this call runs.
        transfer: uuid::Uuid,
        attachments: Vec<OfferedAttachment>,
        /// The chat it stands under, for "New subchat" (#595).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent: Option<String>,
        /// The try it belongs to ([`Action::attempt_mut`]).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attempt: Option<uuid::Uuid>,
    },
    SetChatMode {
        chat: String,
        mode: ChatMode,
    },
    /// Full access in a chat for the usual time, or until the user turns it
    /// off.
    SetFullAccess {
        chat: String,
        open: bool,
    },
    /// The chat goes back to its mode before Full access.
    EndFullAccess {
        chat: String,
    },
    /// On a local model in Full access: the agent leaves the sandbox, or
    /// comes back.
    SetLeavesSandbox {
        chat: String,
        leaves: bool,
    },
    /// Full access in a chat lasts an hour longer.
    AddFullAccessHour {
        chat: String,
    },
    /// Changes a chat's model and effort from its next turn (#282),
    /// checked against the owner's own list.
    SetChatModel {
        chat: String,
        model: String,
        effort: String,
    },
    /// The chat stays on its model's version (#637). A tag of its own, so
    /// an older owner refuses it.
    KeepChatModel {
        chat: String,
    },
    /// Switches a chat to another agent from its next turn, with a model
    /// from the owner's list for it (#282). A tag of its own, so an older
    /// owner refuses it.
    SetChatAgent {
        chat: String,
        agent: ChatAgent,
        model: String,
        effort: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account: Option<String>,
    },
    RenameChat {
        chat: String,
        title: String,
    },
    SetChatGlyph {
        chat: String,
        glyph: String,
    },
    SetChatArchived {
        chat: String,
        archived: bool,
    },
    SendMessage {
        chat: String,
        text: String,
        /// An older owner doesn't know it and queues the message.
        #[serde(default, skip_serializing_if = "SendTiming::is_default")]
        timing: SendTiming,
    },
    /// Distinct wire tag so an older owner cannot send just the text.
    SendMessageWithAttachments {
        #[serde(default)]
        live_send: bool,
        chat: String,
        text: String,
        transfer: uuid::Uuid,
        attachments: Vec<OfferedAttachment>,
        /// An older owner doesn't know it and queues the message.
        #[serde(default, skip_serializing_if = "SendTiming::is_default")]
        timing: SendTiming,
    },
    CancelMessage {
        chat: String,
        message: String,
    },
    StopChat {
        chat: String,
    },
    /// A message this device kept while the owner was offline; `id`
    /// makes it arrive once (remote/outbox.rs).
    DeliverQueued {
        chat: String,
        id: String,
        text: String,
        /// An older owner doesn't know it and queues the message.
        #[serde(default, skip_serializing_if = "SendTiming::is_default")]
        timing: SendTiming,
    },
    /// Queue, Continue, Retry and the usage-limit options (#202).
    Turn {
        chat: String,
        action: crate::turn_flow::TurnAction,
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
    ApprovePair {
        card: String,
    },
    /// The answers on a card for servers, by their names.
    ApproveServers {
        card: String,
        look: Vec<String>,
        change: Vec<String>,
        always: bool,
    },
    /// Ends a chat's work on one of the user's servers.
    EndServer {
        chat: String,
        server: String,
    },
    /// Says what a command there does (D30). It names the command; its text
    /// is the owner's.
    Explain {
        target: crate::ExplainTarget,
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
    /// Gets a project's code or files into its folder there, or looks at
    /// the folder again.
    SetUpProject {
        project: String,
        /// The user asked for it there in so many words. Without it this is
        /// a device that says a project became a git one, which copies no
        /// files of a project that is to live on one device.
        #[serde(default)]
        asked: bool,
    },
    /// The user put the project on `device`, so it may get the code there,
    /// or took it away again. `now`: the user just did, so it undoes that
    /// it was taken away before.
    ShareProject {
        project: String,
        device: String,
        put: bool,
        now: bool,
    },
    /// One folder of the project's files there.
    ListProjectFiles {
        project: String,
        path: String,
        hidden: bool,
    },
    /// Lets the asking device read one file; answered with its lease.
    OpenProjectFile {
        project: String,
        path: String,
    },
    /// Lets the asking device read a picture that the row `seq` shows;
    /// answered with its lease, like a project's file.
    OpenPicture {
        chat: String,
        seq: u64,
        /// As the answer names it. No path is taken from here: the row has
        /// to name it too.
        reference: String,
    },
    ProjectFileChunk {
        lease: uuid::Uuid,
        offset: u64,
    },
    ListFolder {
        path: Option<String>,
        hidden: bool,
    },
    CreateProjectFolder {
        project: String,
    },
    /// The Changes view of a chat there.
    Changes {
        action: super::changes::ChangesAction,
    },
    /// The servers a chat's project lists in its `.mcp.json` there, while
    /// nobody answered the offer to look at them.
    ListedServers {
        chat: String,
    },
    AnswerListedServers {
        chat: String,
        review: bool,
    },
    /// How much room a project's build caches take there (D31).
    ProjectCacheSize {
        project: String,
    },
    ClearProjectCaches {
        project: String,
    },
    /// Chats on Pi may run one command in the project's folder there, as the
    /// user typed it.
    AllowCommand {
        project: String,
        command: String,
    },
    /// Clears old entries of the activity log there.
    ClearLog {
        action: super::activity::ClearLog,
    },
    /// Searches the device's activity log.
    SearchActivity {
        query: String,
        limit: u32,
    },
    StartLogin {
        cli: SignInCli,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account: Option<String>,
    },
    /// The device's own copies of the agent CLIs (D37); with `look` it
    /// asks their source for the newest versions first.
    AgentCopies {
        look: bool,
    },
    /// Updates a CLI's own copy there, or goes back: asks for the card.
    UpdateAgent {
        agent: ChatAgent,
        to: UpdateTo,
    },
    /// Changes the device's agents and their accounts (#344).
    AddAgent {
        agent: ChatAgent,
        name: String,
    },
    RenameAgent {
        account: String,
        name: String,
    },
    RemoveAgent {
        account: String,
    },
    /// Changes the device's model servers (#511).
    AddModelServer {
        name: String,
        address: String,
    },
    RemoveModelServer {
        server: String,
    },
    /// The user's tap, with the row's `confirmable` as they saw it.
    ConfirmModelServer {
        server: String,
        shown: String,
    },
    UnconfirmModelServer {
        server: String,
    },
    /// Sets the device's search service up, its key among it (#515).
    SetWebSearch {
        input: crate::WebSearchInput,
    },
    RemoveWebSearch,
    /// Lets `device` use the device that gets this, or no longer (D35).
    SetAccess {
        device: String,
        allowed: bool,
        /// The request this answers: it counts only while that one waits.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        asked_ms: Option<u64>,
    },
    /// The device that sends it asks the user to let it use the one that
    /// gets it. Gives nothing.
    AskAccess,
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
    /// Checks the sign-ins again after a check that couldn't tell. Asked
    /// only of a device that reported such a problem, so it knows this.
    RetrySignInCheck,
    /// What moving the chat to `to` would do.
    PreviewMove {
        chat: String,
        to: String,
        folder: Option<String>,
    },
    MoveChat {
        chat: String,
        to: String,
        options: crate::moves::MoveOptions,
    },
    /// `confirmed`: the user answered the dialog that asked (D46). Without
    /// it, an app from before that dialog, this device asks with a card.
    DeleteChat {
        chat: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        confirmed: Option<Confirmed>,
    },
    /// The user lifts a chat's restriction to local models.
    LiftRestriction {
        chat: String,
    },
    /// Changes one of the device's own settings, or with `value_json`
    /// `None` resets it. It passes that device's policy (#232).
    SetSetting {
        setting: String,
        value_json: Option<String>,
    },
    DecideProposal {
        id: String,
        revision: u32,
        approve: bool,
        credentials: Vec<crate::proposals::ProposalCredential>,
    },
    AllowProposalAgain {
        id: String,
        revision: u32,
    },
    ReviewProposalServer {
        proposal: String,
        server: String,
        picks: Option<Vec<crate::proposals::ProposalToolChoice>>,
    },
    EnterServerKey {
        proposal: String,
        server: String,
        keys: Vec<crate::proposals::ProposalCredential>,
    },
    DeclineProposalServer {
        proposal: String,
        server: String,
    },
    /// A new value for one of an MCP server's secrets on the device that
    /// gets this. `server` in it is the server's ID.
    ReplaceMcpSecret {
        secret: crate::proposals::ProposalCredential,
    },
    /// The first key of a web server nobody gave one yet, for the device that
    /// gets this. It has no name, so `field` in it is empty.
    AddMcpKey {
        secret: crate::proposals::ProposalCredential,
    },
}

impl Action {
    /// For a new chat: the ID of this try to start it. The same try sent
    /// again carries the same one, so the owner answers with the chat it
    /// already has (#461). An older owner ignores it and starts another.
    pub(crate) fn attempt_mut(&mut self) -> Option<&mut Option<uuid::Uuid>> {
        match self {
            Action::StartChat { attempt, .. }
            | Action::StartChatInMode { attempt, .. }
            | Action::StartChatWithModel { attempt, .. }
            | Action::StartChatWithOptions { attempt, .. } => Some(attempt),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Reply {
    /// The file stays where it is, for this reason.
    FileRefused {
        problem: aitvaras_store::device_files::FileProblem,
    },
    WorkerOptions {
        capacity: crate::core::workers::Capacity,
    },
    WorkerApproval {
        claimed: Box<crate::core::workers::Claimed>,
    },
    WorkerResult {
        started: bool,
    },
    Subchat {
        heard: crate::core::subchats::Heard,
    },
    ChatClosed {
        chat: aitvaras_model::ChatId,
        hops: u32,
        handovers: String,
    },
    ChatAddress {
        chat: aitvaras_model::ChatId,
        title: String,
        hops: u32,
        handovers: String,
    },
    MailBody {
        message: aitvaras_model::conversation::Message,
    },
    MailReceipt {
        id: uuid::Uuid,
        status: aitvaras_model::conversation::Status,
    },
    ProjectHistory {
        project: aitvaras_model::ProjectId,
        answer: crate::core::history::Answer,
    },
    ProjectPresence {
        project: aitvaras_model::ProjectId,
        rows: Vec<crate::ActiveChat>,
        truncated: bool,
    },
    /// A yes or no, never since when.
    InUse {
        in_use: bool,
    },
    /// `None`: explanations are off for that agent.
    Explained {
        text: Option<String>,
    },
    Done,
    /// The answer to a click on Run (D43).
    Command {
        start: crate::CommandStart,
    },
    /// [`Action::StopAll`]: the devices it couldn't reach.
    Stopped {
        unreachable: Vec<String>,
    },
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
    CacheSize {
        bytes: u64,
    },
    ListedServers {
        names: Vec<String>,
    },
    Changes {
        reply: super::changes::ChangesReply,
    },
    LogCleared {
        state: super::activity::LogCleared,
    },
    ActivityHits {
        search: crate::ActivitySearch,
    },
    AgentCopies {
        copies: Vec<AgentCopy>,
    },
    Kept {
        unknown: Vec<u64>,
    },
    Preview {
        preview: crate::moves::MovePreview,
    },
    Moved {
        started: crate::moves::MoveStarted,
    },
    Checked {
        checked: MoveChecked,
    },
    /// A piece of a Move's part, base64, and the part's whole size.
    Chunk {
        data: String,
        total: u64,
    },
    AttachmentInfo {
        lease: uuid::Uuid,
        name: String,
        info: PartInfo,
    },
    Code {
        answer: CodeAnswer,
    },
    Files {
        answer: FilesAnswer,
    },
    ProjectFiles {
        files: crate::files::ProjectFiles,
    },
    ProjectFile {
        lease: uuid::Uuid,
        info: PartInfo,
    },
    MoveState {
        state: MoveAnswer,
        /// With `Committed`: the chat's Moves, this one last, signed by
        /// the source (mirrors). Never sent before the Move commits.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        handovers: Option<Vec<WireHandover>>,
    },
    Heads {
        heads: Vec<MirrorEntry>,
        more: bool,
    },
    Rows {
        head: Box<WireHead>,
        rows: Vec<WireRow>,
        more: bool,
    },
    /// Whether this device reaches the device asked about.
    Reaches {
        online: bool,
    },
    Failed {
        error: CoreError,
    },
}

/// How a Move stands at its source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MoveAnswer {
    /// The target owns the chat.
    Committed,
    /// The source still owns it and the Move is over.
    Aborted,
    /// Still undecided: ask again.
    Open,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Which device answered comes from its connection. A device that names
    /// another one in its message changes nothing.
    #[test]
    fn an_answer_cannot_say_which_device_it_came_from() {
        for action in [
            serde_json::json!({ "type": "approve", "card": "c", "forProject": false }),
            serde_json::json!({ "type": "deny", "card": "c", "reason": null }),
            serde_json::json!({ "type": "approvePair", "card": "c" }),
            serde_json::json!({
                "type": "answerPlan", "chat": "c", "request": "r", "approve": true, "feedback": null
            }),
            serde_json::json!({
                "type": "answerQuestions", "chat": "c", "request": "r", "answers": []
            }),
        ] {
            let plain: Action = serde_json::from_value(action.clone()).unwrap();
            let mut posing = action;
            posing["on"] = "Mac".into();
            posing["from"] = "Mac".into();
            assert_eq!(serde_json::from_value::<Action>(posing).unwrap(), plain);
        }
    }
}
