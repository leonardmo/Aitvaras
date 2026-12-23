//! The fixed glyph set (`design/glyphs.json`) and how a chat or a project
//! gets one: the user's choice, else an agent's, else by its words.

use std::sync::LazyLock;

use aitvaras_model::{ChatId, Project, ProjectId};
use aitvaras_store::{StoreError, WriteCtx, chats, ops};
use rusqlite::Connection;
use serde::Deserialize;

/// What a project shows until something fits. No chat uses it: it would
/// look like a project.
pub const FOLDER: &str = "folder";
/// A named chat's when its words fit no other.
pub const PLAIN: &str = "note";
/// General's, which has no subject of its own.
const GENERAL: &str = "house";

#[derive(Deserialize)]
struct Set {
    fallback: String,
    glyphs: Vec<Glyph>,
}

#[derive(Deserialize)]
struct Glyph {
    name: String,
    #[serde(rename = "use")]
    purpose: String,
    #[serde(default)]
    words: String,
}

static SET: LazyLock<Set> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../../design/glyphs.json"))
        .expect("design/glyphs.json is checked by make design")
});

/// A plain chat bubble: no glyph was picked.
pub fn fallback() -> &'static str {
    &SET.fallback
}

/// The set's own spelling of `name`, if it has it.
pub fn known(name: &str) -> Option<&'static str> {
    SET.glyphs
        .iter()
        .find(|glyph| glyph.name == name)
        .map(|glyph| glyph.name.as_str())
}

/// `name` if it says something about a chat: not the bubble every chat
/// starts with, nor a project's folder.
pub fn for_chat(name: &str) -> Option<&'static str> {
    known(name).filter(|name| *name != FOLDER && *name != fallback())
}

/// The names an agent picks from, each with its use.
pub fn choices() -> String {
    SET.glyphs
        .iter()
        .filter(|glyph| for_chat(&glyph.name).is_some())
        .map(|glyph| format!("{} ({})", glyph.name, glyph.purpose))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The glyph whose words `text` uses most, the first one mentioned on a
/// tie. `None` when it uses none.
pub fn matching(text: &str) -> Option<&'static str> {
    let words = words(text);
    let mut best: Option<(usize, usize, &'static str)> = None;
    for glyph in SET.glyphs.iter().filter(|g| for_chat(&g.name).is_some()) {
        let own: Vec<String> = std::iter::once(glyph.name.to_lowercase())
            .chain(glyph.words.split_whitespace().map(str::to_owned))
            .collect();
        let hits: Vec<usize> = words
            .iter()
            .enumerate()
            .filter(|(_, word)| own.iter().any(|own| same(word, own)))
            .map(|(at, _)| at)
            .collect();
        if let Some(first) = hits.first()
            && best.is_none_or(|(count, at, _)| (hits.len(), at) > (count, *first))
        {
            best = Some((hits.len(), *first, glyph.name.as_str()));
        }
    }
    best.map(|(_, _, name)| name)
}

/// The words of `text` in lower case, with "HomeServer" as two.
fn words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut lower = false;
    for c in text.chars() {
        if !c.is_alphanumeric() || (c.is_uppercase() && lower) {
            words.push(std::mem::take(&mut word));
        }
        if c.is_alphanumeric() {
            word.extend(c.to_lowercase());
        }
        lower = c.is_lowercase();
    }
    words.push(word);
    words.retain(|word| !word.is_empty());
    words
}

/// The same word, a simple plural, or a compound that starts with it
/// ("Gartenplan").
fn same(word: &str, own: &str) -> bool {
    word == own
        || word
            .strip_prefix(own)
            .is_some_and(|rest| rest == "s" || (own.chars().count() >= 5 && !rest.is_empty()))
}

/// A project's icon while nobody picked one.
pub fn unset(project: &Project) -> &'static str {
    fitting(project).unwrap_or(FOLDER)
}

fn fitting(project: &Project) -> Option<&'static str> {
    if project.id == ProjectId::GENERAL {
        return Some(GENERAL);
    }
    matching(&project.name)
}

/// A project's icon on every device: the user's, else what an agent picked,
/// else one that fits its name, else a folder. The same data gives the same
/// icon everywhere, so nothing is written for a name that fits.
pub fn of_project(conn: &Connection, project: &Project) -> Result<ProjectGlyph, StoreError> {
    let set = ops::project_glyphs(conn, project.id)?;
    let chosen = set.chosen.as_deref().and_then(known);
    let found = chosen
        .or_else(|| set.picked.as_deref().and_then(known))
        .or_else(|| fitting(project));
    Ok(ProjectGlyph {
        name: found.unwrap_or(FOLDER),
        chosen: chosen.is_some(),
        open: found.is_none(),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProjectGlyph {
    pub name: &'static str,
    /// The user picked it.
    pub chosen: bool,
    /// Nothing fits yet: the next agent that names a chat there is asked.
    pub open: bool,
}

/// The project's name if an agent should pick its icon.
pub fn wanted(conn: &Connection, project: ProjectId) -> Result<Option<String>, StoreError> {
    let Some(project) = ops::get_project(conn, project)? else {
        return Ok(None);
    };
    Ok(of_project(conn, &project)?.open.then_some(project.name))
}

/// Stores the agent's icon for `chat`'s project, only where none fits yet.
pub fn pick_for_project(
    ctx: &mut WriteCtx<'_>,
    chat: ChatId,
    glyph: &str,
) -> Result<(), StoreError> {
    let Some(chat) = chats::get(ctx.conn(), chat)? else {
        return Ok(());
    };
    if wanted(ctx.conn(), chat.project)?.is_some() {
        ctx.pick_project_glyph(chat.project, glyph)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_finds_its_glyph() {
        for (text, glyph) in [
            ("Garden planner", Some("house")),
            ("Recipes app", Some("food")),
            ("AndroidEasyThing", Some("phone")),
            ("HomeServerTest", Some("house")),
            ("Travel 2027", Some("trip")),
            ("Studium", Some("school")),
            ("Urlaubsplanung", Some("trip")),
            ("Steuern", Some("wallet")),
            ("fix the crash in the login, another crash", Some("bug")),
            ("Zephyr", None),
            ("", None),
            // Neither is a subject.
            ("Folder", None),
            ("chat", None),
            // Only whole words and compounds: no "ci" in "city".
            ("City", None),
        ] {
            assert_eq!(matching(text), glyph, "{text}");
        }
    }

    #[test]
    fn agents_pick_neither_the_folder_nor_the_bubble() {
        let choices = choices();
        assert!(choices.contains("bug (A bug or a failing test)"));
        assert!(!choices.contains("folder ("), "{choices}");
        assert!(!choices.contains("chat ("), "{choices}");
        assert_eq!(for_chat("folder"), None);
        assert_eq!(known("folder"), Some("folder"));
        assert_eq!(known("no-such-glyph"), None);
    }
}
