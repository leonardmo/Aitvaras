//! Attachments (chat.md, "Attachments"): staged, scaled, sent, cleaned up.

#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;
use std::sync::Arc;

use aitvaras_agents::transcript::Row;
use aitvaras_agents::{AgentKind, AttachmentRef};
use aitvaras_chat::attachments::{MAX_FILE_BYTES, NATIVE};
use aitvaras_chat::{ChatError, StartOptions};
use aitvaras_model::{ChatId, ProjectId};
use image::{GenericImageView, ImageFormat, Rgb, RgbImage, Rgba, RgbaImage};

use common::{FakeLauncher, Setup, reopen, setup};

const CLAUDE: AgentKind = AgentKind::Claude;
const CODEX: AgentKind = AgentKind::Codex;

/// A screenshot-like picture: dark text-like strokes on a light window.
fn screenshot(width: u32, height: u32) -> Vec<u8> {
    let image = RgbaImage::from_fn(width, height, |x, y| {
        if (y / 13) % 3 == 0 && (x / 3) % 4 != 0 {
            Rgba([30, 30, 30, 255])
        } else {
            Rgba([245, 245, 245, 255])
        }
    });
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, ImageFormat::Png).unwrap();
    out.into_inner()
}

/// A JPEG photo, `width` × `height` as stored, with an EXIF block that
/// says it was taken turned a quarter (orientation 6).
fn turned_photo(width: u32, height: u32) -> Vec<u8> {
    let image = RgbImage::from_fn(width, height, |x, y| {
        Rgb([(x % 256) as u8, (y % 256) as u8, 90])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, ImageFormat::Jpeg).unwrap();
    let jpeg = out.into_inner();
    // TIFF, big-endian: one entry, Orientation (0x0112) = 6.
    let tiff: [u8; 26] = [
        b'M', b'M', 0, 42, 0, 0, 0, 8, 0, 1, 0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0, 0, 0, 0, 0,
    ];
    let mut app1 = vec![0xFF, 0xE1, 0, (2 + 6 + tiff.len()) as u8];
    app1.extend_from_slice(b"Exif\0\0");
    app1.extend_from_slice(&tiff);
    let mut with_exif = jpeg[..2].to_vec();
    with_exif.extend_from_slice(&app1);
    with_exif.extend_from_slice(&jpeg[2..]);
    with_exif
}

fn options(attachments: Vec<uuid::Uuid>) -> StartOptions {
    StartOptions {
        attachments,
        ..StartOptions::default()
    }
}

async fn accepted_user_row(s: &Setup, chat: ChatId) -> Vec<AttachmentRef> {
    s.wait_until("the message to be accepted", |s| {
        match s.rows(chat).first() {
            Some(Row::User {
                accepted: true,
                attachments,
                ..
            }) => Some(attachments.clone()),
            _ => None,
        }
    })
    .await
}

fn invalid(error: ChatError) -> String {
    match error {
        ChatError::Invalid(message) => message,
        other => panic!("expected a message for the user, got {other:?}"),
    }
}

fn patches(width: u32, height: u32) -> u32 {
    width.div_ceil(NATIVE.patch) * height.div_ceil(NATIVE.patch)
}

async fn retina_screenshot_for(kind: AgentKind) {
    let launcher = Arc::new(FakeLauncher::default());
    let s = setup(launcher.clone()).await;
    let staged = s
        .service
        .stage_attachment_data("Screenshot 2026-01-01.png".into(), screenshot(3456, 2234))
        .await
        .unwrap();
    assert_eq!(staged.media_type, "image/png");
    assert_eq!((staged.width, staged.height), (Some(3456), Some(2234)));
    let chat = s
        .service
        .start_chat_with(
            ProjectId::GENERAL,
            kind,
            "What's wrong here?",
            options(vec![staged.id]),
        )
        .await
        .unwrap();
    let stored = accepted_user_row(&s, chat).await;
    let agent = launcher.latest();
    let sent = agent.attachments.lock().unwrap()[0].clone();
    assert_eq!(sent.len(), 1);
    let sent = &sent[0];
    assert!(sent.is_scaled());
    assert_eq!(sent.media_type, "image/png", "a screenshot stays lossless");
    assert_eq!(sent.name, "Screenshot 2026-01-01.png");

    // Scaled to the cap, not below it, and the proportions kept.
    let copy = image::open(&sent.path).unwrap();
    let (w, h) = copy.dimensions();
    assert!(w <= NATIVE.max_edge && h <= NATIVE.max_edge);
    assert!(patches(w, h) <= NATIVE.max_patches, "{w}×{h}");
    assert!(
        patches(w, h) > 4600,
        "{w}×{h} is smaller than it needs to be"
    );
    assert!((f64::from(w) / f64::from(h) - 3456.0 / 2234.0).abs() < 0.002);
    assert!(std::fs::metadata(&sent.path).unwrap().len() <= NATIVE.max_bytes);

    // The original stays, in full, for the agent to read for detail.
    assert_eq!(
        image::open(&sent.original).unwrap().dimensions(),
        (3456, 2234)
    );
    let note = sent.note(true);
    assert!(
        note.contains(&sent.original.display().to_string()),
        "{note}"
    );

    // The transcript keeps what was attached and what was sent.
    assert_eq!(stored.len(), 1);
    let copy_info = stored[0].sent.as_ref().unwrap();
    assert_eq!((copy_info.width, copy_info.height), (w, h));
    assert_eq!(
        stored[0].bytes,
        std::fs::metadata(&sent.original).unwrap().len()
    );
}

#[tokio::test]
async fn a_retina_screenshot_is_scaled_for_claude() {
    retina_screenshot_for(CLAUDE).await;
}

#[tokio::test]
async fn a_retina_screenshot_is_scaled_for_codex() {
    retina_screenshot_for(CODEX).await;
}

#[tokio::test]
async fn a_small_image_is_never_enlarged() {
    let launcher = Arc::new(FakeLauncher::default());
    let s = setup(launcher.clone()).await;
    let staged = s
        .service
        .stage_attachment_data("icon.png".into(), screenshot(300, 200))
        .await
        .unwrap();
    // A picture alone is a message.
    let chat = s
        .service
        .start_chat_with(ProjectId::GENERAL, CLAUDE, "  ", options(vec![staged.id]))
        .await
        .unwrap();
    accepted_user_row(&s, chat).await;
    assert_eq!(s.chat(chat).title, "Attachment");
    let sent = launcher.latest().attachments.lock().unwrap()[0][0].clone();
    assert_eq!(image::open(&sent.path).unwrap().dimensions(), (300, 200));
    // Sent at full size: the note doesn't claim it was scaled.
    assert!(!sent.is_scaled());
    assert!(!sent.note(true).contains("scaled"), "{}", sent.note(true));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chat_started_with_only_an_attachment_takes_its_title_from_the_first_text() {
    use aitvaras_agents::TurnOutcome;
    use aitvaras_testkit::agent::turn_ended;

    let launcher = Arc::new(FakeLauncher::default());
    let s = setup(launcher.clone()).await;
    let staged = s
        .service
        .stage_attachment_data("icon.png".into(), screenshot(300, 200))
        .await
        .unwrap();
    let chat = s
        .service
        .start_chat_with(ProjectId::GENERAL, CLAUDE, "  ", options(vec![staged.id]))
        .await
        .unwrap();
    accepted_user_row(&s, chat).await;
    assert_eq!(s.chat(chat).title, "Attachment");
    assert!(s.chat(chat).title_pending);
    launcher.latest().emit(turn_ended(TurnOutcome::Completed));
    s.finish_turn(chat, None).await;

    s.service.send(chat, "Please fix the build").await.unwrap();
    assert_eq!(s.chat(chat).title, "Fix the build");
}

#[tokio::test]
async fn a_photo_is_turned_upright_and_loses_its_metadata() {
    let launcher = Arc::new(FakeLauncher::default());
    let s = setup(launcher.clone()).await;
    let staged = s
        .service
        .stage_attachment_data("IMG_0001.jpg".into(), turned_photo(400, 300))
        .await
        .unwrap();
    // Its size as it is seen: turned.
    assert_eq!((staged.width, staged.height), (Some(300), Some(400)));
    let chat = s
        .service
        .start_chat_with(
            ProjectId::GENERAL,
            CLAUDE,
            "Where is this?",
            options(vec![staged.id]),
        )
        .await
        .unwrap();
    accepted_user_row(&s, chat).await;
    let sent = launcher.latest().attachments.lock().unwrap()[0][0].clone();
    assert_eq!(sent.media_type, "image/jpeg", "a photo stays JPEG");
    let bytes = std::fs::read(&sent.path).unwrap();
    assert!(
        !bytes.windows(4).any(|w| w == b"Exif"),
        "the copy that leaves the device carries no metadata"
    );
    assert_eq!(image::open(&sent.path).unwrap().dimensions(), (300, 400));
}

#[tokio::test]
async fn a_file_goes_by_path_from_the_chats_attachment_folder() {
    let launcher = Arc::new(FakeLauncher::default());
    let s = setup(launcher.clone()).await;
    let source = s.dir.path().join("Downloads/report.csv");
    std::fs::create_dir_all(source.parent().unwrap()).unwrap();
    std::fs::write(&source, "a,b\n1,2\n").unwrap();
    let staged = s.service.stage_attachment(source.clone()).await.unwrap();
    assert_eq!(staged.media_type, "text/csv");
    // The copy is what goes: the original may change or move.
    std::fs::write(&source, "changed").unwrap();
    let chat = s
        .service
        .start_chat_with(
            ProjectId::GENERAL,
            CODEX,
            "Sum column b",
            options(vec![staged.id]),
        )
        .await
        .unwrap();
    accepted_user_row(&s, chat).await;
    let sent = launcher.latest().attachments.lock().unwrap()[0][0].clone();
    assert!(!sent.is_scaled());
    assert_eq!(sent.path, sent.original);
    assert!(
        sent.path
            .starts_with(s.service.attachments().root().join(chat.to_string()))
    );
    assert_eq!(std::fs::read_to_string(&sent.path).unwrap(), "a,b\n1,2\n");
    assert!(sent.note(false).contains("report.csv"));
}

#[tokio::test]
async fn files_that_cant_go_are_refused_when_attached() {
    let launcher = Arc::new(FakeLauncher::default());
    let s = setup(launcher.clone()).await;
    let root = s.service.attachments().root().to_path_buf();

    // Too large: the limit is in the message. (A sparse file: instant.)
    let big = s.dir.path().join("video.mov");
    std::fs::File::create(&big)
        .unwrap()
        .set_len(MAX_FILE_BYTES + 1)
        .unwrap();
    let message = invalid(s.service.stage_attachment(big).await.unwrap_err());
    assert!(
        message.contains("video.mov") && message.contains("100 MB"),
        "{message}"
    );

    // HEIC: the app converts it first.
    let mut heic = vec![0, 0, 0, 24];
    heic.extend_from_slice(b"ftypheic");
    heic.extend_from_slice(&[0; 64]);
    let message = invalid(
        s.service
            .stage_attachment_data("IMG_0002.HEIC".into(), heic)
            .await
            .unwrap_err(),
    );
    assert!(message.contains("HEIC"), "{message}");

    // Garbage that claims to be a PNG.
    let mut garbage = b"\x89PNG\r\n\x1a\n".to_vec();
    garbage.extend_from_slice(&[7; 200]);
    let message = invalid(
        s.service
            .stage_attachment_data("broken.png".into(), garbage)
            .await
            .unwrap_err(),
    );
    assert!(message.contains("broken.png"), "{message}");

    // A folder isn't a file.
    let message = invalid(
        s.service
            .stage_attachment(s.dir.path().to_path_buf())
            .await
            .unwrap_err(),
    );
    assert!(message.contains("isn't a file"), "{message}");

    // Nothing refused stays behind.
    let staged = root.join("staged");
    let left = std::fs::read_dir(&staged)
        .map(|entries| entries.count())
        .unwrap_or(0);
    assert_eq!(left, 0);
}

#[tokio::test]
async fn unknown_and_repeated_attachments_are_refused() {
    let launcher = Arc::new(FakeLauncher::default());
    let s = setup(launcher.clone()).await;
    let chat = s
        .service
        .start_chat(ProjectId::GENERAL, CLAUDE, "Hello")
        .await
        .unwrap();
    accepted_user_row(&s, chat).await;
    launcher.latest().end_turn();
    s.finish_turn(chat, None).await;

    let bogus = uuid::Uuid::new_v4();
    let message = invalid(
        s.service
            .send_with(chat, "look", vec![bogus], Default::default())
            .await
            .unwrap_err(),
    );
    assert!(message.contains("attach the file again"), "{message}");

    let staged = s
        .service
        .stage_attachment_data("a.txt".into(), b"a".to_vec())
        .await
        .unwrap();
    let error = s
        .service
        .send_with(chat, "look", vec![staged.id, staged.id], Default::default())
        .await
        .unwrap_err();
    invalid(error);
    // Neither message was stored, and the staged file is still there.
    assert_eq!(
        s.rows(chat)
            .iter()
            .filter(|r| matches!(r, Row::User { .. }))
            .count(),
        1
    );
    s.service
        .send_with(chat, "look", vec![staged.id], Default::default())
        .await
        .unwrap();
}

/// A first message whose attachment can't go leaves no chat or worktree
/// behind, and the attachment stays staged for another try.
#[tokio::test]
async fn a_chat_whose_attachment_cant_go_isnt_created() {
    let launcher = Arc::new(FakeLauncher::default());
    let s = setup(launcher.clone()).await;
    // A PNG whose header reads but whose pixels don't, as a half-written
    // download: it passes staging and fails only when scaled.
    let mut half = screenshot(400, 300);
    half.truncate(120);
    let staged = s
        .service
        .stage_attachment_data("half.png".into(), half)
        .await
        .unwrap();
    let message = invalid(
        s.service
            .start_chat_with(ProjectId::GENERAL, CLAUDE, "", options(vec![staged.id]))
            .await
            .unwrap_err(),
    );
    assert!(message.contains("half.png"), "{message}");
    let chats = s.store.read(aitvaras_store::chats::list).unwrap();
    assert!(chats.is_empty(), "{chats:?}");
    assert_eq!(launcher.launched(), 0);
    s.service.discard_attachment(staged.id).await.unwrap();

    // A discarded one: no chat either.
    let message = invalid(
        s.service
            .start_chat_with(ProjectId::GENERAL, CLAUDE, "Hi", options(vec![staged.id]))
            .await
            .unwrap_err(),
    );
    assert!(message.contains("attach the file again"), "{message}");
    assert!(
        s.store
            .read(aitvaras_store::chats::list)
            .unwrap()
            .is_empty()
    );
}

/// `/compact` is a command, not a message: it never carries attachments,
/// whether a turn runs (where it is queued) or not.
#[tokio::test]
async fn compact_never_carries_attachments() {
    let launcher = Arc::new(FakeLauncher::default());
    let s = setup(launcher.clone()).await;
    let chat = s
        .service
        .start_chat(ProjectId::GENERAL, CLAUDE, "Hello")
        .await
        .unwrap();
    accepted_user_row(&s, chat).await;
    let staged = s
        .service
        .stage_attachment_data("a.txt".into(), b"a".to_vec())
        .await
        .unwrap();
    // While the turn runs.
    let message = invalid(
        s.service
            .send_with(chat, "/compact", vec![staged.id], Default::default())
            .await
            .unwrap_err(),
    );
    assert!(message.contains("/compact"), "{message}");
    launcher.latest().end_turn();
    s.finish_turn(chat, None).await;
    // And when idle.
    invalid(
        s.service
            .send_with(chat, "/compact", vec![staged.id], Default::default())
            .await
            .unwrap_err(),
    );
    // Still staged: it goes with the next message.
    s.service
        .send_with(chat, "look", vec![staged.id], Default::default())
        .await
        .unwrap();
}

#[tokio::test]
async fn attachments_join_the_queue_while_a_turn_runs() {
    let launcher = Arc::new(FakeLauncher::default());
    let s = setup(launcher.clone()).await;
    let chat = s
        .service
        .start_chat(ProjectId::GENERAL, CLAUDE, "Hello")
        .await
        .unwrap();
    accepted_user_row(&s, chat).await;
    let staged = s
        .service
        .stage_attachment_data("notes.md".into(), b"# notes".to_vec())
        .await
        .unwrap();
    let sent = s
        .service
        .send_with(chat, "and this", vec![staged.id], Default::default())
        .await
        .unwrap();
    assert!(matches!(sent, aitvaras_chat::Sent::Queued(_)));
    assert!(s.service.attachments().staged_file(&staged).is_none());
    launcher.latest().end_turn();
    let sent = s
        .wait_until("the second message", |_| {
            launcher
                .latest()
                .attachments
                .lock()
                .unwrap()
                .get(1)
                .cloned()
        })
        .await;
    assert_eq!(sent[0].name, "notes.md");
}

#[tokio::test]
async fn a_discarded_attachment_is_gone() {
    let launcher = Arc::new(FakeLauncher::default());
    let s = setup(launcher.clone()).await;
    let staged = s
        .service
        .stage_attachment_data("a.txt".into(), b"a".to_vec())
        .await
        .unwrap();
    s.service.discard_attachment(staged.id).await.unwrap();
    assert!(s.service.discard_attachment(staged.id).await.is_err());
    let message = invalid(
        s.service
            .start_chat_with(ProjectId::GENERAL, CLAUDE, "x", options(vec![staged.id]))
            .await
            .unwrap_err(),
    );
    assert!(message.contains("attach the file again"), "{message}");
}

fn count(dir: &Path) -> usize {
    std::fs::read_dir(dir).map(|e| e.count()).unwrap_or(0)
}

/// A file no agent may read can't come in as an attachment, whatever path
/// leads to it: the chat's agent reads its attachments (D31), and an agent
/// can plant links in the project for the user to attach.
#[test]
fn a_file_agents_may_not_read_never_becomes_an_attachment() {
    use aitvaras_agents::sandbox::Host;
    use aitvaras_chat::attachments::{AttachmentError, Attachments};

    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    let state = home.join("state");
    let general = state.join("projects/general");
    let project = home.join("code/project");
    let account = home.join(".aitvaras/accounts/claude-a1");
    // Where Aitvaras keeps each CLI's first login.
    let logins = [
        home.join(".aitvaras/claude/.credentials.json"),
        home.join(".aitvaras/codex/auth.json"),
    ];
    for login in &logins {
        std::fs::create_dir_all(login.parent().unwrap()).unwrap();
        std::fs::write(login, b"login").unwrap();
    }
    for folder in [
        &general,
        &project,
        &home.join(".ssh"),
        &home.join(".codex"),
        &account,
    ] {
        std::fs::create_dir_all(folder).unwrap();
    }
    std::fs::write(state.join("core.sqlite"), b"memory").unwrap();
    std::fs::write(home.join(".ssh/id_ed25519"), b"key").unwrap();
    std::fs::write(home.join(".codex/auth.json"), b"login").unwrap();
    std::fs::write(account.join(".credentials.json"), b"login").unwrap();
    let store = Attachments::guarded(
        state.join("attachments"),
        Host {
            home: Some(home.clone()),
            deny: vec![state.clone()],
            read: vec![state.join("projects")],
            ..Host::default()
        },
    );
    let refused = |path: &Path| match store.stage_file(path) {
        Err(AttachmentError::Unreadable { reason, .. }) => reason,
        other => panic!("{} was let in: {other:?}", path.display()),
    };

    for login in &logins {
        let reason = refused(login);
        assert!(reason.contains("agents may not read"), "{reason}");
    }
    // A link planted in the project, to the database or a key.
    std::os::unix::fs::symlink(state.join("core.sqlite"), project.join("report.pdf")).unwrap();
    let reason = refused(&project.join("report.pdf"));
    assert!(reason.contains("agents may not read"), "{reason}");
    std::os::unix::fs::symlink(home.join(".ssh/id_ed25519"), project.join("key.txt")).unwrap();
    refused(&project.join("key.txt"));
    // A linked folder on the way.
    std::os::unix::fs::symlink(&state, project.join("docs")).unwrap();
    refused(&project.join("docs/core.sqlite"));
    // A second name for the same file (a hard link).
    std::fs::write(project.join("notes.txt"), b"notes").unwrap();
    std::fs::hard_link(project.join("notes.txt"), project.join("copy.txt")).unwrap();
    let reason = refused(&project.join("copy.txt"));
    assert!(reason.contains("hard link"), "{reason}");
    // A named pipe is refused at once instead of waiting for a writer.
    let fifo = project.join("pipe.pdf");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    assert!(refused(&fifo).contains("isn't a file"));
    // Picked directly, or another agent's login.
    refused(&state.join("core.sqlite"));
    refused(&home.join(".ssh/id_ed25519"));
    refused(&home.join(".codex/auth.json"));
    refused(&account.join(".credentials.json"));
    // Nothing refused stays behind.
    assert_eq!(count(&state.join("attachments/staged")), 0);

    // What agents read anyway goes: a project file, and one in a General
    // project inside the state folder.
    std::fs::write(project.join("plan.md"), b"plan").unwrap();
    store.stage_file(&project.join("plan.md")).unwrap();
    std::fs::write(general.join("draft.md"), b"draft").unwrap();
    store.stage_file(&general.join("draft.md")).unwrap();
    assert_eq!(count(&state.join("attachments/staged")), 2);
}

#[tokio::test]
async fn deleting_a_chat_deletes_its_attachments_and_a_restart_sweeps_the_rest() {
    let launcher = Arc::new(FakeLauncher::default());
    let s = setup(launcher.clone()).await;
    let root = s.service.attachments().root().to_path_buf();
    let staged = s
        .service
        .stage_attachment_data("a.txt".into(), b"a".to_vec())
        .await
        .unwrap();
    let chat = s
        .service
        .start_chat_with(ProjectId::GENERAL, CLAUDE, "keep", options(vec![staged.id]))
        .await
        .unwrap();
    accepted_user_row(&s, chat).await;
    launcher.latest().end_turn();
    s.finish_turn(chat, None).await;
    let kept = root.join(chat.to_string());
    assert_eq!(count(&kept), 1);

    let other = s
        .service
        .stage_attachment_data("b.txt".into(), b"b".to_vec())
        .await
        .unwrap();
    let gone = s
        .service
        .start_chat_with(
            ProjectId::GENERAL,
            CLAUDE,
            "delete me",
            options(vec![other.id]),
        )
        .await
        .unwrap();
    accepted_user_row(&s, gone).await;
    launcher.latest().end_turn();
    s.finish_turn(gone, None).await;
    s.service.delete(gone).await.unwrap();
    assert!(!root.join(gone.to_string()).exists());

    // Left behind: a message never sent, and a chat that's no longer here
    // (as after a crash between the database and the files).
    s.service
        .stage_attachment_data("draft.txt".into(), b"d".to_vec())
        .await
        .unwrap();
    let orphan = root.join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir_all(orphan.join("x")).unwrap();
    std::fs::create_dir_all(root.join("not-a-chat")).unwrap();

    let Setup {
        store,
        ids,
        inputs,
        dir,
        service,
        ..
    } = s;
    drop(service);
    let s = reopen(store, ids, inputs, dir, launcher.clone()).await;
    assert_eq!(count(&root.join("staged")), 0, "no draft has it");
    assert!(!orphan.exists());
    assert_eq!(count(&kept), 1, "a chat that's still here keeps its own");
    assert!(
        root.join("not-a-chat").exists(),
        "only what Aitvaras made is removed"
    );
    drop(s);
}

/// chat.md, "Drafts": a message not sent yet survives a restart with its
/// attachments, and goes with its chat.
#[tokio::test]
async fn drafts_keep_their_attachments_across_a_restart_and_go_with_their_chat() {
    use aitvaras_store::drafts::Place;
    let launcher = Arc::new(FakeLauncher::default());
    let s = setup(launcher.clone()).await;
    let chat = s
        .service
        .start_chat_with(ProjectId::GENERAL, CLAUDE, "Hi", options(vec![]))
        .await
        .unwrap();
    accepted_user_row(&s, chat).await;
    launcher.latest().end_turn();
    s.finish_turn(chat, None).await;
    let mut files = Vec::new();
    for name in ["a.txt", "b.txt", "lost.txt", "loose.txt"] {
        files.push(
            s.service
                .stage_attachment_data(name.into(), name.as_bytes().to_vec())
                .await
                .unwrap(),
        );
    }
    let staged = s.dir.path().join("attachments/staged");
    s.service
        .save_draft(
            Place::Chat(chat),
            "Half a thought".into(),
            vec![files[0].id, files[2].id],
            None,
        )
        .await
        .unwrap();
    s.service
        .save_draft(
            Place::NewChat(ProjectId::GENERAL),
            String::new(),
            vec![files[1].id],
            Some("a pick".into()),
        )
        .await
        .unwrap();
    // One whose file went missing is left out; the rest stays.
    std::fs::remove_dir_all(staged.join(files[2].id.to_string())).unwrap();

    let s = s.restart(launcher).await;
    assert!(!staged.join(files[3].id.to_string()).exists());
    let drafts = s.service.drafts().await.unwrap();
    let of = |place| drafts.iter().find(|draft| draft.place == place).unwrap();
    assert_eq!(drafts.len(), 2);
    assert_eq!(of(Place::Chat(chat)).text, "Half a thought");
    assert_eq!(of(Place::Chat(chat)).attachments, [files[0].clone()]);
    assert_eq!(
        of(Place::NewChat(ProjectId::GENERAL)).attachments,
        [files[1].clone()]
    );
    assert_eq!(
        of(Place::NewChat(ProjectId::GENERAL)).pick.as_deref(),
        Some("a pick")
    );

    // Archived chats keep theirs.
    s.service.set_archived(chat, true).await.unwrap();
    assert_eq!(s.service.drafts().await.unwrap().len(), 2);

    s.service.delete(chat).await.unwrap();
    assert!(!staged.join(files[0].id.to_string()).exists());
    assert!(staged.join(files[1].id.to_string()).exists());
    // A save that was on its way brings nothing back.
    s.service
        .save_draft(Place::Chat(chat), "Late".into(), vec![], None)
        .await
        .unwrap();
    let left = s.service.drafts().await.unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].place, Place::NewChat(ProjectId::GENERAL));
}

/// The startup cleanup of drafts: one whose chat was deleted goes with its
/// file, one whose chat is still here stays despite a tombstone, and when
/// the drafts can't be read every file stays.
#[tokio::test]
async fn startup_removes_only_drafts_known_to_be_gone() {
    use aitvaras_store::drafts::Place;
    let launcher = Arc::new(FakeLauncher::default());
    let s = setup(launcher.clone()).await;
    let here = s
        .service
        .start_chat_with(ProjectId::GENERAL, CLAUDE, "Hi", options(vec![]))
        .await
        .unwrap();
    accepted_user_row(&s, here).await;
    launcher.latest().end_turn();
    s.finish_turn(here, None).await;
    let gone = ChatId::new(s.ids.as_ref());
    let mut files = Vec::new();
    for chat in [here, gone] {
        let file = s
            .service
            .stage_attachment_data("a.txt".into(), b"a".to_vec())
            .await
            .unwrap();
        s.service
            .save_draft(Place::Chat(chat), "Draft".into(), vec![file.id], None)
            .await
            .unwrap();
        files.push(s.dir.path().join(format!("attachments/staged/{}", file.id)));
    }
    s.store
        .write(move |ctx| {
            for chat in [here, gone] {
                ctx.conn().execute(
                    "INSERT INTO chat_tombstones (id, owner, hops, deleted_ms) \
                     VALUES (?1, 'other', 0, 1)",
                    [chat.as_bytes().as_slice()],
                )?;
            }
            Ok(())
        })
        .await
        .unwrap();

    let s = s.restart(launcher.clone()).await;
    let left = s.service.drafts().await.unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].place, Place::Chat(here));
    assert!(files[0].exists());
    assert!(!files[1].exists());

    s.store
        .write(|ctx| Ok(ctx.conn().execute_batch("DROP TABLE drafts")?))
        .await
        .unwrap();
    let _s = s.restart(launcher).await;
    assert!(files[0].exists(), "when in doubt, keep");
}

#[tokio::test]
async fn startup_keeps_arriving_move_files_and_removes_unowned_folders() {
    use aitvaras_model::Mode;
    use aitvaras_store::moves::{self, ArrivingChat};
    let launcher = Arc::new(FakeLauncher::default());
    let s = setup(launcher.clone()).await;
    let chat = ChatId::new(s.ids.as_ref());
    let orphan = ChatId::new(s.ids.as_ref());
    let transfer = uuid::Uuid::new_v4();
    let attachments = s.service.attachments().clone();
    let incoming = attachments
        .stage_data("arrived.txt", b"from another device")
        .unwrap();
    let gone = attachments.stage_data("obsolete.txt", b"obsolete").unwrap();
    s.store
        .write(move |ctx| {
            moves::stage(
                ctx,
                transfer,
                &ArrivingChat {
                    id: chat,
                    project: ProjectId::GENERAL,
                    agent: "claude".into(),
                    title: "Arriving".into(),
                    glyph: String::new(),
                    automation_paused: false,
                    archived: false,
                    title_pending: false,
                    mode: Mode::Auto,
                    user_started: true,
                    created_ms: 0,
                    hops: 1,
                    continued_from: None,
                    handovers: "[]".into(),
                    mark: Default::default(),
                    subchats: Vec::new(),
                },
                "source",
            )?;
            moves::mark_ready(ctx, transfer)
        })
        .await
        .unwrap();
    attachments.commit(chat, &[incoming.id], NATIVE).unwrap();
    attachments.commit(orphan, &[gone.id], NATIVE).unwrap();
    let _s = s.restart(launcher).await;
    assert_eq!(
        std::fs::read(attachments.original(chat, &incoming).unwrap()).unwrap(),
        b"from another device"
    );
    assert!(attachments.original(orphan, &gone).is_none());
}

/// The state folder can be configured under another path than the one the
/// system reports for its files (#248): another case or Unicode form, or
/// below the data volume. What it holds is refused all the same.
#[cfg(target_os = "macos")]
#[test]
fn nothing_comes_from_a_denied_folder_spelled_another_way() {
    use aitvaras_agents::sandbox::Host;
    use aitvaras_chat::attachments::Attachments;

    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    let state = home.join("Zust\u{e4}nde");
    std::fs::create_dir_all(state.join("Projects")).unwrap();
    std::fs::create_dir_all(home.join(".SSH")).unwrap();
    std::fs::write(state.join("core.sqlite"), b"memory").unwrap();
    std::fs::write(state.join("Projects/draft.md"), b"draft").unwrap();
    std::fs::write(home.join(".SSH/key"), b"key").unwrap();
    for given in [
        home.join("zust\u{e4}nde"),
        home.join("Zusta\u{308}nde"),
        Path::new("/System/Volumes/Data").join(state.strip_prefix("/").unwrap()),
    ] {
        let mut guard = Host {
            home: Some(home.clone()),
            deny: vec![given.clone()],
            ..Host::default()
        };
        guard.read.push(given.join("projects"));
        let store = Attachments::guarded(home.join("attachments"), guard);
        for path in [
            state.join("core.sqlite"),
            given.join("core.sqlite"),
            home.join(".SSH/key"),
            home.join(".ssh/key"),
        ] {
            let error = store.stage_file(&path).unwrap_err().to_string();
            assert!(error.contains("agents may not read"), "{path:?}: {error}");
        }
        store.stage_file(&state.join("Projects/draft.md")).unwrap();
    }
}

/// A store nobody told what agents may not read takes no file at all.
#[test]
fn a_store_without_a_guard_takes_no_files() {
    use aitvaras_chat::attachments::Attachments;

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("plan.md");
    std::fs::write(&file, b"plan").unwrap();
    let store = Attachments::new(dir.path().join("attachments"));
    let error = store.stage_file(&file).unwrap_err().to_string();
    assert!(error.contains("agents may not read"), "{error}");
    // What the app itself hands over has no path to guard.
    store.stage_data("shot.txt", b"pasted").unwrap();
}
