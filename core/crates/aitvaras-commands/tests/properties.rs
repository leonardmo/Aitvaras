//! Any text at all: never a crash, and the same answer every time.

use std::path::Path;

use aitvaras_commands::{Place, warnings};
use proptest::prelude::*;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn any_text_is_judged(command in "(?s).{0,400}") {
        let place = Place::new(Path::new("/home/user/project"));
        prop_assert_eq!(warnings(&command, &place), warnings(&command, &place));
    }

    #[test]
    fn any_shell_like_text_is_judged(parts in prop::collection::vec(prop::sample::select(vec![
        "rm", "sudo", "sh", "-c", "curl", "|", "&&", ";", "(", ")", "{", "}", "'", "\"", "`",
        "$(", "${", "<<EOF\n", "\nEOF\n", "<(", ">", "~", "/", "..", "\\", "é", "\n", " ", " ",
        "find", "-exec", "git", "push", "env", "-S", "xargs", "cd", "eval", "[[", "]]", "if",
        "then", "fi", "#", "=", "*", "&",
    ]), 0..60)) {
        warnings(&parts.concat(), &Place::new(Path::new("/home/user/project")));
    }
}

/// Non-ASCII after a brace crashed the parser's C code on Linux; an empty or
/// non-ASCII argument crashed the option rules.
#[test]
fn odd_characters_are_judged() {
    let place = Place::new(Path::new("/home/user/project"));
    for c in ['\u{e9}', '\u{4e2d}', '\u{1f600}', '\u{10ffff}'] {
        for command in [
            format!("echo {{{c}"),
            format!("echo {{1{c}"),
            format!("echo {{1..{c}}}"),
            format!("gh {c}"),
            format!("rm -r '{c}'"),
        ] {
            let found = warnings(&command, &place);
            assert_eq!(found.len(), usize::from(command.starts_with("rm")));
        }
    }
    assert_eq!(warnings("gh pr create --body ''", &place).len(), 1);
    assert_eq!(warnings("rsync '' a host.example:b", &place).len(), 1);
}
