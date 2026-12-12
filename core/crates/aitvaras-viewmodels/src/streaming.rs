//! Answers while they stream in (chat.md, "Streaming answers").
//!
//! An answer streams for seconds to minutes, and the transcript updates
//! every frame. Parsing the whole text on every update costs more the longer
//! the answer gets, and makes the app measure every block again. Instead the
//! text is cut at checkpoints: the start of a top-level block after a
//! blank line. A top-level block that a blank line and another top-level
//! block follow is finished: Markdown closes every paragraph, list, quote,
//! fence and table before that, so formatting never crosses a checkpoint
//! and nothing later can change a finished block. (Without the blank line
//! it can: a line right after a table may still become one of its rows.)
//! The checkpoint also waits for the next block's first line to be
//! complete, because a half-written line can still turn into another list
//! item that continues the list before it. Finished blocks are parsed once and sent
//! once ("committed"); only the last top-level block, the tail, is parsed
//! on every update.
//!
//! Link definitions can still differ from the stored message, which is
//! parsed whole: a link whose `[label]: target` definition comes after
//! it, or a label defined twice in different pieces (the later one wins
//! while streaming, the first one in the stored row). Definitions before
//! a link carry across checkpoints.
//!
//! The tail is shown as if its open formatting were already closed
//! ([`for_display`]): `**bol` shows as bold "bol", not as two asterisks
//! that turn into bold later; a table line waits for its `|---|` row.

use pulldown_cmark::{Event, Parser};

use crate::markdown::{Definitions, MdBlock, OPTIONS, parse_with};

/// The parsed state of one streaming text.
#[derive(Debug, Default)]
pub struct StreamParser {
    /// The text up to the last checkpoint.
    committed_text: String,
    /// Its blocks: final.
    committed: Vec<MdBlock>,
    definitions: Definitions,
    /// Counts restarts: a text that doesn't continue the last one.
    generation: u64,
}

/// What one update did.
#[derive(Debug)]
pub struct StreamStep {
    /// The blocks after the last checkpoint, open formatting closed.
    pub tail: Vec<MdBlock>,
    /// Bytes parsed for this update (the counted budget).
    pub parsed: usize,
}

impl StreamParser {
    /// Blocks that won't change any more.
    pub fn committed(&self) -> &[MdBlock] {
        &self.committed
    }

    /// Changes whenever the text stopped continuing the previous one and
    /// the committed blocks started over.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Starts over even if the next text begins like the last one: a new
    /// segment after a stored message.
    pub fn restart(&mut self) {
        *self = StreamParser {
            generation: self.generation + 1,
            ..StreamParser::default()
        };
    }

    /// Forgets the text: the next one starts over.
    pub fn clear(&mut self) {
        if !self.committed_text.is_empty() || !self.committed.is_empty() {
            *self = StreamParser {
                generation: self.generation + 1,
                ..StreamParser::default()
            };
        }
    }

    /// Takes the stream's whole text so far. `resolve` runs once on every
    /// new committed block and on the tail (pictures are looked up there).
    pub fn update(&mut self, text: &str, resolve: impl Fn(&mut [MdBlock])) -> StreamStep {
        if !text.starts_with(self.committed_text.as_str()) {
            *self = StreamParser {
                generation: self.generation + 1,
                ..StreamParser::default()
            };
        }
        let tail = &text[self.committed_text.len()..];
        let shape = shape(tail);
        let mut parsed = tail.len();
        let checkpoints: Vec<usize> = shape
            .starts
            .iter()
            .copied()
            // From the start of the line: an indented block's own start
            // is after its indent.
            .map(|at| tail[..at].rfind('\n').map_or(0, |line| line + 1))
            // A blank line before it, and its first line complete: until
            // then that line can still join the block before it (`1` that
            // becomes `1. item` continues a list; `[x]` that becomes
            // `[x]: target` is a definition).
            .filter(|&at| at > 0 && ends_with_blank_line(&tail[..at]) && tail[at..].contains('\n'))
            .collect();
        if let Some(&last) = checkpoints.last() {
            // One piece per checkpoint: the same pieces as a fresh parse
            // of the whole text, however the text arrived.
            let first_new = self.committed.len();
            let mut from = 0;
            for &to in &checkpoints {
                let piece = &tail[from..to];
                let (blocks, added) = parse_with(piece, &self.definitions);
                parsed += piece.len();
                self.committed.extend(blocks);
                for (label, target) in added {
                    // The first definition of a label wins.
                    self.definitions.entry(label).or_insert(target);
                }
                from = to;
            }
            resolve(&mut self.committed[first_new..]);
            self.committed_text.push_str(&tail[..last]);
        }
        let tail = &text[self.committed_text.len()..];
        let shown = if shape.ends_in_code {
            tail.to_owned()
        } else {
            let held = if shape.ends_in_table {
                tail
            } else {
                hold_table_lines(tail)
            };
            for_display(held)
        };
        parsed += shown.len();
        let (mut blocks, _) = parse_with(&shown, &self.definitions);
        resolve(&mut blocks);
        StreamStep {
            tail: blocks,
            parsed,
        }
    }
}

/// Where a text's top-level blocks start, and what its end is inside.
struct Shape {
    starts: Vec<usize>,
    /// The text ends inside a code block (fenced or indented): shown as it
    /// is, since nothing in code is formatting.
    ends_in_code: bool,
    /// The text ends inside a table: its rows show as they arrive.
    ends_in_table: bool,
}

fn shape(text: &str) -> Shape {
    let end = text.trim_end().len();
    let mut depth = 0usize;
    let mut starts = Vec::new();
    let mut ends_in_code = false;
    let mut ends_in_table = false;
    for (event, range) in Parser::new_ext(text, OPTIONS).into_offset_iter() {
        match event {
            Event::Start(_) => {
                if depth == 0 {
                    starts.push(range.start);
                }
                depth += 1;
            }
            Event::End(tag) => {
                depth -= 1;
                let reaches_end = range.end >= end;
                match tag {
                    pulldown_cmark::TagEnd::CodeBlock => ends_in_code |= reaches_end,
                    pulldown_cmark::TagEnd::Table => ends_in_table |= reaches_end,
                    _ => {}
                }
            }
            Event::Rule if depth == 0 => starts.push(range.start),
            _ => {}
        }
    }
    Shape {
        starts,
        ends_in_code,
        ends_in_table,
    }
}

/// Holds back the last line while it may be a table's header or its
/// half-written `|---|` row, so it doesn't flash as text first.
fn hold_table_lines(text: &str) -> &str {
    if ends_with_blank_line(text) {
        return text;
    }
    let body = text.strip_suffix('\n').unwrap_or(text);
    let line_start = |end: usize| body[..end].rfind('\n').map_or(0, |at| at + 1);
    let last = line_start(body.len());
    let line = &body[last..];
    if !line.contains('|') {
        return text;
    }
    let delimiter = !line.trim().is_empty()
        && line
            .chars()
            .all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'));
    if delimiter && last > 0 {
        let previous = line_start(last - 1);
        if body[previous..last].contains('|') {
            return &text[..previous];
        }
    }
    &text[..last]
}

fn ends_with_blank_line(text: &str) -> bool {
    let trimmed = text.trim_end_matches([' ', '\t']);
    trimmed.ends_with("\n\n") || trimmed.ends_with("\n\r\n")
}

/// An opened inline construct that hasn't been closed yet.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Open {
    /// `*`, `_` or `~`, and how many.
    Emphasis(char, usize),
    /// Inline code, by its backtick count.
    Code(usize),
    /// `$$` display math, and how many `{` are open in it.
    Math(usize),
    /// A link's `](` target.
    Target,
}

/// The tail as it should look: open formatting closed, and a delimiter
/// just typed (with nothing after it yet) left out.
pub fn for_display(text: &str) -> String {
    if ends_with_blank_line(text) {
        // The paragraph has ended: whatever is still open is literal text.
        return text.to_owned();
    }
    let body = text.trim_end();
    let region = body.rfind("\n\n").map_or(0, |at| at + 2);
    let mut stack: Vec<(Open, usize)> = Vec::new();
    let chars: Vec<(usize, char)> = body[region..]
        .char_indices()
        .map(|(at, c)| (region + at, c))
        .collect();
    let at = |i: usize| chars.get(i).map(|&(_, c)| c);
    let mut i = 0;
    // Where a delimiter run that may still become an opener begins, if the
    // text ends with one.
    let mut pending: Option<usize> = None;
    // The rest of a closer typed halfway (`**bold*`).
    let mut finish = String::new();
    while i < chars.len() {
        let (offset, c) = chars[i];
        let run = chars[i..].iter().take_while(|&&(_, d)| d == c).count();
        let after = i + run;
        let at_end = after == chars.len();
        match (stack.last().map(|&(open, _)| open), c) {
            (Some(Open::Code(n)), '`') => {
                if run == n {
                    stack.pop();
                }
                i = after;
                continue;
            }
            (Some(Open::Code(_)), _) => {
                i += 1;
                continue;
            }
            (Some(Open::Math(0)), '$') if run >= 2 => {
                stack.pop();
                i += 2;
                continue;
            }
            (Some(Open::Math(depth)), _) => {
                // Math wants balanced braces before it can close.
                let depth = match c {
                    '{' => depth + 1,
                    '}' => depth.saturating_sub(1),
                    _ => depth,
                };
                if let Some(top) = stack.last_mut() {
                    top.0 = Open::Math(depth);
                }
                i += if c == '\\' { 2 } else { 1 };
                continue;
            }
            (Some(Open::Target), ')') => {
                stack.pop();
                i += 1;
                continue;
            }
            (Some(Open::Target), _) => {
                i += 1;
                continue;
            }
            _ => {}
        }
        let before = i.checked_sub(1).and_then(at);
        let next = at(after);
        let opens_here = before.is_none_or(|b| b.is_whitespace() || is_punct(b));
        match c {
            '\\' => i += 2,
            '`' => {
                if at_end && opens_here {
                    pending = Some(offset);
                } else {
                    stack.push((Open::Code(run), offset));
                }
                i = after;
            }
            '$' => {
                if at_end && opens_here {
                    pending = Some(offset);
                } else if run >= 2 {
                    stack.push((Open::Math(0), offset));
                    i += 2;
                    continue;
                }
                // Single `$`: inline math or money. Left alone, so "$5"
                // never shows as math for a moment.
                i = after;
            }
            ']' if next == Some('(') => {
                stack.push((Open::Target, offset));
                i += 2;
            }
            '*' | '_' | '~' => {
                let left = next.is_some_and(|n| {
                    !n.is_whitespace()
                        && !(is_punct(n)
                            && before.is_some_and(|b| !b.is_whitespace() && !is_punct(b)))
                });
                let right = before.is_some_and(|b| {
                    !b.is_whitespace()
                        && !(is_punct(b)
                            && next.is_some_and(|n| !n.is_whitespace() && !is_punct(n)))
                });
                let inside_word = c == '_'
                    && before.is_some_and(char::is_alphanumeric)
                    && next.is_some_and(char::is_alphanumeric);
                let counts = c != '~' || run >= 2;
                if !counts || inside_word {
                    i = after;
                    continue;
                }
                match stack.last() {
                    Some(&(Open::Emphasis(open, n), _)) if open == c && right => {
                        stack.pop();
                        if at_end && run < n {
                            finish.extend(std::iter::repeat_n(c, n - run));
                        }
                    }
                    _ if at_end && opens_here => {
                        pending = Some(offset);
                    }
                    _ if left && !right => stack.push((Open::Emphasis(c, run), offset)),
                    _ => {}
                }
                i = after;
            }
            _ => i += 1,
        }
    }
    let mut shown = body[..pending.unwrap_or(body.len())].to_owned();
    // An opener with nothing after it yet is left out rather than closed.
    if let Some(&(_, offset)) = stack.last()
        && shown[offset..]
            .chars()
            .all(|c| matches!(c, '*' | '_' | '~' | '`' | '$' | ']' | '('))
    {
        stack.pop();
        shown.truncate(offset);
    }
    let trimmed = shown.trim_end().len();
    shown.truncate(trimmed);
    shown.push_str(&finish);
    for (open, _) in stack.iter().rev() {
        match *open {
            Open::Emphasis(c, n) => shown.extend(std::iter::repeat_n(c, n)),
            Open::Code(n) => shown.extend(std::iter::repeat_n('`', n)),
            Open::Math(depth) => {
                shown.extend(std::iter::repeat_n('}', depth));
                shown.push_str("$$");
            }
            Open::Target => shown.push(')'),
        }
    }
    shown
}

fn is_punct(c: char) -> bool {
    c.is_ascii_punctuation() || (!c.is_alphanumeric() && !c.is_whitespace())
}

/// The patches a transcript sends for a text as it grows, without a chat:
/// for apps' tests and previews, which feed it prefixes of an answer.
#[derive(Debug, Default)]
pub struct StreamFeed {
    parser: StreamParser,
    /// The generation and committed blocks sent so far.
    sent: Option<(u64, usize)>,
}

impl StreamFeed {
    pub fn update(&mut self, text: &str) -> crate::transcript::StreamChange {
        use crate::transcript::{StreamChange, Streaming};
        let step = self
            .parser
            .update(text, |blocks| crate::markdown::resolve_images(blocks, None));
        let committed = self.parser.committed();
        let change = match self.sent {
            Some((generation, sent)) if generation == self.parser.generation() => {
                StreamChange::Grow {
                    committed: committed[sent..].to_vec(),
                    tail: step.tail,
                }
            }
            _ => StreamChange::Start {
                streaming: Streaming {
                    committed: committed.to_vec(),
                    tail: step.tail,
                },
            },
        };
        self.sent = Some((self.parser.generation(), committed.len()));
        change
    }
}
