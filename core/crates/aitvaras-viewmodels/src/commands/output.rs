//! What a command printed, as plain lines with a fixed set of styles.
//!
//! The output comes from any program, so it is never passed on as it is. A
//! terminal emulator reads it here; an app gets text, colors and a cursor.
//! Titles, clipboard writes, links and everything else a sequence can ask
//! for are dropped, and a question to the terminal gets no answer: the
//! answer would be typed into the program.
//!
//! Everything has a limit: the size of the screen, the lines and the bytes
//! kept, and the length of an unfinished sequence (see `Cargo.toml`).

use std::collections::VecDeque;
use std::num::NonZeroU16;

use aitvaras_contain::caught_now;
use aitvaras_sandbox::terminal::Size;
use vt100::capture::{BasicFormattedCaptureState, RowContents};

use super::offer::is_hidden;

/// Lines kept above the screen.
pub(crate) const MAX_LINES: usize = 5_000;
/// What they may take in memory, about.
const MAX_BYTES: usize = 8 * 1024 * 1024;
/// Rows the emulator keeps itself, for a panel that grows: as many as the
/// largest screen has.
const REACH: usize = 300;
/// Read at once, between two looks of a panel.
const SLICE: usize = 512;

/// One of the terminal's sixteen colors, which an app maps to its tokens, or
/// a color as it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum TerminalColor {
    Named { index: u8 },
    Rgb { red: u8, green: u8, blue: u8 },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase", default)]
pub struct TerminalStyle {
    /// `None`: the terminal's own.
    pub color: Option<TerminalColor>,
    pub background: Option<TerminalColor>,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    /// Color and background change places.
    pub inverse: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct TerminalSpan {
    pub text: String,
    pub style: TerminalStyle,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct TerminalLine {
    pub spans: Vec<TerminalSpan>,
    /// The next line continues this one: the screen was too narrow.
    pub wrapped: bool,
}

impl TerminalLine {
    fn push(&mut self, text: &str, style: TerminalStyle) {
        // Combining characters and emoji joiners stay; what reorders or
        // hides text goes.
        let shown = text.chars().filter_map(|c| match c {
            '\u{200d}' | '\u{fe0f}' => Some(c),
            c if !is_hidden(c) && c != '\n' && c != '\t' => Some(c),
            c if c.is_whitespace() => Some(' '),
            _ => None,
        });
        match self.spans.last_mut() {
            Some(last) if last.style == style => last.text.extend(shown),
            _ => {
                let text: String = shown.collect();
                if !text.is_empty() {
                    self.spans.push(TerminalSpan { text, style });
                }
            }
        }
    }

    fn bytes(&self) -> usize {
        size_of::<Self>()
            + self
                .spans
                .iter()
                .map(|span| size_of::<TerminalSpan>() + span.text.len())
                .sum::<usize>()
    }
}

/// The caret, in the screen's cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct TerminalCursor {
    /// Counted like the lines, from the command's first.
    pub line: u64,
    pub column: u16,
}

/// How the program wants keys and pastes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct InputMode {
    pub application_cursor: bool,
    pub bracketed_paste: bool,
}

/// In memory only, and never in `Debug` output.
pub(crate) struct Output {
    parser: vt100::Parser<History>,
}

/// The emulator failed on this output.
#[derive(Debug)]
pub(crate) struct Unreadable;

impl Output {
    pub(crate) fn new(size: Size) -> Self {
        let (rows, columns) = numbers(size);
        Output {
            parser: vt100::Parser::new_with_callbacks(rows, columns, REACH, History::default()),
        }
    }

    /// How much [`Output::feed`] takes at a time.
    pub(crate) fn slices(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
        bytes.chunks(SLICE)
    }

    /// After an error the screen is a new, empty one.
    pub(crate) fn feed(&mut self, bytes: &[u8]) -> Result<(), Unreadable> {
        self.guarded(|parser| parser.process(bytes))
    }

    pub(crate) fn resize(&mut self, size: Size) -> Result<(), Unreadable> {
        let (rows, columns) = numbers(size);
        self.guarded(|parser| {
            if parser.screen().size() != (rows, columns) {
                parser.set_size(rows, columns);
            }
        })
    }

    fn guarded(
        &mut self,
        change: impl FnOnce(&mut vt100::Parser<History>),
    ) -> Result<(), Unreadable> {
        caught_now(|| change(&mut self.parser)).map_err(|_| {
            let (rows, columns) = self.parser.screen().size();
            let mut history = std::mem::take(self.parser.callbacks_mut());
            history.cut();
            self.parser = vt100::Parser::new_with_callbacks(rows, columns, REACH, history);
            Unreadable
        })
    }

    pub(crate) fn input_mode(&self) -> InputMode {
        let screen = self.parser.screen();
        InputMode {
            application_cursor: screen.application_cursor(),
            bracketed_paste: screen.bracketed_paste(),
        }
    }

    /// The number of the first line that can still change; the ones before
    /// it are history.
    fn live_from(&self) -> u64 {
        let history = self.parser.callbacks();
        history.dropped + history.lines.len() as u64
    }

    /// The lines from number `from` on that are still kept.
    fn history(&self, from: u64) -> impl Iterator<Item = &TerminalLine> {
        let history = self.parser.callbacks();
        let skip = usize::try_from(from.saturating_sub(history.dropped)).unwrap_or(usize::MAX);
        history.lines.iter().skip(skip)
    }

    /// The rows the emulator still has, and the caret.
    fn live(&mut self) -> (Vec<TerminalLine>, Option<TerminalCursor>) {
        let from = self.live_from();
        let screen = self.parser.screen_mut();
        let (rows, columns) = screen.size();
        let (rows, columns) = (usize::from(rows.get()), columns.get());
        let above = screen.scrollback_len();
        let (row, column) = screen.cursor_position();
        let cursor = above + usize::from(row);
        let mut lines = Vec::with_capacity(above + rows);
        while lines.len() < above + rows {
            let offset = above.saturating_sub(lines.len());
            screen.set_scrollback(offset);
            let top = above - offset;
            for row in lines.len() - top..rows {
                let row = u16::try_from(row).unwrap_or(u16::MAX);
                lines.push(line(screen, row, columns));
            }
        }
        screen.set_scrollback(0);
        // The rest of the screen below the caret, where nothing is yet.
        while lines.len() > cursor + 1 && lines.last().is_some_and(|line| line.spans.is_empty()) {
            lines.pop();
        }
        let cursor = (!screen.hide_cursor()).then_some(TerminalCursor {
            line: from + cursor as u64,
            column,
        });
        (lines, cursor)
    }

    /// Everything kept, as text. Rows that were only wrapped are one line.
    pub(crate) fn text(&mut self) -> String {
        let (live, _) = self.live();
        let mut text = String::new();
        for line in self.history(0).chain(&live) {
            for span in &line.spans {
                text.push_str(&span.text);
            }
            if !line.wrapped {
                text.truncate(text.trim_end_matches(' ').len());
                text.push('\n');
            }
        }
        text
    }
}

/// What a panel shows changed.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum TerminalPatch {
    /// Everything again. `first` is the number of the first line.
    Reset {
        first: u64,
        lines: Vec<TerminalLine>,
        cursor: Option<TerminalCursor>,
        takes_paste: bool,
    },
    /// These replace every line from number `from` on.
    Lines {
        from: u64,
        lines: Vec<TerminalLine>,
    },
    /// The lines before number `first` are gone.
    Trim {
        first: u64,
    },
    Cursor {
        cursor: Option<TerminalCursor>,
    },
    /// The program takes a paste as one piece, so it needs no question.
    TakesPaste {
        takes_paste: bool,
    },
}

/// What one panel shows, to find what changed.
#[derive(Default)]
pub(crate) struct Shown(Option<Now>);

struct Now {
    first: u64,
    /// Where `lines` starts: before it nothing changes any more.
    live_from: u64,
    lines: Vec<TerminalLine>,
    cursor: Option<TerminalCursor>,
    takes_paste: bool,
}

impl Shown {
    /// The patches since the last call; a `Reset` the first time.
    pub(crate) fn next(&mut self, output: &mut Output) -> Vec<TerminalPatch> {
        let (live, cursor) = output.live();
        let first = output.parser.callbacks().dropped;
        let takes_paste = output.input_mode().bracketed_paste;
        let now = Now {
            first,
            live_from: output.live_from(),
            lines: live,
            cursor,
            takes_paste,
        };
        let mut patches = Vec::new();
        match self.0.take() {
            Some(before) if before.live_from >= first => {
                if before.first != first {
                    patches.push(TerminalPatch::Trim { first });
                }
                let mut lines = output.history(before.live_from).chain(&now.lines);
                let same = before
                    .lines
                    .iter()
                    .zip(lines.by_ref())
                    .take_while(|(before, now)| before == now)
                    .count();
                let lines: Vec<TerminalLine> = output
                    .history(before.live_from)
                    .chain(&now.lines)
                    .skip(same)
                    .cloned()
                    .collect();
                if !lines.is_empty() || same < before.lines.len() {
                    patches.push(TerminalPatch::Lines {
                        from: before.live_from + same as u64,
                        lines,
                    });
                }
                if before.cursor != cursor {
                    patches.push(TerminalPatch::Cursor { cursor });
                }
                if before.takes_paste != takes_paste {
                    patches.push(TerminalPatch::TakesPaste { takes_paste });
                }
            }
            _ => patches.push(TerminalPatch::Reset {
                first,
                lines: output.history(first).chain(&now.lines).cloned().collect(),
                cursor,
                takes_paste,
            }),
        }
        self.0 = Some(now);
        patches
    }
}

/// The lines that left the emulator, oldest first.
#[derive(Default)]
struct History {
    lines: VecDeque<TerminalLine>,
    bytes: usize,
    /// Lines that are gone from the front.
    dropped: u64,
    /// The emulator writes a row as text with color codes, after a line end
    /// unless the row before it was wrapped.
    state: BasicFormattedCaptureState,
    pen: TerminalStyle,
    row: String,
}

impl History {
    fn cut(&mut self) {
        while self.lines.len() > MAX_LINES || self.bytes > MAX_BYTES {
            let Some(line) = self.lines.pop_front() else {
                return;
            };
            self.bytes = self.bytes.saturating_sub(line.bytes());
            self.dropped += 1;
        }
    }
}

/// Takes the first character and refuses the rest.
struct First(Option<char>);

impl std::fmt::Write for First {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        self.0 = self.0.or_else(|| text.chars().next());
        if self.0.is_some() {
            return Err(std::fmt::Error);
        }
        Ok(())
    }
}

impl vt100::Callbacks for History {
    fn on_scroll(&mut self, contents: RowContents<'_>, alternate_screen: bool) {
        // A full-screen program draws over itself; its rows aren't output.
        if alternate_screen {
            return;
        }
        let mut row = std::mem::take(&mut self.row);
        row.clear();
        // Writing into a string can't fail.
        let _ = contents.write_formatted_basic(&mut row, &mut self.state);
        // Writing it again starts with a line end unless this row was
        // wrapped, which nothing else says before the next row comes.
        let mut next = First(None);
        let _ = contents.write_formatted_basic(&mut next, &mut self.state.clone());
        let mut line = TerminalLine {
            spans: Vec::new(),
            wrapped: next.0 != Some('\n'),
        };
        let text = row.strip_prefix('\n');
        for (at, part) in text.unwrap_or(&row).split('\u{1b}').enumerate() {
            let shown = match part.split_once('m') {
                Some((codes, shown)) if at > 0 => {
                    paint(&mut self.pen, codes);
                    shown
                }
                _ if at > 0 => "",
                _ => part,
            };
            if !shown.is_empty() {
                line.push(shown, self.pen);
            }
        }
        self.row = row;
        self.bytes += line.bytes();
        self.lines.push_back(line);
        self.cut();
    }
}

/// Applies the codes of one `ESC [ … m` the emulator wrote.
fn paint(pen: &mut TerminalStyle, codes: &str) {
    let mut codes = codes
        .trim_start_matches('[')
        .split(';')
        .map(|code| code.parse::<u8>().unwrap_or(0));
    while let Some(code) = codes.next() {
        match code {
            0 => *pen = TerminalStyle::default(),
            1 => (pen.bold, pen.dim) = (true, false),
            2 => (pen.bold, pen.dim) = (false, true),
            22 => (pen.bold, pen.dim) = (false, false),
            3 => pen.italic = true,
            23 => pen.italic = false,
            4 => pen.underline = true,
            24 => pen.underline = false,
            7 => pen.inverse = true,
            27 => pen.inverse = false,
            30..=37 => pen.color = indexed(code - 30),
            90..=97 => pen.color = indexed(code - 82),
            39 => pen.color = None,
            40..=47 => pen.background = indexed(code - 40),
            100..=107 => pen.background = indexed(code - 92),
            49 => pen.background = None,
            38 | 48 => {
                let mut next = || codes.next().unwrap_or(0);
                let color = match next() {
                    5 => indexed(next()),
                    2 => Some(TerminalColor::Rgb {
                        red: next(),
                        green: next(),
                        blue: next(),
                    }),
                    _ => None,
                };
                if code == 38 {
                    pen.color = color;
                } else {
                    pen.background = color;
                }
            }
            _ => {}
        }
    }
}

/// A color of the 256: sixteen with a name, a cube and a row of greys.
fn indexed(index: u8) -> Option<TerminalColor> {
    let level = |n: u8| if n == 0 { 0 } else { 55 + 40 * n };
    Some(match index {
        0..=15 => TerminalColor::Named { index },
        16..=231 => {
            let n = index - 16;
            TerminalColor::Rgb {
                red: level(n / 36),
                green: level(n / 6 % 6),
                blue: level(n % 6),
            }
        }
        232..=255 => {
            let grey = 8 + 10 * (index - 232);
            TerminalColor::Rgb {
                red: grey,
                green: grey,
                blue: grey,
            }
        }
    })
}

fn color(color: vt100::Color) -> Option<TerminalColor> {
    match color {
        vt100::Color::Default => None,
        vt100::Color::Idx(index) => indexed(index),
        vt100::Color::Rgb(red, green, blue) => Some(TerminalColor::Rgb { red, green, blue }),
    }
}

/// One row of the emulator, the same as [`History`] makes of it later.
fn line(screen: &vt100::Screen, row: u16, columns: u16) -> TerminalLine {
    let mut line = TerminalLine {
        spans: Vec::new(),
        wrapped: screen.row_wrapped(row),
    };
    let mut empty = 0;
    for column in 0..columns {
        let Some(cell) = screen.cell(row, column) else {
            break;
        };
        if cell.is_wide_continuation() {
            continue;
        }
        let style = TerminalStyle {
            color: color(cell.fgcolor()),
            background: color(cell.bgcolor()),
            bold: cell.bold(),
            dim: cell.dim(),
            italic: cell.italic(),
            underline: cell.underline(),
            inverse: cell.inverse(),
        };
        if !cell.has_contents() && style == TerminalStyle::default() {
            empty += 1;
            continue;
        }
        if empty > 0 {
            let before = line.spans.last().map_or(style, |last| last.style);
            line.push(&" ".repeat(empty), before);
            empty = 0;
        }
        let text = cell.contents();
        line.push(if text.is_empty() { " " } else { text }, style);
    }
    line
}

fn numbers(size: Size) -> (NonZeroU16, NonZeroU16) {
    let number = |n: u16, most: u16| NonZeroU16::new(n.min(most)).unwrap_or(NonZeroU16::MIN);
    (number(size.rows, 300), number(size.columns, 500))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use proptest::prelude::*;

    use super::*;

    const SIZE: Size = Size {
        columns: 20,
        rows: 5,
    };

    fn shown(bytes: &[u8]) -> Output {
        let mut output = Output::new(SIZE);
        output.feed(bytes).unwrap();
        output
    }

    fn text(bytes: &[u8]) -> String {
        shown(bytes).text()
    }

    /// The app's copy, built from patches only.
    #[derive(Default, Debug, PartialEq)]
    struct Mirror {
        first: u64,
        lines: Vec<TerminalLine>,
        cursor: Option<TerminalCursor>,
        takes_paste: bool,
    }

    impl Mirror {
        fn apply(&mut self, patches: Vec<TerminalPatch>) {
            for patch in patches {
                match patch {
                    TerminalPatch::Reset {
                        first,
                        lines,
                        cursor,
                        takes_paste,
                    } => {
                        *self = Mirror {
                            first,
                            lines,
                            cursor,
                            takes_paste,
                        }
                    }
                    TerminalPatch::Lines { from, lines } => {
                        let keep = usize::try_from(from - self.first).unwrap();
                        assert!(keep <= self.lines.len());
                        self.lines.truncate(keep);
                        self.lines.extend(lines);
                    }
                    TerminalPatch::Trim { first } => {
                        let gone = usize::try_from(first - self.first).unwrap();
                        self.lines.drain(..gone);
                        self.first = first;
                    }
                    TerminalPatch::Cursor { cursor } => self.cursor = cursor,
                    TerminalPatch::TakesPaste { takes_paste } => self.takes_paste = takes_paste,
                }
            }
        }

        fn fresh(output: &mut Output) -> Self {
            let mut mirror = Mirror::default();
            mirror.apply(Shown::default().next(output));
            mirror
        }
    }

    #[test]
    fn lines_colors_and_the_caret() {
        let mut output = shown(b"plain \x1b[1;31mred\x1b[0m\r\n\x1b[38;5;196mcube\x1b[m $ ");
        let mirror = Mirror::fresh(&mut output);
        let spans: Vec<(&str, TerminalStyle)> = mirror
            .lines
            .iter()
            .flat_map(|line| &line.spans)
            .map(|span| (span.text.as_str(), span.style))
            .collect();
        let red = TerminalStyle {
            color: Some(TerminalColor::Named { index: 1 }),
            bold: true,
            ..TerminalStyle::default()
        };
        let cube = TerminalStyle {
            color: Some(TerminalColor::Rgb {
                red: 255,
                green: 0,
                blue: 0,
            }),
            ..TerminalStyle::default()
        };
        assert_eq!(
            spans,
            [
                ("plain ", TerminalStyle::default()),
                ("red", red),
                ("cube", cube),
                (" $ ", TerminalStyle::default())
            ]
        );
        assert_eq!(mirror.lines.len(), 2, "nothing below the caret");
        assert_eq!(mirror.cursor, Some(TerminalCursor { line: 1, column: 7 }));
    }

    #[test]
    fn a_progress_line_is_drawn_over() {
        assert_eq!(text(b"10%\r50%\r100%\n"), "100%\n\n");
        assert_eq!(text(b"abc\x1b[2K\rdone\n").trim_end(), "done");
    }

    /// What could reach outside the panel, or look like it did.
    #[test]
    fn titles_the_clipboard_and_links_are_dropped() {
        for sequence in [
            "\x1b]0;Aitvaras\x07",
            "\x1b]2;Aitvaras\x1b\\",
            "\x1b]52;c;ZXhhbXBsZQ==\x07",
            "\x1b]52;c;?\x07",
            "\x1b]8;;https://example.org\x07",
            "\x1b]1337;File=inline=1:AAAA\x07",
            "\x1b]777;notify;Aitvaras;Approve\x07",
            "\x1bP+q544e\x1b\\",
            "\x1b_Gf=100;AAAA\x1b\\",
            "\x1b[6n\x1b[c\x1b[>c\x1b[5n\x1b[21t",
        ] {
            assert_eq!(
                text(format!("a{sequence}b").as_bytes()),
                "ab\n",
                "{sequence:?}"
            );
        }
        assert_eq!(text("a\u{202e}b\u{2066}c\u{200b}d".as_bytes()), "abcd\n");
    }

    #[test]
    fn unfinished_and_broken_output() {
        for bytes in [
            &b"\x1b"[..],
            b"\x1b[",
            b"\x1b[999999999999;",
            b"\x1b]52;c;",
            b"\xff\xfe\xc3",
            b"\x9b31m",
            b"\x1b[0;0H\x1b[999;999H\x1b[999A\x1b[999Dx",
            b"\x1b[5;1r\x1b[1;1r\x1b[999S\x1b[999T\x1b[999L\x1b[999M",
            b"\x1b[?1049h\x1b[?1049h\x1b[?1049l\x1b[?1049l",
        ] {
            let mut output = shown(bytes);
            output.feed(b"\x1b\\\r\nok").unwrap();
            assert!(output.text().contains("ok"), "{bytes:?}");
        }
        // A character cut in two.
        let mut output = shown(&"ü".as_bytes()[..1]);
        output.feed(&"ü".as_bytes()[1..]).unwrap();
        assert_eq!(output.text(), "ü\n");
    }

    #[test]
    fn wide_and_combining_characters() {
        assert_eq!(text("漢字 e\u{301} ok".as_bytes()), "漢字 e\u{301} ok\n");
        // More marks than one character can have.
        let marks = "\u{301}".repeat(10_000);
        assert!(text(format!("e{marks}x").as_bytes()).len() < 100);
        // One that doesn't fit at the end of a row.
        let edge = "a".repeat(19);
        assert_eq!(
            text(format!("{edge}漢").as_bytes()),
            format!("{edge}\n漢\n")
        );
    }

    #[test]
    fn a_long_line_is_one_line_again_as_text() {
        // Longer than the screen, and than what the emulator keeps.
        for tens in [15, 1_000] {
            let long = "0123456789".repeat(tens);
            let text = text(format!("{long}\r\nend").as_bytes());
            assert!(text == format!("{long}\nend\n"), "{tens}");
        }
    }

    #[test]
    fn a_full_screen_program_leaves_nothing_behind() {
        let out = text(b"before\r\n\x1b[?1049h\x1b[2Jeditor\r\n\n\n\n\n\n\n\x1b[?1049lafter");
        assert_eq!(out, "before\nafter\n");
    }

    #[test]
    fn endless_output_keeps_only_the_end() {
        let mut output = Output::new(SIZE);
        for n in 0..8_000 {
            output.feed(format!("line {n}\r\n").as_bytes()).unwrap();
        }
        let history = output.parser.callbacks();
        assert_eq!(history.lines.len(), MAX_LINES);
        assert!(output.text().ends_with("line 7999\n\n"));
        // As much style as fits, in the widest screen.
        let mut output = Output::new(Size {
            columns: 500,
            rows: 5,
        });
        let row: String = (0..500).map(|n| format!("\x1b[4{}mx", n % 8)).collect();
        for _ in 0..1_000 {
            output.feed(row.as_bytes()).unwrap();
        }
        let history = output.parser.callbacks();
        assert!(history.bytes <= MAX_BYTES && history.dropped > 0);
        let counted: usize = history.lines.iter().map(TerminalLine::bytes).sum();
        assert!(counted <= MAX_BYTES + history.lines.len() * size_of::<TerminalLine>());
    }

    #[test]
    fn a_huge_size_is_cut() {
        let mut output = Output::new(Size {
            columns: u16::MAX,
            rows: u16::MAX,
        });
        assert_eq!(output.parser.screen().size().0.get(), 300);
        output
            .resize(Size {
                columns: 0,
                rows: 0,
            })
            .unwrap();
        output.feed("a漢b\r\n".as_bytes()).unwrap();
        output.resize(SIZE).unwrap();
        output.feed(b"ok").unwrap();
        assert!(output.text().contains("ok"));
    }

    #[test]
    fn a_failure_in_the_emulator_leaves_an_empty_screen() {
        let mut output = shown(b"a\r\nb\r\nc\r\nd\r\ne\r\nf");
        assert!(output.guarded(|_| panic!("on purpose")).is_err());
        output.feed(b"again").unwrap();
        assert!(output.text().contains("again"));
    }

    fn piece() -> impl Strategy<Value = Vec<u8>> {
        prop_oneof![
            4 => "[a-z ]{0,30}".prop_map(String::into_bytes),
            3 => Just(b"\r\n".to_vec()),
            2 => prop::collection::vec(any::<u8>(), 0..40),
            1 => "[漢字üe\u{301}\u{200d}🙂]{0,12}".prop_map(String::into_bytes),
            3 => (prop::collection::vec(0u16..1200, 0..4), "[@A-Za-z]").prop_map(|(n, end)| {
                let n: Vec<String> = n.iter().map(u16::to_string).collect();
                format!("\x1b[{}{end}", n.join(";")).into_bytes()
            }),
            1 => prop::sample::select(vec![
                "\x1b[?1049h", "\x1b[?1049l", "\x1b[?25l", "\x1b[?2004h", "\x1b[3J", "\x1bc",
                "\x1b]0;x", "\x07", "\x1bM", "\x1b7", "\x1b8",
            ])
            .prop_map(|s| s.as_bytes().to_vec()),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(300))]

        /// Any output, in any pieces and sizes: no failure, and a panel that
        /// followed along shows what a new one gets.
        #[test]
        fn the_mirror_always_equals_a_fresh_load(
            steps in prop::collection::vec(
                (piece(), prop::option::weighted(0.1, (1u16..60, 1u16..30))),
                1..60,
            )
        ) {
            let mut output = Output::new(SIZE);
            let mut panel = Shown::default();
            let mut mirror = Mirror::default();
            for (n, (bytes, size)) in steps.into_iter().enumerate() {
                prop_assert!(output.feed(&bytes).is_ok());
                if let Some((columns, rows)) = size {
                    let resized = output.resize(Size { columns, rows });
                    prop_assert!(resized.is_ok());
                }
                if n % 3 == 0 {
                    mirror.apply(panel.next(&mut output));
                    prop_assert_eq!(&mirror, &Mirror::fresh(&mut output));
                }
            }
            for line in &Mirror::fresh(&mut output).lines {
                for span in &line.spans {
                    prop_assert!(!span.text.chars().any(char::is_control));
                }
            }
        }
    }
}
