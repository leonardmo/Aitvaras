//! The agent's own short words in a turn's panel and box
//! (design/components/activity-panel.md, "Narration" and "The box"): which
//! part of a reply they are, and what shows of their Markdown.

use url::Url;

use crate::markdown::{
    Definitions, ImageSource, MdBlock, MdBlockKind, MdSpan, Places, SpanKind, parse_with,
};

const SHORT: &str = "in short:";
const OPEN: &str = "still open:";
/// What agents wrote before "In short:", at the start of their reply.
const FINISHED: &str = "Finished:";
/// The longest box text: a few sentences or a short list.
const MAX_SAID: usize = 800;

/// A reply's words for the box, and the answer without them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Lead<'a> {
    /// Without its "In short:". A "Still open:" stays: it says more than the
    /// box's color does.
    pub(crate) said: &'a str,
    /// The answer. Empty when the words are all there is.
    pub(crate) rest: &'a str,
    /// Something is open or needs the user, as the agent says.
    pub(crate) open: bool,
}

/// The "In short:" or "Still open:" paragraph that ends a reply, both in this
/// order, or a list under one. Only the end counts: a reply that starts with
/// "In short:" and goes on is an answer like any other. Older chats have a
/// "Finished:" paragraph at the start instead.
pub(crate) fn lead(text: &str) -> Option<Lead<'_>> {
    at_end(text, false).or_else(|| at_start(text))
}

/// The same while the text streams in: also once only the marker is there.
/// Its first letters are held back, so they don't appear and go again, and so
/// is the start of a list or a "Still open:" that may join the words.
pub(crate) fn streaming_lead(text: &str) -> Option<Lead<'_>> {
    lead(text).or_else(|| at_end(text, true)).or_else(|| {
        let (at, last) = *paragraphs(text).last()?;
        let bare = last.trim();
        let number = bare.trim_end_matches(['.', ')']);
        let joins = begins(last, &[OPEN])
            || undecorated(last).is_empty()
            || matches!(bare, "-" | "+")
            || !number.is_empty() && number.chars().all(|c| c.is_ascii_digit());
        at_end(&text[..at], false).filter(|_| joins)
    })
}

/// Whether the paragraph is about to become one with a marker: "In sh".
fn begins(paragraph: &str, markers: &[&str]) -> bool {
    let so_far = undecorated(paragraph).to_lowercase();
    let so_far = so_far.trim_end_matches(['*', '_']);
    !so_far.is_empty() && markers.iter().any(|marker| marker.starts_with(so_far))
}

fn at_start(text: &str) -> Option<Lead<'_>> {
    let text = text.trim_start();
    let (lead, rest) = text.split_once("\n\n").unwrap_or((text, ""));
    let said = lead.trim().strip_prefix(FINISHED)?.trim_start();
    (is_up_to(said, MAX_SAID) && !said.contains('\n')).then(|| Lead {
        said,
        rest: rest.trim_start(),
        open: false,
    })
}

fn at_end(text: &str, streaming: bool) -> Option<Lead<'_>> {
    let paragraphs = paragraphs(text);
    let marked = |index: usize| {
        let (at, paragraph) = *paragraphs.get(index)?;
        marker(paragraph).map(|(open, skip)| (at, at + skip, open))
    };
    let found = (0..paragraphs.len())
        .rev()
        .find_map(|index| marked(index).map(|mark| (index, mark)));
    let Some((index, (mut at, mut from, open))) = found else {
        let (at, last) = *paragraphs.last().filter(|_| streaming)?;
        return begins(last, &[SHORT, OPEN]).then(|| Lead {
            said: "",
            rest: text[..at].trim_end(),
            open: false,
        });
    };
    if !paragraphs[index + 1..]
        .iter()
        .all(|(_, next)| is_list(next))
    {
        return None;
    }
    // The words before it may end with lists of their own.
    let before = paragraphs[..index]
        .iter()
        .rposition(|(_, paragraph)| !is_list(paragraph));
    if open
        && let Some((before, start, false)) = before.and_then(marked)
        && !text[start..at].trim().is_empty()
        // Too long together, what is open is what counts.
        && is_up_to(text[start..].trim(), MAX_SAID)
    {
        (at, from) = (before, start);
    }
    let words = text[from..].trim();
    let said = match marked(index) {
        Some((start, _, true)) if start == at => text[at..].trim(),
        _ => words,
    };
    (is_up_to(said, MAX_SAID) && (streaming || !words.is_empty())).then(|| Lead {
        said,
        rest: text[..at].trim_end(),
        open: open || goes_on_open(said),
    })
}

/// Models also write "In short: … Still open: …" as one paragraph.
fn goes_on_open(said: &str) -> bool {
    said.match_indices("Still open:")
        .any(|(at, _)| said[..at].ends_with(|c: char| c.is_whitespace() || matches!(c, '*' | '_')))
}

/// The text's paragraphs and where they start. A code block is part of the
/// one it follows, with its blank lines.
fn paragraphs(text: &str) -> Vec<(usize, &str)> {
    let mut found: Vec<(usize, usize)> = Vec::new();
    let (mut at, mut fenced, mut blank) = (0, false, true);
    for line in text.split_inclusive('\n') {
        let bare = line.trim();
        let fence = bare.starts_with("```") || bare.starts_with("~~~");
        if blank && !fenced && !bare.is_empty() {
            found.push((at, at));
        }
        at += line.len();
        if let Some((_, end)) = found.last_mut()
            && (fenced || !bare.is_empty())
        {
            *end = at;
        }
        fenced ^= fence;
        blank = bare.is_empty();
    }
    found
        .into_iter()
        .map(|(from, to)| (from, &text[from..to]))
        .collect()
}

/// Whether the paragraph starts with a marker: if it says that something is
/// open, and where its words start.
fn marker(paragraph: &str) -> Option<(bool, usize)> {
    let bare = undecorated(paragraph);
    let (open, mark) = [(false, SHORT), (true, OPEN)]
        .into_iter()
        // Models write it bold: "**In short:** …" or "**In short**: …".
        .find_map(|(open, marker)| {
            let word = marker.trim_end_matches(':');
            let after = bare
                .get(..word.len())
                .filter(|start| start.eq_ignore_ascii_case(word))
                .map(|_| &bare[word.len()..])?;
            let after = after.trim_start_matches(['*', '_']).strip_prefix(':')?;
            Some((open, after.trim_start_matches(['*', '_'])))
        })?;
    Some((open, paragraph.len() - mark.len()))
}

fn undecorated(paragraph: &str) -> &str {
    paragraph.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '#' | '*' | '_'))
}

fn is_list(paragraph: &str) -> bool {
    let line = paragraph.trim_start();
    let number = line.trim_start_matches(|c: char| c.is_ascii_digit());
    ["- ", "* ", "+ "].iter().any(|mark| line.starts_with(mark))
        || number.len() < line.len() && (number.starts_with(". ") || number.starts_with(") "))
}

/// The words as a sentence of their own: models go on in lower case after the
/// colon.
pub(crate) fn sentence(said: &str) -> String {
    let mut rest = said.chars();
    rest.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(rest).collect()
    })
}

/// At most `most` characters, in any script.
pub(crate) fn is_up_to(text: &str, most: usize) -> bool {
    text.chars().nth(most).is_none()
}

/// The words as paragraphs and list items, for a place with little room:
/// without pictures, tables or code blocks of their own, and with every
/// link's host beside it. Files are links only where `places` finds them.
pub(crate) fn blocks(text: &str, places: &Places) -> Vec<MdBlock> {
    aitvaras_contain::caught_now(|| short(text, places)).unwrap_or_else(|_| as_written(text))
}

/// A progress note's words. Without Markdown's marks they stay as they are, so
/// a name like `__init__` keeps its own.
pub(crate) fn note(text: &str) -> Vec<MdBlock> {
    if has_marks(text) || text.contains("://") {
        blocks(text, &Places::default())
    } else {
        as_written(text)
    }
}

fn has_marks(text: &str) -> bool {
    ["`", "**", "]("].iter().any(|mark| text.contains(mark))
}

fn as_written(text: &str) -> Vec<MdBlock> {
    vec![MdBlock {
        quote: 0,
        depth: 0,
        marker: None,
        kind: MdBlockKind::Paragraph {
            spans: vec![MdSpan {
                text: text.to_owned(),
                ..MdSpan::default()
            }],
        },
    }]
}

fn short(text: &str, places: &Places) -> Vec<MdBlock> {
    let mut blocks = Vec::new();
    for mut block in parse_with(text, &Definitions::new()).0 {
        let code = |text: String, kind| MdSpan {
            text,
            kind,
            ..MdSpan::default()
        };
        let mut spans = match block.kind {
            MdBlockKind::Paragraph { spans } => spans,
            MdBlockKind::Heading { mut spans, .. } => {
                for span in &mut spans {
                    span.bold = true;
                }
                spans
            }
            MdBlockKind::Code { code: text, .. } => {
                vec![code(text.trim_end().to_owned(), SpanKind::Code)]
            }
            MdBlockKind::Math { tex } => vec![code(tex, SpanKind::Math)],
            MdBlockKind::Table { header, rows, .. } => {
                let mut spans = Vec::new();
                for (index, row) in std::iter::once(header).chain(rows).enumerate() {
                    if index > 0 {
                        spans.push(code("\n".into(), SpanKind::Text));
                    }
                    for (column, cell) in row.into_iter().enumerate() {
                        if column > 0 {
                            spans.push(code(" | ".into(), SpanKind::Text));
                        }
                        spans.extend(cell);
                    }
                }
                spans
            }
            // Never fetched, never drawn here: its name, and where it is.
            MdBlockKind::Image { alt, source, link } => {
                let address = match source {
                    ImageSource::Remote { url } => Some(url),
                    _ => None,
                };
                let name = if alt.is_empty() {
                    "Picture".into()
                } else {
                    alt
                };
                vec![MdSpan {
                    link: link.or(address),
                    ..code(name, SpanKind::Text)
                }]
            }
            MdBlockKind::Rule => continue,
        };
        for span in &mut spans {
            span.text.retain(|c| !turns_text_around(c));
        }
        block.kind = MdBlockKind::Paragraph {
            spans: with_hosts(spans),
        };
        blocks.push(block);
    }
    places.resolve(&mut blocks);
    blocks
}

/// Marks that change the direction of the text around them: with one, a
/// link's host could read as another.
fn turns_text_around(c: char) -> bool {
    matches!(c, '\u{200e}' | '\u{200f}' | '\u{061c}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Says where each link goes, unless its words are that address already.
fn with_hosts(spans: Vec<MdSpan>) -> Vec<MdSpan> {
    let mut all: Vec<MdSpan> = Vec::new();
    let mut words = String::new();
    let mut spans = spans.into_iter().peekable();
    while let Some(mut span) = spans.next() {
        let Some(link) = span.link.clone() else {
            all.push(span);
            continue;
        };
        let Some(place) = place(&link) else {
            span.link = None;
            all.push(span);
            continue;
        };
        words.push_str(&span.text);
        all.push(span);
        if spans
            .peek()
            .is_some_and(|next| next.link.as_ref() == Some(&link))
        {
            continue;
        }
        if !names(&std::mem::take(&mut words), &link, &place) {
            all.push(MdSpan {
                text: format!(" ({place})"),
                ..MdSpan::default()
            });
        }
    }
    all
}

/// The host of a web link or the address of a mail link.
fn place(link: &str) -> Option<String> {
    let url = Url::parse(link.trim()).ok()?;
    match url.scheme() {
        "mailto" => Some(url.path().to_owned()),
        _ => url.host_str().map(str::to_owned),
    }
}

/// Whether the words name `place` and nothing that reads as another one: a
/// user name before an `@`, or letters that only look like these.
fn names(words: &str, link: &str, place: &str) -> bool {
    let words = words.trim();
    if words == place {
        return true;
    }
    if link.starts_with("mailto:") || !words.is_ascii() || words.contains(['@', ' ', '\\']) {
        return false;
    }
    let whole = if words.contains("://") {
        words.to_owned()
    } else {
        format!("https://{words}")
    };
    Url::parse(&whole).is_ok_and(|url| url.host_str() == Some(place))
}

/// The blocks as one plain text, for a place that draws no formatting.
pub(crate) fn plain(blocks: &[MdBlock]) -> String {
    let mut text = String::new();
    for block in blocks {
        if !text.is_empty() {
            text.push('\n');
        }
        if let Some(marker) = &block.marker {
            text.push_str(&marker.label);
            text.push(' ');
        }
        if let MdBlockKind::Paragraph { spans } = &block.kind {
            text.extend(spans.iter().map(|span| span.text.as_str()));
        }
    }
    text
}

/// One line without Markdown's marks. Text that has none stays as it is, so
/// a name like `__init__` keeps its own.
pub(crate) fn unmarked(text: &str) -> String {
    if has_marks(text) {
        plain(&blocks(text, &Places::default()))
    } else {
        text.to_owned()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn parts(text: &str) -> Option<(&str, &str, bool)> {
        lead(text).map(|lead| (lead.rest, lead.said, lead.open))
    }

    #[test]
    fn what_is_open_joins_the_list_before_it() {
        assert_eq!(
            parts("Long.\n\nIn short: two things:\n\n- a\n- b\n\nStill open: c."),
            Some(("Long.", "two things:\n\n- a\n- b\n\nStill open: c.", true))
        );
        // Too long together: what is open is what counts.
        let items = "- a line of a list that goes on and on and on, up to its end\n".repeat(15);
        let long = format!("In short: these:\n\n{items}\nStill open: I need your password.");
        let (_, said, open) = parts(&long).unwrap();
        assert_eq!((said, open), ("Still open: I need your password.", true));
        // A list of the answer is no part of it.
        assert_eq!(
            parts("Long:\n\n- a\n\nStill open: c."),
            Some(("Long:\n\n- a", "Still open: c.", true))
        );
    }

    #[test]
    fn the_last_paragraph_is_for_the_box() {
        for (text, rest, said, open) in [
            (
                "It waits now.\n\nIn short: fixed it.",
                "It waits now.",
                "fixed it.",
                false,
            ),
            (
                "A.\n\nStill open: one test.\n",
                "A.",
                "Still open: one test.",
                true,
            ),
            ("A.\n\n**In short:** b", "A.", "b", false),
            ("A.\n\n**In short**: b", "A.", "b", false),
            ("A.\n\n## In short:\nb", "A.", "b", false),
            ("A.\n\nin short: b\nc", "A.", "b\nc", false),
            ("In short: done.", "", "done.", false),
            // A list, and both paragraphs.
            (
                "A.\n\nStill open:\n\n- b\n\n- c",
                "A.",
                "Still open:\n\n- b\n\n- c",
                true,
            ),
            (
                "A.\n\nIn short: b.\n\nStill open: c.",
                "A.",
                "b.\n\nStill open: c.",
                true,
            ),
            // Both in one.
            (
                "A.\n\nIn short: b. Still open: c.",
                "A.",
                "b. Still open: c.",
                true,
            ),
            (
                "A.\n\nIn short: says `Still open:` now.",
                "A.",
                "says `Still open:` now.",
                false,
            ),
            // Older chats.
            ("Finished: a.\n\nb", "b", "a.", false),
            ("Finished: a.", "", "a.", false),
        ] {
            assert_eq!(parts(text), Some((rest, said, open)), "{text:?}");
        }
    }

    #[test]
    fn what_only_looks_like_it_stays_in_the_answer() {
        let long = format!("A.\n\nIn short: {}", "a".repeat(MAX_SAID + 1));
        for text in [
            "",
            "Done.\n\nb",
            "In short: yes.\n\nThe test waits for the event.",
            "A, in short: b",
            "A.\n\nIn short, b",
            "A.\n\nIn short:",
            "A.\n\n```\nx\n\nIn short: b\n```",
            "Finished: a.\n- b",
            &long,
        ] {
            assert_eq!(parts(text), None, "{text:?}");
        }
        // Measured in characters, in any script.
        assert!(lead(&format!("In short: {}", "я".repeat(MAX_SAID))).is_some());
    }

    /// Whatever the cut, the chat never shows a word it takes back.
    #[test]
    fn the_paragraph_never_flashes_in_the_chat() {
        let text = "It waits now.\n\n**In short:** fixed `it`.";
        let mut shown = "";
        for (at, _) in text.char_indices().skip(1) {
            let so_far = &text[..at];
            let now = streaming_lead(so_far).map_or(so_far, |lead| lead.rest);
            assert!(now.trim_end().len() >= shown.len(), "{so_far:?}");
            assert!(
                "It waits now.\n\n**".starts_with(now),
                "{so_far:?}: {now:?}"
            );
            shown = now.trim_end_matches(['*', '\n']);
        }
        // The bold may end before the colon.
        let text = "Long.\n\n**In short**: done.";
        for (at, _) in text.char_indices().skip("Long.\n\n**I".len()) {
            let now = streaming_lead(&text[..at]).map(|lead| lead.rest);
            assert_eq!(now, Some("Long."), "{:?}", &text[..at]);
        }
        // Nor does it come back while what is open joins it.
        for text in [
            "Long.\n\nIn short: two things:\n\n- a\n- b\n\n**Still open:** c.",
            "Long.\n\nIn short: these:\n\n1. a\n2. b\n\nStill open: c.",
            "Long.\n\nIn short: it works.\n\nStill open: c.",
        ] {
            for (at, _) in text.char_indices().skip("Long.\n\nI".len()) {
                let now = streaming_lead(&text[..at]).map(|lead| lead.rest);
                assert_eq!(now, Some("Long."), "{:?}", &text[..at]);
            }
        }
        // It was part of the answer after all.
        assert_eq!(streaming_lead("In short: yes.\n\nThe test"), None);
    }

    fn words(text: &str) -> String {
        plain(&blocks(text, &Places::default()))
    }

    #[test]
    fn a_link_says_where_it_goes() {
        for (text, shown) in [
            (
                "[the guide](https://example.org/a)",
                "the guide (example.org)",
            ),
            (
                "[**the** guide](https://example.org/a) b",
                "the guide (example.org) b",
            ),
            ("[example.org](https://example.org/a)", "example.org"),
            (
                "[https://example.org/a](https://example.org/a)",
                "https://example.org/a",
            ),
            // Another address in its words, or letters that look like these.
            (
                "[bank.example](https://evil.example)",
                "bank.example (evil.example)",
            ),
            (
                "[https://bank.example@evil.example](https://bank.example@evil.example)",
                "https://bank.example@evil.example (evil.example)",
            ),
            (
                "[bаnk.example](https://bаnk.example)",
                "bаnk.example (xn--bnk-6cd.example)",
            ),
            (
                "[write](mailto:person@example.org)",
                "write (person@example.org)",
            ),
            // Nothing turns the host around.
            ("[a\u{202e}](https://evil.example)", "a (evil.example)"),
            ("![chart](https://example.org/p.png)", "chart (example.org)"),
            ("![chart](p.png)", "chart"),
            ("[run](javascript:x)", "run"),
            ("[key](file:///etc/hosts)", "key"),
            (
                "<a href=\"https://evil.example\">safe</a>",
                "<a href=\"https://evil.example\">safe</a>",
            ),
        ] {
            assert_eq!(words(text), shown, "{text:?}");
        }
    }

    #[test]
    fn only_paragraphs_and_list_items_are_left() {
        let text =
            "# A\n\n- b `c`\n- d\n\n```sh\nls\n```\n\n---\n\n| x | y |\n|---|---|\n| 1 | 2 |";
        let blocks = blocks(text, &Places::default());
        assert!(
            blocks
                .iter()
                .all(|block| matches!(block.kind, MdBlockKind::Paragraph { .. }))
        );
        assert_eq!(plain(&blocks), "A\n• b c\n• d\nls\nx | y\n1 | 2");
        assert_eq!(unmarked("Fix `a_b` in **c**"), "Fix a_b in c");
        assert_eq!(unmarked("Fix __init__ and *.rs"), "Fix __init__ and *.rs");
    }
}
