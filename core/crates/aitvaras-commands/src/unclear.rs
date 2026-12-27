//! Commands with redirects or here-documents that the grammar can't place.
//!
//! It loses words after a redirect (`rm 2>/dev/null -rf x`) and mixes up what
//! else is on the line where a here-document starts, so a warning could be
//! missing. Such a command isn't read more cleverly: it warns and asks.

use std::collections::HashMap;

use tree_sitter::Node;

use crate::scan::is_shell;
use crate::split::{self, Redirect};
use crate::words::{children, text};

/// Programs that only pass on text. After the start of a here-document they
/// hide nothing.
const HARMLESS: &[&str] = &["cat", "echo", "grep", "head", "tail", "wc"];

/// Whether something about a redirect or a here-document of this script isn't
/// certain.
///
/// `glued`: it is read apart from what is around it, so any error counts.
pub(crate) fn is_unclear(root: Node<'_>, source: &str, glued: bool) -> bool {
    let mut redirects = glued;
    // What the grammar gave up on. Behind a redirect it can be anywhere:
    // `X=$(a) 2>b; c` loses the `;`.
    let mut errors = false;
    let mut open = vec![root];
    while let Some(node) = open.pop() {
        let below = children(node);
        match node.kind() {
            "ERROR" => {
                errors = true;
                redirects |= text(node, source).contains(['<', '>']);
            }
            "file_redirect" => {
                redirects = true;
                if has_more(node, source) {
                    return true;
                }
            }
            "herestring_redirect" => redirects = true,
            "command" if is_split(&below, source) => return true,
            "heredoc_redirect" => {
                redirects = true;
                let body = below.iter().find(|child| child.kind() == "heredoc_body");
                if body.is_some_and(|body| hides_commands(node, *body, source))
                    || feeds_shell(node, source)
                {
                    return true;
                }
                if is_harmless(node, source) {
                    // Nothing else on this line counts.
                    open.extend(body.copied());
                    continue;
                }
                // Anything but what the grammar does place there.
                if below.iter().any(|child| {
                    !matches!(
                        child.kind(),
                        "file_redirect"
                            | "heredoc_start"
                            | "heredoc_body"
                            | "heredoc_end"
                            | "pipeline"
                            | "list"
                            | "command"
                            | "comment"
                            | "redirected_statement"
                    )
                }) {
                    return true;
                }
            }
            _ => {}
        }
        open.extend(below);
    }
    redirects && errors
}

/// Whether the grammar ends a redirect in the middle of its name and takes the
/// rest for the program's (`>$dir/a$i.txt x`).
fn is_split(parts: &[Node<'_>], source: &str) -> bool {
    let is_redirect = |node: &Node<'_>| node.kind().ends_with("_redirect");
    parts.windows(2).any(|pair| {
        is_redirect(&pair[0])
            && !is_redirect(&pair[1])
            && between(pair, source).is_some_and(str::is_empty)
    })
}

/// Whether a new line parts the two.
fn is_next_line(pair: &[Node<'_>], source: &str) -> bool {
    between(pair, source).is_some_and(|gap| gap.replace("\\\n", "").contains('\n'))
}

fn between<'s>(pair: &[Node<'_>], source: &'s str) -> Option<&'s str> {
    source.get(pair[0].end_byte()..pair[1].start_byte())
}

/// Lines the grammar glued to the command before them, as after a pipeline of
/// three programs: each with the rest of the statement it is in.
/// By the node they are glued to.
pub(crate) fn glued_lines<'s>(root: Node<'_>, source: &'s str) -> HashMap<usize, &'s str> {
    let mut found = HashMap::new();
    // With where the statement around it ends.
    let mut open = vec![(root, None)];
    while let Some((node, around)) = open.pop() {
        let is_statement = matches!(
            node.kind(),
            "command"
                | "pipeline"
                | "list"
                | "negated_command"
                | "redirected_statement"
                | "file_redirect"
        );
        let end = around.unwrap_or(node.end_byte());
        let below = children(node);
        if matches!(node.kind(), "command" | "file_redirect") {
            found.extend(
                below
                    .windows(2)
                    // `\` and a new line go on with the same command.
                    .find(|pair| is_next_line(pair, source))
                    .and_then(|pair| source.get(pair[1].start_byte()..end))
                    .map(|line| (node.id(), line)),
            );
        }
        let around = is_statement.then_some(end);
        open.extend(below.into_iter().map(|child| (child, around)));
    }
    found
}

/// Whether the shell runs something in a here-document's body that the grammar
/// left as text: a substitution, where the end mark isn't quoted.
fn hides_commands(document: Node<'_>, body: Node<'_>, source: &str) -> bool {
    let quoted = children(document)
        .into_iter()
        .find(|child| child.kind() == "heredoc_start")
        .is_some_and(|start| text(start, source).contains(['\'', '"', '\\']));
    if quoted {
        return false;
    }
    let mut at = body.start_byte();
    let mut left = String::new();
    for child in children(body) {
        if child.kind().ends_with("expansion") || child.kind() == "command_substitution" {
            left.push_str(source.get(at..child.start_byte()).unwrap_or_default());
            // Keeps what stands before and after it apart.
            left.push(' ');
            at = child.end_byte();
        }
    }
    left.push_str(source.get(at..body.end_byte()).unwrap_or_default());
    let left = left
        .replace("\\\\", "")
        .replace("\\`", "")
        .replace("\\$", "");
    left.contains('`') || left.contains("$(")
}

/// Whether a here-document's program, other than `cat`, is piped into a shell
/// on the same line. The grammar doesn't join the two.
fn feeds_shell(document: Node<'_>, source: &str) -> bool {
    let piped = children(document)
        .into_iter()
        .filter(|child| child.kind() == "pipeline")
        .any(|child| {
            text(child, source)
                .split_whitespace()
                .any(|word| is_shell(word.rsplit('/').next().unwrap_or(word)))
        });
    let program = document
        .parent()
        .and_then(|statement| statement.child_by_field_name("body"))
        .and_then(|body| text(body, source).split_whitespace().next());
    piped && program != Some("cat")
}

/// Whether a redirect holds more than where it goes: words of the program, or
/// what the grammar gave up on.
fn has_more(redirect: Node<'_>, source: &str) -> bool {
    let mut end = None;
    let parts = children(redirect);
    // From a new line on, it is another command (`glued_lines`).
    let next = parts.windows(2).position(|pair| is_next_line(pair, source));
    for child in parts.iter().take(next.map_or(parts.len(), |at| at + 1)) {
        match child.kind() {
            "file_descriptor" => {}
            // `>$dir/a$i` comes in several parts, all of one word.
            _ if end.is_some_and(|end| end != child.start_byte()) => return true,
            _ => end = Some(child.end_byte()),
        }
    }
    // `2>&-` has no word of its own.
    let text = text(redirect, source);
    text.split_once("&-")
        .is_some_and(|(_, more)| !more.is_empty())
}

/// Whether what follows the start of a here-document, up to the end of its
/// line, is certainly nothing but pipes through [`HARMLESS`] programs.
fn is_harmless(document: Node<'_>, source: &str) -> bool {
    let start = children(document)
        .into_iter()
        .find(|child| child.kind() == "heredoc_start");
    let Some(rest) = start.and_then(|start| source.get(start.end_byte()..)) else {
        return false;
    };
    let line = rest.lines().next().unwrap_or_default();
    split::commands(&format!("true {line}")).is_some_and(|commands| {
        commands.iter().enumerate().all(|(at, command)| {
            command.redirects.iter().all(goes_nowhere)
                && match command.words.as_slice() {
                    // No words for the program with the here-document.
                    [_] if at == 0 => true,
                    [name, args @ ..] if at > 0 => {
                        name.is_fixed()
                            && HARMLESS.contains(&name.text.as_str())
                            // No file outside the project.
                            && args.iter().all(|arg| arg.is_fixed() && !arg.text.contains('/'))
                    }
                    _ => false,
                }
        })
    })
}

/// `2>&1` or `>/dev/null`.
fn goes_nowhere(redirect: &Redirect) -> bool {
    let to = redirect.to.text.as_str();
    redirect.to.is_fixed()
        && match redirect.operator {
            ">&" => matches!(to, "1" | "2"),
            _ => to == "/dev/null",
        }
}
