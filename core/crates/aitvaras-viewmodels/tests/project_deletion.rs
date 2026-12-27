#![allow(clippy::unwrap_used)]

mod common;

use aitvaras_model::{ChatId, ProjectId, Risk, Trigger};
use aitvaras_store::{activity, chats, memory, ops};
use aitvaras_viewmodels::{
    ChatAgent, ChatMode, CoreError, DraftChoice, DraftDevice, DraftPick, DraftPlace,
    MemoryScopeInput, NewMemoryInput,
};

use common::open;

fn memory(title: &str, scope: MemoryScopeInput) -> NewMemoryInput {
    NewMemoryInput {
        title: title.into(),
        text: "A private fact".into(),
        scope,
        always_known: false,
        sensitive: true,
    }
}

#[tokio::test]
async fn project_deletion_lists_affected_memories_and_asks_once() {
    let h = open().await;
    let project = h.core.create_project("Garden").await.unwrap();
    let scope = MemoryScopeInput::Project {
        project_id: project.id.clone(),
    };
    let active = h
        .core
        .add_memory(memory("Keep the seed list", scope.clone()))
        .await
        .unwrap();
    let trash = h.core.add_memory(memory("Old notes", scope)).await.unwrap();
    let general = h
        .core
        .add_memory(memory("General notes", MemoryScopeInput::General))
        .await
        .unwrap();
    h.core.trash_memory(&trash).await.unwrap();

    let body = h.dir.path().join("project-file.txt");
    std::fs::write(&body, "An untouched file.").unwrap();
    let folder = h.dir.path().to_str().unwrap();
    h.core
        .set_project_folder(&project.id, Some(folder.to_owned()))
        .await
        .unwrap();

    // A message for a new chat there, not sent yet, and what it should run on.
    let pick = DraftPick {
        device: Some(DraftDevice::Paired { id: "a1".into() }),
        choice: Some(DraftChoice {
            agent: ChatAgent::Pi,
            account: None,
            model: "server/model".into(),
            effort: String::new(),
            made_for: DraftDevice::ThisDevice,
        }),
        mode: Some(ChatMode::Ask),
    };
    let place = DraftPlace::NewChat {
        project: Some(project.id.clone()),
    };
    let file = h
        .core
        .stage_attachment_data("seeds.txt", b"seeds".to_vec())
        .await
        .unwrap();
    let staged = std::path::PathBuf::from(file.path.unwrap());
    h.core
        .save_draft(
            place.clone(),
            "Order seeds".into(),
            vec![file.id],
            Some(pick.clone()),
        )
        .await
        .unwrap();

    for approve in [false, true] {
        let draft = &h.core.drafts().await.unwrap()[0];
        assert_eq!((&draft.place, &draft.pick), (&place, &Some(pick.clone())));
        assert!(staged.exists());
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let deletion = h
            .core
            .delete_project(&project.id, move |card, name, count| {
                let _ = sender.send((card, name, count));
            });
        tokio::pin!(deletion);
        let (card, name, count) = tokio::select! {
            result = &mut deletion => panic!("delete completed before approval: {result:?}"),
            card = receiver => card.unwrap(),
        };
        assert_eq!((name.as_str(), count), ("Garden", 1));
        assert_eq!(h.core.memories_in_project(&project.id).await.unwrap(), 1);
        if approve {
            assert!(h.core.approve(&card, true).await.is_err());
            h.core.approve(&card, false).await.unwrap();
        } else {
            h.core.deny(&card, None).await.unwrap();
        }
        assert_eq!(deletion.await.unwrap(), approve);
    }

    assert!(h.core.drafts().await.unwrap().is_empty());
    assert!(!staged.exists());
    // A save that was on its way leaves nothing either.
    let late = h
        .core
        .stage_attachment_data("late.txt", b"late".to_vec())
        .await
        .unwrap();
    h.core
        .save_draft(place, "Order seeds".into(), vec![late.id], None)
        .await
        .unwrap();
    assert!(h.core.drafts().await.unwrap().is_empty());
    assert!(!std::path::Path::new(&late.path.unwrap()).exists());

    let store = h.core.store();
    let id = project.id.parse().unwrap();
    assert!(
        store
            .read(|conn| ops::get_project(conn, id))
            .unwrap()
            .is_none()
    );
    for id in [active, trash] {
        let id = id.parse().unwrap();
        let kept = store.read(|conn| memory::get(conn, id)).unwrap().unwrap();
        assert!(matches!(kept.state, memory::State::Trashed { .. }));
    }
    let id = general.parse().unwrap();
    assert_eq!(
        store
            .read(|conn| memory::get(conn, id))
            .unwrap()
            .unwrap()
            .state,
        memory::State::Active
    );
    let entry = store
        .read(|conn| activity::range(conn, 1, 100))
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(entry.tool, "project.delete");
    assert_eq!(entry.risk, Risk::Confirmable);
    assert_eq!(entry.provenance.trigger, Trigger::User);
    assert!(entry.summary.contains("1 memory"));
    assert!(
        !serde_json::to_string(&entry)
            .unwrap()
            .contains("A private fact")
    );
    assert_eq!(std::fs::read_to_string(body).unwrap(), "An untouched file.");
}

#[tokio::test]
async fn undo_keeps_an_archived_memory_after_its_project_is_deleted() {
    let h = open().await;
    let project = h.core.create_project("Garden").await.unwrap();
    let scope = MemoryScopeInput::Project {
        project_id: project.id.clone(),
    };
    let id = h.core.add_memory(memory("Old notes", scope)).await.unwrap();
    let key = id.parse().unwrap();
    let store = h.core.store();
    store
        .write(move |ctx| {
            ctx.local_op(
                ops::EntityKind::Memory,
                key,
                "state",
                serde_json::to_value(memory::State::Archived)?,
            )
        })
        .await
        .unwrap();

    let (sender, receiver) = tokio::sync::oneshot::channel();
    let deletion = h.core.delete_project(&project.id, move |card, _, count| {
        let _ = sender.send((card, count));
    });
    tokio::pin!(deletion);
    let (card, count) = tokio::select! {
        result = &mut deletion => panic!("delete completed before approval: {result:?}"),
        card = receiver => card.unwrap(),
    };
    assert_eq!(count, 1);
    h.core.approve(&card, false).await.unwrap();
    assert!(deletion.await.unwrap());
    let trash = store.read(|conn| memory::get(conn, key)).unwrap().unwrap();
    assert!(matches!(trash.state, memory::State::Trashed { .. }));

    h.core
        .undo_memory_change(&id, &trash.last_change.to_string())
        .await
        .unwrap();
    store.write(memory::cleanup).await.unwrap();
    let restored = store.read(|conn| memory::get(conn, key)).unwrap().unwrap();
    assert_eq!(restored.state, memory::State::Archived);
    assert_eq!(restored.scope, ProjectId::GENERAL);
}

#[tokio::test]
async fn project_deletion_refuses_a_replaced_memory_even_when_the_count_matches() {
    let h = open().await;
    let project = h.core.create_project("Garden").await.unwrap();
    let scope = MemoryScopeInput::Project {
        project_id: project.id.clone(),
    };
    let active = h
        .core
        .add_memory(memory("First fact", scope.clone()))
        .await
        .unwrap();
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let deletion = h.core.delete_project(&project.id, move |card, _, count| {
        let _ = sender.send((card, count));
    });
    tokio::pin!(deletion);
    let (card, count) = tokio::select! {
        result = &mut deletion => panic!("delete completed before approval: {result:?}"),
        card = receiver => card.unwrap(),
    };
    assert_eq!(count, 1);
    h.core.trash_memory(&active).await.unwrap();
    h.core.add_memory(memory("New fact", scope)).await.unwrap();
    h.core.approve(&card, false).await.unwrap();
    assert!(matches!(deletion.await, Err(CoreError::Invalid { .. })));
    assert_eq!(h.core.memories_in_project(&project.id).await.unwrap(), 1);
}

#[tokio::test]
async fn project_deletion_refuses_general_and_a_project_with_a_new_chat() {
    let h = open().await;
    assert!(matches!(
        h.core
            .delete_project(&ProjectId::GENERAL.to_string(), |_, _, _| panic!(
                "unavailable"
            ))
            .await,
        Err(CoreError::Invalid { .. })
    ));
    assert!(matches!(
        h.core
            .delete_project("bad id", |_, _, _| panic!("unavailable"))
            .await,
        Err(CoreError::NotFound { .. })
    ));

    let project = h.core.create_project("Garden").await.unwrap();
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let deletion = h.core.delete_project(&project.id, move |card, _, _| {
        let _ = sender.send(card);
    });
    tokio::pin!(deletion);
    let card = tokio::select! {
        result = &mut deletion => panic!("delete completed before approval: {result:?}"),
        card = receiver => card.unwrap(),
    };
    let project_id = project.id.parse().unwrap();
    let store = h.core.store();
    let chat_id = ChatId::new(store.ids().as_ref());
    store
        .write(move |ctx| {
            chats::create(
                ctx,
                &chats::NewChat::by_user(chat_id, project_id, "claude", "Garden chat"),
            )
        })
        .await
        .unwrap();
    h.core.approve(&card, false).await.unwrap();
    assert!(matches!(deletion.await, Err(CoreError::Invalid { .. })));
    assert!(
        store
            .read(|conn| ops::get_project(conn, project_id))
            .unwrap()
            .is_some()
    );
    assert!(
        store
            .read(|conn| chats::get(conn, chat_id))
            .unwrap()
            .is_some()
    );
    assert!(matches!(
        h.core
            .delete_project(&project.id, |_, _, _| panic!("existing chats"))
            .await,
        Err(CoreError::Invalid { .. })
    ));
}

#[tokio::test]
async fn a_chat_discovered_after_project_deletion_keeps_history_but_cannot_send() {
    let h = open().await;
    let project = h.core.create_project("Garden").await.unwrap();
    let project = project.id.parse().unwrap();
    let store = h.core.store();
    let chat = ChatId::new(store.ids().as_ref());
    store
        .write(move |ctx| {
            // The chat existed only on an offline device at the time its
            // project was deleted. Its history can still arrive later.
            ctx.delete_project(project)?;
            chats::create(
                ctx,
                &chats::NewChat::by_user(chat, project, "claude", "Garden chat"),
            )?;
            chats::write_rows(
                ctx,
                chat,
                &[(
                    1,
                    serde_json::json!({"row": "marker", "notice": "A kept row"}).to_string(),
                )],
            )
        })
        .await
        .unwrap();

    assert!(matches!(
        h.core.send_message(&chat.to_string(), "Another turn").await,
        Err(CoreError::NotFound { .. })
    ));
    let record = store.read(|conn| chats::get(conn, chat)).unwrap().unwrap();
    assert_eq!(record.rows, 1);
    assert_eq!(record.status, chats::ChatStatus::Idle);
}
