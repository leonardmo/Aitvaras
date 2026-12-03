//! The placeholder title a chat gets on its first Send (chat.md, "Titles").
//! A model title replaces it later.

/// Words that open a request without saying what it's about.
const FILLER: &[&str] = &[
    "please", "can", "could", "would", "you", "hey", "hi", "hello", "bitte", "kannst", "du",
];

const MAX_WORDS: usize = 6;
const MAX_CHARS: usize = 60;

/// The first meaningful words of the first line, without leading filler.
pub fn placeholder_title(text: &str) -> String {
    let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let words: Vec<&str> = line.split_whitespace().collect();
    let start = words
        .iter()
        .position(|w| {
            let bare: String = w
                .chars()
                .filter(|c| c.is_alphanumeric())
                .collect::<String>()
                .to_lowercase();
            !FILLER.contains(&bare.as_str())
        })
        .unwrap_or(0);
    let mut title = String::new();
    for word in words.iter().skip(start).take(MAX_WORDS) {
        if title.chars().count() + word.chars().count() + 1 > MAX_CHARS {
            break;
        }
        if !title.is_empty() {
            title.push(' ');
        }
        title.push_str(word);
    }
    let title = title
        .trim_end_matches(['?', '.', ',', ':', ';', '!'])
        .to_owned();
    let mut chars = title.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => "New chat".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filler_is_dropped_and_length_capped() {
        assert_eq!(
            placeholder_title("can you please fix the login bug?"),
            "Fix the login bug"
        );
        assert_eq!(placeholder_title("Bitte erkläre das"), "Erkläre das");
        assert_eq!(
            placeholder_title("one two three four five six seven"),
            "One two three four five six"
        );
        assert_eq!(
            placeholder_title("\n\n  rename the module\nmore"),
            "Rename the module"
        );
        assert_eq!(placeholder_title("   "), "New chat");
        assert_eq!(placeholder_title("please"), "Please");
        let long = "a".repeat(100);
        assert_eq!(placeholder_title(&long), "New chat");
    }
}
