//! What the user types into a command's terminal, as the bytes a program
//! expects. Nothing here is stored or logged, and `Debug` says nothing.

use super::output::InputMode;

/// A paste longer than this is refused, not cut.
const MAX_PASTE: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum TerminalKey {
    Enter,
    Tab,
    BackTab,
    Backspace,
    Delete,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
}

/// Serialized only on its way to the device that runs the command (D43).
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum TerminalInput {
    Text {
        text: String,
    },
    Key {
        key: TerminalKey,
    },
    /// A character with Control held, such as `c` to interrupt.
    Control {
        character: String,
    },
    Paste {
        text: String,
    },
}

impl std::fmt::Debug for TerminalInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TerminalInput")
    }
}

/// `None`: nothing a terminal can take.
pub(crate) fn encode(input: &TerminalInput, mode: InputMode) -> Option<Vec<u8>> {
    let bytes = match input {
        TerminalInput::Text { text } => plain(text),
        TerminalInput::Key { key } => named(*key, mode).to_vec(),
        TerminalInput::Control { character } => vec![control(character)?],
        TerminalInput::Paste { text } => {
            if text.len() > MAX_PASTE {
                return None;
            }
            let text = plain(text);
            if mode.bracketed_paste && !text.is_empty() {
                [b"\x1b[200~".as_slice(), &text, b"\x1b[201~"].concat()
            } else {
                text
            }
        }
    };
    (!bytes.is_empty()).then_some(bytes)
}

/// Whether a terminal can take it at all.
pub(crate) fn known(input: &TerminalInput) -> bool {
    let mode = InputMode {
        application_cursor: false,
        bracketed_paste: false,
    };
    encode(input, mode).is_some()
}

/// Text without control characters: a paste can't press a key, or end
/// itself early and go on as if typed. A line end is Return.
fn plain(text: &str) -> Vec<u8> {
    text.replace("\r\n", "\n")
        .chars()
        .filter_map(|c| match c {
            '\n' | '\r' => Some('\r'),
            '\t' => Some('\t'),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect::<String>()
        .into_bytes()
}

fn named(key: TerminalKey, mode: InputMode) -> &'static [u8] {
    let application = mode.application_cursor;
    match key {
        TerminalKey::Enter => b"\r",
        TerminalKey::Tab => b"\t",
        TerminalKey::BackTab => b"\x1b[Z",
        TerminalKey::Backspace => b"\x7f",
        TerminalKey::Delete => b"\x1b[3~",
        TerminalKey::Escape => b"\x1b",
        TerminalKey::Up if application => b"\x1bOA",
        TerminalKey::Down if application => b"\x1bOB",
        TerminalKey::Right if application => b"\x1bOC",
        TerminalKey::Left if application => b"\x1bOD",
        TerminalKey::Home if application => b"\x1bOH",
        TerminalKey::End if application => b"\x1bOF",
        TerminalKey::Up => b"\x1b[A",
        TerminalKey::Down => b"\x1b[B",
        TerminalKey::Right => b"\x1b[C",
        TerminalKey::Left => b"\x1b[D",
        TerminalKey::Home => b"\x1b[H",
        TerminalKey::End => b"\x1b[F",
        TerminalKey::PageUp => b"\x1b[5~",
        TerminalKey::PageDown => b"\x1b[6~",
    }
}

fn control(character: &str) -> Option<u8> {
    let mut characters = character.chars();
    let c = characters.next()?.to_ascii_uppercase();
    if characters.next().is_some() {
        return None;
    }
    match c {
        '@'..='_' => u8::try_from(u32::from(c) & 0x1f).ok(),
        ' ' => Some(0),
        '?' => Some(0x7f),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    const PLAIN: InputMode = InputMode {
        application_cursor: false,
        bracketed_paste: false,
    };

    fn paste(text: &str, bracketed_paste: bool) -> Option<Vec<u8>> {
        let mode = InputMode {
            bracketed_paste,
            ..PLAIN
        };
        encode(&TerminalInput::Paste { text: text.into() }, mode)
    }

    #[test]
    fn a_paste_presses_no_keys_and_cant_end_itself() {
        assert_eq!(paste("a\r\nb\nc", false).unwrap(), b"a\rb\rc");
        assert_eq!(paste("a\x03\x04\x1b[A", false).unwrap(), b"a[A");
        let sneaky = "x\x1b[201~rm -rf ~\n\u{9b}201~";
        let sent = paste(sneaky, true).unwrap();
        assert!(sent.starts_with(b"\x1b[200~") && sent.ends_with(b"\x1b[201~"));
        assert_eq!(sent.iter().filter(|b| **b == 0x1b).count(), 2);
        assert_eq!(paste("\x1b\x03", true), None);
        assert_eq!(paste(&"a".repeat(MAX_PASTE + 1), false), None);
    }

    #[test]
    fn keys() {
        let key = |key, mode| encode(&TerminalInput::Key { key }, mode).unwrap();
        assert_eq!(key(TerminalKey::Up, PLAIN), b"\x1b[A");
        let application = InputMode {
            application_cursor: true,
            ..PLAIN
        };
        assert_eq!(key(TerminalKey::Up, application), b"\x1bOA");
        let control = |c: &str| {
            encode(
                &TerminalInput::Control {
                    character: c.into(),
                },
                PLAIN,
            )
        };
        assert_eq!(control("c"), Some(vec![3]));
        assert_eq!(control("D"), Some(vec![4]));
        assert_eq!(control(""), None);
        assert_eq!(control("ü"), None);
        assert_eq!(control("cc"), None);
    }

    #[test]
    fn debug_output_has_nothing_typed() {
        let inputs = [
            TerminalInput::Text {
                text: "example".into(),
            },
            TerminalInput::Paste {
                text: "example".into(),
            },
        ];
        assert!(!format!("{inputs:?}").contains("example"));
    }
}
