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
