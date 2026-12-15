//! User input: the message, an optional catch-up handover, attachments, and
//! the in-text tokens `/command`, `@file` and `$skill`.
//!
//! A token is recognized only when all of these hold, so emails, system
//! paths, URLs and code stay plain text:
//! - it starts the text or follows whitespace or an opening bracket/quote;
//! - it's outside inline code and fenced code blocks;
//! - a `/command` or `$skill` names a command or skill the agent reported,
//!   and an `@file` resolves to an existing file.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::event::{CommandInfo, InputId};

/// The largest PDF sent inline as a document. Claude takes 32 MB per
/// request, base64 included; a larger one goes as a file the agent reads.
pub const MAX_INLINE_PDF: u64 = 20 * 1024 * 1024;

/// One attachment as the agent gets it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attachment {
    /// Absolute path of what is sent: the scaled copy of an image, the
    /// file itself otherwise.
    pub path: PathBuf,
    pub media_type: String,
    /// The name the user gave it.
    pub name: String,
    /// Absolute path of the file as attached, which the agent may read for
    /// detail when [`Attachment::path`] is a scaled copy.
    pub original: PathBuf,
    /// What is sent has fewer pixels than the original. (An image's copy
    /// is always re-encoded, so a different path alone says nothing.)
    pub resized: bool,
}

impl Attachment {
    /// Whether what is sent is a scaled-down copy of the original.
    pub fn is_scaled(&self) -> bool {
        self.resized
    }

    /// The line that goes with it: its name, and where the agent finds
    /// the file (or, for a scaled image, the full-size original).
    pub fn note(&self, inline: bool) -> String {
        if !inline {
            return format!(
                "Attached file: {} (read it at {})",
                self.name,
                self.original.display()
            );
        }
        if self.is_scaled() {
            format!(
                "Attached image: {} (scaled to fit; the full-size original is {})",
                self.name,
                self.original.display()
            )
        } else {
            format!(
                "Attached: {} (the file is {})",
                self.name,
                self.original.display()
            )
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnInput {
    pub id: InputId,
    pub text: String,
    /// The catch-up handover (D11), if this backend missed messages.
    pub catch_up: Option<String>,
    /// Facts for every turn (where the agent runs). Unlike the catch-up,
    /// they never change how a command is sent: a turn that starts with a
    /// command goes without them.
    pub facts: Option<String>,
    pub attachments: Vec<Attachment>,
    /// Sent exactly as written: no file mention, skill or command is read
    /// from the text. For text that isn't the user's, such as the Auto
    /// reviewer's prompt with the agent's call in it (D33): an `@path` in
    /// it must never bring a file in.
    pub literal: bool,
}

impl TurnInput {
    pub fn text(id: InputId, text: impl Into<String>) -> Self {
        Self {
            id,
            text: text.into(),
            catch_up: None,
            facts: None,
            attachments: Vec::new(),
            literal: false,
        }
    }

    /// [`TurnInput::text`], sent exactly as written.
    pub fn literal(id: InputId, text: impl Into<String>) -> Self {
        Self {
            literal: true,
            ..Self::text(id, text)
        }
    }

    /// Recognize a leading slash command with the normal tokenizer. This
    /// does not resolve files or consult the disk.
    pub(crate) fn command(&self, context: &MentionContext<'_>) -> Option<String> {
        if self.literal || !self.text.starts_with('/') {
            return None;
        }
        match token(&self.text, context, &|_| false)? {
            (Segment::Command { name, .. }, _) => Some(name),
            _ => None,
        }
    }

    /// The text's commands, mentions and plain parts, as an adapter sends
    /// them: one plain part when the input is literal.
    pub fn segments(
        &self,
        context: &MentionContext<'_>,
        exists: &dyn Fn(&Path) -> bool,
    ) -> Vec<Segment> {
        if self.literal {
            return vec![Segment::Text(self.text.clone())];
        }
        parse(&self.text, context, exists)
    }
}

/// Whether the catch-up went out with this input.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CatchUp {
    /// There was none.
    None,
    /// Sent in the same turn, before the message.
    Sent,
    /// The input was a control command the model never sees; the catch-up
    /// stays pending for the next message.
    Deferred,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Segment {
    Text(String),
    /// A command the agent reported. `rest` is the remaining text when the
    /// command starts the input.
    Command {
        name: String,
        path: Option<String>,
        skill: bool,
    },
    File {
        token: String,
        path: String,
    },
    Skill {
        name: String,
        path: Option<String>,
    },
}

/// What the parser needs: the agent's commands and skills and the project.
#[derive(Clone, Copy, Debug)]
pub struct MentionContext<'a> {
    pub commands: &'a [CommandInfo],
    pub project: &'a Path,
}

/// Split `text` into plain text and recognized tokens. `exists` decides
/// whether an `@` path is a file (injected so tests don't touch the disk).
pub fn parse(
    text: &str,
    context: &MentionContext<'_>,
    exists: &dyn Fn(&Path) -> bool,
) -> Vec<Segment> {
    let mut segments = Vec::new();
    let mut plain = String::new();
    let mut rest = text;
    let mut previous: Option<char> = None;
    while let Some(c) = rest.chars().next() {
        // Code: copy verbatim up to the closing fence or backtick.
        if c == '`' {
            let fence = if rest.starts_with("```") { "```" } else { "`" };
            let end = rest[fence.len()..]
                .find(fence)
                .map(|i| i + 2 * fence.len())
                .unwrap_or(rest.len());
            plain.push_str(&rest[..end]);
            previous = rest[..end].chars().last();
            rest = &rest[end..];
            continue;
        }
        let at_boundary = previous.is_none_or(|p| p.is_whitespace() || "([{\"'".contains(p));
        if at_boundary
            && matches!(c, '/' | '@' | '$')
            && let Some((segment, used)) = token(rest, context, exists)
        {
            if !plain.is_empty() {
                segments.push(Segment::Text(std::mem::take(&mut plain)));
            }
            segments.push(segment);
            previous = rest[..used].chars().last();
            rest = &rest[used..];
            continue;
        }
        plain.push(c);
        previous = Some(c);
        rest = &rest[c.len_utf8()..];
    }
    if !plain.is_empty() {
        segments.push(Segment::Text(plain));
    }
    segments
}

fn token(
    rest: &str,
    context: &MentionContext<'_>,
    exists: &dyn Fn(&Path) -> bool,
) -> Option<(Segment, usize)> {
    let sigil = rest.chars().next()?;
    let body = &rest[1..];
    match sigil {
        '/' | '$' => {
            let len = body
                .find(|c: char| !(c.is_ascii_alphanumeric() || "-_:.".contains(c)))
                .unwrap_or(body.len());
            // A trailing dot is punctuation, not part of the name.
            let name = body[..len].trim_end_matches('.');
            let after = body[name.len()..].chars().next();
            // `/etc/hosts`, `/usr/bin`: a path, not a command.
            if name.is_empty()
                || after.is_some_and(|c| c == '/' || c == '\\' || c.is_alphanumeric())
            {
                return None;
            }
            let info = context
                .commands
                .iter()
                .find(|command| command.name == name)?;
            let segment = if sigil == '$' {
                if !info.skill {
                    return None;
                }
                Segment::Skill {
                    name: info.name.clone(),
                    path: info.path.clone(),
                }
            } else {
                Segment::Command {
                    name: info.name.clone(),
                    path: info.path.clone(),
                    skill: info.skill,
                }
            };
            Some((segment, 1 + name.len()))
        }
        '@' => {
            let len = body
                .find(|c: char| c.is_whitespace() || "\"'`<>()[]{}".contains(c))
                .unwrap_or(body.len());
            let raw = body[..len].trim_end_matches(['.', ',', ';', ':', '!', '?']);
            // `@scope/pkg@1`, `@user`: no path separator or extension, unlikely a file.
            if raw.is_empty() || raw.contains("://") {
                return None;
            }
            let candidate = Path::new(raw);
            let path = if candidate.is_absolute() {
                candidate.to_path_buf()
            } else {
                context.project.join(candidate)
            };
            if !exists(&path) {
                return None;
            }
            Some((
                Segment::File {
                    token: format!("@{raw}"),
                    path: path.to_string_lossy().into_owned(),
                },
                1 + raw.len(),
            ))
        }
        _ => None,
    }
}

/// The text with every file and skill mention replaced by its full path,
/// and mid-text commands by the path of their file. A command that starts
/// the input stays as typed, because the CLI runs it.
pub fn resolve_paths(segments: &[Segment]) -> String {
    let mut out = String::new();
    for (index, segment) in segments.iter().enumerate() {
        match segment {
            Segment::Text(text) => out.push_str(text),
            Segment::Command { name, path, .. } => match (index, path) {
                (0, _) | (_, None) => {
                    out.push('/');
                    out.push_str(name);
                }
                (_, Some(path)) => out.push_str(path),
            },
            Segment::File { path, .. } => out.push_str(path),
            Segment::Skill { name, path } => match path {
                Some(path) => out.push_str(path),
                None => {
                    out.push('$');
                    out.push_str(name);
                }
            },
        }
    }
    out
}

/// The command the input starts with, if any.
pub fn leading_command(segments: &[Segment]) -> Option<&Segment> {
    segments
        .first()
        .filter(|segment| matches!(segment, Segment::Command { .. }))
}
