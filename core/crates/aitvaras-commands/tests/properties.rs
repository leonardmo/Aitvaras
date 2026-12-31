//! Any text at all: never a crash, and the same answer every time.

use std::path::Path;

use aitvaras_commands::{Place, always_asks, is_read, on_server, warnings};
use aitvaras_model::CommandWarning;
use proptest::prelude::*;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn any_text_is_judged(command in "(?s).{0,400}") {
        let place = Place::new(Path::new("/home/user/project"));
        prop_assert_eq!(warnings(&command, &place), warnings(&command, &place));
        on_server(&command);
    }

    #[test]
    fn any_shell_like_text_is_judged(parts in prop::collection::vec(prop::sample::select(vec![
        "rm", "sudo", "sh", "-c", "curl", "|", "&&", ";", "(", ")", "{", "}", "'", "\"", "`",
        "$(", "${", "<<EOF\n", "\nEOF\n", "<(", ">", "~", "/", "..", "\\", "é", "\n", " ", " ",
        "find", "-exec", "git", "push", "env", "-S", "xargs", "cd", "eval", "[[", "]]", "if",
        "then", "fi", "#", "=", "*", "&", "F", "F=", ":=", ":-", "%", "%.*", "[0]", ",", "{}", "$F",
        "for F in ", "; do ", "; done", "set -- ", "printf -v ", "/etc/", "ssh",
    ]), 0..60)) {
        let command = parts.concat();
        warnings(&command, &Place::new(Path::new("/home/user/project")));
        on_server(&command);
    }

    /// What counts as a read (D14) never deletes, downloads, rewrites git,
    /// sends data or needs admin rights by the warnings' own rules.
    #[test]
    fn a_read_raises_no_warning_but_place(parts in prop::collection::vec(prop::sample::select(vec![
        "ls", "cat", "grep", "find", "git", "status", "log", "push", "-delete", "-exec", "rm",
        "sudo", "curl", "sh", "-c", "sort", "-o", "rg", "--pre", "x", "/etc/hosts", "|", "&&",
        ";", ">", "/dev/null", "2>&1", "'", "\"", "$(", ")", "`", "<", "cd", "..", "*", " ", " ",
        "echo", "tee", "xargs", "--output=f", "-C", "branch", "new", "--out=f", "-lO", "-rm",
        "--compress=sh", "--pr=x", "/bin/zsh", "-lc", "fish", "ksh", "'a\\'", "#'", "---c",
    ]), 0..30)) {
        reads_agree(&parts.concat())?;
    }

    /// The same around redirects, where the grammar and the check for reads
    /// see different words.
    #[test]
    fn a_read_with_redirects_raises_no_warning_but_place(
        parts in prop::collection::vec(prop::sample::select(vec![
            "ls", "cat", "grep", "git", "status", "cd", "echo", "rm", "sudo", "ssh", "-rf", "--x=y",
            "src", "../x", "/etc/hosts", "~/x", "<a", "< a", "<cd", "2>/dev/null", "> /dev/null",
            ">/dev/null", "2>&1", "2>&-", "&>/dev/null", "</dev/null", "<", "|", "&&", "||", ";",
            "!", "'a b'", "\"$x\"", "*", "#", "\n", "\\\n", "sh -c", "'ls <a b'", "/bin/zsh -lc",
            "'cat 2>/dev/null ../x'", "<<E", "<<<x",
        ]), 0..12),
    ) {
        reads_agree(&parts.join(" "))?;
    }
}

fn reads_agree(command: &str) -> Result<(), TestCaseError> {
    let place = Place::new(Path::new("/home/user/project"));
    if is_read(command, &place) {
        let found = warnings(command, &place);
        prop_assert!(
            found.iter().all(|w| *w == CommandWarning::OutsideProject),
            "{command}: {found:?}"
        );
        prop_assert!(!always_asks(command, &place), "{command}");
    }
    Ok(())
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
