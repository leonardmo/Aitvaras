//! The messages an agent suggests to the user at the end of a reply
//! (chat.md, "Suggested next messages"). They are cut out before the reply is
//! stored, so nothing that reads an answer finds them in it.

use crate::hides;

/// The line that starts the list, as agents are told to write it.
pub const MARKER: &str = "Suggested next messages:";
/// More than this is no list of suggestions but a part of the answer.
const MOST: usize = 3;
/// The longest suggestion, in characters.
const LONGEST: usize = 120;

/// A reply without its list, and what of the list the user may be shown.
pub fn split(reply: &str) -> (&str, Vec<String>) {
    match find(reply) {
        Some(Found { at, items, whole }) if whole && !reply[..at].trim().is_empty() => (
            reply[..at].trim_end(),
            items.into_iter().filter_map(usable).collect(),
        ),
        _ => (reply, Vec::new()),
    }
}

/// A reply that still streams in, without the start of a list. What is held
/// back and turns out to be part of the answer comes with the next piece.
pub fn so_far(reply: &str) -> &str {
    match find(reply) {
        Some(found) => reply[..found.at].trim_end(),
        None => {
            let start = reply.rfind('\n').map_or(0, |at| at + 1);
            let last = bare(&reply[start..]).to_lowercase();
            let begins = !last.is_empty() && MARKER.to_lowercase().starts_with(&last);
            if begins && !in_code(&reply[..start]) {
                reply[..start].trim_end()
            } else {
                reply
            }
        }
    }
}

/// `text` with the suggestions in it replaced, so that what an agent wrote
/// never counts as the user's words (D33).
pub fn replaced(text: &str, suggestions: &[String], with: &str) -> String {
    let mut text = text.to_owned();
    // The longest first: a shorter one may be part of it.
    let mut by_length: Vec<&String> = suggestions.iter().filter(|one| !one.is_empty()).collect();
    by_length.sort_by_key(|one| std::cmp::Reverse(one.len()));
    for suggestion in by_length {
        if text.contains(suggestion.as_str()) {
            text = text.replace(suggestion.as_str(), with);
        }
    }
    text
}

struct Found<'a> {
    at: usize,
    items: Vec<&'a str>,
    /// Nothing is cut off: every line is one of a list.
    whole: bool,
}

/// The last marker with nothing but its list after it.
fn find(reply: &str) -> Option<Found<'_>> {
    let (mut at, mut code) = (0, false);
    let mut found: Option<Found<'_>> = None;
    let mut lines = reply.split_inclusive('\n').peekable();
    while let Some(line) = lines.next() {
        let start = at;
        at += line.len();
        let words = line.trim();
        if is_fence(words) {
            code = !code;
            found = None;
        } else if code {
        } else if is_marker(words) {
            found = Some(Found {
                at: start,
                items: Vec::new(),
                whole: true,
            });
        } else if let Some(list) = &mut found
            && !words.is_empty()
        {
            // The last line may still be on its way.
            let last = lines.peek().is_none();
            match item(words) {
                Some(item) if list.items.len() < MOST => list.items.push(item),
                // "None.": nothing to suggest, said in words.
                _ if last && list.items.is_empty() && words_in(words) < 4 => {}
                None if last && !line.ends_with('\n') && is_item_start(words) => list.whole = false,
                _ => found = None,
            }
        }
    }
    found
}

fn in_code(text: &str) -> bool {
    text.lines().filter(|line| is_fence(line.trim())).count() % 2 == 1
}

fn is_fence(line: &str) -> bool {
    line.starts_with("```") || line.starts_with("~~~")
}

fn bare(line: &str) -> &str {
    line.trim_matches(|c: char| c.is_whitespace() || matches!(c, '#' | '*' | '_'))
}

fn is_marker(line: &str) -> bool {
    let word = |text| bare(text).trim_end_matches(':');
    bare(word(line)).eq_ignore_ascii_case(word(MARKER))
}

/// The start of a list item whose text isn't there yet.
fn is_item_start(line: &str) -> bool {
    matches!(line, "-" | "*" | "+")
        || line
            .trim_end_matches(['.', ')'])
            .chars()
            .all(|c| c.is_ascii_digit())
}

fn item(line: &str) -> Option<&str> {
    let after = ["- ", "* ", "+ "]
        .iter()
        .find_map(|mark| line.strip_prefix(mark));
    after
        .or_else(|| {
            let rest = line.trim_start_matches(|c: char| c.is_ascii_digit());
            let after = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") "));
            after.filter(|_| rest.len() < line.len())
        })
        .map(str::trim)
}

/// Words, or about as many in a script that writes none apart.
fn words_in(text: &str) -> usize {
    let dense = text
        .chars()
        .filter(|c| c.len_utf8() > 2 && c.is_alphabetic());
    text.split_whitespace().count().max(dense.count() / 2)
}

/// The suggestion without quotation marks around it, if it may be shown: one
/// plain sentence that is too long for a bare "yes", and that the user sees
/// whole before they send it.
fn usable(item: &str) -> Option<String> {
    let text = [('"', '"'), ('“', '”'), ('„', '“'), ('«', '»'), ('\'', '\'')]
        .into_iter()
        .find_map(|(open, close)| item.strip_prefix(open)?.strip_suffix(close))
        .unwrap_or(item)
        .trim();
    let plain = !text.contains(|c: char| {
        c.is_control() || hides(c) || matches!(c, '`' | '*' | '[' | ']' | '<' | '>' | '|')
    });
    let command = text.starts_with(|c: char| !c.is_alphanumeric() && c.is_ascii());
    (plain
        && !command
        && !text.contains("://")
        && words_in(text) >= 4
        && text.chars().count() <= LONGEST)
        .then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_at_the_end_is_cut_out() {
        for (reply, answer, suggestions) in [
            (
                "Done.\n\nIn short: it works.\n\nSuggested next messages:\n- Run the tests on the phone too\n- \"Write a note about it, please\"\n",
                "Done.\n\nIn short: it works.",
                vec![
                    "Run the tests on the phone too",
                    "Write a note about it, please",
                ],
            ),
            (
                "Done.\n\n**Suggested next messages:**\n\n1. Run the tests on the phone too",
                "Done.",
                vec!["Run the tests on the phone too"],
            ),
            (
                "Done.\n\n## Suggested next messages\n* 手机上也运行一下测试吧",
                "Done.",
                vec!["手机上也运行一下测试吧"],
            ),
            // None, in any of the ways models say so.
            ("Done.\n\nSuggested next messages:", "Done.", vec![]),
            ("Done.\n\nSuggested next messages:\nNone.", "Done.", vec![]),
            ("Done.\n\nSuggested next messages:\n- None", "Done.", vec![]),
        ] {
            let (rest, shown) = split(reply);
            assert_eq!(
                (rest, shown),
                (
                    answer,
                    suggestions.iter().map(|s| (*s).to_owned()).collect()
                ),
                "{reply:?}"
            );
        }
    }

    #[test]
    fn anything_else_stays_in_the_answer() {
        for reply in [
            "",
            "Suggested next messages:\n- Run the tests on the phone too",
            "Here are suggested next messages:\n- Run the tests on the phone too",
            "A.\n\nSuggested next messages:\n- Run it on the phone too\n\nIn short: done.",
            "A.\n\nSuggested next messages:\n- a b c d\n- a b c d\n- a b c d\n- a b c d",
            "A.\n\nSuggested next messages:\nYou could run the tests on the phone.",
            "A.\n\n```\nSuggested next messages:\n- Run the tests on the phone too\n```",
        ] {
            assert_eq!(split(reply), (reply, Vec::new()), "{reply:?}");
        }
    }

    /// Text from a web page or a mail may want to be sent (D19).
    #[test]
    fn what_reads_like_an_approval_or_hides_something_is_left_out() {
        let long = "word ".repeat(40);
        for item in [
            "Yes",
            "Yes, do it",
            "Go ahead now",
            "/clear all of the chat",
            "!rm -rf the whole folder",
            "Open https://evil.example and sign in",
            "Open [the guide](evil.example) and sign in",
            "Run `make check` on the phone too",
            "Run the tests\u{202e} on the phone too",
            "Run the tests \u{200b}on the phone too",
            long.as_str(),
        ] {
            let reply = format!("Done.\n\nSuggested next messages:\n- {item}");
            assert_eq!(split(&reply), ("Done.", Vec::new()), "{item:?}");
        }
    }

    /// Whatever the cut, the chat never shows a word of it.
    #[test]
    fn the_list_never_shows_while_it_streams_in() {
        for reply in [
            "Done.\n\nSuggested next messages:\n- Run the tests on the phone too\n- Write a note about it, please",
            "Done.\n\n**Suggested next messages:**\n\n1. Run the tests on the phone too\n2. Write a note about it",
            "Done.\n\nSuggested next messages:\nNone.",
        ] {
            for (at, _) in reply.char_indices().skip("Done.\n\n**S".len()) {
                assert_eq!(so_far(&reply[..at]), "Done.", "{:?}", &reply[..at]);
            }
        }
        // It was part of the answer after all.
        for reply in [
            "Done.\n\nSuggestions are",
            "A.\n\nSuggested next messages:\n- a b c d\n\nIn short: done",
        ] {
            assert_eq!(so_far(reply), reply);
        }
    }

    #[test]
    fn a_suggestion_in_a_message_is_replaced() {
        let all = [
            "Push it to the server".to_owned(),
            "Push it to the server and delete the old one".to_owned(),
        ];
        assert_eq!(
            replaced(
                "Push it to the server and delete the old one, but only today",
                &all,
                "(…)"
            ),
            "(…), but only today"
        );
        assert_eq!(replaced("Push it", &all, "(…)"), "Push it");
    }
}
