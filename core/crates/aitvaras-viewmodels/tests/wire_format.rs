//! The serialized patches, pinned. This JSON is what the remote path will
//! send (D6), so a change here is a protocol change: review the snapshot
//! diff like an API change.
#![allow(clippy::unwrap_used)]

mod common;

use aitvaras_agents::{AgentEvent, RequestId, RequestKind, ToolStatus};
use aitvaras_model::ProjectId;
use aitvaras_viewmodels::markdown::Markdown;
use aitvaras_viewmodels::{
    ChatAgent, ChatState, DemoAction, QueuedMessage, ReviewStage, ReviewingView, ServerView,
    StopActions, StreamChange, Streaming, ToolReviewView, TranscriptItem, TranscriptLive,
    TranscriptPatch, TurnAction, UsageLimitOptions, WindowRequest,
};
use common::chat::{ChatsMirror, TranscriptMirror, open_chats};
use common::{ActivityMirror, ApprovalsMirror, ProjectsMirror, open};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn patches_as_json() {
    let h = open().await;
    let project = h.core.create_project("Garden").await.unwrap();

    let projects = ProjectsMirror::new();
    let cards = ApprovalsMirror::new();
    let log = ActivityMirror::new();
    let _p = h.core.subscribe_projects(projects.clone());
    let _c = h.core.subscribe_approvals(cards.clone());
    let _l = h
        .core
        .subscribe_activity(WindowRequest::Tail { rows: 10 }, log.clone());
    // Every screen's Reset must arrive before the demo writes the card, or a
    // slow first load puts the card in the Reset instead of an Insert.
    projects
        .deliveries
        .until(|| projects.deliveries.count() == 1)
        .await;
    cards
        .deliveries
        .until(|| cards.deliveries.count() == 1)
        .await;
    log.deliveries.until(|| log.deliveries.count() == 1).await;

    h.core
        .run_demo(DemoAction::WriteNote, Some(project.id.clone()))
        .unwrap();
    cards.deliveries.until(|| cards.cards().len() == 1).await;
    let card = cards.cards()[0].clone();
    h.core
        .deny(&card.id, Some("Not today".into()))
        .await
        .unwrap();
    log.deliveries.until(|| log.window().total == 1).await;
    cards.deliveries.until(|| cards.cards().is_empty()).await;

    insta::assert_json_snapshot!("projects", *projects.batches.lock().unwrap());
    insta::assert_json_snapshot!("approvals", *cards.batches.lock().unwrap());
    insta::assert_json_snapshot!("activity", log.patches());
}

/// A transcript with every kind of row, as a fresh subscription loads it,
/// the chats list, and the patches that only arrive later.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chat_patches_as_json() {
    let c = open_chats().await;
    let core = &c.h.core;
    let chat = core
        .start_chat(
            &ProjectId::GENERAL.to_string(),
            ChatAgent::ClaudeCode,
            "Fix the build",
        )
        .await
        .unwrap();
    let agent = c.launcher.latest().await;
    let mirror = TranscriptMirror::new();
    let _sub = core
        .subscribe_transcript(&chat, WindowRequest::Tail { rows: 20 }, mirror.clone())
        .unwrap();

    agent.emit(AgentEvent::Message {
        item: "m1".into(),
        role: aitvaras_agents::Role::Assistant,
        text: "Looking at **the logs** in `build.log`, where $n^2$ grows:\n\n- one\n- two".into(),
        input: None,
        commentary: true,
    });
    agent.emit(AgentEvent::ToolStarted {
        call: "c1".into(),
        name: "Read".into(),
        input: serde_json::json!({ "file_path": "/tmp/project/build.log" }),
    });
    agent.emit(AgentEvent::ToolFinished {
        call: "c1".into(),
        status: ToolStatus::Succeeded,
        output: serde_json::json!("error: missing semicolon"),
    });
    agent.request("r1", "Bash");
    let card = |w: &common::chat::Transcript| {
        w.rows.iter().find_map(|row| match &row.item {
            TranscriptItem::Approval {
                card_id: Some(card),
                actionable: true,
                ..
            } => Some(card.clone()),
            _ => None,
        })
    };
    mirror
        .deliveries
        .until(|| card(&mirror.window()).is_some())
        .await;
    core.deny(&card(&mirror.window()).unwrap(), Some("Not that".into()))
        .await
        .unwrap();
    agent.emit(AgentEvent::ToolFinished {
        call: "call-r1".into(),
        status: ToolStatus::Denied {
            reason: "Not that".into(),
        },
        output: serde_json::Value::Null,
    });
    agent.emit(AgentEvent::Request {
        id: RequestId("p1".into()),
        call: None,
        kind: RequestKind::Plan {
            text: "1. Add the semicolon".into(),
        },
    });
    mirror
        .deliveries
        .until(|| {
            mirror.window().rows.iter().any(|row| {
                matches!(
                    &row.item,
                    TranscriptItem::Plan {
                        actionable: true,
                        ..
                    }
                )
            }) && mirror.window().rows.iter().any(|row| {
                matches!(
                    &row.item,
                    TranscriptItem::Tool {
                        state: aitvaras_viewmodels::ToolRowState::Denied,
                        ..
                    }
                )
            }) && mirror.window().rows.iter().any(|row| {
                // The card's row is updated after the denial on its own;
                // the snapshot below must not race it.
                matches!(&row.item, TranscriptItem::Approval { answered: true, .. })
            }) && mirror.window().rows.iter().any(|row| {
                // So is the first message's, once the agent has it.
                matches!(&row.item, TranscriptItem::User { accepted: true, .. })
            })
        })
        .await;

    let fresh = TranscriptMirror::new();
    let _fresh = core
        .subscribe_transcript(&chat, WindowRequest::Tail { rows: 20 }, fresh.clone())
        .unwrap();
    fresh
        .deliveries
        .until(|| fresh.deliveries.count() == 1)
        .await;
    insta::assert_json_snapshot!("transcript_reset", fresh.patches());

    let list = ChatsMirror::new();
    let _list = core.subscribe_chats(list.clone());
    list.deliveries.until(|| list.deliveries.count() == 1).await;
    insta::assert_json_snapshot!("chats", list.chats());

    // The patches that only follow a Reset, built by hand so their order
    // doesn't depend on timing.
    let later = vec![
        TranscriptPatch::Update {
            rows: vec![fresh.window().rows[0].clone()],
        },
        TranscriptPatch::TrimFront { count: 2 },
        TranscriptPatch::Counts {
            total: 40,
            newer: 3,
        },
        TranscriptPatch::Stream {
            change: StreamChange::Start {
                streaming: Streaming {
                    committed: Markdown::parse("# Plan").blocks,
                    tail: Markdown::parse("Adding the **bol**").blocks,
                },
            },
        },
        TranscriptPatch::Stream {
            change: StreamChange::Grow {
                committed: Markdown::parse("Adding the **bold** part.").blocks,
                tail: Markdown::parse("- one").blocks,
            },
        },
        TranscriptPatch::Stream {
            change: StreamChange::End,
        },
        TranscriptPatch::Live {
            live: TranscriptLive {
                quiet_since_ms: None,
                state: ChatState::Running,
                context: Some(aitvaras_viewmodels::ContextGauge {
                    used_tokens: Some(71_000),
                    window_tokens: Some(100_000),
                    added_bytes: 52,
                    can_compact: true,
                    compact_queued: true,
                    tokens_per_second: Some(42),
                }),
                queue: vec![QueuedMessage {
                    id: "00000000-0000-0000-0000-000000000009".into(),
                    text: "Then the tests".into(),
                    held: false,
                    waiting_on: Some("server".into()),
                    undelivered: true,
                    into_turn: true,
                    fits_turn: true,
                }],
                workers: Vec::new(),
                proposals: vec![aitvaras_viewmodels::proposals::ProposalView {
                    id: "00000000-0000-0000-0000-00000000000a".into(),
                    revision: 1,
                    status: "pending".into(),
                    may_repeat: false,
                    changes: vec![aitvaras_viewmodels::proposals::ProposalChangeView {
                        label: "Light or dark".into(),
                        before: "system".into(),
                        after: "dark".into(),
                        warning: None,
                        connect: Some(aitvaras_viewmodels::proposals::ProposalConnectView {
                            name: "tracker".into(),
                            address: "https://mcp.example.com/mcp".into(),
                            scope: "This project".into(),
                            location: "this device".into(),
                            headers: vec!["X-Region: eu".into()],
                        }),
                    }],
                    fields: Vec::new(),
                    servers: vec![aitvaras_viewmodels::proposals::ProposalServerView {
                        id: "00000000-0000-0000-0000-00000000000b".into(),
                        name: "tracker".into(),
                        status: "unchecked".into(),
                        tools: Vec::new(),
                        hosted: true,
                        needs_sign_in: false,
                        keys: vec!["Authorization".into()],
                        other_keys: vec![],
                        has_key: true,
                        problem: Some("The server didn't accept this key.".into()),
                    }],
                }],
                queue_paused: false,
                automation_paused: false,
                stop: None,
                next_wakeup_ms: None,
                reviewing: vec![ToolReviewView {
                    title: "Save a memory".into(),
                    reviewing: ReviewingView {
                        stage: ReviewStage::Reasoned,
                        started_ms: 1_796_086_800_000,
                    },
                }],
                servers: vec![ServerView {
                    id: 1,
                    title: "Server on port 3000".into(),
                    command: "npm run dev".into(),
                    started_ms: 1_796_086_800_000,
                }],
                handover: Some(aitvaras_viewmodels::HandoverView {
                    from: ChatAgent::ClaudeCode,
                    to: ChatAgent::Codex,
                    messages: 212,
                    tokens: 80_000,
                    budget: 50_000,
                    over_budget: true,
                    everything: true,
                    card: Some(aitvaras_viewmodels::HandoverCardView {
                        queued: Some("00000000-0000-0000-0000-000000000009".into()),
                        summarize_blocked: None,
                        summarizing: false,
                        failed: None,
                    }),
                    from_account: "claude".into(),
                    to_account: "codex".into(),
                }),
                sessions: vec![aitvaras_viewmodels::BackendSessionView {
                    agent: ChatAgent::ClaudeCode,
                    new_messages: 12,
                    account: "claude@work".into(),
                }],
            },
        },
        TranscriptPatch::Live {
            live: TranscriptLive {
                quiet_since_ms: None,
                state: ChatState::Stopped,
                context: None,
                queue: Vec::new(),
                workers: Vec::new(),
                proposals: Vec::new(),
                handover: None,
                sessions: Vec::new(),
                queue_paused: true,
                automation_paused: false,
                stop: Some(StopActions {
                    reason: "Usage limit reached".into(),
                    after_seq: 41,
                    can_retry: true,
                    usage_limit: Some(UsageLimitOptions {
                        auto_continue: true,
                        continues_at_ms: Some(1_796_086_830_000),
                        keep_awake: true,
                        continue_with: vec![ChatAgent::Codex],
                    }),
                }),
                next_wakeup_ms: Some(1_796_087_000_000),
                servers: Vec::new(),
                reviewing: Vec::new(),
            },
        },
    ];
    insta::assert_json_snapshot!("transcript_later", later);
    core.shutdown().await;
}

/// The app messages between peers and the Devices screens (#146), pinned
/// the same way: a change here is a protocol change.
#[test]
fn remote_messages_as_json() {
    use aitvaras_viewmodels::remote::wire::{
        Action, AppMessage, MirrorEntry, OfferedAttachment, PartInfo, Reply, ScreenSpec,
        WireHandover, WireHead, WireRow,
    };
    use aitvaras_viewmodels::{
        AccessAsk, AccessRow, AddressLabel, AddressRow, AgentAccount, AgentUsage, BundledPi,
        ChatMode, CliRow, CoreError, DeviceDetails, DeviceLink, DevicePatch, DeviceRow,
        DeviceUpdate, DevicesPatch, FolderEntry, FolderListing, LoginRow, LoginStage, NetworkView,
        SignInCli, SignInState, ToolRow, UsageLimitView,
    };

    let messages = vec![
        AppMessage::Subscribe {
            sub: 1,
            screen: ScreenSpec::Transcript {
                conversations: false,
                commands: false,
                handed: false,
                pictures: false,
                chat: "c".into(),
                window: WindowRequest::Tail { rows: 50 },
            },
        },
        AppMessage::Subscribe {
            sub: 2,
            screen: ScreenSpec::Device,
        },
        AppMessage::Subscribe {
            sub: 3,
            screen: ScreenSpec::Waiting,
        },
        AppMessage::SomeoneThere,
        AppMessage::UserThere,
        AppMessage::SetWindow {
            sub: 1,
            window: WindowRequest::Around {
                seq: 9,
                before: 2,
                after: 2,
            },
        },
        AppMessage::Unsubscribe { sub: 1 },
        AppMessage::Keep { subs: vec![1, 2] },
        AppMessage::Batch {
            sub: 1,
            seq: 1,
            patches: serde_json::json!([]),
        },
        AppMessage::Ended { sub: 2 },
        AppMessage::OpsChanged,
        AppMessage::MirrorHeads {
            after: Some("c".into()),
            marks: true,
        },
        AppMessage::MirrorRows {
            chat: "c".into(),
            hops: 1,
            since: 4,
            after_seq: 10,
            marks: true,
        },
        AppMessage::MirrorsChanged,
        AppMessage::MirrorOwnerOnline {
            device: "ab".repeat(32),
        },
        AppMessage::Action {
            action: Action::DeleteChat {
                chat: "c".into(),
                confirmed: None,
            },
        },
        AppMessage::Action {
            action: Action::DeleteChat {
                chat: "c".into(),
                confirmed: Some(aitvaras_viewmodels::remote::wire::Confirmed { stop: true }),
            },
        },
        AppMessage::Action {
            action: Action::LiftRestriction { chat: "c".into() },
        },
        AppMessage::Action {
            action: Action::OpenPicture {
                chat: "c".into(),
                seq: 3,
                reference: "out/a.png".into(),
            },
        },
        AppMessage::Action {
            action: Action::StartChatInMode {
                project: "p".into(),
                agent: ChatAgent::Codex,
                text: "Hello".into(),
                mode: ChatMode::Ask,
                attempt: None,
            },
        },
        AppMessage::Action {
            action: Action::SetChatMode {
                chat: "c".into(),
                mode: ChatMode::Auto,
            },
        },
        AppMessage::Action {
            action: Action::StartLogin {
                account: None,
                cli: SignInCli::ClaudeCode,
            },
        },
        AppMessage::Action {
            action: Action::StartLogin {
                account: Some("claude@ab12".into()),
                cli: SignInCli::ClaudeCode,
            },
        },
        AppMessage::Action {
            action: Action::AgentCopies { look: true },
        },
        AppMessage::Action {
            action: Action::UpdateAgent {
                agent: ChatAgent::ClaudeCode,
                to: aitvaras_viewmodels::UpdateTo::Newest,
            },
        },
        AppMessage::Action {
            action: Action::UpdateAgent {
                agent: ChatAgent::Codex,
                to: aitvaras_viewmodels::UpdateTo::Previous,
            },
        },
        AppMessage::Action {
            action: Action::AddAgent {
                agent: ChatAgent::Codex,
                name: "Work".into(),
            },
        },
        AppMessage::Action {
            action: Action::RenameAgent {
                account: "codex@ab12".into(),
                name: "Office".into(),
            },
        },
        AppMessage::Action {
            action: Action::RetrySignInCheck,
        },
        AppMessage::Action {
            action: Action::SetAccess {
                device: "cd".repeat(32),
                allowed: true,
                asked_ms: None,
            },
        },
        AppMessage::Action {
            action: Action::SetAccess {
                device: "cd".repeat(32),
                allowed: true,
                asked_ms: Some(1_766_000_000_000),
            },
        },
        AppMessage::Action {
            action: Action::AskAccess,
        },
        AppMessage::Action {
            action: Action::AddModelServer {
                name: "Mine".into(),
                address: "http://localhost:11434".into(),
            },
        },
        AppMessage::Action {
            action: Action::ConfirmModelServer {
                server: "s".into(),
                shown: "seen".into(),
            },
        },
        AppMessage::Action {
            action: Action::UnconfirmModelServer { server: "s".into() },
        },
        AppMessage::Action {
            action: Action::RemoveModelServer { server: "s".into() },
        },
        AppMessage::Action {
            action: Action::RemoveAgent {
                account: "codex@ab12".into(),
            },
        },
        AppMessage::Action {
            action: Action::LoginCallback {
                login: "l".into(),
                target: "/callback?code=x&state=y".into(),
            },
        },
        AppMessage::Action {
            action: Action::ListFolder {
                path: Some("/home/user".into()),
                hidden: false,
            },
        },
        AppMessage::Action {
            action: Action::Turn {
                chat: "c".into(),
                action: TurnAction::ContinueWith {
                    after_seq: 41,
                    agent: ChatAgent::Codex,
                },
            },
        },
        AppMessage::Action {
            action: Action::Turn {
                chat: "c".into(),
                action: TurnAction::SaveQueued {
                    id: "q".into(),
                    text: "Then the tests".into(),
                },
            },
        },
        AppMessage::Action {
            action: Action::Turn {
                chat: "c".into(),
                action: TurnAction::Handover {
                    choice: aitvaras_viewmodels::HandoverChoice::Summarize,
                },
            },
        },
        AppMessage::Action {
            action: Action::DeliverQueued {
                chat: "c".into(),
                id: "q".into(),
                text: "Kept while you were offline".into(),
                timing: aitvaras_viewmodels::SendTiming::AfterTurn,
            },
        },
        AppMessage::Action {
            action: Action::StartChatWithModel {
                account: None,
                project: "p".into(),
                agent: ChatAgent::ClaudeCode,
                text: "Hello".into(),
                mode: None,
                model: Some("big-1".into()),
                effort: Some("high".into()),
                attempt: Some(uuid::Uuid::from_u128(7)),
            },
        },
        AppMessage::Action {
            action: Action::StartChatWithOptions {
                project: "p".into(),
                agent: ChatAgent::Codex,
                text: "Look at this".into(),
                mode: Some(ChatMode::Ask),
                model: None,
                effort: None,
                account: Some("codex:work".into()),
                worktree: true,
                parent: None,
                transfer: uuid::Uuid::nil(),
                attachments: vec![OfferedAttachment {
                    id: uuid::Uuid::nil(),
                    name: "notes.txt".into(),
                    info: PartInfo {
                        bytes: 3,
                        sha256: "ab".into(),
                    },
                }],
                attempt: None,
            },
        },
        AppMessage::Action {
            action: Action::SetFullAccess {
                chat: "c".into(),
                open: true,
            },
        },
        AppMessage::Action {
            action: Action::EndFullAccess { chat: "c".into() },
        },
        AppMessage::Action {
            action: Action::ApproveServers {
                card: "a".into(),
                look: vec!["home".into()],
                change: vec![],
                always: true,
            },
        },
        AppMessage::Action {
            action: Action::ApproveServersWithKeys {
                card: "a".into(),
                look: vec![],
                change: vec!["home".into()],
                always: false,
                approvals: vec!["certificate".into()],
            },
        },
        AppMessage::Action {
            action: Action::ApproveWithKey {
                card: "a".into(),
                approval: "certificate".into(),
            },
        },
        AppMessage::Action {
            action: Action::LookUpAgentServer {
                name: "home".into(),
            },
        },
        AppMessage::Action {
            action: Action::AskAgentKeyTest {
                server: "aitvaras-0".into(),
            },
        },
        AppMessage::Action {
            action: Action::TestAgentKey {
                ask: "{}".into(),
                approval: "certificate".into(),
            },
        },
        AppMessage::Action {
            action: Action::EndServer {
                chat: "c".into(),
                server: "home".into(),
            },
        },
        AppMessage::Action {
            action: Action::SetLeavesSandbox {
                chat: "c".into(),
                leaves: true,
            },
        },
        AppMessage::Action {
            action: Action::SetChatModel {
                chat: "c".into(),
                model: "big-1".into(),
                effort: "low".into(),
            },
        },
        AppMessage::Action {
            action: Action::SetChatAgent {
                account: None,
                chat: "c".into(),
                agent: ChatAgent::Codex,
                model: "gpt-big".into(),
                effort: "medium".into(),
            },
        },
    ];
    let head = WireHead {
        archived: None,
        archive_sig: None,
        mark: Some(aitvaras_store::restricted::Mark {
            restricted: true,
            web: Some(false),
        }),
        mark_sig: Some("c2ln".into()),
        parent: None,
        parent_sig: None,
        chat: "c".into(),
        owner: "ab".repeat(32),
        owner_name: "Mac".into(),
        hops: 1,
        project: "p".into(),
        agent: "claude".into(),
        title: "Fix login".into(),
        status: "idle".into(),
        mode: ChatMode::Auto,
        created_ms: 1_700_000_000_000,
        updated_ms: 1_700_000_000_001,
        rev: 5,
        rows: 2,
        branch: Some("feature".into()),
        continued_from: Some("o".into()),
        continued_owner: Some("cd".repeat(32)),
        cert: "Y2VydA==".into(),
        sig: "c2ln".into(),
        handovers: vec![WireHandover {
            from: "cd".repeat(32),
            to: "ab".repeat(32),
            hops: 1,
            cert: "Y2VydA==".into(),
            sig: "c2ln".into(),
        }],
    };
    let replies = vec![
        Reply::InUse { in_use: true },
        Reply::Done,
        Reply::LoginRequested {
            login: "l".into(),
            card: "c".into(),
        },
        Reply::AgentCopies {
            copies: vec![
                aitvaras_viewmodels::AgentCopy {
                    agent: ChatAgent::ClaudeCode,
                    current: Some("2.1.400".into()),
                    previous: Some("2.1.390".into()),
                    newest: Some("2.1.410".into()),
                    step: Some(aitvaras_viewmodels::UpdateStep::SignedIn),
                    failed: Some("It didn't start.".into()),
                    not_offered: None,
                    back_failed: true,
                    others: 1,
                    unanswered: false,
                },
                aitvaras_viewmodels::AgentCopy {
                    agent: ChatAgent::Codex,
                    current: None,
                    previous: None,
                    newest: None,
                    step: None,
                    failed: None,
                    not_offered: Some("Update Codex on this device yourself.".into()),
                    back_failed: true,
                    others: 1,
                    unanswered: false,
                },
            ],
        },
        Reply::Folder {
            listing: FolderListing {
                path: "/home/user".into(),
                parent: Some("/home".into()),
                home: "/home/user".into(),
                is_git: false,
                folders: vec![FolderEntry {
                    name: "repo".into(),
                    path: "/home/user/repo".into(),
                    is_git: true,
                }],
                truncated: false,
            },
        },
        Reply::Kept { unknown: vec![2] },
        Reply::Heads {
            heads: vec![
                MirrorEntry::Chat(Box::new(head.clone())),
                MirrorEntry::Deleted {
                    chat: "d".into(),
                    owner: "ab".repeat(32),
                    hops: 0,
                    deleted_ms: 1_700_000_000_000,
                    cert: "Y2VydA==".into(),
                    sig: "c2ln".into(),
                    handovers: vec![],
                },
            ],
            more: false,
        },
        Reply::Rows {
            head: Box::new(head),
            rows: vec![WireRow {
                seq: 1,
                rev: 5,
                row: "{}".into(),
                sig: "c2ln".into(),
            }],
            more: true,
        },
        Reply::Reaches { online: true },
        Reply::Failed {
            error: CoreError::Unreachable {
                message: "Server is offline.".into(),
            },
        },
    ];
    let devices = vec![DevicesPatch::Reset {
        devices: vec![DeviceRow {
            id: "ab".repeat(32),
            name: "Server".into(),
            link: DeviceLink::Online,
            app_version: Some("1.0.0".into()),
            newer: false,
            has_screen: Some(false),
            syncs_through: None,
            may_use: Some(true),
            agents_reported: 1,
            unread: false,
            unread_chats: Vec::new(),
        }],
    }];
    let device = vec![DevicePatch::Reset {
        details: DeviceDetails {
            shows_activity: true,
            may_use: true,
            model_servers: Vec::new(),
            programs: Some(vec![aitvaras_viewmodels::AgentProgram {
                agent: ChatAgent::ClaudeCode,
                title: "Claude Code".into(),
                line: "Version 2.1.0. Aitvaras's own copy.".into(),
                version: Some("2.1.0".into()),
                needs: Some("2.1.341".into()),
                status: Some("Version 2.2.0 is available.".into()),
                working: false,
                failed: false,
                update: Some("Update".into()),
                go_back: Some("Go Back to 2.0.0".into()),
                card: None,
                set_up: true,
                missing: false,
            }]),
            web_search: Some(aitvaras_viewmodels::WebSearchView {
                service: Some(aitvaras_viewmodels::WebSearchService {
                    kind: aitvaras_viewmodels::SearchServiceKind::Searxng,
                    name: "SearXNG".into(),
                    address: Some("http://127.0.0.1:8888".into()),
                    problem: None,
                }),
                web_access: true,
            }),
            pi: Some(BundledPi {
                version: "1.11.0".into(),
                found: true,
            }),
            access: vec![AccessRow {
                device: "cd".repeat(32),
                name: "Laptop".into(),
                allowed: false,
                can_allow: true,
                code: "7KQM-X4TD".into(),
                same_name: true,
                allow_on: vec!["Phone".into()],
                allow_there: true,
                ask: Some(AccessAsk::Waits {
                    asked_ms: 1_766_000_000_000,
                }),
            }],
            network: Some(NetworkView {
                port: 41_234,
                addresses: vec![AddressRow {
                    address: "192.0.2.7".into(),
                    interface: "eth0".into(),
                    label: AddressLabel::Public,
                    chosen: true,
                }],
                all_networks: false,
                fixed_address: None,
                problem: None,
            }),
            accounts: vec![AgentAccount {
                id: "codex@ab12".into(),
                agent: ChatAgent::Codex,
                title: "Codex (Work)".into(),
                name: "Work".into(),
                state: SignInState::SignedIn,
                problem: None,
                version: Some("1.2.3".into()),
                models: vec![],
                models_problem: Some("Its models couldn't be read: the CLI exited.".into()),
            }],
            name: "Server".into(),
            app_version: "1.0.0".into(),
            update: DeviceUpdate::UpToDate,
            tools: vec![ToolRow {
                name: "codex".into(),
                found: false,
                install: Some("npm install -g @openai/codex".into()),
                docs: "https://example.org/docs".into(),
            }],
            clis: vec![CliRow {
                cli: SignInCli::Codex,
                title: "Codex".into(),
                state: SignInState::SignedOut,
                problem: None,
            }],
            logins: vec![LoginRow {
                account: None,
                id: "l".into(),
                cli: SignInCli::Codex,
                title: "Codex".into(),
                stage: LoginStage::Waiting,
                link: Some("https://auth.example.org/device".into()),
                link_host: Some("auth.example.org".into()),
                fallback_link: None,
                device_code: Some("ABCD-1234".into()),
                relays_callback: false,
                accepts_code: false,
                callback_port: None,
                message: None,
                expires_ms: 1_700_000_000_000,
            }],
            usage: vec![AgentUsage {
                account: None,
                agent: ChatAgent::Codex,
                limits: [
                    aitvaras_model::UsageLimit::window(
                        aitvaras_model::WEEK,
                        58.0,
                        Some(1_700_000_000),
                    ),
                    aitvaras_model::UsageLimit::of_model("Opus", 20.0, None, None),
                ]
                .iter()
                .flatten()
                .map(UsageLimitView::from)
                .collect(),
            }],
        },
    }];
    insta::assert_json_snapshot!("remote_messages", messages);
    insta::assert_json_snapshot!("remote_replies", replies);
    insta::assert_json_snapshot!("devices", devices);
    insta::assert_json_snapshot!("device", device);
}

#[test]
fn usage_from_before_the_window_length_still_reads() {
    // What an older device sends. What this one stored before is
    // `aitvaras_model`'s to test.
    let sent = serde_json::json!({ "agent": "codex", "fiveHour": null,
        "weekly": { "usedPercent": 58, "resetsMs": 1000 } });
    let usage: aitvaras_viewmodels::AgentUsage = serde_json::from_value(sent).unwrap();
    let [weekly] = &usage.limits[..] else {
        panic!("{usage:?}")
    };
    assert_eq!((weekly.used_percent, weekly.resets_ms), (58, Some(1000)));
    assert_eq!(weekly.title, "Week");
}

/// An app from before the dialog says only which chat: it gets the card.
#[test]
fn an_older_app_that_deletes_a_chat_confirmed_nothing() {
    use aitvaras_viewmodels::remote::wire::Action;
    let old = serde_json::json!({ "type": "deleteChat", "chat": "c" });
    let action: Action = serde_json::from_value(old).unwrap();
    let Action::DeleteChat { confirmed, .. } = action else {
        panic!("{action:?}")
    };
    assert_eq!(confirmed, None);
}

#[test]
fn older_project_rows_leave_mode_unspecified() {
    let old = serde_json::json!({
        "id": "p",
        "name": "Project",
        "isGeneral": false,
        "folder": null
    });
    let row: aitvaras_viewmodels::ProjectRow = serde_json::from_value(old).unwrap();
    assert_eq!(row.mode, None);
    // The app shows a folder then.
    assert!(row.glyph.is_empty() && !row.glyph_chosen);
}

/// A device one minor version older (same protocol major) sends chats and
/// transcripts without the turn flow's fields (#202): they still load.
#[test]
fn chats_and_transcripts_from_an_older_peer_still_load() {
    let old = serde_json::json!({
        "id": "c",
        "projectId": "p",
        "title": "Tidy the notes",
        "agentTitle": "Claude Code",
        "state": "running",
        "unseen": false,
        "updatedMs": 1,
        "mode": "auto",
        "sandboxed": true
    });
    let summary: aitvaras_viewmodels::ChatSummary = serde_json::from_value(old).unwrap();
    assert!(!summary.keep_awake);
    assert!(!summary.archived);
    assert!(summary.glyph.is_empty());

    let old = serde_json::json!({ "state": "running", "streaming": null });
    let live: TranscriptLive = serde_json::from_value(old).unwrap();
    assert!(live.queue.is_empty());
    assert!(!live.queue_paused);
    assert_eq!(live.stop, None);
    assert_eq!(live.next_wakeup_ms, None);
}

/// The model servers of a device (#508), as an app gets them.
#[test]
fn a_model_server_as_json() {
    use aitvaras_viewmodels::{
        ModelFit, ModelServerKind, ModelServerRow, ModelServerTrust, ServerModel,
    };
    let row = ModelServerRow {
        id: "s".into(),
        name: "Mine".into(),
        address: "http://localhost:11434".into(),
        checking: false,
        problem: None,
        kind: Some(ModelServerKind::Ollama),
        trust: Some(ModelServerTrust::ThisDevice),
        confirmable: None,
        models: vec![ServerModel {
            id: "x:4b".into(),
            context_tokens: Some(32_768),
            max_context_tokens: Some(262_144),
            images: Some(false),
            tools: Some(true),
            running: Some(true),
            local: true,
            coding: ModelFit::Yes,
            choice: "s/x:4b".into(),
            unusable: None,
            note: None,
        }],
    };
    insta::assert_json_snapshot!("model_server", row);
}
