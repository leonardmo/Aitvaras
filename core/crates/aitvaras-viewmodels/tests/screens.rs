//! Screens end to end: actions on the core, patches to a mirror, and the
//! mirror compared with the database.
#![allow(clippy::unwrap_used)]

mod common;

use std::time::Duration;

use aitvaras_viewmodels::{
    ActivityOutcome, ActivityPatch, CoreError, DemoAction, MAX_PROJECT_NAME, WindowRequest,
};
use common::{ActivityMirror, ApprovalsMirror, ProjectsMirror, open, open_with, read_log};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_screen_starts_with_one_reset() {
    let h = open().await;
    let projects = ProjectsMirror::new();
    let approvals = ApprovalsMirror::new();
    let activity = ActivityMirror::new();
    let _p = h.core.subscribe_projects(projects.clone());
    let _a = h.core.subscribe_approvals(approvals.clone());
    let _l = h
        .core
        .subscribe_activity(WindowRequest::Tail { rows: 50 }, activity.clone());
    projects
        .deliveries
        .until(|| projects.deliveries.count() == 1)
        .await;
    approvals
        .deliveries
        .until(|| approvals.deliveries.count() == 1)
        .await;
    activity
        .deliveries
        .until(|| activity.deliveries.count() == 1)
        .await;

    assert!(matches!(
        projects.batches.lock().unwrap()[0].as_slice(),
        [aitvaras_viewmodels::ProjectsPatch::Reset { rows }]
            if rows.len() == 1 && rows[0].is_general
    ));
    assert_eq!(
        activity.patches(),
        vec![ActivityPatch::Reset {
            rows: vec![],
            total: 0,
            newer: 0
        }]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn projects_arrive_sorted_as_small_patches() {
    let h = open().await;
    let mirror = ProjectsMirror::new();
    let _sub = h.core.subscribe_projects(mirror.clone());
    mirror
        .deliveries
        .until(|| mirror.deliveries.count() >= 1)
        .await;

    for name in ["Thesis", "garden", "Archive"] {
        h.core.create_project(name).await.unwrap();
    }
    mirror.deliveries.until(|| mirror.names().len() == 4).await;
    // General first, the rest by name.
    assert_eq!(mirror.names(), ["General", "Archive", "garden", "Thesis"]);
    // Only the first batch is a Reset; the rest are inserts.
    let batches = mirror.batches.lock().unwrap().clone();
    assert!(
        batches[1..]
            .iter()
            .flatten()
            .all(|p| matches!(p, aitvaras_viewmodels::ProjectsPatch::Insert { .. }))
    );
    // The user's order.
    let ids: Vec<String> = {
        let rows = mirror.rows.lock().unwrap();
        rows.iter().map(|row| row.id.clone()).collect()
    };
    h.core.move_project(&ids[3], &ids[1]).await.unwrap();
    let moved = ["General", "Thesis", "Archive", "garden"];
    mirror.deliveries.until(|| mirror.names() == moved).await;
    assert!(h.core.move_project(&ids[0], &ids[1]).await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn project_names_are_checked() {
    let h = open().await;
    assert!(matches!(
        h.core.create_project("   ").await,
        Err(CoreError::Invalid { .. })
    ));
    let long = "x".repeat(MAX_PROJECT_NAME + 1);
    assert!(matches!(
        h.core.create_project(&long).await,
        Err(CoreError::Invalid { .. })
    ));
    let row = h.core.create_project("  Padded  ").await.unwrap();
    assert_eq!(row.name, "Padded");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_card_appears_and_leaves_and_the_log_shows_the_result() {
    let h = open().await;
    let cards = ApprovalsMirror::new();
    let log = ActivityMirror::new();
    let _c = h.core.subscribe_approvals(cards.clone());
    let _l = h
        .core
        .subscribe_activity(WindowRequest::Tail { rows: 10 }, log.clone());
    let project = h.core.create_project("Notes").await.unwrap();

    h.core
        .run_demo(DemoAction::WriteNote, Some(project.id.clone()))
        .unwrap();
    cards.deliveries.until(|| cards.cards().len() == 1).await;
    let card = cards.cards()[0].clone();
    assert_eq!(card.title, "Write a note");
    assert_eq!(card.project_name.as_deref(), Some("Notes"));
    assert!(card.can_allow_for_project);
    // Nothing ran yet.
    assert_eq!(log.window().total, 0);

    h.core.approve(&card.id, true).await.unwrap();
    cards.deliveries.until(|| cards.cards().is_empty()).await;
    log.deliveries.until(|| log.window().total == 1).await;
    let row = log.window().rows[0].clone();
    assert_eq!(row.outcome, ActivityOutcome::Succeeded);
    assert_eq!(
        row.outcome_text,
        "Ran after you allowed it for this project"
    );
    assert_eq!(row.project_name.as_deref(), Some("Notes"));

    // The grant now covers the next call: no card, straight into the log.
    h.core
        .run_demo(DemoAction::WriteNote, Some(project.id))
        .unwrap();
    log.deliveries.until(|| log.window().total == 2).await;
    assert_eq!(
        log.window().rows[1].outcome_text,
        "Ran allowed for this project"
    );
    assert!(cards.cards().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deny_and_bad_answers() {
    let h = open().await;
    let cards = ApprovalsMirror::new();
    let log = ActivityMirror::new();
    let _c = h.core.subscribe_approvals(cards.clone());
    let _l = h
        .core
        .subscribe_activity(WindowRequest::Tail { rows: 10 }, log.clone());

    h.core.run_demo(DemoAction::WriteNote, None).unwrap();
    cards.deliveries.until(|| cards.cards().len() == 1).await;
    let card = cards.cards()[0].clone();
    assert!(!card.can_allow_for_project);

    // No project, so no project grant.
    assert!(matches!(
        h.core.approve(&card.id, true).await,
        Err(CoreError::Invalid { .. })
    ));
    // Garbage and unknown IDs.
    assert!(matches!(
        h.core.approve("not-an-id", false).await,
        Err(CoreError::NotFound { .. })
    ));
    assert!(matches!(
        h.core
            .deny("00000000-0000-0000-0000-00000000ffff", None)
            .await,
        Err(CoreError::NotFound { .. })
    ));
    assert!(matches!(
        h.core.run_demo(DemoAction::Tidy, Some("nope".into())),
        Err(CoreError::NotFound { .. })
    ));

    h.core
        .deny(&card.id, Some("  not now ".into()))
        .await
        .unwrap();
    assert!(matches!(
        h.core.approve(&card.id, false).await,
        Err(CoreError::AlreadyDecided { .. })
    ));
    log.deliveries.until(|| log.window().total == 1).await;
    let row = log.window().rows[0].clone();
    assert_eq!(row.outcome, ActivityOutcome::Denied);
    assert_eq!(row.outcome_text, "You denied it: not now");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reads_are_not_logged() {
    let h = open().await;
    let log = ActivityMirror::new();
    let _l = h
        .core
        .subscribe_activity(WindowRequest::Tail { rows: 10 }, log.clone());
    h.core.run_demo(DemoAction::Look, None).unwrap();
    h.core.run_demo(DemoAction::Tidy, None).unwrap();
    log.deliveries.until(|| log.window().total >= 1).await;
    assert_eq!(log.window().total, 1);
    assert_eq!(log.window().rows[0].tool, "demo.tidy");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn following_the_end_reads_only_new_rows() {
    let h = open().await;
    h.core.seed_demo(5_000).await.unwrap();
    let log = ActivityMirror::new();
    let sub = h
        .core
        .subscribe_activity(WindowRequest::Tail { rows: 100 }, log.clone());
    log.deliveries.until(|| log.window().total == 5_000).await;
    assert_eq!(log.window().seqs(), (4_901..=5_000).collect::<Vec<_>>());

    // One new entry: one row read, one Append, one TrimFront.
    let before = h.core.metrics();
    h.core.seed_demo(1).await.unwrap();
    log.deliveries.until(|| log.window().total == 5_001).await;
    let spent = h.core.metrics().since(before);
    assert_eq!(spent.rows_read, 1);
    assert_eq!(spent.batches_sent, 1);
    assert_eq!(log.window().seqs(), (4_902..=5_001).collect::<Vec<_>>());
    assert_eq!(log.window().newer, 0);
    sub.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scrolled_back_the_window_stays_put() {
    let h = open().await;
    h.core.seed_demo(300).await.unwrap();
    let log = ActivityMirror::new();
    let sub = h
        .core
        .subscribe_activity(WindowRequest::Tail { rows: 50 }, log.clone());
    log.deliveries.until(|| log.window().total == 300).await;

    // Scroll back: the window moves to 90..=110, reading only rows the
    // app doesn't hold (none overlap here, so it is one Reset).
    sub.set_window(WindowRequest::Around {
        seq: 100,
        before: 10,
        after: 10,
    });
    log.deliveries
        .until(|| log.window().seqs().first() == Some(&90))
        .await;
    assert_eq!(log.window().seqs(), (90..=110).collect::<Vec<_>>());
    assert_eq!(log.window().newer, 190);

    // Scroll a little further back: only the new rows cross.
    let before = h.core.metrics();
    sub.set_window(WindowRequest::Around {
        seq: 95,
        before: 10,
        after: 10,
    });
    log.deliveries
        .until(|| log.window().seqs().first() == Some(&85))
        .await;
    assert_eq!(h.core.metrics().since(before).rows_read, 5);
    assert_eq!(log.window().seqs(), (85..=105).collect::<Vec<_>>());

    // New entries while scrolled back: the rows don't move, only counts.
    let start = log.patches().len();
    h.core.seed_demo(20).await.unwrap();
    log.deliveries.until(|| log.window().total == 320).await;
    assert_eq!(log.window().seqs(), (85..=105).collect::<Vec<_>>());
    assert_eq!(log.window().newer, 215);
    assert!(
        log.patches()[start..]
            .iter()
            .all(|p| matches!(p, ActivityPatch::Counts { .. }))
    );

    // "Jump to latest" returns to following.
    sub.set_window(WindowRequest::Tail { rows: 50 });
    log.deliveries.until(|| log.window().newer == 0).await;
    assert_eq!(log.window().seqs(), (271..=320).collect::<Vec<_>>());
    sub.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn search_finds_entries_and_ignores_syntax() {
    let h = open().await;
    h.core.seed_demo(30).await.unwrap();
    let found = h.core.search_activity("inbox 2".into(), 5).await.unwrap();
    // "Inbox 2", "Inbox 20".."Inbox 29": prefix match on every word.
    assert_eq!(found.total, 11);
    assert_eq!(found.hits.len(), 5);
    assert!(found.hits.windows(2).all(|w| w[0].seq > w[1].seq));
    assert_eq!(found.terms, ["inbox", "2"]);

    for garbage in ["", "\"", "*(", "NEAR(", "inbox OR", "-"] {
        let result = h.core.search_activity(garbage.into(), 5).await;
        assert!(result.is_ok(), "{garbage:?}: {result:?}");
    }
    let capped = h
        .core
        .search_activity("tidy".into(), u32::MAX)
        .await
        .unwrap();
    assert_eq!(capped.hits.len(), 30);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn batches_are_at_least_one_frame_apart() {
    let frame = Duration::from_millis(40);
    let h = open_with(frame).await;
    let log = ActivityMirror::new();
    let _sub = h
        .core
        .subscribe_activity(WindowRequest::Tail { rows: 1_000 }, log.clone());
    log.deliveries.until(|| log.deliveries.count() == 1).await;

    // Many small commits in quick succession.
    for _ in 0..30 {
        h.core.seed_demo(3).await.unwrap();
    }
    log.deliveries.until(|| log.window().total == 90).await;
    let times: Vec<_> = log.batches.lock().unwrap().iter().map(|b| b.0).collect();
    assert!(times.len() < 30, "{} batches for 30 commits", times.len());
    for pair in times.windows(2) {
        assert!(pair[1] - pair[0] >= frame, "{:?}", pair[1] - pair[0]);
    }
    let (total, seqs) = read_log(&h, 1, 90);
    assert_eq!(total, 90);
    assert_eq!(log.window().seqs(), seqs);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_listener_call_after_close() {
    let h = open().await;
    for _ in 0..20 {
        let log = ActivityMirror::new();
        let sub = h
            .core
            .subscribe_activity(WindowRequest::Tail { rows: 10 }, log.clone());
        let core = h.core.clone();
        let writer = tokio::spawn(async move { core.seed_demo(200).await });
        tokio::task::yield_now().await;
        sub.close().await;
        let calls = log.deliveries.count();
        writer.await.unwrap().unwrap();
        // A write after everything above is a barrier: any update that was
        // going to happen has happened.
        h.core.seed_demo(1).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(log.deliveries.count(), calls);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_project_does_not_reset_the_log() {
    let h = open().await;
    h.core.seed_demo(10).await.unwrap();
    let log = ActivityMirror::new();
    let _sub = h
        .core
        .subscribe_activity(WindowRequest::Tail { rows: 5 }, log.clone());
    log.deliveries.until(|| log.window().total == 10).await;
    h.core.create_project("New").await.unwrap();
    h.core.seed_demo(1).await.unwrap();
    log.deliveries.until(|| log.window().total == 11).await;
    let resets = log
        .patches()
        .iter()
        .filter(|p| matches!(p, ActivityPatch::Reset { .. }))
        .count();
    assert_eq!(resets, 1);
}

/// J1: a project made on its page has its folder and instructions at once,
/// and a failed creation leaves neither a project nor a folder.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_is_created_with_its_folder_or_not_at_all() {
    use aitvaras_viewmodels::{NewProject, NewProjectFolder};
    let h = open().await;
    let mirror = ProjectsMirror::new();
    let _p = h.core.subscribe_projects(mirror.clone());
    let new = |name: &str, instructions: &str, folder| NewProject {
        name: name.into(),
        instructions: instructions.into(),
        folder,
        device: None,
    };

    let picked = tempfile::tempdir().unwrap();
    let path = picked.path().to_string_lossy().into_owned();
    let row = h
        .core
        .create_project_with(new(
            " Thesis ",
            "  Write in German.\r\nCite.  ",
            NewProjectFolder::Existing { path: path.clone() },
        ))
        .await
        .unwrap();
    assert_eq!(row.name, "Thesis");
    assert_eq!(row.folder.as_deref(), Some(path.as_str()));
    mirror.deliveries.until(|| mirror.names().len() == 2).await;
    let shown = mirror
        .rows
        .lock()
        .unwrap()
        .clone()
        .into_iter()
        .find(|r| r.id == row.id)
        .unwrap();
    assert_eq!(shown.folder.as_deref(), Some(path.as_str()));
    assert_eq!(shown.instructions, "Write in German.\nCite.");

    let gone = picked.path().join("gone").to_string_lossy().into_owned();
    for bad in [
        new("", "", NewProjectFolder::Elsewhere),
        new("A", "", NewProjectFolder::Existing { path: gone }),
        new("A", "", NewProjectFolder::Existing { path: "rel".into() }),
        new("A", "nul \0 byte", NewProjectFolder::Elsewhere),
        new("A", &"x".repeat(16_001), NewProjectFolder::Elsewhere),
    ] {
        assert!(matches!(
            h.core.create_project_with(bad).await,
            Err(CoreError::Invalid { .. })
        ));
    }
    assert_eq!(mirror.names(), ["General", "Thesis"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_is_renamed_and_general_is_not() {
    let h = open().await;
    let mirror = ProjectsMirror::new();
    let _p = h.core.subscribe_projects(mirror.clone());
    let row = h.core.create_project("Old").await.unwrap();
    h.core.rename_project(&row.id, " New ").await.unwrap();
    h.core
        .set_project_instructions(&row.id, "Be brief.")
        .await
        .unwrap();
    mirror
        .deliveries
        .until(|| {
            mirror
                .rows
                .lock()
                .unwrap()
                .iter()
                .any(|r| r.name == "New" && r.instructions == "Be brief.")
        })
        .await;
    assert!(h.core.rename_project(&row.id, "  ").await.is_err());
    let general = mirror
        .rows
        .lock()
        .unwrap()
        .clone()
        .into_iter()
        .find(|r| r.is_general)
        .unwrap();
    assert!(h.core.rename_project(&general.id, "Mine").await.is_err());
    let nobody = uuid::Uuid::from_u128(7).to_string();
    assert!(h.core.rename_project(&nobody, "Ghost").await.is_err());
    assert!(h.core.set_project_instructions(&nobody, "x").await.is_err());
    assert_eq!(mirror.names(), ["General", "New"]);
}

/// Each project has an icon that fits its name, until the user picks one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_has_an_icon_the_user_can_change() {
    let h = open().await;
    let mirror = ProjectsMirror::new();
    let _p = h.core.subscribe_projects(mirror.clone());
    let row = h.core.create_project("Garden").await.unwrap();
    assert_eq!((row.glyph.as_str(), row.glyph_chosen), ("house", false));
    let plain = h.core.create_project("Zephyr").await.unwrap();
    assert_eq!(plain.glyph, "folder");
    let shows = async |id: &str, glyph: &str, chosen: bool| {
        mirror
            .deliveries
            .until(|| {
                let rows = mirror.rows.lock().unwrap();
                rows.iter()
                    .any(|r| r.id == id && r.glyph == glyph && r.glyph_chosen == chosen)
            })
            .await;
    };
    shows(&row.id, "house", false).await;
    h.core
        .set_project_glyph(&row.id, Some("star"))
        .await
        .unwrap();
    shows(&row.id, "star", true).await;
    // The user's stays when the name says something else.
    h.core.rename_project(&row.id, "Recipes").await.unwrap();
    assert!(
        h.core
            .set_project_glyph(&row.id, Some("no-such-glyph"))
            .await
            .is_err()
    );
    let nobody = uuid::Uuid::from_u128(7_000).to_string();
    assert!(
        h.core
            .set_project_glyph(&nobody, Some("star"))
            .await
            .is_err()
    );
    shows(&row.id, "star", true).await;
    // Back to Aitvaras's pick.
    h.core.set_project_glyph(&row.id, None).await.unwrap();
    shows(&row.id, "food", false).await;
}

/// J1: the preset folder is made in this user's home, and two projects of
/// one name never share it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_project_gets_a_default_folder_of_its_own() {
    use aitvaras_viewmodels::{NewProject, NewProjectFolder};
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir(&home).unwrap();
    let mut config = aitvaras_viewmodels::CoreConfig::new(dir.path().join("core.sqlite"));
    config.home = Some(home.clone());
    config.agents = aitvaras_viewmodels::AgentSource::Disabled;
    let core = aitvaras_viewmodels::Core::open(config, aitvaras_testkit::RecordingNotifier::new())
        .await
        .unwrap();
    let new = |name: &str| NewProject {
        name: name.into(),
        instructions: String::new(),
        folder: NewProjectFolder::Default,
        device: None,
    };
    let projects = home.join("Aitvaras").join("Projects");

    // Asking for the name of the folder doesn't make it.
    let shown = core.default_project_folder("Thesis").await.unwrap();
    assert_eq!(shown, projects.join("Thesis").to_string_lossy());
    assert!(!projects.exists());

    let first = core.create_project_with(new("Thesis")).await.unwrap();
    assert_eq!(first.folder.as_deref(), Some(shown.as_str()));
    assert!(projects.join("Thesis").is_dir());
    let second = core.create_project_with(new("Thesis")).await.unwrap();
    assert_eq!(
        second.folder.as_deref(),
        Some(projects.join("Thesis 2").to_string_lossy().as_ref())
    );

    // A file is in the way: an error, and no project.
    std::fs::write(projects.join("Blocked"), "x").unwrap();
    assert!(core.create_project_with(new("Blocked")).await.is_err());
    assert!(projects.join("Blocked").is_file());
    let names = ProjectsMirror::new();
    let _p = core.subscribe_projects(names.clone());
    names.deliveries.until(|| !names.names().is_empty()).await;
    assert_eq!(names.names(), ["General", "Thesis", "Thesis"]);
}
