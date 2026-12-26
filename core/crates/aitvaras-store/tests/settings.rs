//! Setting values (#232): replicated ones converge, this device's own never
//! leave it, values from newer versions are kept and ignored, and project
//! settings fall back to the all-devices one.

mod common;

use aitvaras_model::settings::{SettingKind, id};
use aitvaras_model::{AllowedCommand, ChatId, Mode, ProjectId};
use aitvaras_store::chats::{self, NewChat};
use aitvaras_store::mcp::tool_marks;
use aitvaras_store::ops::{EntityKind, Op, all_ops, has_grant, registers_digest};
use aitvaras_store::replication::{VersionVector, ops_missing};
use aitvaras_store::settings::{new_chat_defaults, own_value, states, value};
use aitvaras_store::{Change, StoreError};
use common::{Peer, open};
use serde_json::{Value, json};
use uuid::Uuid;

fn get(peer: &Peer, setting: &str, project: Option<ProjectId>) -> Value {
    let setting = setting.to_owned();
    peer.store
        .read(move |c| value(c, &setting, project))
        .expect("read the setting")
}

fn set(peer: &Peer, setting: &'static str, project: Option<ProjectId>, value: Value) {
    peer.store
        .write_blocking(move |ctx| ctx.set_setting(setting, project, value))
        .expect("set the setting");
}

fn exported(peer: &Peer) -> Vec<Op> {
    peer.store
        .read(|c| ops_missing(c, &VersionVector::new(), usize::MAX))
        .expect("export ops")
        .0
}

fn sync(from: &Peer, to: &Peer) {
    let ops = exported(from);
    to.store
        .write_blocking(move |ctx| ctx.merge_remote(&ops))
        .expect("merge ops");
}

#[test]
fn defaults_apply_until_set_and_reset_goes_back() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    assert_eq!(get(&peer, id::CHATS_MODE, None), json!("auto"));
    assert_eq!(get(&peer, id::APPEARANCE_MODE, None), json!("system"));

    set(&peer, id::CHATS_MODE, None, json!("ask"));
    set(&peer, id::APPEARANCE_MODE, None, json!("dark"));
    assert_eq!(get(&peer, id::CHATS_MODE, None), json!("ask"));
    assert_eq!(get(&peer, id::APPEARANCE_MODE, None), json!("dark"));

    peer.store
        .write_blocking(|ctx| {
            ctx.reset_setting(id::CHATS_MODE, None)?;
            ctx.reset_setting(id::APPEARANCE_MODE, None)
        })
        .unwrap();
    assert_eq!(get(&peer, id::CHATS_MODE, None), json!("auto"));
    assert_eq!(get(&peer, id::APPEARANCE_MODE, None), json!("system"));
}

#[test]
fn a_change_is_announced() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let mut changes = peer.store.subscribe();
    set(&peer, id::APPEARANCE_ALWAYS_ANIMATE, None, json!(true));
    assert_eq!(changes.try_recv().unwrap(), Change::Settings);
    set(&peer, id::CHATS_MODEL, None, json!("opus"));
    assert_eq!(changes.try_recv().unwrap(), Change::Settings);
}

#[test]
fn wrong_requests_are_refused_and_change_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let refused = |setting: &'static str, project: Option<ProjectId>, value: Value| {
        peer.store
            .write_blocking(move |ctx| ctx.set_setting(setting, project, value))
            .unwrap_err()
    };
    let gone = ProjectId(Uuid::from_u128(77));
    assert!(matches!(
        refused("no.such", None, json!(1)),
        StoreError::Invalid(_)
    ));
    assert!(matches!(
        refused(id::ACTIVITY_CLEAR, None, json!(7)),
        StoreError::Invalid(_)
    ));
    assert!(matches!(
        refused(id::CHATS_MODE, None, json!("turbo")),
        StoreError::Invalid(_)
    ));
    assert!(matches!(
        refused(id::CHATS_MODE, None, Value::Null),
        StoreError::Invalid(_)
    ));
    assert!(matches!(
        refused(id::CHATS_MODE, Some(gone), json!("ask")),
        StoreError::Invalid(_)
    ));
    assert!(matches!(
        refused(id::PROJECT_MODE, None, json!("ask")),
        StoreError::Invalid(_)
    ));
    assert!(matches!(
        refused(id::PROJECT_MODE, Some(gone), json!("ask")),
        StoreError::NotFound(_)
    ));
    assert!(matches!(
        refused(id::APPEARANCE_COLORS, None, json!(["zz", "00"])),
        StoreError::Invalid(_)
    ));
    assert!(peer.store.read(all_ops).unwrap().is_empty());
    assert_eq!(get(&peer, id::CHATS_MODE, None), json!("auto"));
}

/// A this-device value never appears in a synced operation; the other
/// device keeps its own.
#[test]
fn this_device_values_never_leave_the_device() {
    let (a_dir, b_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (a, b) = (open(a_dir.path(), 1), open(b_dir.path(), 2));
    set(&a, id::APPEARANCE_MODE, None, json!("dark"));
    set(&a, id::APPEARANCE_BACKDROP, None, json!("moss"));
    set(&a, id::APPEARANCE_COLORS, None, json!(["123456", "ABCDEF"]));
    set(&a, id::APPEARANCE_ALWAYS_ANIMATE, None, json!(true));
    set(&a, id::CHATS_MODEL, None, json!("opus"));

    let ops = exported(&a);
    let text = serde_json::to_string(
        &ops.iter()
            .map(|op| (op.field.clone(), op.value.clone()))
            .collect::<Vec<_>>(),
    )
    .unwrap();
    for leaked in ["appearance", "dark", "moss", "123456"] {
        assert!(!text.contains(leaked), "{leaked} left the device: {text}");
    }
    assert!(text.contains("opus"), "all-devices values do sync");

    sync(&a, &b);
    assert_eq!(get(&b, id::APPEARANCE_MODE, None), json!("system"));
    assert_eq!(get(&b, id::CHATS_MODEL, None), json!("opus"));
}

/// Two devices changing one setting offline converge on the latest change,
/// whichever order they sync in.
#[test]
fn two_devices_changing_one_setting_offline_converge() {
    let (a_dir, b_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (a, b) = (open(a_dir.path(), 1), open(b_dir.path(), 2));
    let project = a
        .store
        .write_blocking(|ctx| ctx.create_project("Site"))
        .unwrap()
        .id;
    sync(&a, &b);

    set(&a, id::CHATS_MODE, None, json!("ask"));
    set(&a, id::PROJECT_AGENT, Some(project), json!("codex"));
    b.clock.advance_ms(5);
    set(&b, id::CHATS_MODE, None, json!("auto"));
    b.store
        .write_blocking(move |ctx| ctx.reset_setting(id::PROJECT_AGENT, Some(project)))
        .unwrap();

    sync(&b, &a);
    sync(&a, &b);
    for peer in [&a, &b] {
        assert_eq!(get(peer, id::CHATS_MODE, None), json!("auto"));
        // The later reset wins over the earlier change.
        assert_eq!(get(peer, id::PROJECT_AGENT, Some(project)), json!("claude"));
    }
    assert_eq!(
        a.store.read(registers_digest).unwrap(),
        b.store.read(registers_digest).unwrap()
    );
}

/// Changing a setting often keeps one op per field.
#[test]
fn changes_keep_only_the_newest_op_per_field() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    for n in 0..200 {
        let mode = ["ask", "auto"][n % 2];
        set(&peer, id::CHATS_MODE, None, json!(mode));
    }
    let ops = peer.store.read(all_ops).unwrap();
    assert_eq!(ops.len(), 2, "setting and value: {ops:?}");
}

/// A value from a newer version is kept, passed on and ignored: the
/// default applies. So is a setting this version doesn't know.
#[test]
fn values_from_a_newer_version_are_kept_and_ignored() {
    let (a_dir, b_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (a, b) = (open(a_dir.path(), 1), open(b_dir.path(), 2));
    set(&a, id::CHATS_MODE, None, json!("ask"));
    // Stand in for a newer version: rewrite the value to one this version
    // doesn't know, and add a setting it doesn't know.
    let mut ops = exported(&a);
    let mode = ops
        .iter_mut()
        .find(|op| op.field == "settingValue")
        .unwrap();
    mode.value = json!("turbo");
    let mut unknown = mode.clone();
    unknown.id = Uuid::from_u128(9_001);
    unknown.entity = Uuid::from_u128(9_002);
    unknown.value = json!({ "future": true });
    ops.push(unknown);
    b.store
        .write_blocking(move |ctx| ctx.merge_remote(&ops))
        .unwrap();

    assert_eq!(get(&b, id::CHATS_MODE, None), json!("auto"));
    assert_eq!(
        b.store
            .read(|c| own_value(c, id::CHATS_MODE, None))
            .unwrap(),
        None
    );
    let kept = serde_json::to_string(
        &exported(&b)
            .iter()
            .map(|op| op.value.clone())
            .collect::<Vec<_>>(),
    )
    .unwrap();
    assert!(kept.contains("turbo") && kept.contains("future"), "{kept}");
    let states = b
        .store
        .read(|c| states(c, SettingKind::AllDevices, None))
        .unwrap();
    assert!(states.iter().all(|state| state.def.accepts(&state.value)));
}

/// Older versions read setting values as tool marks without a server, and
/// skip them; tool marks aren't mistaken for settings either.
#[test]
fn settings_and_tool_marks_share_a_kind_without_mixing() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    set(&peer, id::CHATS_MODE, None, json!("ask"));
    let ops = peer.store.read(all_ops).unwrap();
    assert!(ops.iter().all(|op| op.kind == EntityKind::ToolMark));
    let marks = peer
        .store
        .read(|c| tool_marks(c, Uuid::from_u128(1)))
        .unwrap();
    assert!(marks.is_empty());
}

/// A project default replaces the all-devices one, shows "Default" until
/// it's changed, and resetting it goes back.
#[test]
fn a_project_default_replaces_the_all_devices_one_until_reset() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let project = peer
        .store
        .write_blocking(|ctx| ctx.create_project("Site"))
        .unwrap()
        .id;
    let is_default = |setting: &str| {
        let states = peer
            .store
            .read(move |c| states(c, SettingKind::Project, Some(project)))
            .unwrap();
        states
            .iter()
            .find(|s| s.def.id == setting)
            .unwrap()
            .is_default
    };
    set(&peer, id::CHATS_MODE, None, json!("ask"));
    assert_eq!(get(&peer, id::PROJECT_MODE, Some(project)), json!("ask"));
    assert!(is_default(id::PROJECT_MODE));

    set(&peer, id::PROJECT_MODE, Some(project), json!("auto"));
    assert_eq!(get(&peer, id::PROJECT_MODE, Some(project)), json!("auto"));
    assert_eq!(get(&peer, id::CHATS_MODE, None), json!("ask"));
    assert!(!is_default(id::PROJECT_MODE));

    peer.store
        .write_blocking(move |ctx| ctx.reset_setting(id::PROJECT_MODE, Some(project)))
        .unwrap();
    assert_eq!(get(&peer, id::PROJECT_MODE, Some(project)), json!("ask"));
    assert!(is_default(id::PROJECT_MODE));
}

/// New chats start with what the project fixes, else what was last chosen
/// there, else the all-devices setting.
#[test]
fn new_chats_start_with_the_projects_choices() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let project = peer
        .store
        .write_blocking(|ctx| ctx.create_project("Site"))
        .unwrap()
        .id;
    let defaults = || {
        peer.store
            .read(move |c| new_chat_defaults(c, project))
            .unwrap()
    };
    let start = defaults();
    assert_eq!((start.agent.as_str(), start.mode), ("claude", Mode::Auto));
    assert_eq!((start.model.as_str(), start.effort.as_str()), ("", ""));

    set(&peer, id::CHATS_MODEL, None, json!("sonnet"));
    set(&peer, id::CHATS_MODE, None, json!("ask"));
    assert_eq!(defaults().model, "sonnet");
    assert_eq!(defaults().mode, Mode::Ask);

    // The user starts a Codex chat and switches it to Full access.
    let chat = ChatId(Uuid::from_u128(5));
    peer.store
        .write_blocking(move |ctx| {
            let record = chats::create(ctx, &NewChat::by_user(chat, project, "codex", "x"))?;
            assert_eq!(record.mode, Mode::Ask, "starts in the all-devices mode");
            chats::set_mode(ctx, chat, Mode::FullAccess)?;
            ctx.remember_choice(project, id::CHATS_EFFORT, "high")
        })
        .unwrap();
    let last = defaults();
    assert_eq!(last.agent, "codex");
    assert_eq!(last.mode, Mode::FullAccess);
    assert_eq!(last.effort, "high");
    assert_eq!(last.model, "sonnet");

    // The project fixes its own; it wins over the last choice.
    set(&peer, id::PROJECT_AGENT, Some(project), json!("claude"));
    set(&peer, id::PROJECT_MODE, Some(project), json!("ask"));
    assert_eq!(defaults().agent, "claude");
    assert_eq!(defaults().mode, Mode::Ask);
    assert_eq!(
        peer.store
            .read(move |c| chats::project_mode(c, project))
            .unwrap(),
        Mode::Ask
    );

    // A chat Aitvaras starts itself isn't the user's choice.
    let other = ChatId(Uuid::from_u128(6));
    peer.store
        .write_blocking(move |ctx| {
            ctx.reset_setting(id::PROJECT_AGENT, Some(project))?;
            let mut chat = NewChat::by_user(other, project, "claude", "y");
            chat.user_started = false;
            chats::create(ctx, &chat).map(drop)
        })
        .unwrap();
    assert_eq!(defaults().agent, "codex");

    // Remembering checks what it remembers.
    for (setting, value) in [
        (id::CHATS_MODE, "everything"),
        (id::CHATS_FULL_ACCESS_MINUTES, "60"),
    ] {
        let refused = peer
            .store
            .write_blocking(move |ctx| ctx.remember_choice(project, setting, value))
            .unwrap_err();
        assert!(matches!(refused, StoreError::Invalid(_)), "{setting}");
    }
    let refused = peer
        .store
        .write_blocking(move |ctx| ctx.remember_choice(project, id::CHATS_AGENT, "gpt"))
        .unwrap_err();
    assert!(matches!(refused, StoreError::Invalid(_)));
}

/// A phone starts chats on other devices only: no chat here says what was
/// chosen, so it is remembered by itself.
#[test]
fn choices_for_a_chat_on_another_device_are_remembered() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let project = ProjectId::GENERAL;
    for (agent, model, effort, mode) in [
        ("codex", "gpt-example", "high", "ask"),
        ("claude", "", "", "fullAccess"),
    ] {
        peer.store
            .write_blocking(move |ctx| {
                ctx.remember_choice(project, id::CHATS_AGENT, agent)?;
                ctx.remember_choice(project, id::CHATS_MODEL, model)?;
                ctx.remember_choice(project, id::CHATS_EFFORT, effort)?;
                ctx.remember_choice(project, id::CHATS_MODE, mode)
            })
            .unwrap();
        let next = peer
            .store
            .read(|conn| new_chat_defaults(conn, project))
            .unwrap();
        assert_eq!(
            (
                next.agent.as_str(),
                next.model.as_str(),
                next.effort.as_str(),
                next.mode.as_str()
            ),
            (agent, model, effort, mode)
        );
    }
}

/// A deleted project's fixed defaults no longer apply.
#[test]
fn a_deleted_projects_defaults_dont_apply() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let project = peer
        .store
        .write_blocking(|ctx| ctx.create_project("Site"))
        .unwrap()
        .id;
    set(&peer, id::PROJECT_MODE, Some(project), json!("ask"));
    peer.store
        .write_blocking(move |ctx| ctx.delete_project(project))
        .unwrap();
    let defaults = peer
        .store
        .read(move |c| new_chat_defaults(c, project))
        .unwrap();
    assert_eq!(defaults.mode, Mode::Auto);
}

/// Full access is chosen on each device (devices-and-sync.md): no synced
/// setting can make another device start chats in it.
#[test]
fn full_access_never_arrives_by_sync() {
    let (a_dir, b_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (a, b) = (open(a_dir.path(), 1), open(b_dir.path(), 2));
    let project = b
        .store
        .write_blocking(|ctx| ctx.create_project("Site"))
        .unwrap()
        .id;
    for (setting, place) in [(id::CHATS_MODE, None), (id::PROJECT_MODE, Some(project))] {
        let refused = b
            .store
            .write_blocking(move |ctx| ctx.set_setting(setting, place, json!("fullAccess")));
        assert!(matches!(refused, Err(StoreError::Invalid(_))), "{setting}");
    }
    // Even a value written by another build is ignored.
    set(&b, id::CHATS_MODE, None, json!("ask"));
    let mut ops = exported(&b);
    for op in ops.iter_mut().filter(|op| op.field == "settingValue") {
        op.value = json!("fullAccess");
    }
    a.store
        .write_blocking(move |ctx| ctx.merge_remote(&ops))
        .unwrap();
    let chat = ChatId(Uuid::from_u128(8));
    let record = a
        .store
        .write_blocking(move |ctx| {
            chats::create(ctx, &NewChat::by_user(chat, project, "claude", "x"))
        })
        .unwrap();
    assert_ne!(record.mode, Mode::FullAccess);
}

/// A command on a project's list (#543) is a grant like any other: removed
/// on one device, it is gone on every one.
#[test]
fn a_removed_command_is_gone_on_every_device() {
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (a, b) = (open(a.path(), 1), open(b.path(), 2));
    let project = a
        .store
        .write_blocking(|ctx| Ok(ctx.create_project("Site")?.id))
        .unwrap();
    let grant = AllowedCommand {
        command: "npm test".into(),
        folder: "/work/project".into(),
    }
    .grant(project);
    let has = |peer: &Peer| {
        let grant = grant.clone();
        peer.store.read(move |c| has_grant(c, &grant)).unwrap()
    };
    let set = |peer: &Peer, on: bool| {
        let grant = grant.clone();
        peer.store
            .write_blocking(move |ctx| ctx.set_grant(&grant, on))
            .unwrap();
    };
    set(&a, true);
    sync(&a, &b);
    assert!(has(&a) && has(&b));
    set(&b, false);
    sync(&b, &a);
    assert!(!has(&a) && !has(&b));
}

/// The phone's own memory of a project: no time limit forgets the hour
/// chosen before it, back to what was chosen there earlier, if anything.
#[test]
fn an_empty_mode_forgets_full_access() {
    let dir = tempfile::tempdir().unwrap();
    let peer = open(dir.path(), 1);
    let project = peer
        .store
        .write_blocking(|ctx| ctx.create_project("Website"))
        .unwrap()
        .id;
    let choose = |mode: &'static str| {
        peer.store
            .write_blocking(move |ctx| ctx.remember_choice(project, id::CHATS_MODE, mode))
            .unwrap();
        peer.store
            .read(|conn| aitvaras_store::chats::last_mode(conn, project))
            .unwrap()
    };
    assert_eq!(choose("fullAccess"), Some(Mode::FullAccess));
    assert_eq!(choose(""), None);
    assert_eq!(choose("ask"), Some(Mode::Ask));
    assert_eq!(choose(""), Some(Mode::Ask), "nothing to forget");
    choose("fullAccess");
    assert_eq!(choose("fullAccess"), Some(Mode::FullAccess));
    assert_eq!(choose(""), Some(Mode::Ask));
}
