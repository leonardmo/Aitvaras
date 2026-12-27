//! Commands with redirects or here-documents that the grammar can't place.
//!
//! It loses words after a redirect (`rm 2>/dev/null -rf x`) and mixes up what
//! else is on the line where a here-document starts, so a warning could be
//! missing. Such a command isn't read more cleverly: it warns and asks.

use tree_sitter::Node;

use crate::split::{self, Redirect};
use crate::words::{children, text};

/// Programs that only pass on text, whatever their arguments. After the start
/// of a here-document they hide nothing.
const HARMLESS: &[&str] = &["cat", "echo", "grep", "head", "tail", "wc"];

/// Whether something about a redirect or a here-document of this script isn't
/// certain.
pub(crate) fn is_unclear(root: Node<'_>, source: &str) -> bool {
    let mut open = vec![root];
    while let Some(node) = open.pop() {
        let below = children(node);
        let lost = match node.kind() {
            "ERROR" => text(node, source).contains(['<', '>']),
            "file_redirect" => has_more(node, source),
            "heredoc_redirect" => {
                let mixed = below.iter().any(|child| match child.kind() {
                    "file_redirect" => has_more(*child, source),
                    "heredoc_start" | "heredoc_body" | "heredoc_end" => false,
                    // What the grammar does place there.
                    "pipeline" | "list" | "command" | "comment" | "redirected_statement" => {
                        child.has_error()
                    }
                    _ => true,
                });
                if mixed && is_harmless(node, source) {
                    // Nothing else on this line counts either.
                    open.extend(below.into_iter().filter(|b| b.kind() == "heredoc_body"));
                    continue;
                }
                mixed
            }
            _ => false,
        };
        if lost {
            return true;
        }
        open.extend(below);
    }
    false
}

/// Whether a redirect holds more than where it goes: words of the program, or
/// what the grammar gave up on.
fn has_more(redirect: Node<'_>, source: &str) -> bool {
    let mut end = None;
    for child in children(redirect) {
        match child.kind() {
            "file_descriptor" => {}
            "ERROR" => return true,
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
    // A line that goes on isn't seen whole.
    if line.ends_with('\\') {
        return false;
    }
    split::commands(&format!("true {line}")).is_some_and(|commands| {
        commands.iter().enumerate().all(|(at, command)| {
            command.redirects.iter().all(goes_nowhere)
                && match command.words.as_slice() {
                    // No words for the program with the here-document.
                    [name] if at == 0 => name.text == "true",
                    [name, ..] if at > 0 => {
                        name.is_fixed() && HARMLESS.contains(&name.text.as_str())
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
