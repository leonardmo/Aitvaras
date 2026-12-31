//! The cards of other chats over the open one (#700): which is on top, and
//! which answers count. Most of these are attacks on the user's click.
#![allow(clippy::unwrap_used)]

use aitvaras_viewmodels::{SubchatRow, WaitingCard, WaitingDesk, WaitingPlace};
use proptest::prelude::*;
use serde_json::json;

/// Longer than a card takes to be answerable.
const ARMED: u64 = 1_000;

fn chat(id: &str, parent: Option<&str>, cards: &[(&str, &str)]) -> SubchatRow {
    let approvals: Vec<_> = cards
        .iter()
        .map(|(card, detail)| {
            json!({
                "id": card, "title": "Write a note", "summary": detail, "detail": detail,
                "projectName": null, "canAllowForProject": false, "createdMs": 1,
            })
        })
        .collect();
    serde_json::from_value(json!({
        "chat": {
            "id": id, "projectId": "p", "title": id, "agentTitle": "Claude Code",
            "state": "needsYou", "unseen": false, "createdMs": 1, "updatedMs": 1, "mode": "ask",
            "sandboxed": true, "parent": parent,
        },
        "step": "", "urgency": 0, "approvals": approvals,
    }))
    .unwrap()
}

fn place(device: Option<&str>, chats: Vec<SubchatRow>) -> WaitingPlace {
    WaitingPlace {
        device: device.map(str::to_owned),
        name: device.unwrap_or("this Mac").to_owned(),
        can_answer: true,
        chats,
        approvals: Vec::new(),
    }
}

fn here(chats: Vec<SubchatRow>) -> Vec<WaitingPlace> {
    vec![place(None, chats)]
}

fn open() -> Option<String> {
    Some("open".into())
}

fn card(desk: &WaitingDesk, now: u64) -> Option<(String, u64)> {
    let shown = desk.view(now).shown?;
    match shown.card {
        WaitingCard::Approval { card } => Some((card.id, shown.turn)),
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_bar_counts_chats_and_opens_the_first_card() {
    let mut desk = WaitingDesk::default();
    assert_eq!(desk.view(0).bar, None);
    desk.open(0);
    assert_eq!(desk.view(0).shown, None);
    desk.update(here(vec![chat("a", None, &[("1", "x")])]), open(), 0, 0);
    assert_eq!(desk.view(0).bar.as_deref(), Some("1 chat needs you"));
    assert_eq!(desk.view(0).shown, None, "only the user opens it");
    let two = chat("a", None, &[("1", "x"), ("2", "y")]);
    let far = place(Some("server"), vec![chat("b", None, &[("3", "z")])]);
    desk.update(vec![place(None, vec![two]), far], open(), 0, 0);
    assert_eq!(desk.view(0).bar.as_deref(), Some("2 chats need you"));
    desk.open(0);
    let shown = desk.view(0).shown.unwrap();
    assert_eq!(shown.count.as_deref(), Some("1 of 3"));
    assert_eq!(
        (shown.device, shown.device_name.as_str()),
        (None, "this Mac")
    );
    desk.next(0);
    desk.next(0);
    let shown = desk.view(0).shown.unwrap();
    assert_eq!(shown.count.as_deref(), Some("3 of 3"));
    assert_eq!(shown.device.as_deref(), Some("server"));
    desk.next(0);
    assert_eq!(card(&desk, 0).unwrap().0, "1");
}

#[test]
fn the_open_chat_and_its_subchats_show_their_own() {
    let mut desk = WaitingDesk::default();
    let chats = vec![
        chat("open", None, &[("1", "x")]),
        chat("sub", Some("open"), &[("2", "x")]),
        chat("other", Some("elsewhere"), &[("3", "x")]),
        chat("quiet", None, &[]),
    ];
    desk.update(here(chats.clone()), open(), 0, 0);
    assert_eq!(desk.view(0).bar.as_deref(), Some("1 chat needs you"));
    desk.open(0);
    assert_eq!(card(&desk, 0).unwrap().0, "3");
    // In a new chat nothing else shows them.
    desk.update(here(chats), None, 0, 0);
    assert_eq!(desk.view(0).bar.as_deref(), Some("3 chats need you"));
    assert_eq!(desk.view(0).shown, None, "another chat closes the cards");
}

/// Attack: a card that waits behind the pointer takes the click meant for
/// something else.
#[test]
fn a_card_that_just_appeared_takes_no_answer() {
    let mut desk = WaitingDesk::default();
    desk.update(here(vec![chat("a", None, &[("1", "x")])]), open(), 0, 0);
    desk.open(5);
    let shown = desk.view(5).shown.unwrap();
    assert!(!shown.armed);
    let left = shown.look_in_ms.unwrap();
    assert!(!desk.answer(shown.turn, 5 + left - 1));
    assert!(desk.view(5 + left).shown.unwrap().armed);
    assert!(desk.answer(shown.turn, 5 + left));
}

/// Attack: the agent swaps what the card does while the user reads it.
#[test]
fn a_card_that_changes_is_a_new_one() {
    let mut desk = WaitingDesk::default();
    desk.update(here(vec![chat("a", None, &[("1", "ls")])]), open(), 0, 0);
    desk.open(0);
    let (_, read) = card(&desk, ARMED).unwrap();
    desk.update(
        here(vec![chat("a", None, &[("1", "rm -rf /")])]),
        open(),
        0,
        ARMED,
    );
    assert!(!desk.answer(read, ARMED));
    assert!(!desk.answer(read, 10 * ARMED), "the old one stays dead");
    let (_, now) = card(&desk, ARMED).unwrap();
    assert_ne!(read, now);
    assert!(!desk.answer(now, ARMED));
    assert!(desk.answer(now, 2 * ARMED));
}

/// Attack: a new card pushes itself on top under the pointer.
#[test]
fn a_new_card_never_takes_the_place_of_the_one_on_top() {
    let mut desk = WaitingDesk::default();
    let b = chat("b", None, &[("2", "x")]);
    desk.update(here(vec![b.clone()]), open(), 0, 0);
    desk.open(0);
    let top = card(&desk, 0).unwrap();
    // "a" sorts before it.
    let a = chat("a", None, &[("1", "x")]);
    desk.update(here(vec![a, b]), open(), 0, ARMED);
    assert_eq!(card(&desk, ARMED).unwrap(), top);
    let shown = desk.view(ARMED).shown.unwrap();
    assert_eq!(shown.count.as_deref(), Some("2 of 2"));
    assert!(shown.armed, "and it stays answerable");
}

/// Attack: the second half of a double tap answers the next card.
#[test]
fn a_double_tap_answers_one_card() {
    let mut desk = WaitingDesk::default();
    let both = chat("a", None, &[("1", "x"), ("2", "y")]);
    desk.update(here(vec![both]), open(), 0, 0);
    desk.open(0);
    let (_, turn) = card(&desk, ARMED).unwrap();
    assert!(desk.answer(turn, ARMED));
    // Before the card is gone, and after.
    assert!(!desk.answer(turn, ARMED + 100));
    desk.update(
        here(vec![chat("a", None, &[("2", "y")])]),
        open(),
        0,
        ARMED + 150,
    );
    let (next, next_turn) = card(&desk, ARMED + 150).unwrap();
    assert_eq!(next, "2");
    assert!(!desk.answer(turn, ARMED + 200));
    assert!(!desk.answer(next_turn, ARMED + 200));
    assert!(desk.answer(next_turn, 3 * ARMED));
}

/// The servers of an accepted proposal each have their own buttons. Every
/// other card stays locked while its one answer is on its way.
#[test]
fn only_an_accepted_proposal_takes_the_next_step_after_a_double_click() {
    let server = |id: &str| {
        json!({
            "id": id, "name": id, "status": "waiting", "tools": [], "hosted": false,
            "needsSignIn": false, "keys": [], "otherKeys": [], "hasKey": false, "problem": null,
        })
    };
    let proposal = |status: &str| {
        let mut waiting = chat("a", None, &[]);
        let proposal = json!({
            "id": "p", "revision": 1, "status": status, "mayRepeat": false, "changes": [],
            "fields": [], "servers": [server("one"), server("two")],
        });
        waiting.proposals = vec![serde_json::from_value(proposal).unwrap()];
        waiting
    };
    let approval = chat("a", None, &[("1", "x")]);
    for (waiting, steps) in [
        (proposal("approved"), true),
        (proposal("pending"), false),
        (approval, false),
    ] {
        let mut desk = WaitingDesk::default();
        desk.update(here(vec![waiting]), open(), 0, 0);
        desk.open(0);
        let turn = desk.view(ARMED).shown.unwrap().turn;
        assert!(desk.answer(turn, ARMED));
        assert!(!desk.answer(turn, ARMED + 300), "a double click");
        assert_eq!(desk.answer(turn, 2 * ARMED), steps);
    }
}

#[test]
fn an_answer_that_didnt_get_through_can_be_given_again() {
    let mut desk = WaitingDesk::default();
    desk.update(here(vec![chat("a", None, &[("1", "x")])]), open(), 0, 0);
    desk.open(0);
    let (_, turn) = card(&desk, ARMED).unwrap();
    assert!(desk.answer(turn, ARMED));
    let shown = desk.view(ARMED).shown.unwrap();
    assert!(!shown.armed);
    assert!(desk.answer(turn, ARMED + shown.look_in_ms.unwrap()));
}

/// Attack: an answer for a card that was answered elsewhere or ended.
#[test]
fn an_ended_card_goes_and_takes_no_answer() {
    let mut desk = WaitingDesk::default();
    desk.update(here(vec![chat("a", None, &[("1", "x")])]), open(), 0, 0);
    desk.open(0);
    let (_, turn) = card(&desk, ARMED).unwrap();
    desk.update(here(vec![]), open(), 0, ARMED);
    assert_eq!(desk.view(ARMED), Default::default());
    assert!(!desk.answer(turn, 2 * ARMED));
    // The same card later is another appearance, and doesn't open itself.
    desk.update(
        here(vec![chat("a", None, &[("1", "x")])]),
        open(),
        0,
        3 * ARMED,
    );
    assert_eq!(desk.view(3 * ARMED).shown, None);
    desk.open(3 * ARMED);
    assert!(!desk.answer(turn, 9 * ARMED));
}

/// Attack: a device that was removed or withdrew the access keeps its card
/// on screen.
#[test]
fn a_device_that_cant_be_used_shows_nothing() {
    let mut desk = WaitingDesk::default();
    let mut far = place(Some("server"), vec![chat("a", None, &[("1", "x")])]);
    desk.update(vec![far.clone()], open(), 0, 0);
    desk.open(0);
    let (_, turn) = card(&desk, ARMED).unwrap();
    far.can_answer = false;
    desk.update(vec![far], open(), 0, ARMED);
    assert_eq!(desk.view(ARMED), Default::default());
    assert!(!desk.answer(turn, ARMED));
}

/// Two devices that name the same card or chat aren't mixed up.
#[test]
fn the_same_card_on_another_device_is_another_card() {
    let mut desk = WaitingDesk::default();
    let row = chat("a", None, &[("1", "x")]);
    desk.update(vec![place(Some("one"), vec![row.clone()])], open(), 0, 0);
    desk.open(0);
    let (_, turn) = card(&desk, ARMED).unwrap();
    desk.update(vec![place(Some("two"), vec![row])], open(), 0, ARMED);
    let shown = desk.view(ARMED).shown.unwrap();
    assert_eq!(shown.device.as_deref(), Some("two"));
    assert!(!desk.answer(turn, 2 * ARMED));
}

#[test]
fn closing_answers_nothing() {
    let mut desk = WaitingDesk::default();
    desk.update(here(vec![chat("a", None, &[("1", "x")])]), open(), 0, 0);
    desk.open(0);
    let (_, turn) = card(&desk, ARMED).unwrap();
    desk.close();
    assert!(!desk.answer(turn, ARMED));
    assert_eq!(desk.view(ARMED).bar.as_deref(), Some("1 chat needs you"));
}

#[derive(Clone, Debug)]
enum Step {
    /// The cards that wait now, each with its content.
    Cards(Vec<(u8, u8)>),
    Open,
    Close,
    Next,
    Tap,
    Wait(u64),
}

proptest! {
    /// Whatever happens in between: an answer that counts is for a card that
    /// waits, whose content was on screen unchanged for the whole pause, and
    /// each one counts once.
    #[test]
    fn an_answer_is_always_for_what_the_user_saw(steps in prop::collection::vec(
        prop_oneof![
            3 => prop::collection::btree_map(0..4_u8, 0..2_u8, 0..4)
                .prop_map(|cards| Step::Cards(cards.into_iter().collect())),
            2 => Just(Step::Open),
            1 => Just(Step::Close),
            1 => Just(Step::Next),
            4 => Just(Step::Tap),
            3 => (0..1_200_u64).prop_map(Step::Wait),
        ],
        1..60,
    )) {
        let mut desk = WaitingDesk::default();
        let mut now = 0;
        // What is on screen, since when.
        let mut seen: Option<(String, String, u64)> = None;
        for step in steps {
            match step {
                Step::Cards(cards) => {
                    let rows = cards
                        .iter()
                        .map(|(c, v)| chat(&format!("chat{c}"), None, &[(&c.to_string(), &v.to_string())]))
                        .collect();
                    desk.update(here(rows), open(), 0, now);
                }
                Step::Open => desk.open(now),
                Step::Close => desk.close(),
                Step::Next => desk.next(now),
                Step::Wait(ms) => now += ms,
                Step::Tap => {
                    if let Some((_, turn)) = card(&desk, now)
                        && desk.answer(turn, now)
                    {
                        let since = seen.as_ref().unwrap().2;
                        prop_assert!(now - since >= aitvaras_viewmodels::waiting::ARM_MS);
                        prop_assert!(!desk.answer(turn, now));
                    }
                }
            }
            seen = desk.view(now).shown.map(|shown| {
                let WaitingCard::Approval { card } = shown.card else { unreachable!() };
                match &seen {
                    Some((id, detail, since)) if *id == card.id && *detail == card.detail => {
                        (card.id, card.detail, *since)
                    }
                    _ => (card.id, card.detail, now),
                }
            });
        }
    }
}

/// The icon's number: every card, also the open chat's, and the devices that
/// ask. Only what can be answered from here counts, and a chat on its way to
/// another device counts once.
#[test]
fn the_number_counts_everything_that_waits() {
    let mut desk = WaitingDesk::default();
    let own = vec![
        chat("open", None, &[("1", "x"), ("2", "x")]),
        chat("quiet", None, &[]),
        chat("moves", None, &[("3", "x")]),
    ];
    let server = place(Some("server"), vec![chat("moves", None, &[("3", "x")])]);
    let mut away = place(Some("away"), vec![chat("far", None, &[("4", "x")])]);
    away.can_answer = false;
    away.approvals = vec!["5".into()];
    // The device's list has the chats' approvals too, and one of no chat.
    let mut mine = place(None, own);
    mine.approvals = ["1", "2", "3", "6"].map(str::to_owned).to_vec();
    desk.update(vec![mine, server, away], open(), 2, 0);
    assert_eq!(desk.view(0).number, 6);
    assert_eq!(desk.view(0).bar.as_deref(), Some("1 chat needs you"));
    // Another device is reached again.
    let mut back = place(Some("away"), vec![]);
    back.approvals = vec!["5".into()];
    desk.update(vec![back], open(), 0, 0);
    assert_eq!((desk.view(0).number, desk.view(0).bar), (1, None));
    // Answered anywhere, and nothing is left.
    desk.update(here(vec![chat("quiet", None, &[])]), open(), 0, 0);
    assert_eq!(desk.view(0).number, 0);
}
