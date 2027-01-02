#![allow(clippy::unwrap_used)]
mod common;
use aitvaras_model::{
    ChatId, Mode, ProjectId,
    conversation::{Draft, Kind, Message, Status, grants},
};
use aitvaras_store::{
    Store,
    chats::{self, ChatStatus, NewChat},
    conversation as mail, mirrors, moves,
};
use uuid::Uuid;

const PROJECT: ProjectId = ProjectId::GENERAL;
fn setup(store: &Store) -> Message {
    store
        .write_blocking(|ctx| {
            ctx.ensure_general()?;
            let a = ChatId::new(ctx.ids());
            let b = ChatId::new(ctx.ids());
            for id in [a, b] {
                chats::create(ctx, &NewChat::by_user(id, PROJECT, "claude", "Example"))?;
            }
            ctx.set_grant(&grants(PROJECT, a, b)[0], true)?;
            let m = Message {
                id: ctx.ids().new_uuid(),
                project: PROJECT,
                source: a,
                draft: Draft {
                    chat: b,
                    text: "Report".into(),
                    kind: Kind::Info,
                    reply_to: None,
                    wake_on_receipt: false,
                    topic: None,
                },
                status: Status::Queued,
                permission: mail::permission(ctx.conn(), PROJECT, a, b, None)?.unwrap(),
                reported: false,
                dispatched: false,
            };
            assert!(mail::insert(ctx, a, 0, &m).is_err());
            chats::set_status(ctx, a, ChatStatus::Running, None)?;
            mail::insert(ctx, a, 0, &m)?;
            chats::set_status(ctx, a, ChatStatus::Idle, None)?;
            Ok(m)
        })
        .unwrap()
}

#[test]
fn conversation_restart_move_replay_and_reapproval() {
    let dir = tempfile::tempdir().unwrap();
    let first = common::open(dir.path(), 1);
    let mut m = setup(&first.store);
    drop(first.store);
    let store = common::open_with(dir.path(), first.clock, first.ids);
    store
        .write_blocking(move |ctx| {
            let (a, b) = (m.source, m.draft.chat);
            assert_eq!(mail::pending(ctx.conn(), None)?, vec![(a, m.clone())]);
            m.status = Status::Delivered;
            m.dispatched = true;
            mail::insert(ctx, b, 0, &m)?;
            let moving = Uuid::new_v4();
            moves::freeze(ctx, moving, b, "peer")?;
            assert!(mail::pending(ctx.conn(), Some(b))?.is_empty());
            assert!(!mail::advance(ctx, b, &m, Status::Received, true)?);
            let rows = chats::range(ctx.conn(), b, 1, 1)?
                .into_iter()
                .map(|r| r.json)
                .collect::<Vec<_>>();
            assert!(moves::commit(ctx, moving, "peer")?);
            let back = Uuid::new_v4();
            let arriving = moves::ArrivingChat {
                id: b,
                project: PROJECT,
                agent: "claude".into(),
                title: "Example".into(),
                glyph: "chat".into(),
                automation_paused: false,
                archived: false,
                title_pending: false,
                mode: Mode::Ask,
                user_started: true,
                created_ms: 1,
                hops: 2,
                continued_from: None,
                handovers: "[]".into(),
                mark: Default::default(),
                subchats: Vec::new(),
            };
            moves::stage(ctx, back, &arriving, "peer")?;
            moves::write_arriving_rows(ctx, back, b, &rows)?;
            assert!(mail::pending(ctx.conn(), Some(b))?.is_empty());
            moves::mark_ready(ctx, back)?;
            assert!(moves::own(ctx, back, None, "", "{}")?);
            assert_eq!(mail::pending(ctx.conn(), Some(b))?, vec![(b, m.clone())]);
            assert!(mail::advance(ctx, b, &m, Status::Received, true)?);
            let length = chats::get(ctx.conn(), b)?.unwrap().rows;
            assert_eq!(mail::insert(ctx, b, length, &m)?, Status::Received);
            assert_eq!(chats::get(ctx.conn(), b)?.unwrap().rows, length);
            m.draft.text = "Conflicting payload".into();
            assert!(mail::insert(ctx, b, length, &m).is_err());
            let pair = &grants(PROJECT, a, b)[0];
            ctx.set_grant(pair, false)?;
            ctx.set_grant(pair, true)?;
            assert!(!mail::allowed(ctx.conn(), &m)?);
            Ok(())
        })
        .unwrap();
}

#[test]
fn conversation_archive_and_deletion_end_a_pair() {
    for archive in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let store = common::open(dir.path(), 1).store;
        let m = setup(&store);
        store
            .write_blocking(move |ctx| {
                let b = m.draft.chat;
                if archive {
                    chats::set_archived(ctx, b, true)?;
                    chats::set_archived(ctx, b, false)?;
                } else {
                    mirrors::delete_own(ctx, b)?;
                }
                assert_eq!(
                    mail::find(ctx.conn(), m.source, m.id)?.unwrap().1.status,
                    Status::Failed
                );
                assert!(mail::permission(ctx.conn(), PROJECT, m.source, b, None)?.is_none());
                assert!(!mail::advance(ctx, m.source, &m, Status::Delivered, false)?);
                Ok(())
            })
            .unwrap();
    }
}

/// A review is asked by nobody and tells nobody: mail to or from one goes
/// nowhere, also with a grant.
#[test]
fn conversation_never_reaches_or_leaves_a_review() {
    for source in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let store = common::open(dir.path(), 1).store;
        let m = setup(&store);
        store
            .write_blocking(move |ctx| {
                assert!(mail::allowed(ctx.conn(), &m)?);
                let id = if source { m.source } else { m.draft.chat };
                let sql = "UPDATE chats SET reads_only = 1 WHERE id = ?1";
                ctx.conn().execute(sql, [id.as_bytes().as_slice()])?;
                assert!(!mail::allowed(ctx.conn(), &m)?);
                Ok(())
            })
            .unwrap();
    }
}

#[test]
fn conversation_move_waits_for_a_newer_grant() {
    let dir = tempfile::tempdir().unwrap();
    let store = common::open(dir.path(), 1).store;
    let mut m = setup(&store);
    store
        .write_blocking(move |ctx| {
            let pair = &grants(PROJECT, m.source, m.draft.chat)[0];
            ctx.set_grant(pair, false)?;
            let mut version = m
                .permission
                .split('/')
                .map(str::to_owned)
                .collect::<Vec<_>>();
            version[1] = (version[1].parse::<u64>().unwrap() + 1000).to_string();
            m.permission = version.join("/");
            assert_eq!(mail::delivery_allowed(ctx.conn(), &m)?, None);
            Ok(())
        })
        .unwrap();
}

#[test]
fn conversation_archive_preserves_a_local_agent_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let store = common::open(dir.path(), 1).store;
    let mut m = setup(&store);
    store
        .write_blocking(move |ctx| {
            let (a, b) = (m.source, m.draft.chat);
            assert!(mail::dispatch(ctx, &m)?);
            m.dispatched = true;
            assert!(mail::advance(ctx, a, &m, Status::Delivered, false)?);
            m.status = Status::Delivered;
            mail::insert(ctx, b, 0, &m)?;
            assert!(mail::advance(ctx, b, &m, Status::Received, true)?);
            chats::set_archived(ctx, b, true)?;
            assert_eq!(
                mail::find(ctx.conn(), a, m.id)?.unwrap().1.status,
                Status::Received
            );
            Ok(())
        })
        .unwrap();
}

#[test]
fn only_unreported_requests_replies_and_opted_in_final_receipts_wake() {
    let dir = tempfile::tempdir().unwrap();
    let store = common::open(dir.path(), 1).store;
    let mut m = setup(&store);
    let (a, b) = (m.source, m.draft.chat);
    m.status = Status::Delivered;
    assert!(!mail::wakes(b, &m));
    for kind in [Kind::Request, Kind::Reply] {
        m.draft.kind = kind;
        assert!(mail::wakes(b, &m));
        assert!(
            !mail::wakes(ChatId(Uuid::new_v4()), &m),
            "recovered copy is not the recipient"
        );
    }
    for status in [
        Status::Queued,
        Status::Delivered,
        Status::Cancelled,
        Status::Received,
        Status::Failed,
    ] {
        m.status = status;
        m.reported = false;
        m.draft.wake_on_receipt = false;
        assert!(!mail::wakes(a, &m));
        m.draft.wake_on_receipt = true;
        assert_eq!(
            mail::wakes(a, &m),
            matches!(status, Status::Received | Status::Failed)
        );
        m.reported = true;
        assert!(!mail::wakes(a, &m));
    }
}
