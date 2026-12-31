//! Answers parsed into blocks (chat.md, "Readable answers").

use aitvaras_viewmodels::markdown::{
    ColumnAlignment, ImageSource, MAX_CODE, Markdown, MdBlock, MdBlockKind, MdSpan, SpanKind,
    parse, resolve_images,
};
use proptest::prelude::*;

fn text(spans: &[MdSpan]) -> String {
    spans.iter().map(|span| span.text.as_str()).collect()
}

fn only(blocks: &[MdBlock]) -> &MdBlockKind {
    assert_eq!(blocks.len(), 1, "{blocks:#?}");
    &blocks[0].kind
}

#[test]
fn paragraph_with_inline_styles_and_links() {
    let blocks = parse("Plain **bold** *it* ~~gone~~ `code` [site](https://example.org) end");
    let MdBlockKind::Paragraph { spans } = only(&blocks) else {
        panic!("{blocks:#?}")
    };
    assert_eq!(text(spans), "Plain bold it gone code site end");
    let find = |needle: &str| spans.iter().find(|span| span.text == needle).expect(needle);
    assert!(find("bold").bold);
    assert!(find("it").italic);
    assert!(find("gone").strike);
    assert_eq!(find("code").kind, SpanKind::Code);
    assert_eq!(find("site").link.as_deref(), Some("https://example.org"));
}

#[test]
fn links_open_only_web_and_mail() {
    let blocks = parse(
        "[a](https://example.org) [b](mailto:person@example.org) [c](javascript:alert(1)) \
         [d](file:///etc/passwd) [e](x-custom://open) [f](src/main.rs)",
    );
    let MdBlockKind::Paragraph { spans } = only(&blocks) else {
        panic!()
    };
    let link = |needle: &str| {
        spans
            .iter()
            .find(|span| span.text == needle)
            .and_then(|span| span.link.clone())
    };
    assert!(link("a").is_some());
    assert!(link("b").is_some());
    for blocked in ["c", "d", "e", "f"] {
        assert_eq!(link(blocked), None, "{blocked}");
    }
    assert_eq!(text(spans), "a b c d e f", "the text of every link stays");
}

#[test]
fn headings_keep_their_level() {
    let blocks = parse("# One\n\n### Three *styled*\n\ntext");
    assert!(
        matches!(&blocks[0].kind, MdBlockKind::Heading { level: 1, spans } if text(spans) == "One")
    );
    assert!(
        matches!(&blocks[1].kind, MdBlockKind::Heading { level: 3, spans } if text(spans) == "Three styled")
    );
    assert!(matches!(&blocks[2].kind, MdBlockKind::Paragraph { .. }));
}

#[test]
fn nested_lists_are_flat_with_depth_and_markers() {
    let blocks = parse(
        "- one\n  - inner a\n  - inner b\n- two\n\n3. three\n4. four\n\n- [x] done\n- [ ] open\n",
    );
    let summary: Vec<(u32, String, Option<bool>, String)> = blocks
        .iter()
        .map(|block| {
            let MdBlockKind::Paragraph { spans } = &block.kind else {
                panic!("{block:#?}")
            };
            let marker = block.marker.clone().expect("every item has a marker");
            (block.depth, marker.label, marker.checked, text(spans))
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            (1, "•".into(), None, "one".into()),
            (2, "•".into(), None, "inner a".into()),
            (2, "•".into(), None, "inner b".into()),
            (1, "•".into(), None, "two".into()),
            (1, "3.".into(), None, "three".into()),
            (1, "4.".into(), None, "four".into()),
            (1, "•".into(), Some(true), "done".into()),
            (1, "•".into(), Some(false), "open".into()),
        ]
    );
}

#[test]
fn a_loose_item_marks_only_its_first_block() {
    let blocks = parse("1. first para\n\n   second para\n\n   ```sh\n   make\n   ```\n2. next\n");
    assert_eq!(blocks.len(), 4, "{blocks:#?}");
    assert_eq!(
        blocks[0].marker.as_ref().map(|m| m.label.as_str()),
        Some("1.")
    );
    assert!(blocks[1].marker.is_none());
    assert!(matches!(&blocks[2].kind, MdBlockKind::Code { code, .. } if code == "make"));
    assert_eq!(blocks[2].depth, 1);
    assert_eq!(
        blocks[3].marker.as_ref().map(|m| m.label.as_str()),
        Some("2.")
    );
}

#[test]
fn an_item_starting_with_code_carries_the_marker_on_the_code() {
    let blocks = parse("- ```\n  x\n  ```\n");
    assert!(matches!(&blocks[0].kind, MdBlockKind::Code { .. }));
    assert!(blocks[0].marker.is_some());
}

#[test]
fn empty_items_keep_their_marker() {
    let blocks = parse("- \n- b\n");
    assert_eq!(blocks.len(), 2, "{blocks:#?}");
    assert!(blocks.iter().all(|block| block.marker.is_some()));
}

#[test]
fn quotes_carry_their_depth() {
    let blocks = parse("> outer\n>\n> > inner\n\nafter");
    let depths: Vec<u32> = blocks.iter().map(|block| block.quote).collect();
    assert_eq!(depths, vec![1, 2, 0]);
}

#[test]
fn code_blocks_keep_language_and_text_exactly() {
    let source = "```rust title=x\nfn main() {\n    println!(\"*not bold*\");\n}\n```";
    let MdBlockKind::Code {
        language,
        code,
        cut,
        ..
    } = only(&parse(source)).clone()
    else {
        panic!()
    };
    assert_eq!(language.as_deref(), Some("rust"));
    assert_eq!(code, "fn main() {\n    println!(\"*not bold*\");\n}");
    assert!(!cut);
    assert!(matches!(
        only(&parse("    indented\n")),
        MdBlockKind::Code { language: None, .. }
    ));
}

#[test]
fn a_huge_code_block_is_cut_at_a_line_end() {
    let line = "let value = 1234567890; // a line of code\n";
    let body = line.repeat(10 * MAX_CODE / line.len());
    let MdBlockKind::Code { code, cut, .. } = only(&parse(&format!("```\n{body}```"))).clone()
    else {
        panic!()
    };
    assert!(cut);
    assert!(code.len() <= MAX_CODE);
    assert!(code.ends_with("code"), "cut at a line end");
}

#[test]
fn a_table_with_inline_code_keeps_columns_and_alignment() {
    let source = "| Name | `cmd` | n |\n|:--|:-:|--:|\n| a | `make test` | 1 |\n| b **bold** | | 22 |\n| short |\n";
    let MdBlockKind::Table {
        alignments,
        header,
        rows,
    } = only(&parse(source)).clone()
    else {
        panic!()
    };
    assert_eq!(
        alignments,
        vec![
            ColumnAlignment::Left,
            ColumnAlignment::Center,
            ColumnAlignment::Right
        ]
    );
    assert_eq!(header[1][0].kind, SpanKind::Code);
    assert_eq!(rows.len(), 3);
    assert!(
        rows.iter().all(|row| row.len() == 3),
        "rows padded to the header"
    );
    assert_eq!(rows[0][1][0].kind, SpanKind::Code);
    assert_eq!(rows[0][1][0].text, "make test");
    assert!(rows[1][0].iter().any(|span| span.bold));
    assert!(rows[2][1].is_empty());
}

#[test]
fn inline_and_display_math() {
    let blocks = parse("Euler: $e^{i\\pi}+1=0$ and\n\n$$\n\\int_0^1 x\\,dx\n$$\n\nafter");
    let MdBlockKind::Paragraph { spans } = &blocks[0].kind else {
        panic!("{blocks:#?}")
    };
    assert!(
        spans
            .iter()
            .any(|span| span.kind == SpanKind::Math && span.text == "e^{i\\pi}+1=0")
    );
    assert!(matches!(&blocks[1].kind, MdBlockKind::Math { tex } if tex == "\\int_0^1 x\\,dx"));
    assert!(matches!(&blocks[2].kind, MdBlockKind::Paragraph { .. }));
}

#[test]
fn display_math_inside_a_paragraph_splits_it() {
    let blocks = parse("before $$x^2$$ after");
    let kinds: Vec<&str> = blocks
        .iter()
        .map(|block| match &block.kind {
            MdBlockKind::Paragraph { .. } => "p",
            MdBlockKind::Math { .. } => "math",
            _ => "other",
        })
        .collect();
    assert_eq!(kinds, vec!["p", "math", "p"]);
}

#[test]
fn unknown_math_passes_through_as_source() {
    // The core can't know what a renderer supports; it keeps the source so
    // the app can show it when drawing fails.
    let blocks = parse("$$\\notacommand{x} \\begin{weird}$$");
    assert!(
        matches!(only(&blocks), MdBlockKind::Math { tex } if tex == "\\notacommand{x} \\begin{weird}")
    );
}

#[test]
fn dollar_amounts_are_not_math() {
    let blocks = parse("It costs $5 and $10 later.");
    let MdBlockKind::Paragraph { spans } = only(&blocks) else {
        panic!()
    };
    assert_eq!(text(spans), "It costs $5 and $10 later.", "{spans:#?}");
}

#[test]
fn a_picture_inside_a_link_keeps_the_link() {
    // The badge pattern: clicking the picture opens the job, not the picture.
    let blocks = parse(
        "[![build passing](https://ci.example.org/badge.svg)](https://ci.example.org/job/42)",
    );
    let MdBlockKind::Image { alt, source, link } = only(&blocks) else {
        panic!("{blocks:#?}")
    };
    assert_eq!(alt, "build passing");
    assert!(
        matches!(source, ImageSource::Remote { url } if url == "https://ci.example.org/badge.svg")
    );
    assert_eq!(link.as_deref(), Some("https://ci.example.org/job/42"));

    // Inside text it becomes a link span to the outer target.
    let blocks =
        parse("see [![badge](https://ci.example.org/b.svg)](https://ci.example.org/job/1) here");
    let MdBlockKind::Paragraph { spans } = only(&blocks) else {
        panic!("{blocks:#?}")
    };
    let badge = spans
        .iter()
        .find(|span| span.text == "badge")
        .expect("badge span");
    assert_eq!(badge.link.as_deref(), Some("https://ci.example.org/job/1"));

    // An outer target that can't be opened is dropped, not trusted.
    let blocks = parse("[![x](https://ci.example.org/x.svg)](javascript:alert(1))");
    assert!(matches!(
        only(&blocks),
        MdBlockKind::Image { link: None, .. }
    ));
}

#[test]
fn images_alone_become_blocks_and_remote_ones_are_not_fetched() {
    let blocks = parse(
        "![chart](out/chart.png)\n\n![logo](https://example.org/a.png)\n\ntext ![inline](https://example.org/b.png) here",
    );
    assert!(
        matches!(&blocks[0].kind, MdBlockKind::Image { alt, source: ImageSource::Unavailable { reference, .. }, .. }
        if alt == "chart" && reference == "out/chart.png")
    );
    assert!(
        matches!(&blocks[1].kind, MdBlockKind::Image { source: ImageSource::Remote { url }, .. }
        if url == "https://example.org/a.png")
    );
    let MdBlockKind::Paragraph { spans } = &blocks[2].kind else {
        panic!()
    };
    assert_eq!(text(spans), "text inline here");
    assert!(
        spans
            .iter()
            .any(|span| span.link.as_deref() == Some("https://example.org/b.png"))
    );
}

#[test]
fn rules_and_raw_html_show() {
    let blocks = parse("a\n\n---\n\n<div>raw</div>\n\nb <span>x</span>");
    assert!(matches!(blocks[1].kind, MdBlockKind::Rule));
    assert!(
        matches!(&blocks[2].kind, MdBlockKind::Paragraph { spans } if text(spans) == "<div>raw</div>")
    );
    assert!(
        matches!(&blocks[3].kind, MdBlockKind::Paragraph { spans } if text(spans) == "b <span>x</span>")
    );
}

#[test]
fn broken_markdown_keeps_its_text() {
    // Unclosed fence while streaming, unclosed emphasis.
    let blocks = parse("**unclosed bold and `tick\n\n```python\nprint(1)");
    let MdBlockKind::Paragraph { spans } = &blocks[0].kind else {
        panic!("{blocks:#?}")
    };
    assert_eq!(text(spans), "**unclosed bold and `tick");
    assert!(matches!(&blocks[1].kind, MdBlockKind::Code { code, .. } if code.contains("print(1)")));
    assert!(parse("").is_empty());
    assert!(parse("   \n\n  ").is_empty());
}

#[test]
fn more_broken_markdown_keeps_its_text() {
    let paragraph = |input: &str| match only(&parse(input)) {
        MdBlockKind::Paragraph { spans } => text(spans),
        other => panic!("{other:#?}"),
    };
    // A stray pipe without a delimiter row is no table.
    assert_eq!(
        paragraph("| stray | pipe\nno table follows"),
        "| stray | pipe no table follows"
    );
    // Display math never closed shows its source, never a gap.
    assert_eq!(
        paragraph("$$\n\\frac{1}{2}\nnever closed"),
        "$$ \\frac{1}{2} never closed"
    );
    // A link never closed stays text and opens nothing.
    let blocks = parse("[unclosed link](https://example.org and more");
    let MdBlockKind::Paragraph { spans } = only(&blocks) else {
        panic!("{blocks:#?}")
    };
    assert_eq!(text(spans), "[unclosed link](https://example.org and more");
    assert!(spans.iter().all(|span| span.link.is_none()));

    // Ragged rows: short ones are filled, so every row has the header's
    // cells (GFM drops cells past the header).
    let blocks = parse("| a | b |\n|---|---|\n| one |\n| x | y | z |");
    let MdBlockKind::Table { header, rows, .. } = only(&blocks) else {
        panic!("{blocks:#?}")
    };
    assert_eq!(header.len(), 2);
    assert!(rows.iter().all(|row| row.len() == 2), "{rows:#?}");
    assert_eq!(text(&rows[0][0]), "one");
    assert_eq!(text(&rows[0][1]), "");
    assert_eq!(
        (text(&rows[1][0]), text(&rows[1][1])),
        ("x".into(), "y".into())
    );

    // A fence never closed inside a quote still shows its code.
    let blocks = parse("> quote\n> ```\n> code in a quote never closed");
    assert_eq!(blocks.len(), 2, "{blocks:#?}");
    assert_eq!((blocks[0].quote, blocks[1].quote), (1, 1));
    assert!(
        matches!(&blocks[1].kind, MdBlockKind::Code { code, .. } if code == "code in a quote never closed")
    );

    // Mixed list markers and uneven indents keep every item and its depth.
    let blocks = parse("1. one\n   - two\n      * three\n  4) four");
    let items: Vec<(u32, String)> = blocks
        .iter()
        .map(|block| match &block.kind {
            MdBlockKind::Paragraph { spans } => (block.depth, text(spans)),
            other => panic!("{other:#?}"),
        })
        .collect();
    assert_eq!(
        items,
        [
            (1, "one".into()),
            (2, "two".into()),
            (3, "three".into()),
            (1, "four".into())
        ]
    );
    assert!(blocks.iter().all(|block| block.marker.is_some()));
}

#[test]
fn local_images_resolve_only_inside_the_chat_folder() {
    let root = tempfile::tempdir().expect("dir");
    let folder = root.path().join("chat");
    std::fs::create_dir_all(folder.join("out")).expect("dir");
    // A 3×2 PNG.
    let png: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R', 0, 0,
        0, 3, 0, 0, 0, 2, 8, 6, 0, 0, 0, 0, 0, 0, 0,
    ];
    std::fs::write(folder.join("out/chart one.png"), png).expect("write");
    std::fs::write(root.path().join("secret.png"), png).expect("write");
    std::fs::write(folder.join("notes.txt"), "not a picture").expect("write");
    let mut blocks = parse(
        "![a](out/chart%20one.png)\n\n![b](../secret.png)\n\n![c](notes.txt)\n\n![d](missing.png)",
    );
    let absolute_outside = root.path().join("secret.png");
    blocks.extend(parse(&format!("![e]({})", absolute_outside.display())));
    resolve_images(&mut blocks, Some(&folder));
    let sources: Vec<&ImageSource> = blocks
        .iter()
        .map(|block| match &block.kind {
            MdBlockKind::Image { source, .. } => source,
            other => panic!("{other:#?}"),
        })
        .collect();
    assert!(
        matches!(sources[0], ImageSource::File { width: 3, height: 2, path } if path.ends_with("chart one.png")),
        "{:?}",
        sources[0]
    );
    for (index, why) in [
        (1, "is outside this chat's folder, so it isn't shown"),
        (2, "isn't a picture that can be shown"),
        (3, "isn't in this chat's folder"),
        (4, "is outside this chat's folder, so it isn't shown"),
    ] {
        assert!(
            matches!(sources[index], ImageSource::Unavailable { note, .. } if note == why),
            "{index}: {:?}",
            sources[index]
        );
    }
    // Without a folder nothing is read.
    let mut blocks = parse("![a](out/chart%20one.png)");
    resolve_images(&mut blocks, None);
    assert!(matches!(
        &blocks[0].kind,
        MdBlockKind::Image {
            source: ImageSource::Unavailable { .. },
            ..
        }
    ));
}

/// A PNG header claiming `width`×`height` pixels: all a size reader looks at.
fn png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    bytes
}

#[test]
fn a_picture_with_too_many_pixels_is_not_shown() {
    // Small on disk, enormous when decoded: the app would run out of memory.
    let folder = tempfile::tempdir().expect("dir");
    std::fs::write(folder.path().join("huge.png"), png(60_000, 60_000)).expect("write");
    std::fs::write(folder.path().join("screen.png"), png(5_120, 2_880)).expect("write");
    let mut blocks = parse("![huge](huge.png)\n\n![screen](screen.png)");
    resolve_images(&mut blocks, Some(folder.path()));
    assert!(
        matches!(
            &blocks[0].kind,
            MdBlockKind::Image {
                source: ImageSource::Unavailable { note, .. },
                ..
            } if note == "is too large to show"
        ),
        "{:?}",
        blocks[0]
    );
    assert!(
        matches!(
            &blocks[1].kind,
            MdBlockKind::Image {
                source: ImageSource::File { width: 5_120, .. },
                ..
            }
        ),
        "a 5K screenshot still shows: {:?}",
        blocks[1]
    );
}

#[test]
fn an_item_that_starts_with_a_list_keeps_its_marker() {
    for (source, outer) in [("1. - a", "1."), ("- - a", "•")] {
        let blocks = parse(source);
        let markers: Vec<(u32, String)> = blocks
            .iter()
            .filter_map(|block| {
                block
                    .marker
                    .as_ref()
                    .map(|m| (block.depth, m.label.clone()))
            })
            .collect();
        assert_eq!(
            markers,
            vec![(1, outer.to_owned()), (2, "•".to_owned())],
            "{source}: {blocks:#?}"
        );
        assert!(
            matches!(&blocks.last().expect("block").kind, MdBlockKind::Paragraph { spans } if text(spans) == "a")
        );
    }
}

#[test]
fn an_image_inside_an_image_keeps_all_its_text() {
    let blocks = parse("![a ![b](c.png) d](e.png)");
    let MdBlockKind::Image { alt, source, .. } = only(&blocks) else {
        panic!("{blocks:#?}")
    };
    assert_eq!(alt, "a b d");
    assert!(matches!(source, ImageSource::Unavailable { reference, .. } if reference == "e.png"));
}

proptest! {
    /// Any input parses without panicking, and no text character of a plain
    /// line (no Markdown syntax) is lost.
    #[test]
    fn any_input_parses(input in "\\PC{0,400}") {
        let _ = parse(&input);
    }

    #[test]
    fn plain_words_survive(words in proptest::collection::vec("[a-zA-Z0-9]{1,12}", 1..40)) {
        let line = words.join(" ");
        let blocks = parse(&line);
        let MdBlockKind::Paragraph { spans } = &blocks[0].kind else { panic!() };
        prop_assert_eq!(text(spans), line);
    }
}

/// The file each span names, by its text.
fn files(blocks: &[MdBlock]) -> Vec<(String, Option<String>)> {
    blocks
        .iter()
        .flat_map(|block| match &block.kind {
            MdBlockKind::Paragraph { spans } | MdBlockKind::Heading { spans, .. } => spans.clone(),
            MdBlockKind::Table { header, rows, .. } => header
                .iter()
                .chain(rows.iter().flatten())
                .flatten()
                .cloned()
                .collect(),
            _ => Vec::new(),
        })
        .map(|span| (span.text, span.file))
        .collect()
}

/// Links to local paths and code spans that are paths name the file only
/// when it exists inside the chat's folder; nothing else names a file.
#[test]
fn spans_name_files_only_inside_the_chats_folder() {
    let root = tempfile::tempdir().expect("dir");
    let folder = root.path().join("chat");
    std::fs::create_dir_all(folder.join("src")).expect("dir");
    std::fs::write(folder.join("src/main.rs"), "fn main() {}").expect("write");
    std::fs::write(folder.join("read me.md"), "# hi").expect("write");
    std::fs::write(root.path().join("secret.txt"), "x").expect("write");
    std::os::unix::fs::symlink(root.path().join("secret.txt"), folder.join("link.txt"))
        .expect("link");
    let main = folder.join("src/main.rs").canonicalize().expect("main");
    let main = main.to_string_lossy().into_owned();
    let readme = folder.join("read me.md").canonicalize().expect("readme");
    let readme = Some(readme.to_string_lossy().into_owned());

    let blocks = Markdown::parse_in(
        &format!(
            "[main](src/main.rs) [line](src/main.rs:12) [col](src/main.rs:12:3) [abs]({main}) \
         [file](file://{main}) [spaced](read%20me.md) [gone](src/gone.rs) [up](../secret.txt) \
         [link](link.txt) [dir](src) [web](https://example.org) [anchor](#top)\n\n\
         `src/main.rs` `src/main.rs:7` `read me.md` `cargo test` `x` `../secret.txt`\n\n\
         | File |\n|---|\n| `src/main.rs` |"
        ),
        Some(&folder),
    )
    .blocks;

    let main = Some(main);
    let named: Vec<(String, Option<String>)> = files(&blocks)
        .into_iter()
        .filter(|(text, _)| !text.trim().is_empty())
        .collect();
    // Spans naming no file merge with the plain text around them.
    let expect = |text: &str, file: &Option<String>| {
        let found = named
            .iter()
            .find(|(t, _)| {
                if file.is_some() {
                    t == text
                } else {
                    t.contains(text)
                }
            })
            .unwrap_or_else(|| panic!("{text}: {named:#?}"));
        assert_eq!(&found.1, file, "{text}");
    };
    for text in [
        "main",
        "line",
        "col",
        "abs",
        "file",
        "src/main.rs",
        "src/main.rs:7",
        "File",
    ] {
        if text == "File" {
            expect(text, &None);
        } else {
            expect(text, &main);
        }
    }
    expect("spaced", &readme);
    // A code span is one word: a name with a space isn't taken as a path.
    expect("read me.md", &None);
    for text in [
        "gone",
        "up",
        "link",
        "dir",
        "web",
        "anchor",
        "cargo test",
        "x",
        "../secret.txt",
    ] {
        expect(text, &None);
    }
    // The web link keeps its link and names no file.
    let web = blocks.iter().find_map(|block| match &block.kind {
        MdBlockKind::Paragraph { spans } => spans.iter().find(|span| span.text == "web").cloned(),
        _ => None,
    });
    assert_eq!(
        web.and_then(|span| span.link).as_deref(),
        Some("https://example.org")
    );
    // The table cell's code span.
    let in_table = files(&blocks[2..]);
    assert!(
        in_table
            .iter()
            .any(|(text, file)| text == "src/main.rs" && *file == main),
        "{in_table:#?}"
    );

    // Without a folder (a mirror) nothing names a file, not even the raw target.
    let blocks = Markdown::parse_in("[main](src/main.rs) `src/main.rs`", None).blocks;
    assert_eq!(blocks, parse("[main](src/main.rs) `src/main.rs`"));
    assert!(
        files(&blocks).iter().all(|(_, file)| file.is_none()),
        "{:#?}",
        files(&blocks)
    );
}
