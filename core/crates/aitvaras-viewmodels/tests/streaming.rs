//! Streaming answers: checkpoints, the tail's early formatting, budgets.

use aitvaras_viewmodels::markdown::{MdBlock, MdBlockKind, SpanKind, parse};
use aitvaras_viewmodels::streaming::{StreamParser, for_display};
use proptest::prelude::*;

fn feed(parser: &mut StreamParser, text: &str) -> Vec<MdBlock> {
    parser.update(text, |_| {}).tail
}

/// Committed blocks then the tail: what the app shows.
fn shown(parser: &mut StreamParser, text: &str) -> Vec<MdBlock> {
    let tail = feed(parser, text);
    let mut all = parser.committed().to_vec();
    all.extend(tail);
    all
}

#[test]
fn finished_blocks_are_committed_and_the_last_one_is_the_tail() {
    let mut parser = StreamParser::default();
    let tail = feed(&mut parser, "# Plan\n\nFirst");
    assert!(
        parser.committed().is_empty(),
        "the next line isn't complete yet"
    );
    assert_eq!(tail.len(), 2);
    let tail = feed(&mut parser, "# Plan\n\nFirst para\nand more");
    assert_eq!(parser.committed().len(), 1, "{:#?}", parser.committed());
    assert!(matches!(
        parser.committed()[0].kind,
        MdBlockKind::Heading { .. }
    ));
    assert!(matches!(
        tail.as_slice(),
        [MdBlock {
            kind: MdBlockKind::Paragraph { .. },
            ..
        }]
    ));

    // A list stays the tail while items may still follow, even across a
    // blank line (it could turn loose or get another item).
    let mut parser = StreamParser::default();
    feed(&mut parser, "- a\n- b\n\n");
    assert!(parser.committed().is_empty());
    feed(&mut parser, "- a\n- b\n\n- c");
    assert!(
        parser.committed().is_empty(),
        "another item continues the list"
    );
    feed(&mut parser, "- a\n- b\n\n- c\n\nAfter the list\n");
    assert_eq!(parser.committed().len(), 3, "all items are final now");

    // A line that may still become an item of the list waits.
    let mut parser = StreamParser::default();
    feed(&mut parser, "1. a\n\n1");
    assert!(parser.committed().is_empty());
    feed(&mut parser, "1. a\n\n1. b\n");
    assert!(parser.committed().is_empty());

    // Without a blank line a block isn't final yet: a line after a table
    // can still become a row.
    let mut parser = StreamParser::default();
    feed(&mut parser, "| a | b |\n|---|---|\n# Not a row");
    assert!(parser.committed().is_empty());

    // A fence with blank lines inside is one block until it closes.
    let mut parser = StreamParser::default();
    let tail = feed(&mut parser, "```\nlet a = 1;\n\nlet b = **2");
    assert!(parser.committed().is_empty());
    let [
        MdBlock {
            kind: MdBlockKind::Code { code, .. },
            ..
        },
    ] = tail.as_slice()
    else {
        panic!("{tail:#?}")
    };
    assert_eq!(
        code, "let a = 1;\n\nlet b = **2",
        "nothing in code is closed or held"
    );
}

#[test]
fn a_text_that_doesnt_continue_the_last_one_starts_over() {
    let mut parser = StreamParser::default();
    feed(&mut parser, "One\n\nTwo\n\nThree\n");
    assert_eq!(parser.committed().len(), 2);
    let generation = parser.generation();
    let all = shown(&mut parser, "Other\n\nText");
    assert_eq!(parser.generation(), generation + 1);
    assert_eq!(all, parse("Other\n\nText"));
}

#[test]
fn link_definitions_carry_across_checkpoints() {
    let text = "[docs]: https://example.org/docs\n\nIntro\n\nSee [the docs][docs] now";
    let mut parser = StreamParser::default();
    let all = shown(&mut parser, text);
    assert_eq!(all, parse(text));
    let MdBlockKind::Paragraph { spans } = &all.last().unwrap().kind else {
        panic!("{all:#?}")
    };
    assert!(
        spans
            .iter()
            .any(|s| s.link.as_deref() == Some("https://example.org/docs"))
    );
}

#[test]
fn the_tail_is_formatted_before_its_markers_close() {
    for (text, expected) in [
        ("Adding the **bol", "Adding the **bol**"),
        ("Adding the **", "Adding the"),
        ("Adding the *", "Adding the"),
        ("Adding the **bold*", "Adding the **bold**"),
        ("*a **b", "*a **b***"),
        ("run `cargo te", "run `cargo te`"),
        ("run `", "run"),
        (
            "see [docs](https://example.org/do",
            "see [docs](https://example.org/do)",
        ),
        ("see [docs](", "see [docs"),
        ("$$\\frac{a}{b", "$$\\frac{a}{b}$$"),
        ("$$\\{x", "$$\\{x$$"),
        ("~~old", "~~old~~"),
        // Left alone: money, arithmetic, words with underscores.
        ("costs $5 and", "costs $5 and"),
        ("2 * 3 = 6", "2 * 3 = 6"),
        ("snake_case_name", "snake_case_name"),
        ("in `code **` ok", "in `code **` ok"),
        ("escaped \\*star", "escaped \\*star"),
        // A paragraph that ended: what's open stays literal.
        ("**not closed\n\n", "**not closed\n\n"),
        // A closer at the end of a line still closes the bold.
        ("**two\nlines", "**two\nlines**"),
        ("**two\n", "**two**"),
    ] {
        assert_eq!(for_display(text), expected, "{text:?}");
    }

    let mut parser = StreamParser::default();
    let tail = feed(&mut parser, "Adding the **bol");
    let MdBlockKind::Paragraph { spans } = &tail[0].kind else {
        panic!("{tail:#?}")
    };
    assert!(
        spans.iter().any(|s| s.text == "bol" && s.bold),
        "{spans:#?}"
    );
    assert!(!spans.iter().any(|s| s.text.contains('*')), "{spans:#?}");

    // Unclosed display math shows as math (drawn or as its source).
    let tail = feed(&mut StreamParser::default(), "$$\\frac{a}{b");
    assert!(
        tail.iter()
            .any(|b| matches!(&b.kind, MdBlockKind::Math { tex } if tex == "\\frac{a}{b}")),
        "{tail:#?}"
    );
}

#[test]
fn a_table_line_waits_for_its_delimiter_row() {
    let mut parser = StreamParser::default();
    let text = "Results:\n\n| Step | Time |";
    assert_eq!(shown(&mut parser, text), parse("Results:"));
    assert_eq!(shown(&mut parser, &format!("{text}\n|")), parse("Results:"));
    assert_eq!(
        shown(&mut parser, &format!("{text}\n|---|")),
        parse("Results:")
    );
    // Once the delimiter row has every column, the table shows.
    let table = shown(&mut parser, &format!("{text}\n|---|--"));
    assert!(
        matches!(table.last().unwrap().kind, MdBlockKind::Table { .. }),
        "{table:#?}"
    );
    // Rows of a table show as they arrive.
    let table = shown(&mut parser, &format!("{text}\n|---|---|\n| build | 4"));
    let MdBlockKind::Table { rows, .. } = &table.last().unwrap().kind else {
        panic!("{table:#?}")
    };
    assert_eq!(rows.len(), 1);

    // A pipe in prose waits only until its line is followed by another.
    let mut parser = StreamParser::default();
    assert!(feed(&mut parser, "use a | b").is_empty());
    let tail = feed(&mut parser, "use a | b\nthen");
    let MdBlockKind::Paragraph { spans } = &tail[0].kind else {
        panic!("{tail:#?}")
    };
    assert!(spans.iter().any(|s| s.text.contains("a | b")));
}

/// The parse of `text` that the stream ends with: finished text.
fn finished(text: &str) -> String {
    format!("{text}\n\n")
}

const FRAGMENTS: &[&str] = &[
    "Plain text",
    "**bold** and *italic* and ~~old~~",
    "a `code span` here",
    "see [the site](https://example.org)",
    "- one\n- two",
    "1. first\n2. second",
    "- [ ] todo\n- [x] done",
    "> quoted line",
    "```rust\nfn x() {}\n\nfn y() {}\n```",
    "    indented code",
    "| a | b |\n|---|:-:|\n| 1 | 2 |",
    "$$x^2 + y^2$$",
    "inline $a+b$ math",
    "# Heading",
    "Setext\n---",
    "---",
    "![chart](out/chart.png)",
    "costs $5",
    "**unclosed",
    "<b>html</b>",
];

fn markdown_text() -> impl Strategy<Value = String> {
    prop::collection::vec(
        (
            prop::sample::select(FRAGMENTS),
            prop::sample::select(&["\n", "\n\n", " ", "\n\n\n"][..]),
        ),
        1..12,
    )
    .prop_map(|parts| parts.into_iter().map(|(a, b)| format!("{a}{b}")).collect())
}

/// Cuts `text` into arrivals at char boundaries.
fn arrivals(text: &str, cuts: &[usize]) -> Vec<usize> {
    let mut points: Vec<usize> = cuts
        .iter()
        .map(|cut| {
            let mut at = cut % (text.len() + 1);
            while !text.is_char_boundary(at) {
                at -= 1;
            }
            at
        })
        .collect();
    points.push(text.len());
    points.sort_unstable();
    points.dedup();
    points
}

proptest! {
    /// However the text arrives, committed blocks never change afterwards,
    /// they are the blocks a fresh parser commits for the same text, and
    /// the finished stream shows exactly the stored message's blocks.
    #[test]
    fn checkpoints_never_split_formatting(
        text in markdown_text(),
        cuts in prop::collection::vec(any::<usize>(), 0..40),
    ) {
        let text = finished(&text);
        let mut parser = StreamParser::default();
        let mut earlier: Vec<MdBlock> = Vec::new();
        for end in arrivals(&text, &cuts) {
            let prefix = &text[..end];
            let tail = feed(&mut parser, prefix);
            prop_assert!(parser.committed().starts_with(&earlier), "committed blocks changed at {end}");
            earlier = parser.committed().to_vec();

            let mut fresh = StreamParser::default();
            let fresh_tail = feed(&mut fresh, prefix);
            prop_assert_eq!(fresh.committed(), parser.committed());
            prop_assert_eq!(&fresh_tail, &tail);
        }
        prop_assert_eq!(shown(&mut parser, &text), parse(&text));
        prop_assert_eq!(parser.generation(), 0);
    }

    /// The tail's display text never panics and never adds text beyond
    /// closing markers.
    #[test]
    fn early_formatting_only_adds_markers(text in "[a-z *_~`$\\[\\]()|\\-\\n]{0,60}") {
        let shown = for_display(&text);
        let letters = |s: &str| s.chars().filter(char::is_ascii_alphabetic).collect::<String>();
        prop_assert!(letters(&text).starts_with(&letters(&shown)));
        let _ = parse(&shown);
    }
}

#[test]
fn each_update_parses_a_bounded_amount_however_long_the_answer() {
    let paragraph = "This is one paragraph of a long answer, with **bold** and `code` in it.\n\n";
    let text: String = (0..600)
        .map(|n| match n % 4 {
            0 => paragraph.to_owned(),
            1 => "- an item\n- another item\n\n".to_owned(),
            2 => "```\nlet x = 1;\n```\n\n".to_owned(),
            _ => format!("## Part {n}\n\n"),
        })
        .collect();
    let mut parser = StreamParser::default();
    let mut most = 0;
    let mut end = 0;
    while end < text.len() {
        end = (end + 12).min(text.len());
        while !text.is_char_boundary(end) {
            end += 1;
        }
        most = most.max(parser.update(&text[..end], |_| {}).parsed);
    }
    assert!(text.len() > 15_000);
    // Only the tail and the pieces just committed: a few blocks' worth.
    assert!(
        most < 4 * paragraph.len(),
        "parsed {most} bytes in one update"
    );
    let all = shown(&mut parser, &text);
    assert_eq!(all, parse(&text));
}

#[test]
fn spans_in_the_tail_keep_their_kinds() {
    let tail = feed(&mut StreamParser::default(), "Use `make check` and $x^2$");
    let MdBlockKind::Paragraph { spans } = &tail[0].kind else {
        panic!("{tail:#?}")
    };
    assert!(spans.iter().any(|s| s.kind == SpanKind::Code));
    assert!(spans.iter().any(|s| s.kind == SpanKind::Math));
}
