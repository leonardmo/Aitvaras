//! Which code blocks of an answer are commands the user can run (D39).
//!
//! What shows must be what runs, so a block with characters nobody sees has
//! no button. The text of a command is never changed on the way: a block
//! that would need it, such as one with prompts, has none either.

/// Longer commands open in full before they run, as a card cuts them.
const LINES: usize = 3;
const CHARACTERS: usize = 200;

/// Whether a code block marked `language` is a command the user can run.
/// `cut`: its end is missing.
pub(crate) fn is_command(language: Option<&str>, code: &str, cut: bool) -> bool {
    let shell = language.is_some_and(|language| {
        ["bash", "sh", "zsh", "shell", "fish"]
            .iter()
            .any(|shell| language.eq_ignore_ascii_case(shell))
    });
    let lines = || {
        code.lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
    };
    shell
        && !cut
        && !code.starts_with("#!")
        && lines().next().is_some()
        // A copy of a terminal: prompts, and maybe output.
        && !lines().any(|line| line == "$" || line.starts_with("$ "))
        && !has_placeholder(code)
        && !code.chars().any(is_hidden)
}

/// Whether a block's language is fish, which the warnings (D30) can't read.
pub(crate) fn is_fish(language: &str) -> bool {
    language.eq_ignore_ascii_case("fish")
}

/// Whether the user has to see `command` in full first.
pub(crate) fn is_long(command: &str) -> bool {
    command.lines().count() > LINES || command.chars().count() > CHARACTERS
}

/// `<your-host>`: something the user has to fill in. A shell would take it
/// for a redirect.
fn has_placeholder(code: &str) -> bool {
    code.match_indices('<').any(|(at, _)| {
        let rest = &code[at + 1..];
        rest.find('>').is_some_and(|end| {
            let name = &rest[..end];
            name.starts_with(|c: char| c.is_alphabetic())
                && name.ends_with(|c: char| c.is_alphanumeric())
                && name
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'))
        })
    })
}

/// Characters that don't show, look like a plain space, or change the order
/// in which others show.
pub(super) fn is_hidden(c: char) -> bool {
    if matches!(c, ' ' | '\n' | '\t') {
        return false;
    }
    c.is_control()
        || c.is_whitespace()
        || matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{600}'..='\u{605}' | '\u{61c}' | '\u{6dd}' | '\u{70f}'
            | '\u{890}'..='\u{891}' | '\u{8e2}' | '\u{115f}'..='\u{1160}'
            | '\u{17b4}'..='\u{17b5}' | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}'
            | '\u{e000}'..='\u{f8ff}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}'
            | '\u{fff0}'..='\u{fffd}' | '\u{110bd}' | '\u{110cd}' | '\u{13430}'..='\u{1345f}'
            | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{10ffff}')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offered(code: &str) -> bool {
        is_command(Some("bash"), code, false)
    }

    #[test]
    fn shell_commands_have_the_button() {
        for code in [
            "npm test",
            "sudo systemctl restart website",
            "# Install it first\nnpm ci\nnpm test",
            "cat <in.txt >out.txt",
            "sort < names.txt > sorted.txt",
            "echo \"a <- b\" && echo $HOME",
            "cat <<'END'\nhello\nEND",
            "echo Grüße",
            "\tnpm test",
        ] {
            assert!(offered(code), "{code:?}");
        }
        for language in ["sh", "zsh", "shell", "fish", "Bash"] {
            assert!(is_command(Some(language), "ls", false), "{language}");
        }
    }

    #[test]
    fn other_blocks_have_none() {
        for language in [None, Some("rust"), Some("text"), Some("console"), Some("")] {
            assert!(!is_command(language, "ls", false), "{language:?}");
        }
        for code in [
            "",
            "  \n",
            "# only a note",
            "#!/bin/bash\nnpm test",
            "$ npm test\n1 passed",
            "ssh <your-host>",
            "ssh me@<host name> uptime",
        ] {
            assert!(!offered(code), "{code:?}");
        }
        assert!(
            !is_command(Some("bash"), "echo a", true),
            "its end is missing"
        );
    }

    /// What shows isn't what would run.
    #[test]
    fn hidden_characters_take_the_button_away() {
        for hidden in [
            '\r',
            '\u{0}',
            '\u{8}',
            '\u{1b}',
            '\u{7f}',
            '\u{9b}',
            '\u{a0}',
            '\u{ad}',
            '\u{61c}',
            '\u{200b}',
            '\u{200d}',
            '\u{200e}',
            '\u{2028}',
            '\u{202e}',
            '\u{2066}',
            '\u{2800}',
            '\u{3000}',
            '\u{3164}',
            '\u{fe0f}',
            '\u{feff}',
            '\u{fffd}',
            '\u{e000}',
            '\u{e0041}',
            '\u{e0100}',
            '\u{f0000}',
            '\u{100000}',
        ] {
            assert!(!offered(&format!("echo a{hidden}b")), "{hidden:?}");
        }
    }

    #[test]
    fn long_commands_open_in_full_first() {
        assert!(!is_long("a\nb\nc"));
        assert!(is_long("a\nb\nc\nd"));
        assert!(!is_long(&"a".repeat(200)));
        assert!(is_long(&"a".repeat(201)));
        assert!(is_long("a\n\n\n\n\n\nrm -rf ~"), "pushed out of sight");
    }
}
