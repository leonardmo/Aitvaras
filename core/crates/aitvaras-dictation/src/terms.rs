//! The rare, specific terms of a chat and its project (voice-and-meetings.md,
//! "Terms"): names of programs, files and identifiers that no speech model
//! knows how to write.
//!
//! What a chat says is data. A term only ever decides how a dictated word is
//! written, and there is no list of ordinary words to check it against. So
//! only text whose shape no ordinary word has counts here.

use std::collections::HashMap;

/// The most one message is helped by. The most frequent ones win.
pub const MOST_TERMS: usize = 200;
const SHORTEST: usize = 3;
const LONGEST: usize = 40;

/// The specific terms of `texts`, the most frequent first, as they are
/// written most often.
pub fn specific<'a>(texts: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut found: HashMap<String, HashMap<&str, usize>> = HashMap::new();
    for text in texts {
        for word in words(text).filter(|word| is_specific(word)) {
            let written = found.entry(word.to_lowercase()).or_default();
            *written.entry(word).or_default() += 1;
        }
    }
    let mut terms: Vec<(usize, String)> = found
        .into_values()
        .filter_map(|written| {
            let count = written.values().sum();
            // The same one each time, also when two are as frequent.
            let word = written.into_iter().max_by_key(|&(word, n)| (n, word))?.0;
            Some((count, word.to_owned()))
        })
        .collect();
    terms.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    terms.truncate(MOST_TERMS);
    terms.into_iter().map(|(_, word)| word).collect()
}

/// Each word with what belongs to it, such as `main.cpp` and `Zephyr-7B`. Of
/// a path only its parts: nobody says the whole one.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split_whitespace()
        // An address isn't said either, and its parts look like names.
        .filter(|word| !word.contains("://") && !word.contains('@'))
        .flat_map(|word| {
            word.split(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '.' | '-')))
        })
        .map(|word| word.trim_matches(['.', '-', '_']))
}

/// Whether its shape says that it is a name and no ordinary word: a capital
/// within it (`UniFFI`), an underscore, letters with digits (`Zephyr-7B`) or
/// a file's ending (`main.cpp`).
fn is_specific(word: &str) -> bool {
    let length = word.chars().count();
    let letters = word.chars().filter(|c| c.is_alphabetic()).count();
    let digits = word.chars().filter(char::is_ascii_digit).count();
    // Hashes, IDs and dates are mostly digits.
    if !(SHORTEST..=LONGEST).contains(&length) || letters < SHORTEST || digits > letters {
        return false;
    }
    if is_hex(word) {
        return false;
    }
    let capital_within = word
        .chars()
        .zip(word.chars().skip(1))
        .any(|(before, c)| before.is_lowercase() && c.is_uppercase());
    capital_within || word.contains('_') || digits > 0 || has_ending(word)
}

/// `4bec63d9`, and the parts of a UUID.
fn is_hex(word: &str) -> bool {
    word.len() >= 7
        && word.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
        && word.chars().any(|c| c.is_ascii_digit())
}

/// One dot with a name before it and two to four small letters or digits
/// behind it. Not `z.B` and not two sentences without a space between them
/// (`done.Then`).
fn has_ending(word: &str) -> bool {
    word.rsplit_once('.').is_some_and(|(name, ending)| {
        name.chars().count() >= SHORTEST
            && (2..=4).contains(&ending.len())
            && ending
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            && ending.chars().any(|c| c.is_ascii_lowercase())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_programs_and_files_are_terms() {
        let text = "UniFFI makes `CoreConfig` in core/src/main.cpp, \
                    (see schema.sql) with Zephyr-7B and run_all. UniFFI again.";
        let found = specific([text]);
        assert_eq!(found[0], "UniFFI", "the most frequent first");
        for term in [
            "CoreConfig",
            "main.cpp",
            "schema.sql",
            "Zephyr-7B",
            "run_all",
        ] {
            assert!(found.contains(&term.to_owned()), "{term}: {found:?}");
        }
        assert_eq!(found.len(), 6, "{found:?}");
    }

    #[test]
    fn ordinary_words_are_none() {
        let text = "Der nächste Test ist am Montag, z.B. um 12:30. I'm done.Then we go! \
                    The cloud MUST stay. Haus-Tür, 2027-01-01, 3.5, 20th, e.g. this.";
        assert_eq!(specific([text]), Vec::<String>::new());
    }

    #[test]
    fn hashes_addresses_and_mail_are_none() {
        let text = "4bec63d93 a8296080e1f2 https://git.example.org/SomeName/x \
                    SomeBody@example.org 64e9e96c-2792-186d";
        assert_eq!(specific([text]), Vec::<String>::new());
    }

    #[test]
    fn it_is_written_as_it_is_most_often_and_there_is_a_limit() {
        assert_eq!(specific(["GitLab GitLab gitLab"]), ["GitLab"]);
        let many: String = (0..1000).map(|n| format!("name{n}x ")).collect();
        assert_eq!(specific([many.as_str()]).len(), MOST_TERMS);
        assert!(specific(["aB".repeat(1_000_000).as_str()]).is_empty());
    }
}
