//! The Memory page and a chat's memory lines (D20): patches keep an app's
//! copy equal to a fresh load, the filters and actions do what the page
//! says, bogus input is refused, and a line's Undo and "Erased" follow the
//! memory.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::{Arc, Mutex};

use aitvaras_agents::{AgentEvent, ToolStatus};
use aitvaras_model::ProjectId;
use aitvaras_store::memory::{self, Access, Actor, By, NewMemory};
use aitvaras_viewmodels::{
    ChatAgent, CoreError, MemoryActorView, MemoryChangeKind, MemoryEditInput, MemoryField,
    MemoryFilter, MemoryKindFilter, MemoryLineKind, MemoryLineView, MemoryListener, MemoryPageItem,
    MemoryPageRow, MemoryPatch, MemoryScopeFilter, MemoryScopeInput, MemorySection,
    MemoryStateFilter, MemoryStateView, NewMemoryInput, TranscriptItem, WindowRequest,
};
use common::chat::{TranscriptMirror, open_chats};
use common::{Deliveries, Harness, open};
use proptest::prelude::*;

#[derive(Clone)]
struct MemoryMirror {
    rows: Arc<Mutex<Vec<MemoryPageRow>>>,
    deliveries: Deliveries,
}

impl MemoryMirror {
    fn new() -> Arc<Self> {
        Arc::new(MemoryMirror {
            rows: Arc::default(),
            deliveries: Deliveries::new(),
        })
    }

    fn rows(&self) -> Vec<MemoryPageRow> {
        self.rows.lock().unwrap().clone()
    }

    fn sections(&self) -> Vec<(MemorySection, String)> {
        self.rows()
            .into_iter()
            .map(|row| {
                let title = match row.item {
                    MemoryPageItem::Memory { memory } => memory.title,
                    MemoryPageItem::Change { change } => {
                        format!("{:?}: {}", change.kind, change.title.unwrap_or_default())
                    }
                };
                (row.section, title)
            })
            .collect()
    }
}

impl MemoryListener for MemoryMirror {
    fn on_patches(&self, patches: Vec<MemoryPatch>) {
        {
            let mut rows = self.rows.lock().unwrap();
            for patch in patches {
                match patch {
                    MemoryPatch::Reset { rows: all } => *rows = all,
                    MemoryPatch::Insert { index, row } => rows.insert(index as usize, row),
                    MemoryPatch::Remove { index } => {
                        rows.remove(index as usize);
                    }
                    MemoryPatch::Update { index, row } => rows[index as usize] = row,
                }
            }
        }
        self.deliveries.bump();
    }
}

/// A fresh subscription's first batch: the page as a new app sees it.
async fn fresh(h: &Harness, filter: MemoryFilter) -> Vec<MemoryPageRow> {
    let mirror = MemoryMirror::new();
    let _sub = h.core.subscribe_memories(filter, mirror.clone());
    mirror
        .deliveries
        .until(|| mirror.deliveries.count() >= 1)
        .await;
    mirror.rows()
}

async fn request_erase(
    core: &aitvaras_viewmodels::Core,
    id: &str,
    approve: bool,
) -> Result<bool, CoreError> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let result = core.erase_memory(id, move |card, _| {
        let _ = sender.send(card);
    });
    tokio::pin!(result);
    tokio::select! {
        result = &mut result => return result,
        card = receiver => {
            let card = card.unwrap();
            if approve {
                core.approve(&card, false).await.unwrap();
            } else {
                core.deny(&card, None).await.unwrap();
            }
        }
    }
    result.await
}

fn general() -> String {
    ProjectId::GENERAL.to_string()
}

fn input(title: &str, scope: MemoryScopeInput) -> NewMemoryInput {
    NewMemoryInput {
        title: title.into(),
        text: format!("{title}, and why it matters."),
        scope,
        always_known: false,
        sensitive: false,
    }
}

/// Saves a memory as a chat's agent would, through the store.
async fn agent_saves(h: &Harness, chat: &str, title: &str, project: ProjectId) -> uuid::Uuid {
    let new = NewMemory {
        title: title.into(),
        text: format!("{title}, as the agent learned it."),
        scope: project,
        always_known: false,
        sensitive: false,
        end_ms: None,
    };
    let by = By {
        actor: Actor::Agent {
            agent: "claude".into(),
            chat: chat.into(),
        },
        access: Some(Access {
            project,
            local: false,
        }),
    };
    h.core
        .store()
        .write(move |ctx| memory::save(ctx, &new, &by))
        .await
        .unwrap()
}

fn memory_ids(rows: &[MemoryPageRow]) -> Vec<String> {
    rows.iter()
        .filter_map(|row| match &row.item {
            MemoryPageItem::Memory { memory } => Some(memory.id.clone()),
            MemoryPageItem::Change { .. } => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_page_in_sections() {
    let h = open().await;
    let garden = h.core.create_project("Garden planner").await.unwrap();
    let mirror = MemoryMirror::new();
    let _sub = h
        .core
        .subscribe_memories(MemoryFilter::default(), mirror.clone());
    mirror
        .deliveries
        .until(|| mirror.deliveries.count() >= 1)
        .await;
    assert!(mirror.rows().is_empty());

    let mut short = input("Prefers short answers", MemoryScopeInput::General);
    short.always_known = true;
    h.core.add_memory(short).await.unwrap();
    let mut allergy = input("Is allergic to peanuts", MemoryScopeInput::General);
    allergy.sensitive = true;
    h.core.add_memory(allergy).await.unwrap();
    agent_saves(
        &h,
        "00000000-0000-0000-0000-0000000000c1",
        "Tomatoes are sown in April",
        garden.id.parse().unwrap(),
    )
    .await;
    let trip = h
        .core
        .add_memory(input("The trip starts on May 3", MemoryScopeInput::General))
        .await
        .unwrap();
    h.core.trash_memory(&trip).await.unwrap();

    let rows = fresh(&h, MemoryFilter::default()).await;
    mirror.deliveries.until(|| mirror.rows() == rows).await;
    insta::assert_json_snapshot!("memory_page", rows);
    // Recent changes, newest first; then always known; then the rest. The
    // trashed one is only in Recent changes.
    assert_eq!(
        mirror.sections(),
        [
            (
                MemorySection::RecentChanges,
                "Trashed: The trip starts on May 3".into()
            ),
            (
                MemorySection::RecentChanges,
                "Saved: The trip starts on May 3".into()
            ),
            (
                MemorySection::RecentChanges,
                "Saved: Tomatoes are sown in April".into()
            ),
            (
                MemorySection::RecentChanges,
                "Saved: Is allergic to peanuts".into()
            ),
            (
                MemorySection::RecentChanges,
                "Saved: Prefers short answers".into()
            ),
            (MemorySection::AlwaysKnown, "Prefers short answers".into()),
            (MemorySection::Memories, "Tomatoes are sown in April".into()),
            (MemorySection::Memories, "Is allergic to peanuts".into()),
        ]
    );
    // Only the latest change of each memory can be undone.
    let undoable: Vec<bool> = rows
        .iter()
        .filter_map(|row| match &row.item {
            MemoryPageItem::Change { change } => Some(change.can_undo),
            MemoryPageItem::Memory { .. } => None,
        })
        .collect();
    assert_eq!(undoable, [true, false, true, true, true]);
    let tomatoes = rows
        .iter()
        .find_map(|row| match &row.item {
            MemoryPageItem::Memory { memory } if memory.title.starts_with("Tomatoes") => {
                Some(memory.clone())
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(tomatoes.project_name.as_deref(), Some("Garden planner"));
    assert!(matches!(
        tomatoes.source,
        MemoryActorView::Agent { ref agent, chat_title: None, .. } if agent == "claude"
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn filters_and_search() {
    let h = open().await;
    let garden = h.core.create_project("Garden planner").await.unwrap();
    let in_garden = || MemoryScopeInput::Project {
        project_id: garden.id.clone(),
    };
    let mut known = input("Prefers short answers", MemoryScopeInput::General);
    known.always_known = true;
    h.core.add_memory(known).await.unwrap();
    let mut seeds = input("Seeds come from the market", in_garden());
    seeds.sensitive = true;
    h.core.add_memory(seeds).await.unwrap();
    h.core
        .add_memory(input("Tomatoes are sown in April", in_garden()))
        .await
        .unwrap();
    let old = h
        .core
        .add_memory(input("The old greenhouse leaks", in_garden()))
        .await
        .unwrap();
    h.core.trash_memory(&old).await.unwrap();

    let titles = |rows: Vec<MemoryPageRow>| -> Vec<String> {
        rows.into_iter()
            .filter_map(|row| match row.item {
                MemoryPageItem::Memory { memory } => Some(memory.title),
                MemoryPageItem::Change { .. } => None,
            })
            .collect()
    };
    let filter = |scope, state, kind, search: &str| MemoryFilter {
        scope,
        state,
        kind,
        search: search.into(),
    };
    let project = || MemoryScopeFilter::Project {
        project_id: garden.id.clone(),
    };
    use MemoryKindFilter as K;
    use MemoryStateFilter as S;

    assert_eq!(
        titles(fresh(&h, filter(MemoryScopeFilter::General, S::InUse, K::All, "")).await),
        ["Prefers short answers"]
    );
    assert_eq!(
        titles(fresh(&h, filter(project(), S::InUse, K::All, "")).await),
        ["Tomatoes are sown in April", "Seeds come from the market"]
    );
    assert_eq!(
        titles(
            fresh(
                &h,
                filter(MemoryScopeFilter::All, S::InUse, K::LocalModelsOnly, "")
            )
            .await
        ),
        ["Seeds come from the market"]
    );
    assert_eq!(
        titles(
            fresh(
                &h,
                filter(MemoryScopeFilter::All, S::InUse, K::AlwaysKnown, "")
            )
            .await
        ),
        ["Prefers short answers"]
    );
    let trash = fresh(&h, filter(project(), S::Trash, K::All, "")).await;
    assert!(
        trash.iter().all(|row| row.section == MemorySection::Trash),
        "{trash:?}"
    );
    let MemoryPageItem::Memory { memory } = &trash[0].item else {
        panic!("{trash:?}");
    };
    // Erased on every device 30 days after it was trashed.
    assert!(matches!(
        memory.state,
        MemoryStateView::Trashed { erase_at_ms } if erase_at_ms == memory.changed_ms + 30 * 86_400_000
    ));
    // Searching hides Recent changes and finds by keyword, also sensitive
    // memories: this is the user's own page.
    let found = fresh(&h, filter(MemoryScopeFilter::All, S::InUse, K::All, "seed")).await;
    assert_eq!(titles(found.clone()), ["Seeds come from the market"]);
    assert!(
        found
            .iter()
            .all(|row| row.section != MemorySection::RecentChanges)
    );
    assert!(
        fresh(
            &h,
            filter(MemoryScopeFilter::All, S::InUse, K::All, "zebra")
        )
        .await
        .is_empty()
    );
    // A malformed project shows nothing rather than everything.
    let bogus = MemoryScopeFilter::Project {
        project_id: "nope".into(),
    };
    assert!(titles(fresh(&h, filter(bogus, S::InUse, K::All, "")).await).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn changing_the_filter_patches_the_rows() {
    let h = open().await;
    let kept = h
        .core
        .add_memory(input("Prefers short answers", MemoryScopeInput::General))
        .await
        .unwrap();
    let trashed = h
        .core
        .add_memory(input("The trip starts on May 3", MemoryScopeInput::General))
        .await
        .unwrap();
    h.core.trash_memory(&trashed).await.unwrap();
    let mirror = MemoryMirror::new();
    let sub = h
        .core
        .subscribe_memories(MemoryFilter::default(), mirror.clone());
    mirror
        .deliveries
        .until(|| memory_ids(&mirror.rows()) == [kept.clone()])
        .await;
    let trash = MemoryFilter {
        state: MemoryStateFilter::Trash,
        ..MemoryFilter::default()
    };
    sub.set_filter(trash.clone());
    mirror
        .deliveries
        .until(|| memory_ids(&mirror.rows()) == [trashed.clone()])
        .await;
    assert_eq!(mirror.rows(), fresh(&h, trash).await);
    sub.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn actions_change_the_page_and_bogus_input_is_refused() {
    let h = open().await;
    let garden = h.core.create_project("Garden planner").await.unwrap();
    let id = h
        .core
        .add_memory(input(
            "Tomatoes are sown in April",
            MemoryScopeInput::General,
        ))
        .await
        .unwrap();

    // Edit: only what is set changes, and the history says so.
    h.core
        .edit_memory(
            &id,
            MemoryEditInput {
                text: Some("In the first week of April.".into()),
                scope: Some(MemoryScopeInput::Project {
                    project_id: garden.id.clone(),
                }),
                sensitive: Some(true),
                ..MemoryEditInput::default()
            },
        )
        .await
        .unwrap();
    let history = h.core.memory_history(&id).await.unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].kind, MemoryChangeKind::Changed);
    assert_eq!(
        history[0].fields,
        [
            MemoryField::Text,
            MemoryField::Scope,
            MemoryField::Sensitive
        ]
    );
    assert_eq!(
        history[0].text_before.as_deref(),
        Some("Tomatoes are sown in April, and why it matters.")
    );
    assert_eq!(history[0].by, MemoryActorView::You);
    assert!(history[0].can_undo && !history[1].can_undo);
    assert_eq!(history[1].kind, MemoryChangeKind::Saved);
    assert!(history[1].fields.is_empty());
    // The user lifts the sensitive flag; an agent never can.
    h.core
        .edit_memory(
            &id,
            MemoryEditInput {
                sensitive: Some(false),
                ..MemoryEditInput::default()
            },
        )
        .await
        .unwrap();

    // Undo only the latest change.
    let stale = history[0].id.clone();
    assert!(matches!(
        h.core.undo_memory_change(&id, &stale).await,
        Err(CoreError::Invalid { .. })
    ));
    let latest = h.core.memory_history(&id).await.unwrap()[0].id.clone();
    h.core.undo_memory_change(&id, &latest).await.unwrap();

    // Trash, restore, erase.
    h.core.trash_memory(&id).await.unwrap();
    h.core.restore_memory(&id).await.unwrap();
    assert_eq!(
        memory_ids(&fresh(&h, MemoryFilter::default()).await),
        std::slice::from_ref(&id)
    );
    h.core.trash_memory(&id).await.unwrap();
    assert!(!request_erase(&h.core, &id, false).await.unwrap());
    assert!(!h.core.memory_history(&id).await.unwrap().is_empty());
    assert!(request_erase(&h.core, &id, true).await.unwrap());
    let activity = h
        .core
        .store()
        .read(|conn| aitvaras_store::activity::range(conn, 1, 100))
        .unwrap();
    let erase = activity.last().unwrap();
    assert_eq!(erase.tool, "memory.erase");
    assert_eq!(erase.risk, aitvaras_model::Risk::Confirmable);
    assert_eq!(erase.provenance.trigger, aitvaras_model::Trigger::User);
    assert_eq!(erase.provenance.input.as_deref(), Some(id.as_str()));
    assert!(matches!(
        erase.outcome,
        aitvaras_model::Outcome::Succeeded {
            decided_by: aitvaras_model::DecidedBy::User { .. }
        }
    ));
    assert!(!serde_json::to_string(&activity).unwrap().contains("April"));
    for state in [
        MemoryStateFilter::InUse,
        MemoryStateFilter::Archived,
        MemoryStateFilter::Trash,
    ] {
        let filter = MemoryFilter {
            state,
            ..MemoryFilter::default()
        };
        let rows = fresh(&h, filter).await;
        // Its text is gone from every row, Recent changes included.
        let json = serde_json::to_string(&rows).unwrap();
        assert!(!json.contains("April"), "{json}");
    }
    assert!(h.core.memory_history(&id).await.unwrap().is_empty());

    // Bogus input.
    for bogus in ["nope", "00000000-0000-0000-0000-000000000000"] {
        assert!(matches!(
            h.core.trash_memory(bogus).await,
            Err(CoreError::NotFound { .. })
        ));
        assert!(matches!(
            h.core.restore_memory(bogus).await,
            Err(CoreError::NotFound { .. })
        ));
        assert!(matches!(
            request_erase(&h.core, bogus, true).await,
            Err(CoreError::NotFound { .. })
        ));
        assert!(matches!(
            h.core.edit_memory(bogus, MemoryEditInput::default()).await,
            Err(CoreError::NotFound { .. })
        ));
        assert!(matches!(
            h.core.undo_memory_change(bogus, bogus).await,
            Err(CoreError::NotFound { .. })
        ));
        assert!(matches!(
            h.core.memories_in_project(bogus).await,
            Err(CoreError::NotFound { .. }) | Ok(0)
        ));
    }
    assert!(matches!(
        h.core
            .add_memory(input("", MemoryScopeInput::General))
            .await,
        Err(CoreError::Invalid { .. })
    ));
    let mut long = input("Long", MemoryScopeInput::General);
    long.text = "x".repeat(memory::MAX_TEXT + 1);
    assert!(matches!(
        h.core.add_memory(long).await,
        Err(CoreError::Invalid { .. })
    ));
    let nowhere = MemoryScopeInput::Project {
        project_id: uuid::Uuid::from_u128(99).to_string(),
    };
    assert!(matches!(
        h.core.add_memory(input("Nowhere", nowhere)).await,
        Err(CoreError::NotFound { .. })
    ));
    // The always-known list has a limit, for the user too.
    let mut big = input("Big", MemoryScopeInput::General);
    big.always_known = true;
    big.text = "y".repeat(memory::MAX_TEXT);
    for _ in 0..3 {
        h.core.add_memory(big.clone()).await.unwrap();
    }
    assert!(matches!(
        h.core.add_memory(big).await,
        Err(CoreError::Invalid { .. })
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_project_counts_its_memories_first() {
    let h = open().await;
    let garden = h.core.create_project("Garden planner").await.unwrap();
    let in_garden = || MemoryScopeInput::Project {
        project_id: garden.id.clone(),
    };
    for title in ["One", "Two", "Three"] {
        h.core.add_memory(input(title, in_garden())).await.unwrap();
    }
    let trashed = h.core.add_memory(input("Gone", in_garden())).await.unwrap();
    h.core.trash_memory(&trashed).await.unwrap();
    h.core
        .add_memory(input("General", MemoryScopeInput::General))
        .await
        .unwrap();
    // Trashed ones are already going.
    assert_eq!(h.core.memories_in_project(&garden.id).await.unwrap(), 3);
    assert_eq!(h.core.memories_in_project(&general()).await.unwrap(), 1);
    let project = garden.id.parse().unwrap();
    h.core
        .store()
        .write(move |ctx| ctx.delete_project(project))
        .await
        .unwrap();
    assert_eq!(h.core.memories_in_project(&garden.id).await.unwrap(), 0);
    let trash = fresh(
        &h,
        MemoryFilter {
            state: MemoryStateFilter::Trash,
            ..MemoryFilter::default()
        },
    )
    .await;
    assert_eq!(memory_ids(&trash).len(), 4);
}

/// The memory line of the transcript row at `seq`, once it has one.
async fn line_at(
    mirror: &TranscriptMirror,
    seq: u64,
    done: impl Fn(&MemoryLineView) -> bool,
) -> MemoryLineView {
    let find = || {
        mirror.window().rows.iter().find_map(|row| match &row.item {
            TranscriptItem::Tool {
                memory: Some(line), ..
            } if row.seq == seq && done(line) => Some(line.clone()),
            _ => None,
        })
    };
    mirror.deliveries.until(|| find().is_some()).await;
    find().unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_shows_its_memory_calls_as_lines_with_undo() {
    let c = open_chats().await;
    let core = &c.h.core;
    let chat = core
        .start_chat(&general(), ChatAgent::ClaudeCode, "Remember this")
        .await
        .unwrap();
    let agent = c.launcher.latest().await;
    let mirror = TranscriptMirror::new();
    let _sub = core
        .subscribe_transcript(&chat, WindowRequest::Tail { rows: 50 }, mirror.clone())
        .unwrap();
    mirror
        .deliveries
        .until(|| mirror.deliveries.count() >= 1)
        .await;

    // The agent saves one memory, and another chat saves a second.
    let saved = agent_saves(&c.h, &chat, "Prefers short answers", ProjectId::GENERAL).await;
    let other = agent_saves(
        &c.h,
        "00000000-0000-0000-0000-0000000000c2",
        "Tests run with npm test",
        ProjectId::GENERAL,
    )
    .await;
    let call = |id: &str, name: &str, output: serde_json::Value| {
        agent.emit(AgentEvent::ToolStarted {
            call: id.into(),
            name: name.into(),
            input: serde_json::json!({"title": "secret words", "text": "never kept"}),
        });
        // As the CLI reports the gateway's answer: its text.
        agent.emit(AgentEvent::ToolFinished {
            call: id.into(),
            status: ToolStatus::Succeeded,
            output: serde_json::Value::String(output.to_string()),
        });
    };
    call(
        "c1",
        "mcp__aitvaras__aitvaras_memory_save",
        serde_json::json!({ "saved": saved }),
    );
    call(
        "c2",
        "mcp__aitvaras__aitvaras_memory_find",
        serde_json::json!({ "memories": [
            {"id": saved, "text": "Build ID 00000000-0000-0000-0000-000000000123"},
            {"id": other}
        ] }),
    );
    // Says it saved one it didn't: no Undo for another chat's change.
    call(
        "c3",
        "mcp__aitvaras__aitvaras_memory_save",
        serde_json::json!({ "saved": other }),
    );
    agent.emit(AgentEvent::ToolStarted {
        call: "c4".into(),
        name: "mcp__aitvaras__aitvaras_memory_trash".into(),
        input: serde_json::json!({ "id": saved }),
    });
    agent.emit(AgentEvent::ToolFinished {
        call: "c4".into(),
        status: ToolStatus::Failed,
        output: serde_json::json!("memory not found"),
    });

    let line = line_at(&mirror, 2, |_| true).await;
    assert_eq!(line.kind, MemoryLineKind::Saved);
    assert_eq!(
        line.memories[0].title.as_deref(),
        Some("Prefers short answers")
    );
    assert!(!line.undone);
    let undo = line
        .undo
        .clone()
        .expect("Undo while it is the latest change");
    assert_eq!(undo.memory_id, saved.to_string());

    let found = line_at(&mirror, 3, |_| true).await;
    assert_eq!(found.kind, MemoryLineKind::Found);
    let titles: Vec<_> = found
        .memories
        .iter()
        .map(|memory| memory.title.clone().unwrap())
        .collect();
    assert_eq!(titles, ["Prefers short answers", "Tests run with npm test"]);
    assert!(found.undo.is_none());

    let foreign = line_at(&mirror, 4, |_| true).await;
    assert!(foreign.undo.is_none(), "{foreign:?}");

    // A failed call stays a tool row.
    mirror
        .deliveries
        .until(|| {
            mirror.window().rows.iter().any(|row| {
                row.seq == 5
                    && matches!(
                        &row.item,
                        TranscriptItem::Tool {
                            memory: None,
                            state: aitvaras_viewmodels::ToolRowState::Failed,
                            ..
                        }
                    )
            })
        })
        .await;

    // Undo from the line: the save goes to the trash, the line says so.
    core.undo_memory_change(&undo.memory_id, &undo.change_id)
        .await
        .unwrap();
    let line = line_at(&mirror, 2, |line| line.undone).await;
    assert!(line.undo.is_none());

    // Erased: the line no longer has the title, and no row has the text.
    assert!(request_erase(core, &saved.to_string(), true).await.unwrap());
    let line = line_at(&mirror, 2, |line| line.memories[0].title.is_none()).await;
    assert_eq!(line.kind, MemoryLineKind::Saved);
    let found = line_at(&mirror, 3, |line| line.memories[0].title.is_none()).await;
    assert_eq!(
        found.memories[1].title.as_deref(),
        Some("Tests run with npm test")
    );
    let json = serde_json::to_string(&mirror.window().rows).unwrap();
    assert!(
        !json.contains("Prefers short answers") && !json.contains("secret words"),
        "{json}"
    );
    core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_update_points_to_its_own_change_even_with_a_shared_clock_tick() {
    let c = open_chats().await;
    let core = &c.h.core;
    let chat = core
        .start_chat(&general(), ChatAgent::ClaudeCode, "Update this memory")
        .await
        .unwrap();
    let agent = c.launcher.latest().await;
    let mirror = TranscriptMirror::new();
    let _sub = core
        .subscribe_transcript(&chat, WindowRequest::Tail { rows: 20 }, mirror.clone())
        .unwrap();
    let id = agent_saves(&c.h, &chat, "Original", ProjectId::GENERAL).await;
    let by = By {
        actor: Actor::Agent {
            agent: "claude".into(),
            chat: chat.clone(),
        },
        access: Some(Access {
            project: ProjectId::GENERAL,
            local: false,
        }),
    };
    let mut changes = Vec::new();
    for (index, title) in ["First", "Second", "Second"].into_iter().enumerate() {
        let by = by.clone();
        let change =
            c.h.core
                .store()
                .write(move |ctx| {
                    let edit = memory::Edit {
                        title: Some(title.into()),
                        ..Default::default()
                    };
                    memory::edit_with_change(ctx, id, &edit, &by)
                })
                .await
                .unwrap();
        changes.push(change.map(|id| id.to_string()));
        let call = format!("update{index}");
        agent.emit(AgentEvent::ToolStarted {
            call: call.clone(),
            name: "mcp__aitvaras__aitvaras_memory_update".into(),
            input: serde_json::json!({ "id": id, "title": title }),
        });
        agent.emit(AgentEvent::ToolFinished {
            call,
            status: ToolStatus::Succeeded,
            output: serde_json::Value::String(
                serde_json::json!({ "changed": id, "change": change }).to_string(),
            ),
        });
        let line = line_at(&mirror, index as u64 + 2, |_| true).await;
        assert_eq!(line.undo.map(|undo| undo.change_id), changes[index]);
    }
    assert!(changes[0].is_some() && changes[1].is_some() && changes[2].is_none());
    let first = line_at(&mirror, 2, |_| true).await;
    assert!(first.undo.is_none());
    core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn confirming_erase_after_a_restore_keeps_the_memory() {
    for trash_again in [false, true] {
        let h = open().await;
        let id = h
            .core
            .add_memory(input("Keep this", MemoryScopeInput::General))
            .await
            .unwrap();
        h.core.trash_memory(&id).await.unwrap();
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let erase = h.core.erase_memory(&id, move |card, _| {
            let _ = sender.send(card);
        });
        tokio::pin!(erase);
        tokio::select! {
            result = &mut erase => panic!("erase completed before approval: {result:?}"),
            card = receiver => {
                h.core.restore_memory(&id).await.unwrap();
                if trash_again {
                    h.core.trash_memory(&id).await.unwrap();
                }
                h.core.approve(&card.unwrap(), false).await.unwrap();
            }
        }
        assert!(matches!(erase.await, Err(CoreError::Invalid { .. })));
        assert!(!h.core.memory_history(&id).await.unwrap().is_empty());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn confirming_erase_refuses_a_synced_edit_before_its_history_arrives() {
    use aitvaras_store::ops::EntityKind;
    use aitvaras_store::replication::{ops_missing, version_vector};
    let owner = open().await;
    let peer_dir = tempfile::tempdir().unwrap();
    let clock = aitvaras_testkit::ManualClock::new();
    let peer_store = aitvaras_store::Store::open(aitvaras_store::StoreConfig {
        path: peer_dir.path().join("core.sqlite"),
        clock: clock.clone(),
        ids: aitvaras_testkit::SequentialIds::with_prefix(2),
        readers: 2,
    })
    .unwrap();
    let memory = owner
        .core
        .add_memory(input("Original", MemoryScopeInput::General))
        .await
        .unwrap();
    let id: uuid::Uuid = memory.parse().unwrap();
    let owner_store = owner.core.store();
    assert_ne!(peer_store.device_hex(), owner_store.device_hex());
    let original_ops = owner_store
        .read(|conn| ops_missing(conn, &Default::default(), 100).map(|(ops, _)| ops))
        .unwrap();
    peer_store
        .write(move |ctx| ctx.merge_remote(&original_ops))
        .await
        .unwrap();
    owner.core.trash_memory(&memory).await.unwrap();
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let erase = owner.core.erase_memory(&memory, move |card, _| {
        let _ = sender.send(card);
    });
    tokio::pin!(erase);
    tokio::select! {
        result = &mut erase => panic!("erase completed before approval: {result:?}"),
        card = receiver => {
            clock.advance_ms(1);
            peer_store.write(move |ctx| memory::edit(ctx, id, &memory::Edit {
                text: Some("A newer peer edit".into()), ..Default::default()
            }, &By::user())).await.unwrap();
            let known = owner_store.read(version_vector).unwrap();
            let content = peer_store.read(|conn| {
                let (ops, _) = ops_missing(conn, &known, 100)?;
                Ok(ops.into_iter().find(|op| op.kind == EntityKind::Memory && op.field == "content"))
            }).unwrap().unwrap();
            owner_store.write(move |ctx| ctx.merge_remote(&[content])).await.unwrap();
            assert_eq!(owner_store.read(|conn| memory::get(conn, id)).unwrap().unwrap().text, "A newer peer edit");
            owner.core.approve(&card.unwrap(), false).await.unwrap();
        }
    }
    assert!(matches!(erase.await, Err(CoreError::Invalid { .. })));
    assert!(
        owner_store
            .read(|conn| memory::get(conn, id))
            .unwrap()
            .is_some()
    );
}

#[derive(Clone, Debug)]
enum Step {
    Add(u8, bool, bool),
    Edit(u8),
    Trash(u8),
    Restore(u8),
    Erase(u8),
    UndoLatest(u8),
    Filter(u8),
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        3 => (0u8..4, any::<bool>(), any::<bool>()).prop_map(|(n, k, s)| Step::Add(n, k, s)),
        2 => (0u8..4).prop_map(Step::Edit),
        2 => (0u8..4).prop_map(Step::Trash),
        1 => (0u8..4).prop_map(Step::Restore),
        1 => (0u8..4).prop_map(Step::Erase),
        2 => (0u8..4).prop_map(Step::UndoLatest),
        2 => (0u8..6).prop_map(Step::Filter),
    ]
}

fn filter_for(n: u8, project: &str) -> MemoryFilter {
    let mut filter = MemoryFilter::default();
    match n {
        1 => filter.state = MemoryStateFilter::Trash,
        2 => filter.kind = MemoryKindFilter::AlwaysKnown,
        3 => {
            filter.scope = MemoryScopeFilter::Project {
                project_id: project.into(),
            }
        }
        4 => filter.search = "memory".into(),
        5 => filter.state = MemoryStateFilter::Archived,
        _ => {}
    }
    filter
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 16, ..ProptestConfig::default() })]

    #[test]
    fn the_mirror_equals_a_fresh_load(steps in prop::collection::vec(step(), 1..14)) {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            let h = open().await;
            let project = h.core.create_project("A").await.unwrap().id;
            let mirror = MemoryMirror::new();
            let sub = h.core.subscribe_memories(MemoryFilter::default(), mirror.clone());
            mirror.deliveries.until(|| mirror.deliveries.count() >= 1).await;
            let mut filter = MemoryFilter::default();
            let mut ids: Vec<Option<String>> = vec![None; 4];
            for step in steps {
                let id = |n: u8| ids[n as usize].clone().unwrap_or_else(|| "nope".into());
                match step {
                    Step::Add(n, known, in_project) => {
                        let scope = if in_project {
                            MemoryScopeInput::Project { project_id: project.clone() }
                        } else {
                            MemoryScopeInput::General
                        };
                        let mut new = input(&format!("Memory {n}"), scope);
                        new.always_known = known;
                        if let Ok(id) = h.core.add_memory(new).await {
                            ids[n as usize] = Some(id);
                        }
                    }
                    Step::Edit(n) => {
                        let edit = MemoryEditInput {
                            text: Some(format!("Changed {n}")),
                            always_known: Some(n % 2 == 0),
                            ..MemoryEditInput::default()
                        };
                        let _ = h.core.edit_memory(&id(n), edit).await;
                    }
                    Step::Trash(n) => { let _ = h.core.trash_memory(&id(n)).await; }
                    Step::Restore(n) => { let _ = h.core.restore_memory(&id(n)).await; }
                    Step::Erase(n) => { let _ = request_erase(&h.core, &id(n), true).await; }
                    Step::UndoLatest(n) => {
                        if let Some(latest) = h.core.memory_history(&id(n)).await.ok()
                            .and_then(|history| history.first().cloned())
                        {
                            let _ = h.core.undo_memory_change(&id(n), &latest.id).await;
                        }
                    }
                    Step::Filter(n) => {
                        filter = filter_for(n, &project);
                        sub.set_filter(filter.clone());
                    }
                }
            }
            let expected = fresh(&h, filter.clone()).await;
            mirror.deliveries.until(|| mirror.rows() == expected).await;
            sub.close().await;
        });
    }
}
