//! Answers as typed blocks (chat.md, "Readable answers").
//!
//! The core parses Markdown once; every app draws the blocks natively. The
//! blocks are a flat list, not a tree: a block carries its quote depth and
//! list nesting, and the first block of a list item carries the item's
//! marker. Flat lists cross the FFI simply and are what a native layout
//! measures anyway (one part per block).
//!
//! What the parser guarantees, whatever the input:
//! - Every character of text the author wrote shows somewhere; nothing
//!   unknown is dropped (raw HTML shows as its source).
//! - Links carry only `http`, `https` and `mailto` targets; any other
//!   target keeps its text and loses the link.
//! - Remote images are never fetched: they show as a link the user can
//!   click. Local images are resolved against the chat's folder by
//!   [`resolve_images`].
//! - A span names a file (`MdSpan::file`) only when [`resolve_images`]
//!   found it inside the chat's folder: a link to a local path, or a code
//!   span that is one. Apps open it in their previewer, never run it.
//! - A code block keeps at most [`MAX_CODE`] bytes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use pulldown_cmark::{
    Alignment, BrokenLink, CodeBlockKind, CowStr, Event, HeadingLevel, Options, Parser, Tag, TagEnd,
};
use serde::{Deserialize, Serialize};

/// Longest code block kept, in bytes; the rest is cut at a line end.
pub const MAX_CODE: usize = 64 * 1024;

/// A text and the blocks to draw for it. `text` is the source, for copying.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct Markdown {
    pub text: String,
    pub blocks: Vec<MdBlock>,
}

impl Markdown {
    /// Marks the commands the user can run (D39).
    pub(crate) fn offer_commands(&mut self) {
        for block in &mut self.blocks {
            if let MdBlockKind::Code {
                language,
                code,
                cut,
                runs,
            } = &mut block.kind
            {
                *runs = crate::commands::offer::is_command(language.as_deref(), code, *cut);
            }
        }
    }

    /// Whether the user can run `command` from here: it is a whole block of
    /// this text. Then the languages of the blocks that have it.
    pub(crate) fn offers(&self, command: &str) -> Option<Vec<&str>> {
        let languages: Vec<&str> = (self.blocks.iter())
            .filter_map(|block| match &block.kind {
                MdBlockKind::Code {
                    language: Some(language),
                    code,
                    runs: true,
                    ..
                } if code == command => Some(language.as_str()),
                _ => None,
            })
            .collect();
        (!languages.is_empty()).then_some(languages)
    }

    /// Parsed without a folder: no span names a file.
    pub fn parse(text: &str) -> Self {
        Self::parse_at(text, &Places::default())
    }

    /// The text as it is, when it can't be parsed.
    fn plain(text: &str) -> Self {
        Markdown {
            text: text.to_owned(),
            blocks: vec![MdBlock {
                quote: 0,
                depth: 0,
                marker: None,
                kind: MdBlockKind::Paragraph {
                    spans: vec![MdSpan {
                        text: text.to_owned(),
                        ..MdSpan::default()
                    }],
                },
            }],
        }
    }

    /// Parsed, with pictures and files resolved against the chat's
    /// `folder` ([`resolve_images`]).
    pub fn parse_in(text: &str, folder: Option<&Path>) -> Self {
        Self::parse_at(text, &Places::new(folder.map(Path::to_owned)))
    }

    /// Parsed, with pictures and files looked for in `places`.
    pub(crate) fn parse_at(text: &str, places: &Places) -> Self {
        let blocks = aitvaras_contain::caught_now(|| {
            let mut blocks = parse_with(text, &Definitions::new()).0;
            places.resolve(&mut blocks);
            blocks
        });
        match blocks {
            Ok(blocks) => Markdown {
                text: text.to_owned(),
                blocks,
            },
            Err(_) => Self::plain(text),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct MdBlock {
    /// Block quotes around it.
    pub quote: u32,
    /// Lists around it: 0 outside a list, 1 in a top-level item.
    pub depth: u32,
    /// Set on the first block of a list item.
    pub marker: Option<ListMarker>,
    pub kind: MdBlockKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ListMarker {
    /// "•" or the item's number with its delimiter ("3.").
    pub label: String,
    /// A task item's box.
    pub checked: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum MdBlockKind {
    Paragraph {
        spans: Vec<MdSpan>,
    },
    Heading {
        /// 1 to 6.
        level: u8,
        spans: Vec<MdSpan>,
    },
    Code {
        /// The fence's first word, if any.
        language: Option<String>,
        code: String,
        /// Whether the end was cut off at [`MAX_CODE`].
        cut: bool,
        /// A command the agent suggests, which the user can run (D39). Set
        /// only in a stored answer of a chat on this device.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[cfg_attr(feature = "ffi", uniffi(default))]
        runs: bool,
    },
    /// Display math, as LaTeX. An app that can't draw it shows the source.
    Math {
        tex: String,
    },
    Table {
        alignments: Vec<ColumnAlignment>,
        header: Vec<Vec<MdSpan>>,
        /// Each row has as many cells as `header`.
        rows: Vec<Vec<Vec<MdSpan>>>,
    },
    Image {
        alt: String,
        source: ImageSource,
        /// Where a click goes when the picture sits inside a link (a
        /// badge): an `http`, `https` or `mailto` target.
        link: Option<String>,
    },
    Rule,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum ColumnAlignment {
    Natural,
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ImageSource {
    /// A picture file in the chat's folder, with its size in pixels.
    File {
        path: String,
        width: u32,
        height: u32,
    },
    /// The same on the device that runs the chat. `open_picture` brings it
    /// here, which the app does by itself when it is `small` and the
    /// connection isn't metered.
    Elsewhere {
        reference: String,
        width: u32,
        height: u32,
        bytes: u64,
        /// Another one after the file changed.
        version: String,
        small: bool,
    },
    /// On the web: never fetched by itself, shown as a link.
    Remote { url: String },
    /// Not shown. `note` says why and reads on from the reference: "a.png
    /// isn't in this chat's folder".
    Unavailable {
        reference: String,
        #[serde(default)]
        note: String,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum SpanKind {
    #[default]
    Text,
    Code,
    /// Inline math, as LaTeX.
    Math,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct MdSpan {
    pub text: String,
    pub kind: SpanKind,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    /// An `http`, `https` or `mailto` target.
    pub link: Option<String>,
    /// An existing file in the chat's folder that the span names, as a
    /// full path: a link's local target, or a code span's text. Parsing
    /// keeps a link's local target here; [`resolve_images`] replaces it
    /// with the file or removes it, and only then may an app use it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

impl MdSpan {
    fn same_style(&self, other: &MdSpan) -> bool {
        self.kind == other.kind
            && self.bold == other.bold
            && self.italic == other.italic
            && self.strike == other.strike
            && self.link == other.link
            && self.file == other.file
    }
}

/// Whether a link target may be opened on click.
pub fn is_openable(target: &str) -> bool {
    let lower = target.trim_start().to_ascii_lowercase();
    ["http://", "https://", "mailto:"]
        .iter()
        .any(|scheme| lower.starts_with(scheme))
}

/// A link target that may name a file: no scheme, or `file:`.
fn is_local(target: &str) -> bool {
    let target = target.trim();
    if target.is_empty() || target.starts_with('#') {
        return false;
    }
    if target.to_ascii_lowercase().starts_with("file:") {
        return true;
    }
    // `scheme:` before any slash is another kind of link; `a.rs:12` is a
    // path with a line.
    match target.split_once(':') {
        Some((head, tail)) => {
            head.contains('/')
                || tail
                    .split(':')
                    .all(|part| part.bytes().all(|b| b.is_ascii_digit()))
        }
        None => true,
    }
}

fn is_remote(target: &str) -> bool {
    let lower = target.trim_start().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// Parses `text` without a folder: pictures stay unavailable and no span
/// names a file. [`resolve_images`] resolves the raw blocks of
/// [`parse_with`] instead.
pub fn parse(text: &str) -> Vec<MdBlock> {
    let mut blocks = parse_with(text, &Definitions::new()).0;
    resolve_images(&mut blocks, None);
    blocks
}

pub(crate) const OPTIONS: Options = Options::ENABLE_TABLES
    .union(Options::ENABLE_STRIKETHROUGH)
    .union(Options::ENABLE_TASKLISTS)
    .union(Options::ENABLE_MATH);

/// Link reference definitions (`[label]: target`), by normalized label.
pub(crate) type Definitions = HashMap<String, String>;

/// Parses `text` with the link definitions of the text before it, and
/// returns the blocks and the definitions `text` adds. Streaming answers
/// are parsed in pieces; this keeps `[x]` working in a later piece.
pub(crate) fn parse_with(text: &str, known: &Definitions) -> (Vec<MdBlock>, Definitions) {
    let mut lookup = |link: BrokenLink<'_>| {
        known
            .get(&label(&link.reference))
            .map(|target| (CowStr::from(target.clone()), CowStr::from("")))
    };
    let mut parser = Parser::new_with_broken_link_callback(text, OPTIONS, Some(&mut lookup));
    let mut builder = Builder::default();
    for event in parser.by_ref() {
        builder.event(event);
    }
    let added = parser
        .reference_definitions()
        .iter()
        .map(|(name, definition)| (label(name), definition.dest.to_string()))
        .collect();
    (builder.finish(), added)
}

/// A link label as CommonMark compares them: case and runs of white space
/// don't matter.
fn label(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Inline content before it becomes blocks: images are pulled out of
/// paragraphs that hold nothing else.
#[derive(Debug)]
enum Inline {
    Span(MdSpan),
    Image {
        alt: String,
        url: String,
        /// The link around it, if any.
        link: Option<String>,
    },
}

#[derive(Debug)]
struct ListLevel {
    /// The next item's number, for an ordered list.
    next: Option<u64>,
}

#[derive(Debug, Default)]
struct TableBuilder {
    alignments: Vec<ColumnAlignment>,
    header: Vec<Vec<MdSpan>>,
    rows: Vec<Vec<Vec<MdSpan>>>,
    in_head: bool,
}

#[derive(Debug)]
enum Container {
    Paragraph,
    Heading(u8),
    Cell,
    Code {
        language: Option<String>,
        code: String,
    },
    Html(String),
}

#[derive(Debug, Default)]
struct Builder {
    blocks: Vec<MdBlock>,
    quote: u32,
    lists: Vec<ListLevel>,
    /// The marker for the next block, set by an item's start.
    marker: Option<ListMarker>,
    container: Option<Container>,
    inlines: Vec<Inline>,
    bold: u32,
    italic: u32,
    strike: u32,
    links: Vec<Option<String>>,
    /// Local targets of the links being read, as written.
    files: Vec<Option<String>>,
    /// Alt text and target of the images being read, innermost last (an
    /// image's alt text can hold another image).
    images: Vec<(String, String)>,
    table: Option<TableBuilder>,
}

impl Builder {
    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => self.text(&text, SpanKind::Text),
            Event::Code(text) => self.text(&text, SpanKind::Code),
            Event::InlineMath(text) => self.text(&text, SpanKind::Math),
            Event::DisplayMath(tex) => {
                if self.in_cell() {
                    self.text(&tex, SpanKind::Math);
                } else {
                    // Display math splits its paragraph: the text before
                    // and after stay paragraphs.
                    let kind = self.take_container_kind();
                    self.flush_inlines(kind.as_ref());
                    self.push(MdBlockKind::Math {
                        tex: tex.trim().to_owned(),
                    });
                    self.container = kind;
                }
            }
            Event::Html(html) => match &mut self.container {
                Some(Container::Html(source)) => source.push_str(&html),
                _ => self.text(&html, SpanKind::Text),
            },
            Event::InlineHtml(html) => self.text(&html, SpanKind::Text),
            Event::FootnoteReference(label) => self.text(&format!("[^{label}]"), SpanKind::Text),
            Event::SoftBreak => self.text(" ", SpanKind::Text),
            Event::HardBreak => self.text("\n", SpanKind::Text),
            Event::Rule => self.push(MdBlockKind::Rule),
            Event::TaskListMarker(checked) => {
                if let Some(marker) = &mut self.marker {
                    marker.checked = Some(checked);
                }
            }
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph => self.open(Container::Paragraph),
            Tag::Heading { level, .. } => self.open(Container::Heading(heading_level(level))),
            Tag::BlockQuote(_) => {
                self.flush_tight_item();
                self.quote += 1;
            }
            Tag::CodeBlock(kind) => {
                self.flush_tight_item();
                let language = match kind {
                    CodeBlockKind::Fenced(info) => info
                        .split_whitespace()
                        .next()
                        .filter(|word| !word.is_empty())
                        .map(str::to_owned),
                    CodeBlockKind::Indented => None,
                };
                self.container = Some(Container::Code {
                    language,
                    code: String::new(),
                });
            }
            Tag::HtmlBlock => {
                self.flush_tight_item();
                self.container = Some(Container::Html(String::new()));
            }
            Tag::List(start) => {
                self.flush_tight_item();
                // An item that starts with a list keeps its own marker.
                if self.marker.is_some() {
                    self.push(MdBlockKind::Paragraph { spans: Vec::new() });
                }
                self.lists.push(ListLevel { next: start });
            }
            Tag::Item => {
                self.flush_tight_item();
                let label = match self.lists.last_mut() {
                    Some(ListLevel { next: Some(number) }) => {
                        let label = format!("{number}.");
                        *number += 1;
                        label
                    }
                    _ => "•".to_owned(),
                };
                self.marker = Some(ListMarker {
                    label,
                    checked: None,
                });
            }
            Tag::Table(alignments) => {
                self.flush_tight_item();
                self.table = Some(TableBuilder {
                    alignments: alignments.into_iter().map(column_alignment).collect(),
                    ..TableBuilder::default()
                });
            }
            Tag::TableHead => {
                if let Some(table) = &mut self.table {
                    table.in_head = true;
                }
            }
            Tag::TableRow => {
                if let Some(table) = &mut self.table {
                    table.rows.push(Vec::new());
                }
            }
            Tag::TableCell => self.container = Some(Container::Cell),
            Tag::Emphasis => self.italic += 1,
            Tag::Strong => self.bold += 1,
            Tag::Strikethrough => self.strike += 1,
            Tag::Link { dest_url, .. } => {
                let openable = is_openable(&dest_url);
                self.links.push(openable.then(|| dest_url.to_string()));
                self.files
                    .push((!openable && is_local(&dest_url)).then(|| dest_url.to_string()));
            }
            Tag::Image { dest_url, .. } => self.images.push((String::new(), dest_url.to_string())),
            // Not enabled; their text still arrives as text.
            Tag::FootnoteDefinition(_)
            | Tag::DefinitionList
            | Tag::DefinitionListTitle
            | Tag::DefinitionListDefinition
            | Tag::MetadataBlock(_)
            | Tag::Superscript
            | Tag::Subscript => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph | TagEnd::Heading(_) => {
                let kind = self.container.take();
                self.flush_inlines(kind.as_ref());
            }
            TagEnd::BlockQuote(_) => {
                self.flush_tight_item();
                self.quote = self.quote.saturating_sub(1);
            }
            TagEnd::CodeBlock => {
                if let Some(Container::Code { language, code }) = self.container.take() {
                    let code = code.strip_suffix('\n').unwrap_or(&code);
                    let (code, cut) = cap_code(code);
                    self.push(MdBlockKind::Code {
                        language,
                        code,
                        cut,
                        runs: false,
                    });
                }
            }
            TagEnd::HtmlBlock => {
                if let Some(Container::Html(source)) = self.container.take() {
                    let source = source.trim_end();
                    if !source.is_empty() {
                        let spans = vec![MdSpan {
                            text: source.to_owned(),
                            ..MdSpan::default()
                        }];
                        self.push(MdBlockKind::Paragraph { spans });
                    }
                }
            }
            TagEnd::List(_) => {
                self.flush_tight_item();
                self.lists.pop();
            }
            TagEnd::Item => {
                self.flush_tight_item();
                // An empty item still shows its marker.
                if self.marker.is_some() {
                    self.push(MdBlockKind::Paragraph { spans: Vec::new() });
                }
            }
            TagEnd::Table => {
                if let Some(table) = self.table.take() {
                    let width = table
                        .alignments
                        .len()
                        .max(table.header.len())
                        .max(table.rows.iter().map(Vec::len).max().unwrap_or(0));
                    let mut header = table.header;
                    header.resize(width, Vec::new());
                    let mut alignments = table.alignments;
                    alignments.resize(width, ColumnAlignment::Natural);
                    let rows = table
                        .rows
                        .into_iter()
                        .map(|mut row| {
                            row.resize(width, Vec::new());
                            row
                        })
                        .collect();
                    self.push(MdBlockKind::Table {
                        alignments,
                        header,
                        rows,
                    });
                }
            }
            TagEnd::TableHead => {
                if let Some(table) = &mut self.table {
                    table.in_head = false;
                }
            }
            TagEnd::TableRow => {}
            TagEnd::TableCell => {
                self.container = None;
                let spans = self.take_spans();
                if let Some(table) = &mut self.table {
                    if table.in_head {
                        table.header.push(spans);
                    } else if let Some(row) = table.rows.last_mut() {
                        row.push(spans);
                    }
                }
            }
            TagEnd::Emphasis => self.italic = self.italic.saturating_sub(1),
            TagEnd::Strong => self.bold = self.bold.saturating_sub(1),
            TagEnd::Strikethrough => self.strike = self.strike.saturating_sub(1),
            TagEnd::Link => {
                self.links.pop();
                self.files.pop();
            }
            TagEnd::Image => {
                if let Some((alt, url)) = self.images.pop() {
                    match self.images.last_mut() {
                        Some((outer, _)) => outer.push_str(&alt),
                        None => {
                            // Only the innermost link: an outer target that
                            // can't be opened is `None` and stays dropped.
                            let link = self.links.last().cloned().flatten();
                            self.inlines.push(Inline::Image { alt, url, link });
                        }
                    }
                }
            }
            TagEnd::FootnoteDefinition
            | TagEnd::DefinitionList
            | TagEnd::DefinitionListTitle
            | TagEnd::DefinitionListDefinition
            | TagEnd::MetadataBlock(_)
            | TagEnd::Superscript
            | TagEnd::Subscript => {}
        }
    }

    fn open(&mut self, container: Container) {
        self.flush_tight_item();
        self.container = Some(container);
    }

    fn in_cell(&self) -> bool {
        matches!(self.container, Some(Container::Cell))
    }

    fn take_container_kind(&mut self) -> Option<Container> {
        match self.container.take() {
            Some(Container::Heading(level)) => Some(Container::Heading(level)),
            Some(Container::Paragraph) => Some(Container::Paragraph),
            other => {
                self.container = other;
                None
            }
        }
    }

    fn text(&mut self, text: &str, kind: SpanKind) {
        match &mut self.container {
            Some(Container::Code { code, .. }) => {
                code.push_str(text);
                return;
            }
            Some(Container::Html(source)) => {
                source.push_str(text);
                return;
            }
            _ => {}
        }
        if let Some((alt, _)) = self.images.last_mut() {
            alt.push_str(text);
            return;
        }
        let span = MdSpan {
            text: text.to_owned(),
            kind,
            bold: self.bold > 0,
            italic: self.italic > 0,
            strike: self.strike > 0,
            link: self.links.iter().rev().find_map(Clone::clone),
            file: self.files.iter().rev().find_map(Clone::clone),
        };
        if let Some(Inline::Span(last)) = self.inlines.last_mut()
            && kind == SpanKind::Text
            && last.same_style(&span)
        {
            last.text.push_str(&span.text);
            return;
        }
        self.inlines.push(Inline::Span(span));
    }

    /// Text of a tight list item arrives without a paragraph around it:
    /// it ends where the next block starts.
    fn flush_tight_item(&mut self) {
        if self.container.is_none() && !self.inlines.is_empty() && self.table.is_none() {
            self.flush_inlines(Some(&Container::Paragraph));
        }
    }

    /// The spans read so far, with images as links.
    fn take_spans(&mut self) -> Vec<MdSpan> {
        let mut spans: Vec<MdSpan> = Vec::new();
        for inline in self.inlines.drain(..) {
            let span = match inline {
                Inline::Span(span) => span,
                Inline::Image { alt, url, link } => image_link(alt, url, link),
            };
            match spans.last_mut() {
                Some(last) if span.kind == SpanKind::Text && last.same_style(&span) => {
                    last.text.push_str(&span.text);
                }
                _ => spans.push(span),
            }
        }
        spans
    }

    fn flush_inlines(&mut self, container: Option<&Container>) {
        let level = match container {
            Some(Container::Heading(level)) => Some(*level),
            _ => None,
        };
        if level.is_none() && self.only_images() {
            let images: Vec<_> = self
                .inlines
                .drain(..)
                .filter_map(|inline| match inline {
                    Inline::Image { alt, url, link } => Some((alt, url, link)),
                    Inline::Span(_) => None,
                })
                .collect();
            for (alt, url, link) in images {
                let source = if is_remote(&url) {
                    ImageSource::Remote { url }
                } else {
                    ImageSource::Unavailable {
                        reference: url,
                        note: MISSING.into(),
                    }
                };
                self.push(MdBlockKind::Image { alt, source, link });
            }
            return;
        }
        let mut spans = self.take_spans();
        trim_spans(&mut spans);
        if spans.is_empty() && level.is_none() {
            return;
        }
        self.push(match level {
            Some(level) => MdBlockKind::Heading { level, spans },
            None => MdBlockKind::Paragraph { spans },
        });
    }

    /// Whether the inline content is one or more images and blanks.
    fn only_images(&self) -> bool {
        let mut any = false;
        for inline in &self.inlines {
            match inline {
                Inline::Image { .. } => any = true,
                Inline::Span(span)
                    if span.kind == SpanKind::Text && span.text.trim().is_empty() => {}
                Inline::Span(_) => return false,
            }
        }
        any
    }

    fn push(&mut self, kind: MdBlockKind) {
        self.blocks.push(MdBlock {
            quote: self.quote,
            depth: u32::try_from(self.lists.len()).unwrap_or(u32::MAX),
            marker: self.marker.take(),
            kind,
        });
    }

    fn finish(mut self) -> Vec<MdBlock> {
        // Unclosed constructs keep their text.
        if let Some(Container::Code { language, code }) = self.container.take() {
            let (code, cut) = cap_code(&code);
            self.push(MdBlockKind::Code {
                language,
                code,
                cut,
                runs: false,
            });
        }
        if !self.inlines.is_empty() {
            self.flush_inlines(Some(&Container::Paragraph));
        }
        self.blocks
    }
}

/// A picture inside text: its alt text, linking to the link around it, or
/// else to the picture itself.
fn image_link(alt: String, url: String, link: Option<String>) -> MdSpan {
    let text = if alt.trim().is_empty() {
        url.clone()
    } else {
        alt
    };
    MdSpan {
        text,
        link: link.or_else(|| is_openable(&url).then_some(url)),
        ..MdSpan::default()
    }
}

/// Drops blanks at the start and end of a paragraph.
fn trim_spans(spans: &mut Vec<MdSpan>) {
    if let Some(first) = spans.first_mut()
        && first.kind == SpanKind::Text
    {
        first.text = first.text.trim_start().to_owned();
    }
    if let Some(last) = spans.last_mut()
        && last.kind == SpanKind::Text
    {
        last.text = last.text.trim_end().to_owned();
    }
    spans.retain(|span| !span.text.is_empty());
}

fn cap_code(code: &str) -> (String, bool) {
    if code.len() <= MAX_CODE {
        return (code.to_owned(), false);
    }
    let mut end = MAX_CODE;
    while !code.is_char_boundary(end) {
        end -= 1;
    }
    let end = code[..end].rfind('\n').unwrap_or(end);
    (code[..end].to_owned(), true)
}

fn heading_level(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn column_alignment(alignment: Alignment) -> ColumnAlignment {
    match alignment {
        Alignment::None => ColumnAlignment::Natural,
        Alignment::Left => ColumnAlignment::Left,
        Alignment::Center => ColumnAlignment::Center,
        Alignment::Right => ColumnAlignment::Right,
    }
}

/// Largest picture file read for its size; bigger files show as
/// unavailable instead of being read.
pub(crate) const MAX_IMAGE_FILE: u64 = 64 * 1024 * 1024;

/// Up to here a picture on another device comes without being asked for.
pub(crate) const SMALL_IMAGE_FILE: u64 = 2 * 1024 * 1024;

/// Most pixels a picture may have to be shown (a 6K screen is 20 million).
/// A small file can claim far more and decode to gigabytes.
pub const MAX_IMAGE_PIXELS: u64 = 64_000_000;

const MISSING: &str = "isn't in this chat's folder";
const OUTSIDE: &str = "is outside this chat's folder, so it isn't shown";
const NO_PICTURE: &str = "isn't a picture that can be shown";
const TOO_LARGE: &str = "is too large to show";
const NO_FOLDER: &str = "can't be shown, since this chat's folder isn't there";
const ELSEWHERE: &str = "is on the device that runs this chat";

/// Where an answer's pictures and files are looked for: in the chat's folder,
/// then in those the agent worked in. Whatever a reference says, only what is
/// really inside the chat's folder (after symlinks) is ever named.
#[derive(Clone, Debug, Default)]
pub(crate) struct Places {
    folder: Option<PathBuf>,
    /// `folder` without symlinks, if it is there.
    root: Option<PathBuf>,
    /// Relative ones count from `root`.
    worked: Vec<String>,
    shown: Shown,
}

/// Where the app is that shows this.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Shown {
    /// On the device with the files.
    #[default]
    Here,
    /// On another one, which can ask for the pictures.
    OverMesh,
    /// Where the files can't be had at all.
    Nowhere,
}

impl Places {
    pub(crate) fn new(folder: Option<PathBuf>) -> Self {
        Places {
            root: folder
                .as_deref()
                .and_then(|folder| folder.canonicalize().ok()),
            folder,
            ..Places::default()
        }
    }

    /// For an app that can open none of the files, such as a copy's.
    pub(crate) fn elsewhere(self) -> Self {
        Places {
            shown: Shown::Nowhere,
            ..self
        }
    }

    /// For an app on another device, which can ask for the pictures.
    pub(crate) fn over_mesh(self) -> Self {
        Places {
            shown: Shown::OverMesh,
            ..self
        }
    }

    /// The file of a picture that shows.
    pub(crate) fn picture_file(&self, reference: &str) -> Option<PathBuf> {
        match self.picture(reference) {
            Ok(ImageSource::File { path, .. }) => Some(path.into()),
            _ => None,
        }
    }

    /// Also looks in these folders, in this order.
    pub(crate) fn and_worked_in(&self, worked: Vec<String>) -> Self {
        Places {
            worked,
            ..self.clone()
        }
    }

    /// Whether a file that is missing now may still be found.
    pub(crate) fn can_change(&self) -> bool {
        self.folder.is_some()
    }

    /// Turns references to local pictures into files with their size.
    /// Anything else stays unavailable and says why: an answer can't make the
    /// app read a file outside the chat.
    ///
    /// Spans get the same treatment: a link's local target, or a code span
    /// whose text is a path, becomes the file it names, and anything else
    /// names no file.
    pub(crate) fn resolve(&self, blocks: &mut [MdBlock]) {
        for block in blocks {
            match &mut block.kind {
                MdBlockKind::Image { source, .. } => {
                    if let ImageSource::Unavailable { reference, note } = source {
                        match self.picture(reference) {
                            Ok(found) => match self.shown {
                                Shown::Here => *source = found,
                                Shown::OverMesh => {
                                    if let Some(there) = on_request(reference, &found) {
                                        *source = there;
                                    }
                                }
                                Shown::Nowhere => *note = ELSEWHERE.into(),
                            },
                            Err(why) => *note = why.into(),
                        }
                    }
                }
                MdBlockKind::Paragraph { spans } | MdBlockKind::Heading { spans, .. } => {
                    resolve_spans(spans, self);
                }
                MdBlockKind::Table { header, rows, .. } => {
                    for cell in header.iter_mut().chain(rows.iter_mut().flatten()) {
                        resolve_spans(cell, self);
                    }
                }
                _ => {}
            }
        }
    }

    /// The chat's folder, then where the agent worked.
    fn bases<'a>(&'a self, root: &'a Path) -> impl Iterator<Item = PathBuf> + 'a {
        std::iter::once(root.to_owned()).chain(self.worked.iter().map(|at| root.join(at)))
    }

    fn picture(&self, reference: &str) -> Result<ImageSource, &'static str> {
        let Some(root) = self.root.as_deref() else {
            return Err(match (&self.folder, self.shown) {
                (Some(_), _) => NO_FOLDER,
                (None, Shown::Nowhere) => ELSEWHERE,
                (None, _) => MISSING,
            });
        };
        let reference = reference.strip_prefix("file://").unwrap_or(reference);
        let decoded = percent_decode(reference);
        // As written first: a file's name may hold a `%`.
        let spellings =
            std::iter::once(reference).chain((decoded != reference).then_some(decoded.as_str()));
        let mut why = MISSING;
        for base in self.bases(root) {
            for path in spellings.clone() {
                match picture_at(&base.join(path), root) {
                    Ok(found) => return Ok(found),
                    // The first that says more than "missing".
                    Err(other) if why == MISSING => why = other,
                    Err(_) => {}
                }
            }
        }
        Err(why)
    }

    fn file(&self, reference: &str) -> Option<String> {
        let root = self.root.as_deref().filter(|_| self.shown == Shown::Here)?;
        self.bases(root)
            .find_map(|base| resolve_from(reference, &base, root))
    }
}

/// A picture found here, for an app on another device: without its path.
fn on_request(reference: &str, found: &ImageSource) -> Option<ImageSource> {
    let ImageSource::File {
        path,
        width,
        height,
    } = found
    else {
        return None;
    };
    let metadata = std::fs::metadata(path).ok()?;
    let changed = metadata
        .modified()
        .ok()
        .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |at| at.as_millis());
    Some(ImageSource::Elsewhere {
        reference: reference.to_owned(),
        width: *width,
        height: *height,
        bytes: metadata.len(),
        version: format!("{}-{changed}", metadata.len()),
        small: metadata.len() <= SMALL_IMAGE_FILE,
    })
}

/// Whether the file at `path` is a picture an app may decode. It came from
/// another device, which may have measured something else.
pub(crate) fn is_picture(path: &Path) -> bool {
    let root = path.parent().and_then(|folder| folder.canonicalize().ok());
    root.is_some_and(|root| picture_at(path, &root).is_ok())
}

/// Whether a picture that isn't shown may turn up in the chat's folder.
pub(crate) fn may_turn_up(source: &ImageSource) -> bool {
    matches!(source, ImageSource::Unavailable { note, .. } if note != ELSEWHERE)
}

/// [`Places::resolve`] in one folder.
pub fn resolve_images(blocks: &mut [MdBlock], folder: Option<&Path>) {
    Places::new(folder.map(Path::to_owned)).resolve(blocks);
}

fn resolve_spans(spans: &mut [MdSpan], places: &Places) {
    for span in spans {
        let named = match (span.file.take(), span.kind) {
            (Some(target), _) => Some(target),
            (None, SpanKind::Code) if looks_like_path(&span.text) => Some(span.text.clone()),
            _ => None,
        };
        span.file = named.and_then(|named| places.file(&named));
    }
}

/// Code that could be a path: one word with a slash or a dot in it.
fn looks_like_path(text: &str) -> bool {
    let text = text.trim();
    !text.is_empty()
        && text.len() <= 1024
        && !text.contains(char::is_whitespace)
        && (text.contains('/') || text.contains('.'))
}

/// `reference` (a link target or a path) as an existing file inside
/// `folder` (already canonical), after symlinks. It is tried as written
/// first, since a file's name may hold `#`, `?` or `%`; then as a link
/// target, percent-decoded and without its fragment or query. A reference
/// that isn't a file as written may end in `:line` or `:line:column`, as
/// agents cite code.
pub(crate) fn resolve_file(reference: &str, folder: &Path) -> Option<String> {
    resolve_from(reference, folder, folder)
}

/// [`resolve_file`] for a reference that counts from `base`. The file must be
/// inside `root` all the same.
fn resolve_from(reference: &str, base: &Path, root: &Path) -> Option<String> {
    let reference = reference.trim();
    let reference = reference.strip_prefix("file://").unwrap_or(reference);
    let find = |path: &str| -> Option<String> {
        if path.is_empty() {
            return None;
        }
        let file = base.join(path).canonicalize().ok()?;
        (file.starts_with(root) && file.is_file()).then(|| file.to_string_lossy().into_owned())
    };
    let cited = |path: &str| -> Option<String> {
        if let Some(file) = find(path) {
            return Some(file);
        }
        let mut rest = path;
        for _ in 0..2 {
            let (head, tail) = rest.rsplit_once(':')?;
            if tail.is_empty() || !tail.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            rest = head;
            if let Some(file) = find(rest) {
                return Some(file);
            }
        }
        None
    };
    let decoded = percent_decode(reference);
    let target = percent_decode(reference.split(['#', '?']).next().unwrap_or(reference));
    cited(reference)
        .or_else(|| (decoded != reference).then(|| cited(&decoded)).flatten())
        .or_else(|| (target != decoded).then(|| cited(&target)).flatten())
}

/// The picture at `path`, if it is inside `root`, or why it isn't shown.
fn picture_at(path: &Path, root: &Path) -> Result<ImageSource, &'static str> {
    let path = path.canonicalize().map_err(|_| MISSING)?;
    if !path.starts_with(root) {
        return Err(OUTSIDE);
    }
    let metadata = std::fs::metadata(&path).map_err(|_| MISSING)?;
    if !metadata.is_file() {
        return Err(NO_PICTURE);
    }
    if metadata.len() > MAX_IMAGE_FILE {
        return Err(TOO_LARGE);
    }
    let size = imagesize::size(&path).map_err(|_| NO_PICTURE)?;
    let (Ok(width), Ok(height)) = (u32::try_from(size.width), u32::try_from(size.height)) else {
        return Err(TOO_LARGE);
    };
    match u64::from(width) * u64::from(height) {
        0 => Err(NO_PICTURE),
        pixels if pixels > MAX_IMAGE_PIXELS => Err(TOO_LARGE),
        _ => Ok(ImageSource::File {
            path: path.to_string_lossy().into_owned(),
            width,
            height,
        }),
    }
}

/// `%20` and friends in a Markdown link target, as UTF-8.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && let (Some(high), Some(low)) = (
                bytes.get(index + 1).and_then(|b| (*b as char).to_digit(16)),
                bytes.get(index + 2).and_then(|b| (*b as char).to_digit(16)),
            )
        {
            out.push(u8::try_from(high * 16 + low).unwrap_or(b'?'));
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod places_tests {
    use super::*;

    /// Where the agent worked adds places to look in, and no way out of the
    /// chat's folder: not for a picture, a link or a code span.
    #[test]
    fn a_folder_worked_in_never_leads_outside() {
        let root = tempfile::tempdir().unwrap();
        for dir in ["chat/site", "chat-old", "other"] {
            std::fs::create_dir_all(root.path().join(dir)).unwrap();
        }
        for file in ["secret.txt", "other/secret.txt", "chat-old/secret.txt"] {
            std::fs::write(root.path().join(file), "x").unwrap();
        }
        std::fs::write(root.path().join("chat/site/in.txt"), "x").unwrap();
        let folder = root.path().join("chat");
        let absolute = root.path().join("other").to_string_lossy().into_owned();
        let named = |worked: &str, text: &str| {
            let places = Places::new(Some(folder.clone())).and_worked_in(vec![worked.into()]);
            let blocks = Markdown::parse_at(text, &places).blocks;
            let MdBlockKind::Paragraph { spans } = &blocks[0].kind else {
                panic!("a paragraph");
            };
            spans[0].file.clone()
        };
        assert!(named("site", "`in.txt`").is_some());
        for worked in ["..", "../chat-old", "../other", absolute.as_str(), "/"] {
            for text in ["`secret.txt`", "[s](secret.txt)", "[s](%2e/secret.txt)"] {
                assert_eq!(named(worked, text), None, "{worked} {text}");
            }
        }
        assert_eq!(named("site", "[s](%2e%2e/%2e%2e/secret.txt)"), None);
    }
}
