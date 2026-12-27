//! Chats, transcripts, project folders and the General project.

// Helpers unwrap like the tests do (clippy.toml only covers #[test] fns).
#![allow(clippy::unwrap_used)]

mod common;

use aitvaras_model::{ChatId, Mode, ProjectId};
use aitvaras_store::chats::{self, ChatStatus, NewChat};
use aitvaras_store::ops::{self, list_projects};
use aitvaras_store::{Change, StoreError};
use common::{Peer, open};

fn new_chat(peer: &Peer) -> ChatId {
    let id = ChatId::new(peer.ids.as_ref());
    peer.store
        .write_blocking(move |ctx| {
            chats::create(
                ctx,
                &NewChat {
                    id,
                    project: ProjectId::GENERAL,
                    agent: "claude".into(),
                    title: "Hello".into(),
                    mode: None,
                    user_started: true,
                    model: String::new(),
                    effort: String::new(),
                },
            )
        })
        .unwrap();
    id
}

fn write(peer: &Peer, chat: ChatId, rows: &[(u64, &str)]) -> Result<u64, StoreError> {
    let rows: Vec<(u64, String)> = rows.iter().map(|(s, j)| (*s, (*j).to_owned())).collect();
    peer.store
        .write_blocking(move |ctx| chats::write_rows(ctx, chat, &rows))
}

#[test]
fn rows_append_and_change_in_place_with_revisions() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let chat = new_chat(&peer);

    assert_eq!(write(&peer, chat, &[(1, "a"), (2, "b")]).unwrap(), 1);
    assert_eq!(write(&peer, chat, &[(2, "b2"), (3, "c")]).unwrap(), 2);

    let all = peer.store.read(|c| chats::range(c, chat, 1, 10)).unwrap();
    let texts: Vec<(u64, u64, &str)> = all
        .iter()
        .map(|r| (r.seq, r.rev, r.json.as_str()))
        .collect();
    assert_eq!(texts, [(1, 1, "a"), (2, 2, "b2"), (3, 2, "c")]);

    let changed = peer
        .store
        .read(|c| chats::changed_since(c, chat, 1, 1, 10))
        .unwrap();
    assert_eq!(changed.iter().map(|r| r.seq).collect::<Vec<_>>(), [2, 3]);
    let record = peer.store.read(|c| chats::get(c, chat)).unwrap().unwrap();
    assert_eq!((record.rows, record.rev), (3, 2));
}

#[test]
fn gaps_and_unknown_chats_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let chat = new_chat(&peer);
    assert!(write(&peer, chat, &[(2, "gap")]).is_err());
    assert!(write(&peer, chat, &[(0, "zero")]).is_err());
    // Nothing of a refused write is kept.
    assert_eq!(
        peer.store
            .read(|c| chats::get(c, chat))
            .unwrap()
            .unwrap()
            .rows,
        0
    );

    let bogus = ChatId::new(peer.ids.as_ref());
    assert!(matches!(
        write(&peer, bogus, &[(1, "x")]),
        Err(StoreError::NotFound("chat"))
    ));
    assert!(
        peer.store
            .write_blocking(move |ctx| chats::set_status(ctx, bogus, ChatStatus::Running, None))
            .is_err()
    );
}

#[test]
fn writes_announce_the_chat_and_the_list() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let chat = new_chat(&peer);
    let mut changes = peer.store.subscribe();
    write(&peer, chat, &[(1, "a")]).unwrap();
    let mut seen = vec![changes.try_recv().unwrap(), changes.try_recv().unwrap()];
    seen.sort_by_key(|c| format!("{c:?}"));
    assert_eq!(seen, [Change::Chat(chat), Change::Chats]);

    peer.store.announce(Change::Chat(chat));
    assert_eq!(changes.try_recv().unwrap(), Change::Chat(chat));
}

#[test]
fn active_chats_are_stopped_at_startup() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let running = new_chat(&peer);
    let waiting = new_chat(&peer);
    let idle = new_chat(&peer);
    for (chat, status) in [
        (running, ChatStatus::Running),
        (waiting, ChatStatus::NeedsYou),
    ] {
        peer.store
            .write_blocking(move |ctx| chats::set_status(ctx, chat, status, None))
            .unwrap();
    }
    let mut stopped = peer.store.write_blocking(chats::stop_all_active).unwrap();
    stopped.sort();
    let mut expected = vec![running, waiting];
    expected.sort();
    assert_eq!(stopped, expected);
    let status = |id| {
        peer.store
            .read(|c| chats::get(c, id))
            .unwrap()
            .unwrap()
            .status
    };
    assert_eq!(status(running), ChatStatus::Stopped);
    assert_eq!(status(waiting), ChatStatus::Stopped);
    assert_eq!(status(idle), ChatStatus::Idle);
}

#[test]
fn unseen_is_set_by_status_and_cleared_by_seen() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let chat = new_chat(&peer);
    peer.store
        .write_blocking(move |ctx| chats::set_status(ctx, chat, ChatStatus::Idle, Some(true)))
        .unwrap();
    let get = || peer.store.read(|c| chats::get(c, chat)).unwrap().unwrap();
    assert!(get().unseen);
    peer.store
        .write_blocking(move |ctx| chats::mark_seen(ctx, chat))
        .unwrap();
    assert!(!get().unseen);
}

#[test]
fn folders_are_per_device_settings() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let project = peer
        .store
        .write_blocking(|ctx| ctx.create_project("Site"))
        .unwrap()
        .id;
    let folder = || peer.store.read(|c| chats::folder(c, project)).unwrap();
    assert_eq!(folder(), None);
    peer.store
        .write_blocking(move |ctx| chats::set_folder(ctx, project, Some("/home/user/site")))
        .unwrap();
    assert_eq!(folder().as_deref(), Some("/home/user/site"));
    peer.store
        .write_blocking(move |ctx| chats::set_folder(ctx, project, None))
        .unwrap();
    assert_eq!(folder(), None);
    // Not part of the replicated log.
    assert!(
        peer.store
            .read(ops::all_ops)
            .unwrap()
            .iter()
            .all(|op| op.field != "folder")
    );
}

#[test]
fn general_exists_once_and_cant_be_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    assert!(
        peer.store
            .write_blocking(|ctx| ctx.ensure_general())
            .unwrap()
    );
    assert!(
        !peer
            .store
            .write_blocking(|ctx| ctx.ensure_general())
            .unwrap()
    );
    let projects = peer.store.read(list_projects).unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0].id, ProjectId::GENERAL);
    assert_eq!(projects[0].name, "General");
    assert!(
        peer.store
            .write_blocking(|ctx| ctx.delete_project(ProjectId::GENERAL))
            .is_err()
    );
    assert_eq!(peer.store.read(list_projects).unwrap().len(), 1);
}

fn chat_in(peer: &Peer, project: ProjectId, mode: Option<Mode>, user_started: bool) -> ChatId {
    let id = ChatId::new(peer.ids.as_ref());
    peer.store
        .write_blocking(move |ctx| {
            chats::create(
                ctx,
                &NewChat {
                    id,
                    project,
                    agent: "codex".into(),
                    title: "T".into(),
                    mode,
                    user_started,
                    model: String::new(),
                    effort: String::new(),
                },
            )
        })
        .unwrap();
    id
}

fn record(peer: &Peer, chat: ChatId) -> chats::ChatRecord {
    peer.store.read(|c| chats::get(c, chat)).unwrap().unwrap()
}

/// #150, D43 of the Swift app: new chats start in the mode the user last
/// chose in that project, Auto in a project without one.
#[test]
fn new_chats_take_the_projects_last_mode() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let other = peer
        .store
        .write_blocking(|ctx| ctx.create_project("Other"))
        .unwrap()
        .id;

    let first = chat_in(&peer, ProjectId::GENERAL, None, true);
    assert_eq!(record(&peer, first).mode, Mode::Auto);

    peer.store
        .write_blocking(move |ctx| chats::set_mode(ctx, first, Mode::FullAccess))
        .unwrap();
    assert_eq!(record(&peer, first).mode, Mode::FullAccess);
    let second = chat_in(&peer, ProjectId::GENERAL, None, true);
    assert_eq!(record(&peer, second).mode, Mode::FullAccess);
    // Another project keeps its own default.
    assert_eq!(
        record(&peer, chat_in(&peer, other, None, true)).mode,
        Mode::Auto
    );

    // The latest choice wins, and an explicit mode is taken as given.
    peer.store
        .write_blocking(move |ctx| chats::set_mode(ctx, second, Mode::Ask))
        .unwrap();
    assert_eq!(
        record(&peer, chat_in(&peer, ProjectId::GENERAL, None, true)).mode,
        Mode::Ask
    );
    let explicit = chat_in(&peer, ProjectId::GENERAL, Some(Mode::Auto), true);
    assert_eq!(record(&peer, explicit).mode, Mode::Auto);
    // Changing one chat leaves the others as they were.
    assert_eq!(record(&peer, first).mode, Mode::FullAccess);
}

/// D31: only Full access in a chat the user started leaves the sandbox.
#[test]
fn only_full_access_in_a_users_chat_is_unsandboxed() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    for (mode, user_started, sandboxed) in [
        (Mode::FullAccess, true, false),
        (Mode::FullAccess, false, true),
        (Mode::Auto, true, true),
        (Mode::Ask, true, true),
    ] {
        let chat = chat_in(&peer, ProjectId::GENERAL, Some(mode), user_started);
        let r = record(&peer, chat);
        assert_eq!(r.user_started, user_started);
        assert_eq!(
            r.sandboxed(),
            sandboxed,
            "{mode:?} user_started={user_started}"
        );
    }
}

#[test]
fn setting_the_mode_of_a_missing_chat_fails() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let bogus = ChatId::new(peer.ids.as_ref());
    let result = peer
        .store
        .write_blocking(move |ctx| chats::set_mode(ctx, bogus, Mode::FullAccess));
    assert!(matches!(result, Err(StoreError::NotFound(_))), "{result:?}");
    // And it chose nothing for the project.
    assert_eq!(
        record(&peer, chat_in(&peer, ProjectId::GENERAL, None, true)).mode,
        Mode::Auto
    );
}

/// A chat that arrives by Move knows its new owner count and what it
/// continues from the moment it's staged, so owning it needs no second
/// write that a crash could lose; and the mirror this device had of it
/// goes in the same transaction.
#[test]
fn an_arriving_chat_carries_its_hops_and_link_into_ownership() {
    use aitvaras_store::{mirrors, moves};
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let chat = ChatId::new(peer.ids.as_ref());
    let from = ChatId::new(peer.ids.as_ref());
    let id = uuid::Uuid::from_u128(7);
    let arriving = moves::ArrivingChat {
        id: chat,
        project: ProjectId::GENERAL,
        agent: "claude".into(),
        title: "Moved".into(),
        glyph: "chat".into(),
        automation_paused: false,
        archived: false,
        title_pending: false,
        mode: Mode::Auto,
        user_started: true,
        created_ms: 1,
        hops: 3,
        continued_from: Some((from, "ab".repeat(32))),
        handovers: "[]".into(),
        mark: Default::default(),
        subchats: Vec::new(),
    };
    peer.store
        .write_blocking(move |ctx| {
            moves::stage(ctx, id, &arriving, &"cd".repeat(32))?;
            moves::write_arriving_rows(ctx, id, chat, &["{}".to_owned()])?;
            moves::mark_ready(ctx, id)
        })
        .unwrap();
    assert!(
        peer.store
            .write_blocking(move |ctx| moves::own(ctx, id, None, "note", "{}"))
            .unwrap()
    );
    let (hops, link) = peer
        .store
        .read(|conn| mirrors::own_links(conn, chat))
        .unwrap()
        .unwrap();
    assert_eq!(hops, 3);
    assert_eq!(link, Some((from, "ab".repeat(32))));
}

/// Mirrors are kept only under a setting this device knows: not for a
/// project it hasn't heard of yet, nor under a value from a newer version.
#[test]
fn an_unknown_mirror_setting_keeps_nothing() {
    use aitvaras_model::MirrorSetting;
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let unknown = ProjectId::new(peer.ids.as_ref());
    assert_eq!(
        peer.store
            .read(|c| ops::known_mirror_setting(c, unknown))
            .unwrap(),
        None
    );
    let project = peer
        .store
        .write_blocking(|ctx| ctx.create_project("Site"))
        .unwrap()
        .id;
    assert_eq!(
        peer.store
            .read(|c| ops::known_mirror_setting(c, project))
            .unwrap(),
        Some(MirrorSetting::AllDevices)
    );
    peer.store
        .write_blocking(move |ctx| ctx.set_project_mirrors(project, &MirrorSetting::Off))
        .unwrap();
    assert_eq!(
        peer.store
            .read(|c| ops::known_mirror_setting(c, project))
            .unwrap(),
        Some(MirrorSetting::Off)
    );
    peer.store
        .write_blocking(move |ctx| {
            ctx.conn().execute(
                "UPDATE registers SET value = '{\"on\":\"someFutureMode\"}' \
                 WHERE entity = ?1 AND field = 'mirrors'",
                [project.0.as_bytes().as_slice()],
            )?;
            Ok(())
        })
        .unwrap();
    assert_eq!(
        peer.store
            .read(|c| ops::known_mirror_setting(c, project))
            .unwrap(),
        None
    );
}

const MINUTE: u64 = 60_000;

fn set_mode(peer: &Peer, chat: ChatId, mode: Mode) {
    peer.store
        .write_blocking(move |ctx| chats::set_mode(ctx, chat, mode))
        .unwrap();
}

/// DS8: Full access ends after the setting's minutes (60 by default), and
/// the chat goes back to the mode it had.
#[test]
fn full_access_ends_and_goes_back_to_the_earlier_mode() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let chat = chat_in(&peer, ProjectId::GENERAL, Some(Mode::Ask), true);
    let start = peer.store.now_ms();
    set_mode(&peer, chat, Mode::FullAccess);
    let r = record(&peer, chat);
    assert_eq!(r.full_access_until_ms, Some(start + 60 * MINUTE));
    assert_eq!(r.mode_before, Some(Mode::Ask));
    assert!(!r.full_access_ended(start + 59 * MINUTE));

    // Choosing it again keeps the end.
    peer.clock.advance_ms(10 * MINUTE);
    set_mode(&peer, chat, Mode::FullAccess);
    assert_eq!(
        record(&peer, chat).full_access_until_ms,
        Some(start + 60 * MINUTE)
    );

    // Not yet: nothing ends.
    assert_eq!(
        peer.store
            .write_blocking(move |ctx| chats::end_full_access(ctx, chat))
            .unwrap(),
        None
    );
    peer.clock.advance_ms(50 * MINUTE);
    let now = peer.store.now_ms();
    assert_eq!(
        peer.store
            .read(|c| chats::full_access_ended(c, now))
            .unwrap(),
        vec![chat]
    );
    assert_eq!(
        peer.store
            .write_blocking(move |ctx| chats::end_full_access(ctx, chat))
            .unwrap(),
        Some(Mode::Ask)
    );
    let r = record(&peer, chat);
    assert_eq!(r.mode, Mode::Ask);
    assert_eq!((r.full_access_until_ms, r.mode_before), (None, None));
    // Ending it doesn't change the project's last choice.
    assert_eq!(
        record(&peer, chat_in(&peer, ProjectId::GENERAL, None, true)).mode,
        Mode::FullAccess
    );
}

/// A shorter setting applies to the next Full access, and a chat started
/// in Full access gets an end too.
#[test]
fn full_access_follows_the_setting_and_new_chats_get_an_end() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    peer.store
        .write_blocking(|ctx| {
            ctx.set_setting(
                aitvaras_model::settings::id::CHATS_FULL_ACCESS_MINUTES,
                None,
                serde_json::Value::from("15"),
            )
        })
        .unwrap();
    let start = peer.store.now_ms();
    let chat = chat_in(&peer, ProjectId::GENERAL, Some(Mode::FullAccess), true);
    let r = record(&peer, chat);
    assert_eq!(r.full_access_until_ms, Some(start + 15 * MINUTE));
    assert_eq!(r.mode_after_full_access(), Mode::Auto);
    // An agent can't propose a longer Full access.
    assert!(
        !aitvaras_model::settings::find(aitvaras_model::settings::id::CHATS_FULL_ACCESS_MINUTES)
            .unwrap()
            .proposable()
    );
    // A value this version doesn't know isn't accepted.
    assert!(
        peer.store
            .write_blocking(|ctx| ctx.set_setting(
                aitvaras_model::settings::id::CHATS_FULL_ACCESS_MINUTES,
                None,
                serde_json::Value::from("100000"),
            ))
            .is_err()
    );
}

/// Add an Hour counts from the end, or from now once it passed; it is
/// refused outside Full access and for a missing chat.
#[test]
fn add_an_hour_extends_only_full_access() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let chat = chat_in(&peer, ProjectId::GENERAL, Some(Mode::Auto), true);
    let refused = peer
        .store
        .write_blocking(move |ctx| chats::extend_full_access(ctx, chat));
    assert!(
        matches!(refused, Err(StoreError::Refused(_))),
        "{refused:?}"
    );
    let bogus = ChatId::new(peer.ids.as_ref());
    let missing = peer
        .store
        .write_blocking(move |ctx| chats::extend_full_access(ctx, bogus));
    assert!(
        matches!(missing, Err(StoreError::NotFound(_))),
        "{missing:?}"
    );

    let start = peer.store.now_ms();
    set_mode(&peer, chat, Mode::FullAccess);
    let until = peer
        .store
        .write_blocking(move |ctx| chats::extend_full_access(ctx, chat))
        .unwrap();
    assert_eq!(until, start + 120 * MINUTE);
    peer.clock.advance_ms(200 * MINUTE);
    let until = peer
        .store
        .write_blocking(move |ctx| chats::extend_full_access(ctx, chat))
        .unwrap();
    assert_eq!(until, start + 260 * MINUTE);
    assert_eq!(record(&peer, chat).mode_before, Some(Mode::Auto));
}

/// A Full access chat without an end (it arrived by a Move, or is from
/// before ends existed) counts as ended.
#[test]
fn full_access_without_an_end_counts_as_ended() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let chat = chat_in(&peer, ProjectId::GENERAL, Some(Mode::FullAccess), true);
    let id = chat.as_bytes().to_vec();
    peer.store
        .write_blocking(move |ctx| {
            ctx.conn().execute(
                "UPDATE chats SET full_access_until_ms = NULL, mode_before = NULL WHERE id = ?1",
                [id.as_slice()],
            )?;
            Ok(())
        })
        .unwrap();
    let r = record(&peer, chat);
    assert!(r.full_access_ended(peer.store.now_ms()));
    assert_eq!(
        peer.store
            .write_blocking(move |ctx| chats::end_full_access(ctx, chat))
            .unwrap(),
        Some(Mode::Auto)
    );
}
