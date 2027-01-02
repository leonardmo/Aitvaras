//! Checks of a skill an agent proposes, and what its card says about it
//! (#195). The CLIs read the file with a full YAML parser and this doesn't,
//! so a header that isn't plain `key: value` lines is refused, never guessed.

use aitvaras_model::hides;
use serde::{Deserialize, Serialize};

use crate::StoreError;

/// The largest text an agent can propose. All of it is on the card.
pub const MAX_SKILL_BYTES: usize = 12 * 1024;

/// What the card of a skill shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillCard {
    pub name: String,
    /// Its file in the project.
    pub file: String,
    /// It takes the place of one that is there.
    pub replaces: bool,
    /// The whole text, with what goes when it replaces one.
    pub lines: Vec<SkillLine>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillLine {
    pub change: LineChange,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineChange {
    Same,
    Added,
    Removed,
}

/// The keys of the skill's header, when it is a text this can vouch for:
/// plain, nothing hidden, and the header says the same name.
fn header(name: &str, content: &str) -> Result<Vec<String>, StoreError> {
    let refused = |why| Err(StoreError::Refused(why));
    if content.len() > MAX_SKILL_BYTES {
        return refused("The skill can be at most 12 KB.");
    }
    let odd = |c: char| (c.is_control() && c != '\n' && c != '\t') || hides(c);
    if content.chars().any(odd) || content.contains("\u{fe0f}\u{fe0f}") {
        return refused("Use plain text with \\n line ends, without hidden characters.");
    }
    let Some((head, body)) = content
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---\n"))
    else {
        return refused("Start the skill with a header between two lines of ---.");
    };
    if body.trim().is_empty() {
        return refused("The skill has no instructions below its header.");
    }
    let mut keys = Vec::new();
    for line in head.lines() {
        if line.trim().is_empty() {
            continue;
        }
        // Goes on with the key above.
        if line.starts_with([' ', '\t']) || line.starts_with("- ") {
            if keys.is_empty() {
                return refused("The skill's header starts with an indented line.");
            }
            continue;
        }
        match line.split_once(':') {
            Some((key, rest))
                if !key.is_empty()
                    && key
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                    && (rest.is_empty() || rest.starts_with(' ')) =>
            {
                if key == "name" && rest.trim() != name {
                    return refused("The header's name must be the skill's name.");
                }
                if keys.iter().any(|seen| seen == key) {
                    return refused("The skill's header has a key twice.");
                }
                keys.push(key.to_owned());
            }
            _ => return refused("Write the skill's header as plain `key: value` lines."),
        }
    }
    if !["name", "description"]
        .map(|key| keys.iter().any(|k| k == key))
        .iter()
        .all(|has| *has)
    {
        return refused("The skill's header needs a name and a description.");
    }
    Ok(keys)
}

/// Checks the text, and says what in it does more than give instructions.
pub fn warning(name: &str, content: &str) -> Result<Option<String>, StoreError> {
    let more: Vec<String> = header(name, content)?
        .into_iter()
        .filter(|key| key != "name" && key != "description")
        .collect();
    let mut notes = Vec::new();
    if let Some((last, first)) = more.split_last() {
        let keys = match first {
            [] => last.clone(),
            first => format!("{} and {last}", first.join(", ")),
        };
        notes.push(format!(
            "Its header also sets {keys}, which can let it use tools or run commands without asking."
        ));
    }
    if content.contains("!`") || content.contains("```!") {
        notes.push("It has commands that run as soon as it is used.".to_owned());
    }
    Ok((!notes.is_empty()).then(|| notes.join(" ")))
}

/// Every line of `after`, and the lines of `before` that go, in place.
pub fn lines(before: Option<&str>, after: &str) -> Vec<SkillLine> {
    let line = |change, text: &str| SkillLine {
        change,
        text: shown(text),
    };
    let new: Vec<&str> = after.lines().collect();
    let Some(before) = before else {
        return new
            .into_iter()
            .map(|text| line(LineChange::Same, text))
            .collect();
    };
    let old: Vec<&str> = before.lines().collect();
    // How many lines the rest of both have in common. Both are small:
    // [`MAX_SKILL_BYTES`], and what the writer reads at most.
    let mut common = vec![vec![0u16; new.len() + 1]; old.len() + 1];
    for (i, a) in old.iter().enumerate().rev() {
        for (j, b) in new.iter().enumerate().rev() {
            common[i][j] = if a == b {
                common[i + 1][j + 1] + 1
            } else {
                common[i + 1][j].max(common[i][j + 1])
            };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < old.len() || j < new.len() {
        if i < old.len() && j < new.len() && old[i] == new[j] {
            out.push(line(LineChange::Same, new[j]));
            (i, j) = (i + 1, j + 1);
        } else if i < old.len() && (j == new.len() || common[i + 1][j] >= common[i][j + 1]) {
            out.push(line(LineChange::Removed, old[i]));
            i += 1;
        } else {
            out.push(line(LineChange::Added, new[j]));
            j += 1;
        }
    }
    out
}

/// What doesn't show in a text, spelled out. Only an old skill can have it.
fn shown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if (c.is_control() && c != '\t') || hides(c) {
            out.push_str(&format!("⟨U+{:04X}⟩", u32::from(c)));
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    const PLAIN: &str = "---\nname: tidy\ndescription: Tidies up\n---\n\nTidy the folder.\n";

    #[test]
    fn a_plain_skill_has_no_warning() {
        assert_eq!(warning("tidy", PLAIN).unwrap(), None);
    }

    #[test]
    fn whatever_else_the_header_sets_is_named() {
        let text = PLAIN.replace(
            "---\n\n",
            "allowed-tools: Bash(*)\nhooks:\n  Stop:\n    - command: x\n---\n\nNow: !`date`\n",
        );
        let said = warning("tidy", &text).unwrap().unwrap();
        assert!(said.contains("also sets allowed-tools and hooks"), "{said}");
        assert!(said.contains("run as soon as"), "{said}");
    }

    /// Attacks: a header that says something else to a YAML parser than to
    /// the card.
    #[test]
    fn a_header_the_card_cant_vouch_for_is_refused() {
        let head = |head: &str| format!("---\n{head}\n---\n\nDo it.\n");
        let fine = "name: tidy\ndescription: d";
        for (why, text) in [
            ("none", "Do it.\n".to_owned()),
            (
                "quoted key",
                head(&format!("{fine}\n\"allowed-tools\": Bash")),
            ),
            ("flow", head(&format!("{{name: tidy, hooks: x}}\n{fine}"))),
            ("merge", head(&format!("{fine}\n<<: *a"))),
            ("complex key", head(&format!("{fine}\n? hooks\n: x"))),
            ("indented", head(&format!("  hooks: x\n{fine}"))),
            ("twice", head(&format!("{fine}\nname: tidy"))),
            ("other name", head("name: other\ndescription: d")),
            ("no description", head("name: tidy")),
            ("hidden", head(&format!("{fine}\u{200b}"))),
            ("line end", head(fine).replace('\n', "\r\n")),
            ("old line end", head(&format!("{fine}\rhooks: x"))),
            ("next line", head(&format!("{fine}\u{85}hooks: x"))),
            ("empty", format!("---\n{fine}\n---\n \n")),
            ("large", head(fine) + &"a".repeat(MAX_SKILL_BYTES)),
        ] {
            assert!(warning("tidy", &text).is_err(), "{why}");
        }
    }

    #[test]
    fn a_replacement_shows_what_goes_and_what_comes() {
        let shown = lines(Some("a\nb\u{202e}\nc"), "a\nx\nc\nd");
        let shown: Vec<_> = shown.iter().map(|l| (l.change, l.text.as_str())).collect();
        use LineChange::{Added, Removed, Same};
        assert_eq!(
            shown,
            [
                (Same, "a"),
                (Removed, "b⟨U+202E⟩"),
                (Added, "x"),
                (Same, "c"),
                (Added, "d"),
            ]
        );
        assert!(lines(None, PLAIN).iter().all(|l| l.change == Same));
    }
}
