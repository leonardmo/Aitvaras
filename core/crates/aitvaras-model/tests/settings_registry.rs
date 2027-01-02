//! The settings registry keeps the rules for every setting
//! (`design/components/settings-and-empty-states.md`): rules 1, 3 and 8 are
//! checked here, with what the registry itself promises.

use std::collections::{BTreeMap, BTreeSet};

use aitvaras_model::settings::{
    CHAT_TEXT_SIZES, LISTED_GROUPS, Page, PageGroup, REGISTRY, STAY_CONNECTED, SearchHit,
    SettingClass, SettingKind, ValueType, find, id, search,
};
use serde_json::json;

#[test]
fn ids_are_unique_and_found() {
    let mut seen = BTreeSet::new();
    for def in REGISTRY {
        assert!(seen.insert(def.id), "{} is in the registry twice", def.id);
        assert_eq!(find(def.id), Some(def));
        assert!(!def.name.is_empty(), "{} has no name", def.id);
    }
    assert_eq!(find("no.such.setting"), None);
}

/// Rule 1: one place per setting, and it fits the kind: project settings
/// on the project page, this-device ones on a device's pages, all-devices
/// ones under "All devices".
#[test]
fn every_entry_has_one_place_a_kind_and_a_class() {
    for def in REGISTRY {
        assert!(!def.place.group.is_empty(), "{} has no group", def.id);
        let group = def.place.page.group();
        match def.kind {
            SettingKind::Project => assert_eq!(def.place.page, Page::Project, "{}", def.id),
            SettingKind::ThisDevice => assert_eq!(group, PageGroup::Devices, "{}", def.id),
            SettingKind::AllDevices => assert_eq!(group, PageGroup::AllDevices, "{}", def.id),
        }
        if def.class == SettingClass::Sensitive {
            assert!(
                def.warning.is_some(),
                "{} needs to say what gets less secure",
                def.id
            );
        } else {
            assert!(def.warning.is_none(), "{} isn't sensitive", def.id);
        }
    }
}

/// Rule 3: at most about 10 settings on a page.
#[test]
fn no_page_has_more_than_ten_settings() {
    let mut per_page: BTreeMap<&str, usize> = BTreeMap::new();
    for def in REGISTRY {
        *per_page.entry(def.place.page.as_str()).or_default() += 1;
    }
    for (page, count) in per_page {
        assert!(count <= 10, "{page} has {count} settings");
    }
}

/// Rule 8: search finds every setting, by its name and by each of its
/// search words.
#[test]
fn search_finds_every_entry() {
    for def in REGISTRY {
        let queries = std::iter::once(def.name).chain(def.search.iter().copied());
        for query in queries {
            assert!(
                search(query).contains(&SearchHit::Setting(def)),
                "searching {query:?} doesn't find {}",
                def.id
            );
        }
    }
    for group in LISTED_GROUPS {
        let queries = std::iter::once(group.title).chain(group.search.iter().copied());
        for query in queries {
            assert!(
                search(query).contains(&SearchHit::Group(group)),
                "searching {query:?} doesn't find {}",
                group.title
            );
        }
    }
    for page in Page::ALL {
        assert!(
            search(page.title()).contains(&SearchHit::Page(page)),
            "{page:?}"
        );
    }
}

#[test]
fn search_matches_word_starts_in_any_order() {
    let mode = find("chats.mode").unwrap();
    assert!(search("FULL acc").contains(&SearchHit::Setting(mode)));
    assert!(search("access full").contains(&SearchHit::Setting(mode)));
    // Inside a word isn't a match.
    assert!(!search("ccess").contains(&SearchHit::Setting(mode)));
    assert!(search("").is_empty());
    assert!(search("   ").is_empty());
    assert!(search("zzzz nothing").is_empty());
    // Pages that list things are found by what they list.
    assert!(search("pair").contains(&SearchHit::Page(Page::AddDevice)));
    assert!(search("always allow").contains(&SearchHit::Page(Page::Permissions)));
}

#[test]
fn project_settings_replace_an_all_devices_one_of_the_same_type() {
    for def in REGISTRY
        .iter()
        // The setup command has nothing to replace: it is each project's own.
        // A project's words for dictation add to the others.
        .filter(|def| {
            def.kind == SettingKind::Project
                && ![id::PROJECT_SETUP, id::PROJECT_WORDS].contains(&def.id)
        })
    {
        let replaced = find(def.replaces.expect("a project setting replaces one")).unwrap();
        assert_eq!(replaced.kind, SettingKind::AllDevices, "{}", def.id);
        assert_eq!(replaced.value, def.value, "{}", def.id);
        assert_eq!(replaced.class, def.class, "{}", def.id);
        assert_eq!(def.default_value(), None, "{} shows Default", def.id);
    }
    for def in REGISTRY
        .iter()
        .filter(|def| def.kind != SettingKind::Project)
    {
        assert!(def.replaces.is_none(), "{}", def.id);
        assert_eq!(def.default_value().is_some(), def.has_value(), "{}", def.id);
    }
}

#[test]
fn defaults_are_accepted_and_values_are_checked() {
    for def in REGISTRY {
        if let Some(default) = def.default_value() {
            assert!(def.accepts(&default), "{}'s default", def.id);
        }
        // Nothing accepts null: a reset writes it.
        assert!(!def.accepts(&serde_json::Value::Null), "{}", def.id);
        if def.value == ValueType::Action {
            assert!(!def.proposable(), "{} is an action", def.id);
        }
    }
    let mode = find("chats.mode").unwrap();
    assert!(mode.accepts(&json!("ask")));
    // Full access is chosen on each device; no synced setting holds it.
    assert!(!mode.accepts(&json!("fullAccess")));
    assert!(
        !mode.accepts(&json!("turbo")),
        "a mode from a newer version"
    );
    assert!(!mode.accepts(&json!(1)));
    let model = find("chats.model").unwrap();
    assert!(model.accepts(&json!("")));
    assert!(!model.accepts(&json!("a\nb")));
    assert!(
        !model.accepts(&json!("--dangerously-skip-permissions")),
        "never a flag"
    );
    assert!(!model.accepts(&json!("-x")));
    assert!(model.accepts(&json!("claude-opus")));
    assert!(!model.accepts(&json!("x".repeat(241))));
    let colors = find("appearance.backdropColors").unwrap();
    assert!(colors.accepts(&json!(["000000", "ffFFff"])));
    assert!(!colors.accepts(&json!(["000000"])));
    assert!(!colors.accepts(&json!(["00000G", "000000"])));
    let words = find("dictation.words").unwrap();
    assert!(words.accepts(&json!(["Kowalski", "UniFFI", "Garden Plan", "日本"])));
    for bad in [
        "",
        "x",
        " x1",
        "...",
        "a\nb",
        "Kowal\u{202e}ski",
        &"x".repeat(61),
    ] {
        assert!(!words.accepts(&json!([bad])), "{bad:?}");
    }
    assert!(!words.accepts(&json!(vec!["word"; 201])));
    assert!(!words.accepts(&json!("Kowalski")));
    let size = find("appearance.chatTextSize").unwrap();
    assert!(size.accepts(&json!("22")));
    assert!(!size.accepts(&json!("23")), "above chat.sizeMax");
    assert!(!size.accepts(&json!("10")), "below chat.sizeMin");
    assert!(
        !size.accepts(&json!(13)),
        "stored as text, like other choices"
    );
}

/// The chat text sizes are the design tokens' `chat.sizeMin` to
/// `chat.sizeMax` in `chat.sizeStep`, with `chat.size` as the default.
#[test]
fn chat_text_sizes_follow_the_tokens() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../design/tokens/type.tokens.json"
    );
    let tokens: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let points = |key: &str| -> u32 {
        let text = tokens["chat"][key]["$value"].as_str().unwrap();
        text.trim_end_matches("px").parse().unwrap()
    };
    let (min, max, step) = (points("sizeMin"), points("sizeMax"), points("sizeStep"));
    let expected: Vec<String> = (min..=max)
        .step_by(step as usize)
        .map(|size| size.to_string())
        .collect();
    assert_eq!(CHAT_TEXT_SIZES, expected.as_slice());
    let def = find("appearance.chatTextSize").unwrap();
    assert_eq!(def.default_value(), Some(json!(points("size").to_string())));
}

/// User-only settings can't be proposed (D16); the activity cleanup removes
/// entries for good, so it is one.
#[test]
fn user_only_settings_cant_be_proposed() {
    let clear = find("device.activity.clear").unwrap();
    assert_eq!(clear.class, SettingClass::UserOnly);
    assert!(!clear.proposable());
    assert!(find("chats.mode").unwrap().proposable());
}

/// Only a phone's app needs keeping alive, so no other device shows it, and
/// an agent can't switch it off to hide its approval cards.
#[test]
fn staying_connected_is_a_phones_own_setting() {
    let here = find(id::STAY_CONNECTED).is_some();
    assert_eq!(here, cfg!(target_os = "android"));
    assert_eq!(STAY_CONNECTED.default_value(), Some(json!(true)));
    assert!(STAY_CONNECTED.accepts(&json!(false)));
    assert!(!STAY_CONNECTED.proposable());
}
