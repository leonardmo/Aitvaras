//! Messages not sent yet (chat.md, "Drafts").

#![allow(clippy::unwrap_used)]

mod common;

use aitvaras_model::{ChatId, ProjectId};
use aitvaras_store::drafts::{self, Draft, Place};

fn draft(place: Place, text: &str) -> Draft {
    Draft {
        place,
        text: text.into(),
        attachments: Vec::new(),
    }
}

#[test]
fn one_draft_per_chat_and_per_project_and_an_empty_one_is_gone() {
    let dir = tempfile::tempdir().unwrap();
    let peer = common::open(dir.path(), 1);
    // A chat on another device is unknown here and has its draft all the same.
    let chat = Place::Chat(ChatId::new(peer.ids.as_ref()));
    let general = Place::NewChat(ProjectId::GENERAL);
    let with_file = Draft {
        attachments: vec![uuid::Uuid::from_u128(7)],
        ..draft(general, "")
    };
    let (a, b) = (draft(chat, "First"), with_file.clone());
    peer.store
        .write_blocking(move |ctx| {
            drafts::save(ctx, &a)?;
            drafts::save(ctx, &draft(chat, "Second"))?;
            drafts::save(ctx, &b)
        })
        .unwrap();
    assert_eq!(
        peer.store.read(drafts::list).unwrap(),
        [draft(chat, "Second"), with_file]
    );
    peer.store
        .write_blocking(move |ctx| {
            drafts::save(ctx, &draft(chat, " \n"))?;
            drafts::save(ctx, &draft(general, ""))
        })
        .unwrap();
    assert!(peer.store.read(drafts::list).unwrap().is_empty());
}

#[test]
fn a_deleted_projects_draft_goes_and_stays_gone() {
    let dir = tempfile::tempdir().unwrap();
    let peer = common::open(dir.path(), 1);
    let project = peer
        .store
        .write_blocking(|ctx| ctx.create_project("Trip"))
        .unwrap()
        .id;
    let place = Place::NewChat(project);
    peer.store
        .write_blocking(move |ctx| {
            drafts::save(ctx, &draft(place, "Pack"))?;
            ctx.delete_project(project)
        })
        .unwrap();
    assert!(peer.store.read(drafts::list).unwrap().is_empty());
    // A save that was on its way.
    peer.store
        .write_blocking(move |ctx| drafts::save(ctx, &draft(place, "Pack")))
        .unwrap();
    assert!(peer.store.read(drafts::list).unwrap().is_empty());
}

#[test]
fn a_draft_doesnt_print_its_text() {
    let printed = format!("{:?}", draft(Place::NewChat(ProjectId::GENERAL), "secret"));
    assert!(!printed.contains("secret"));
}
