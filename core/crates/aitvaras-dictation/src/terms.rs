//! The rare, specific terms of a chat and its project (voice-and-meetings.md,
//! "Terms"): names of programs, files and identifiers that no speech model
//! knows how to write.
//!
//! What a chat says is data: a term only ever decides how a dictated word is
//! written. There is no list of ordinary words to check it against, so a word
//! is replaced only when it sounds like a term and either the term's shape
//! says that it is none (`UniFFI`) or the engine wasn't sure what it heard.
//! It is sure of nearly every ordinary word.

use std::collections::HashMap;
use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::engine::{Answer, Part};

/// The most of each kind that some texts give. The most frequent ones win.
pub const MOST_TERMS: usize = 200;
const SHORTEST: usize = 3;
const LONGEST: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    /// The user added it.
    Own,
    /// Its shape says that it is no ordinary word.
    Specific,
    /// A word with a capital. In German that is every noun, too.
    Name,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Term {
    pub text: String,
    pub kind: Kind,
}

impl Term {
    pub fn new(text: impl Into<String>, kind: Kind) -> Self {
        Self {
            text: text.into(),
            kind,
        }
    }

    /// A name somebody gave, such as a project's: of the kind its shape says.
    pub fn named(text: impl Into<String>) -> Self {
        let text = text.into();
        let kind = if is_specific(&text) {
            Kind::Specific
        } else {
            Kind::Name
        };
        Self { text, kind }
    }
}

/// The terms of `texts`, the specific ones first and of each kind the most
/// frequent first, as they are written most often.
pub fn of_texts<'a>(texts: impl IntoIterator<Item = &'a str>) -> Vec<Term> {
    #[derive(Default)]
    struct Found<'a> {
        written: HashMap<&'a str, usize>,
        /// Written with a small letter, or only where every word has a
        /// capital: an ordinary word.
        small: bool,
        within: bool,
    }
    let mut found: HashMap<String, Found<'_>> = HashMap::new();
    for text in texts {
        let mut starts = true;
        for (word, ends) in words(text) {
            if !word.is_empty() && is_latin(word) {
                let one = found.entry(word.to_lowercase()).or_default();
                *one.written.entry(word).or_default() += 1;
                one.small |= !word.starts_with(char::is_uppercase);
                one.within |= !starts;
                starts = false;
            }
            starts |= ends;
        }
    }
    let mut terms: Vec<(Kind, usize, &str)> = found
        .into_values()
        .filter_map(|one| {
            let count = one.written.values().sum();
            // The same one each time, also when two are as frequent.
            let word = one
                .written
                .into_iter()
                .max_by_key(|&(word, n)| (n, word))?
                .0;
            let kind = if is_specific(word) {
                Kind::Specific
            } else if !one.small && one.within && is_name(word) {
                Kind::Name
            } else {
                return None;
            };
            Some((kind, count, word))
        })
        .collect();
    terms.sort_by(|a, b| (a.0 == Kind::Name, b.1, a.2).cmp(&(b.0 == Kind::Name, a.1, b.2)));
    // Each kind for itself: many identifiers leave room for the names.
    let (mut specific, mut names) = (0, 0);
    terms.retain(|term| {
        let count = if term.0 == Kind::Name {
            &mut names
        } else {
            &mut specific
        };
        *count += 1;
        *count <= MOST_TERMS
    });
    terms
        .into_iter()
        .map(|(kind, _, word)| Term::new(word, kind))
        .collect()
}

/// Each word with what belongs to it, such as `main.cpp` and `Zephyr-7B`, and
/// whether a sentence may end after it. Of a path only its parts: nobody says
/// the whole one.
fn words(text: &str) -> impl Iterator<Item = (&str, bool)> {
    text.split_whitespace()
        // An address isn't said either, and its parts look like names.
        .filter(|word| !word.contains("://") && !word.contains('@'))
        .flat_map(|word| {
            word.split_inclusive(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '.' | '-')))
        })
        .map(|word| {
            let ends = word.ends_with(['.', '!', '?', ':', '*', '#', '"', '|']);
            (word.trim_matches(|c: char| !c.is_alphanumeric()), ends)
        })
}

/// Only letters that German, English and their neighbours write: one that
/// merely looks like them must not get into the user's message.
fn is_latin(word: &str) -> bool {
    word.chars()
        .all(|c| !c.is_alphabetic() || matches!(c, '\0'..='\u{24f}' | '\u{1e00}'..='\u{1eff}'))
}

/// A word of letters alone with one capital, its first.
fn is_name(word: &str) -> bool {
    (4..=LONGEST).contains(&word.chars().count())
        && word.starts_with(char::is_uppercase)
        && word.chars().skip(1).all(char::is_lowercase)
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

/// Where the terms for the message at a place come from. It may block.
pub trait Terms: std::fmt::Debug + Send + Sync {
    fn terms(&self, place: &str) -> Vec<Term>;
}

/// None, so what was heard stays as it is.
#[derive(Debug)]
pub struct NoTerms;

impl Terms for NoTerms {
    fn terms(&self, _place: &str) -> Vec<Term> {
        Vec::new()
    }
}

/// A word that was replaced by a term.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// Where the term is in the text, in UTF-16 units as both apps count.
    pub start: u32,
    pub length: u32,
    /// What the engine heard.
    pub heard: String,
}

/// What was said, with the terms written as they are.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Text {
    pub text: String,
    /// In the order of the text.
    pub changes: Vec<Change>,
}

impl From<String> for Text {
    fn from(text: String) -> Self {
        Self {
            text,
            changes: Vec::new(),
        }
    }
}

/// The most words that are heard for one term ("use effect"), if it doesn't
/// have more itself.
const MOST_WORDS: usize = 4;

/// Up to here the engine isn't sure of a word, and below `VERY_UNSURE` it
/// guesses. Measured: voice-and-meetings.md, "Terms".
const UNSURE: f32 = 0.7;
const UNSURE_FOR_OWN: f32 = 0.8;
const VERY_UNSURE: f32 = 0.5;
/// How far two sounds are apart, as a share of the longer one.
const SAME: f32 = 0.05;
const CLOSE: f32 = 0.2;
const SIMILAR: f32 = 0.3;

struct Word {
    start: usize,
    end: usize,
    sure: f32,
}

/// Writes the terms in what the engine heard as they are.
pub fn write(heard: &Answer, terms: &[Term]) -> Text {
    let text = &heard.text;
    let words = heard_words(text, &heard.parts);
    let terms: Vec<(&Term, Vec<char>)> = terms
        .iter()
        .map(|term| (term, sound(&term.text)))
        .filter(|(term, sound)| sound.len() >= SHORTEST || term.kind == Kind::Own)
        .collect();
    let mut found: Vec<Match<'_>> = (0..words.len())
        .flat_map(|first| meant(text, &words, first, &terms))
        .collect();
    let keep: Vec<bool> = found
        .iter()
        .map(|one| !found.iter().any(|other| gives_way(one, other)))
        .collect();
    let mut keep = keep.into_iter();
    found.retain(|_| keep.next().unwrap_or(true));
    // The closest first, so a term never takes a word beside it along. Of those
    // that sound the same the longest (`AgentSession`, not `Agent`), then the
    // user's own, then what is written like this already.
    found.sort_by(|a, b| {
        a.apart
            .total_cmp(&b.apart)
            .then(b.words.len().cmp(&a.words.len()))
            .then((b.term.kind == Kind::Own).cmp(&(a.term.kind == Kind::Own)))
            .then(b.written.cmp(&a.written))
    });
    let mut taken = vec![false; words.len()];
    found.retain(|one| {
        let free = !taken[one.words.clone()].contains(&true);
        if free {
            taken[one.words.clone()].fill(true);
        }
        free
    });
    found.sort_by_key(|one| one.words.start);
    let (mut out, mut changes) = (String::with_capacity(text.len()), Vec::new());
    let mut at = 0;
    for Match {
        words: of,
        term,
        end,
        ..
    } in found
    {
        let start = words[of.start].start;
        if text[start..end] == term.text {
            continue;
        }
        out.push_str(&text[at..start]);
        changes.push(Change {
            start: units(&out),
            length: units(&term.text),
            heard: text[start..end].to_owned(),
        });
        out.push_str(&term.text);
        at = end;
    }
    out.push_str(&text[at..]);
    Text { text: out, changes }
}

/// The English `'s` that `rest` begins with. It isn't part of a name: only the
/// name before it is replaced.
fn genitive(rest: &str) -> &str {
    ["'s", "’s"]
        .into_iter()
        .find(|end| {
            rest.strip_prefix(end)
                .is_some_and(|rest| !rest.starts_with(char::is_alphanumeric))
        })
        .unwrap_or_default()
}

fn units(text: &str) -> u32 {
    u32::try_from(text.encode_utf16().count()).unwrap_or(u32::MAX)
}

/// The words of `text` and how sure the engine was of each: as sure as of its
/// least sure part. Without matching parts it counts as sure of all.
fn heard_words(text: &str, parts: &[Part]) -> Vec<Word> {
    let joined: String = parts.iter().map(|part| part.text.as_str()).collect();
    let skipped = joined.len() - joined.trim_start().len();
    let known = joined.trim() == text;
    let mut words = Vec::new();
    for word in text.split_whitespace() {
        let from = word.as_ptr() as usize - text.as_ptr() as usize;
        let core = word.trim_matches(|c: char| !c.is_alphanumeric());
        if core.is_empty() {
            continue;
        }
        let start = from + (core.as_ptr() as usize - word.as_ptr() as usize);
        let core = core
            .find(['\'', '’'])
            .filter(|&at| at > 0 && genitive(&core[at..]).len() == core.len() - at)
            .map_or(core, |at| &core[..at]);
        words.push(Word {
            start,
            end: start + core.len(),
            sure: 1.0,
        });
    }
    if known {
        let (mut at, mut word) = (0, 0);
        for part in parts {
            let (start, end) = (at, at + part.text.len());
            at = end;
            while words
                .get(word)
                .is_some_and(|one| one.end + skipped <= start)
            {
                word += 1;
            }
            if let Some(one) = words.get_mut(word)
                && one.start + skipped < end
                && part.text.contains(char::is_alphanumeric)
            {
                one.sure = one.sure.min(part.sure);
            }
        }
    }
    words
}

/// A term that some words may be.
struct Match<'a> {
    apart: f32,
    /// The same, word by word.
    by_words: f32,
    /// It is written like this already.
    written: bool,
    /// The engine guessed one of the words.
    guessed: bool,
    /// Where they end in the text.
    end: usize,
    words: Range<usize>,
    term: &'a Term,
}

/// Whether `one` doesn't count because of `other`: the same term with a word
/// more or less that fits it better, or the user's own word where the chat
/// only spells it another way.
fn gives_way(one: &Match<'_>, other: &Match<'_>) -> bool {
    let (words, others) = (&one.words, &other.words);
    let within = |a: &Range<usize>, b: &Range<usize>| b.start <= a.start && a.end <= b.end;
    let same_term = std::ptr::eq(one.term, other.term)
        && words != others
        && (within(words, others) || within(others, words));
    let own = one.written
        && words == others
        && one.term.kind != Kind::Own
        && other.term.kind == Kind::Own
        && (other.apart <= SAME || other.guessed);
    same_term && fits_better(other, one) || own
}

/// "UniFFI I" sounds just like `UniFFI`, and "Analysis" nearly like `Analysis
/// I`. So where that hardly tells, it is compared word by word.
fn fits_better(one: &Match<'_>, other: &Match<'_>) -> bool {
    if (one.apart - other.apart).abs() > SAME {
        return one.apart < other.apart;
    }
    one.by_words
        .total_cmp(&other.by_words)
        .then(one.words.len().cmp(&other.words.len()))
        .is_lt()
}

/// The words in a term or in what was heard: `UniFFI` has two, and so has
/// `main.py`.
fn parts(text: &str) -> impl Iterator<Item = &str> {
    let mut before = ' ';
    let mut cuts: Vec<usize> = text
        .char_indices()
        .filter(|&(_, c)| {
            let cut = before.is_lowercase() && c.is_uppercase();
            before = c;
            cut
        })
        .map(|(at, _)| at)
        .collect();
    cuts.push(text.len());
    let mut from = 0;
    cuts.into_iter()
        .map(move |to| &text[std::mem::replace(&mut from, to)..to])
        .flat_map(|part| part.split(|c: char| !c.is_alphanumeric()))
        .filter(|part| !part.is_empty())
}

/// How it sounds when each word is said for itself.
fn sound_by_words(text: &str) -> Vec<char> {
    parts(text).flat_map(sound).collect()
}

/// `Analysis II` isn't "Analysis I": a word too short to go by its sound has
/// to be the one that was heard.
fn another_short_word(heard: &str, term: &str) -> bool {
    let words = |text: &str| -> Vec<String> {
        text.split_whitespace()
            .map(|word| {
                word.trim_matches(|c: char| !c.is_alphanumeric())
                    .to_lowercase()
            })
            .collect()
    };
    let (heard, term) = (words(heard), words(term));
    term.len() > 1
        && (term.iter()).any(|word| sound(word).len() < SHORTEST && !heard.contains(word))
}

/// What stands between the words of a term, besides spaces: `Dr. Kowalski`.
fn marks(term: &str) -> String {
    let end = term
        .trim_end()
        .rfind(char::is_whitespace)
        .unwrap_or_default();
    let within = term[..end].split_whitespace();
    within
        .flat_map(|word| {
            word.chars()
                .rev()
                .take_while(|c| !c.is_alphanumeric())
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The terms that the words from `first` on may be.
fn meant<'a>(
    text: &str,
    words: &[Word],
    first: usize,
    terms: &[(&'a Term, Vec<char>)],
) -> Vec<Match<'a>> {
    let mut found = Vec::new();
    let mut sure = 1.0_f32;
    let most = |term: &Term| parts(&term.text).count().max(MOST_WORDS);
    let longest = terms.iter().map(|(term, _)| most(term)).max().unwrap_or(0);
    let mut between = String::new();
    for end in first + 1..=(first + longest).min(words.len()) {
        if end - first > 1 {
            let space = &text[words[end - 2].end..words[end - 1].start];
            let space = &space[genitive(space).len()..];
            between.extend(space.chars().filter(|c| !c.is_whitespace()));
        }
        // Not over a comma or a sentence's end, unless the term has it too.
        let may_be = |term: &Term| {
            end - first <= most(term)
                && (between.is_empty() || {
                    let marks = marks(&term.text);
                    between.chars().all(|c| marks.contains(c))
                })
        };
        if !between.is_empty() && !terms.iter().any(|(term, _)| may_be(term)) {
            break;
        }
        sure = sure.min(words[end - 1].sure);
        let from = |till: usize| &text[words[first].start..till];
        let without = words[end - 1].end;
        let with = without + genitive(&text[without..]).len();
        let heard_as = [without, with].map(|till| (till, sound(from(till))));
        for (term, term_sound) in terms {
            if !may_be(term) {
                continue;
            }
            // A term that ends like this itself: `McDonald's`.
            let whole = term.text.ends_with("'s") || term.text.ends_with("’s");
            let (till, heard_sound) = &heard_as[usize::from(whole)];
            let (till, heard) = (*till, from(*till));
            let longer = heard_sound.len().max(term_sound.len());
            // Nothing that far apart in length is close.
            if heard_sound.len().abs_diff(term_sound.len()) * 2 > longer {
                continue;
            }
            #[allow(clippy::cast_precision_loss)]
            let apart = distance(heard_sound, term_sound) / longer.max(1) as f32;
            let written = heard == term.text;
            if written || is_meant(heard, heard_sound, term, term_sound, apart, sure) {
                found.push(Match {
                    apart,
                    by_words: distance(&sound_by_words(heard), &sound_by_words(&term.text)),
                    written,
                    guessed: sure < VERY_UNSURE,
                    end: till,
                    words: first..end,
                    term,
                });
            }
        }
    }
    found
}

fn is_meant(
    heard: &str,
    heard_sound: &[char],
    term: &Term,
    term_sound: &[char],
    apart: f32,
    sure: f32,
) -> bool {
    // Too short to go by its sound: one of their own gets its capitals, but
    // "it" isn't always `IT`.
    if term_sound.len() < SHORTEST {
        return sure < UNSURE_FOR_OWN && heard.to_lowercase() == term.text.to_lowercase();
    }
    if another_short_word(heard, &term.text) {
        return false;
    }
    // Only a capital more or less: the wind, or the `Mistral` of this chat.
    // Said well enough to leave it.
    // The same with a word beside it: "the mistral".
    let written = term.text.to_lowercase();
    let same_letters = heard
        .split_whitespace()
        .any(|word| word.to_lowercase() == written);
    // A short word is soon like another one: "lama" isn't `Ollama`.
    let long = term_sound.len() >= 7;
    // And a very short one is like "is" or "so": `iOS`.
    let close = |unsure: f32| {
        term_sound.len() >= 5
            && (long || begins_alike(heard_sound, term_sound))
            && sure < unsure
            && apart <= CLOSE
    };
    // In German every noun is a name here, and a short one is soon like some
    // other word: "chart" isn't `Karte`.
    let name = term_sound.len() >= 6 && !same_letters;
    let similar = long && sure < VERY_UNSURE && apart <= SIMILAR;
    match term.kind {
        // For one of their own, the user said that this is how it is written.
        Kind::Own | Kind::Specific => apart <= SAME || close(UNSURE_FOR_OWN) || similar,
        // Several ordinary words together are soon like a name.
        Kind::Name => name && (close(UNSURE) || similar && !heard.contains(char::is_whitespace)),
    }
}

fn begins_alike(a: &[char], b: &[char]) -> bool {
    a.first() == b.first()
}

/// How a word sounds, roughly, as German and English write sounds: `ph`, `v`
/// and `w` are one, `k`, `c`, `ck` and `g` too.
fn sound(word: &str) -> Vec<char> {
    const WRITTEN: &[(&str, &str)] = &[
        ("tsch", "C"),
        ("eigh", "A"),
        ("sch", "S"),
        ("igh", "A"),
        ("sh", "S"),
        ("ch", "k"),
        ("ph", "f"),
        ("ck", "k"),
        ("qu", "kf"),
        ("tz", "s"),
        ("th", "t"),
        ("dt", "t"),
        ("ei", "A"),
        ("ai", "A"),
        ("ay", "A"),
        ("ey", "A"),
        ("eu", "O"),
        ("äu", "O"),
        ("oi", "O"),
        ("au", "U"),
        ("ou", "U"),
        ("ow", "U"),
        ("aw", "U"),
        ("ie", "i"),
        ("ee", "i"),
        ("ea", "i"),
        ("oo", "u"),
        ("q", "k"),
        ("x", "ks"),
        ("z", "s"),
        ("c", "k"),
        ("v", "f"),
        ("w", "f"),
        ("ä", "e"),
        ("ö", "e"),
        ("ü", "i"),
        ("ß", "s"),
        ("y", "i"),
        ("j", "i"),
        ("d", "t"),
        ("b", "p"),
        ("g", "k"),
    ];
    let word: String = word
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    let mut sounds: Vec<char> = Vec::with_capacity(word.len());
    let mut rest = word.as_str();
    while let Some(first) = rest.chars().next() {
        let known = WRITTEN
            .iter()
            .find(|(written, _)| rest.starts_with(written));
        let (length, heard) = match known {
            Some((written, heard)) => (written.len(), *heard),
            // Silent, but at the start.
            None if first == 'h' && !sounds.is_empty() => (1, ""),
            None => (first.len_utf8(), &rest[..first.len_utf8()]),
        };
        for c in heard.chars() {
            if sounds.last() != Some(&c) {
                sounds.push(c);
            }
        }
        rest = &rest[length..];
    }
    sounds
}

fn is_vowel(c: char) -> bool {
    "aeiouAOU".contains(c)
}

/// How much has to change to make one sound of the other.
fn distance(a: &[char], b: &[char]) -> f32 {
    let missing = |c: char| if is_vowel(c) { 0.6 } else { 1.0 };
    let other = |a: char, b: char| {
        const ALIKE: [(char, char); 7] = [
            ('s', 'S'),
            ('m', 'n'),
            ('t', 'S'),
            ('C', 'S'),
            ('f', 'p'),
            ('k', 't'),
            ('l', 'r'),
        ];
        if a == b {
            0.0
        } else if is_vowel(a) && is_vowel(b) {
            0.4
        } else if ALIKE.contains(&(a, b)) || ALIKE.contains(&(b, a)) {
            0.5
        } else if is_vowel(a) == is_vowel(b) {
            1.1
        } else {
            1.5
        }
    };
    let mut row = vec![0.0_f32];
    for &c in b {
        row.push(row[row.len() - 1] + missing(c));
    }
    for &x in a {
        let mut before = row[0];
        row[0] += missing(x);
        for (j, &y) in b.iter().enumerate() {
            let replaced = before + other(x, y);
            before = row[j + 1];
            row[j + 1] = replaced.min(before + missing(x)).min(row[j] + missing(y));
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn specific(text: &str) -> Vec<String> {
        of_texts([text])
            .into_iter()
            .filter(|term| term.kind == Kind::Specific)
            .map(|term| term.text)
            .collect()
    }

    /// Words with how sure the engine was of them.
    fn heard(words: &[(&str, f32)]) -> Answer {
        let parts: Vec<Part> = words
            .iter()
            .enumerate()
            .map(|(at, (word, sure))| Part {
                text: format!("{}{word}", if at > 0 { " " } else { "" }),
                sure: *sure,
            })
            .collect();
        Answer {
            text: parts.iter().map(|part| part.text.as_str()).collect(),
            parts,
        }
    }

    fn terms() -> Vec<Term> {
        vec![
            Term::new("UniFFI", Kind::Specific),
            Term::new("useEffect", Kind::Specific),
            Term::new("nextest", Kind::Own),
            Term::new("Kowalski", Kind::Name),
            Term::new("Claude", Kind::Name),
            Term::new("Ollama", Kind::Name),
            Term::new("Mistral", Kind::Name),
            Term::new("Karte", Kind::Name),
            Term::new("iOS", Kind::Specific),
        ]
    }

    #[test]
    fn names_of_programs_and_files_are_specific() {
        let text = "UniFFI makes `CoreConfig` in core/src/main.cpp, \
                    (see schema.sql) with Zephyr-7B and run_all. UniFFI again.";
        let found = specific(text);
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
    fn ordinary_words_are_not_specific() {
        let text = "Der nächste Test ist am Montag, z.B. um 12:30. I'm done.Then we go! \
                    The cloud MUST stay. Haus-Tür, 2027-01-01, 3.5, 20th, e.g. this.";
        assert_eq!(specific(text), Vec::<String>::new());
    }

    #[test]
    fn hashes_addresses_and_mail_are_no_terms() {
        let text = "4bec63d93 a8296080e1f2 https://git.example.org/SomeName/x \
                    SomeBody@example.org 64e9e96c-2792-186d";
        assert_eq!(of_texts([text]), []);
    }

    #[test]
    fn a_name_has_a_capital_within_a_sentence_and_everywhere() {
        let text = "Ask Kowalski about it. Please wait. Then please ask Grafana, or Cloud. \
                    The cloud is fine.";
        let names: Vec<String> = of_texts([text]).into_iter().map(|term| term.text).collect();
        assert_eq!(names, ["Grafana", "Kowalski"]);
    }

    #[test]
    fn it_is_written_as_it_is_most_often_and_there_is_a_limit() {
        assert_eq!(specific("GitLab GitLab gitLab"), ["GitLab"]);
        let many: String = (0..1000).map(|n| format!("name{n}x ")).collect();
        assert_eq!(of_texts([many.as_str()]).len(), MOST_TERMS);
        assert_eq!(of_texts(["aB".repeat(1_000_000).as_str()]), []);
    }

    #[test]
    fn what_the_engine_misheard_becomes_the_term() {
        for (words, text) in [
            (
                vec![("with", 1.0), ("Uni", 1.0), ("FFI.", 0.9)],
                "with UniFFI.",
            ),
            (
                vec![("the", 1.0), ("use", 1.0), ("effect,", 1.0)],
                "the useEffect,",
            ),
            (
                vec![("run", 1.0), ("next", 0.71), ("test", 1.0)],
                "run nextest",
            ),
            (
                vec![("Frag", 1.0), ("Howalski,", 0.44), ("ob", 1.0)],
                "Frag Kowalski, ob",
            ),
        ] {
            assert_eq!(write(&heard(&words), &terms()).text, text);
        }
    }

    #[test]
    fn words_the_engine_was_sure_of_stay() {
        for text in [
            "not a single cloud in the sky",
            "the llama at the zoo",
            "he used the effect",
            "",
        ] {
            let sure: Vec<(&str, f32)> = text.split(' ').map(|word| (word, 0.97)).collect();
            let sure = if text.is_empty() { Vec::new() } else { sure };
            let written = write(&heard(&sure), &terms());
            assert_eq!(written, Text::from(text.to_owned()));
        }
        // Nor what it wasn't sure of, if it is short or the same word.
        let unsure = heard(&[
            ("the", 0.4),
            ("lama", 0.47),
            ("and", 0.5),
            ("mistral", 0.6),
            ("chart", 0.4),
        ]);
        assert_eq!(write(&unsure, &terms()).changes, []);
    }

    #[test]
    fn a_word_of_the_users_own_is_always_written_their_way() {
        let sure = heard(&[("the", 1.0), ("next", 1.0), ("test", 1.0), ("runs", 1.0)]);
        assert_eq!(write(&sure, &terms()).text, "the nextest runs");
    }

    fn written(words: &[(&str, f32)], terms: &[(&str, Kind)]) -> String {
        let terms: Vec<Term> = (terms.iter())
            .map(|&(text, kind)| Term::new(text, kind))
            .collect();
        write(&heard(words), &terms).text
    }

    #[test]
    fn the_users_own_wins_over_what_the_chat_misspelled() {
        let said = [("ask", 1.0), ("Kovalski", 0.4)];
        let chat = ("Kovalski", Kind::Name);
        for terms in [
            [("Kowalski", Kind::Own), chat],
            [chat, ("Kowalski", Kind::Own)],
        ] {
            assert_eq!(written(&said, &terms), "ask Kowalski");
        }
        // Two of their own that sound the same: as it was heard.
        let both = [("Maier", Kind::Own), ("Meier", Kind::Own)];
        assert_eq!(written(&[("Meier", 1.0)], &both), "Meier");
        assert_eq!(written(&[("Maier", 1.0)], &both), "Maier");
    }

    #[test]
    fn a_word_beside_it_stays() {
        let said = [("frag", 1.0), ("the", 1.0), ("Howalski", 0.4)];
        let text = written(&said, &[("Kowalski", Kind::Name)]);
        assert_eq!(text, "frag the Kowalski");
        // Also one that sounds like the term's end.
        let terms = [
            ("UniFFI", Kind::Specific),
            ("main.py", Kind::Specific),
            ("upstream.rs", Kind::Specific),
            ("Ollama", Kind::Own),
            ("Home Assistant", Kind::Own),
        ];
        for (said, text) in [
            ("With UniFFI I can", "With UniFFI I can"),
            ("With Uni FFI I can", "With UniFFI I can"),
            ("in main.py I added", "in main.py I added"),
            ("give Ollama a try", "give Ollama a try"),
            ("in upstream are es", "in upstream.rs"),
        ] {
            let said: Vec<(&str, f32)> = said.split(' ').map(|word| (word, 0.75)).collect();
            assert_eq!(written(&said, &terms), text);
        }
        let said = [("the", 1.0), ("Rome", 1.0), ("assistant", 0.45)];
        assert_eq!(written(&said, &terms), "the Home Assistant");
    }

    #[test]
    fn no_small_word_beside_a_term_gets_lost() {
        let small = [
            "I", "a", "the", "is", "it", "he", "you", "we", "in", "on", "so", "and", "es", "ist",
            "ein", "die", "am", "zu", "sie", "ob", "so", "ja", "auch", "s", "e",
        ];
        for term in [
            "UniFFI",
            "main.py",
            "useEffect",
            "Kowalski",
            "nextest",
            "Zephyr-7B",
        ] {
            for kind in [Kind::Own, Kind::Specific, Kind::Name] {
                for word in small {
                    for sure in [1.0, 0.75, 0.4] {
                        for said in [[term, word, "x"], [word, term, "x"], ["x", word, term]] {
                            let text = written(&said.map(|word| (word, sure)), &[(term, kind)]);
                            assert_eq!(text, said.join(" "), "{kind:?}, {sure}");
                        }
                    }
                }
            }
        }
    }

    /// Whatever stands beside it, also what sounds like its own first or last
    /// word.
    #[test]
    fn a_term_heard_in_parts_is_written_once() {
        for (term, said) in [
            ("Lineare Algebra I", "Lineare Algebra I"),
            ("Geometrie I", "Geometrie I"),
            ("Chemie II", "Chemie II"),
            (
                "Grundlagen der linearen Algebra I",
                "Grundlagen der linearen Algebra I",
            ),
            (
                "Introduction to Computer Science I",
                "introduction to computer science I",
            ),
            ("Perplexity AI", "Perplexity AI"),
            ("I Robot", "I Robot"),
            ("eCommercePlatform", "e commerce platform"),
            ("AiAssistantService", "AI assistant service"),
            ("useEffect", "use effect"),
            ("UniFFI", "Uni FFI"),
            ("loadSession", "load session"),
            ("iCloudDriveSync", "i cloud drive sync"),
            ("GitHub Actions", "git hub actions"),
            ("Vitamin E", "vitamin e"),
            ("Dr. Anna Kowalski", "Dr. Anna Kowalski"),
            ("St. Petersburg", "St. Petersburg"),
            ("Analysis I, II", "Analysis I, II"),
            ("is_user_logged_in_now", "is user logged in now"),
            (
                "eCommercePlatformServiceWorker",
                "e commerce platform service worker",
            ),
        ] {
            for kind in [Kind::Own, Kind::Specific] {
                for sure in [1.0, 0.75, 0.4] {
                    for (left, right) in [
                        ("x", "x"),
                        ("x", "I"),
                        ("I", "x"),
                        ("a", "the"),
                        ("in", "is"),
                        ("die", "e"),
                        ("I", "I"),
                    ] {
                        let said = format!("{left} {said} {right}");
                        let said: Vec<_> = said.split(' ').map(|word| (word, sure)).collect();
                        let text = written(&said, &[(term, kind)]);
                        assert_eq!(text, format!("{left} {term} {right}"), "{kind:?}, {sure}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_small_word_beside_a_misheard_term_stays() {
        for (term, heard) in [
            ("UniFFI", "Unify"),
            ("UniFFI", "Uni FFI"),
            ("nextest", "next test"),
            ("Kowalski", "Howalski"),
            ("useEffect", "use effect"),
            ("Kubernetes", "Cubernetes"),
            ("main.py", "main pie"),
            ("loadSession", "lode session"),
            ("Ollama", "Olama"),
            ("Perplexity AI", "Perplexety AI"),
        ] {
            for small in [
                "I", "a", "the", "is", "he", "in", "so", "es", "die", "zu", "ob",
            ] {
                for said in [
                    format!("x {heard} {small} x"),
                    format!("x {small} {heard} x"),
                ] {
                    let words: Vec<_> = said.split(' ').map(|word| (word, 0.4)).collect();
                    let text = written(&words, &[(term, Kind::Own)]);
                    assert_eq!(text, said.replace(heard, term));
                }
            }
        }
    }

    #[test]
    fn a_term_with_another_number_is_another_one() {
        let terms = [("Analysis II", Kind::Own)];
        for sure in [1.0, 0.75, 0.4] {
            let said = [("in", 1.0), ("Analysis", 1.0), ("I", sure)];
            assert_eq!(written(&said, &terms), "in Analysis I");
        }
        let said = [("in", 1.0), ("Analysis", 0.4), ("morgen", 1.0)];
        assert_eq!(written(&said, &terms), "in Analysis morgen");
    }

    #[test]
    fn a_misheard_term_takes_its_last_word_along() {
        for (term, said) in [
            ("Perplexity AI", "Proplexity AI"),
            ("Elektrotechnik I", "Elektotechnik I"),
            ("Lineare Algebra I", "Linare Algebro I"),
            ("Home Assistant", "Rome assistant"),
            ("Vitamin E", "Fitamen E"),
        ] {
            let said = format!("x {said} x");
            let said: Vec<_> = said.split(' ').map(|word| (word, 0.4)).collect();
            assert_eq!(written(&said, &[(term, Kind::Own)]), format!("x {term} x"));
        }
    }

    #[test]
    fn a_name_of_the_chat_heard_well_isnt_the_users_own_one() {
        let terms = [("Martina", Kind::Own), ("Martin", Kind::Name)];
        let said = [("ask", 1.0), ("Martin", 0.75), ("now", 1.0)];
        assert_eq!(written(&said, &terms), "ask Martin now");
    }

    #[test]
    fn a_short_term_doesnt_keep_a_longer_one_away() {
        let terms = [("Agent", Kind::Name), ("AgentSession", Kind::Specific)];
        let said = [("the", 1.0), ("Agent", 1.0), ("session", 1.0)];
        assert_eq!(written(&said, &terms), "the AgentSession");
        assert_eq!(written(&said[..2], &terms), "the Agent");
    }

    #[test]
    fn a_names_ending_stays() {
        let terms = [
            ("Kowalski", Kind::Name),
            ("WhatsApp", Kind::Own),
            ("Wendy's", Kind::Own),
        ];
        for (said, text) in [
            ("Kowalski's", "Kowalski's"),
            ("Howalski’s", "Kowalski’s"),
            ("Wendi's", "Wendy's"),
            ("wendy’s", "Wendy's"),
        ] {
            let text = format!("the {text} team");
            let said = [("the", 1.0), (said, 0.4), ("team", 1.0)];
            assert_eq!(written(&said, &terms), text);
        }
        for own in ["McDonald's", "McDonald’s"] {
            for said in [
                vec![("Mcdonald's", 1.0)],
                vec![("Mc", 1.0), ("Donald's", 1.0)],
            ] {
                assert_eq!(written(&said, &[(own, Kind::Own)]), own);
            }
        }
        let said = [("on", 1.0), ("What's", 1.0), ("app", 1.0)];
        assert_eq!(written(&said, &terms), "on WhatsApp");
    }

    #[test]
    fn a_short_word_of_the_users_own_only_gets_its_capitals() {
        let terms = [("Kai", Kind::Own), ("KI", Kind::Own), ("IT", Kind::Own)];
        let said = [("kai", 0.7), ("mag", 1.0), ("ki", 0.7), ("key", 0.1)];
        assert_eq!(written(&said, &terms), "Kai mag KI key");
        let said = [("does", 1.0), ("it", 1.0), ("work", 1.0)];
        assert_eq!(written(&said, &terms), "does it work");
    }

    #[test]
    fn many_identifiers_leave_room_for_the_names() {
        let mut text: String = (0..1000).map(|n| format!("name{n}x ")).collect();
        text.push_str("and ask Kowalski.");
        let found = of_texts([text.as_str()]);
        assert!(found.contains(&Term::new("Kowalski", Kind::Name)));
    }

    #[test]
    fn letters_that_only_look_like_ours_make_no_term() {
        // The "о" of both is a Cyrillic one.
        let text = "Use GitLabCоnfig and ask Kоwalski. Then ask Kоwalski again.";
        assert_eq!(of_texts([text]), []);
    }

    #[test]
    fn a_term_never_spans_two_sentences() {
        let apart = heard(&[("for", 1.0), ("use.", 0.6), ("Effect", 0.6), ("is", 1.0)]);
        assert_eq!(write(&apart, &terms()).changes, []);
    }

    #[test]
    fn each_change_says_where_it_is_and_what_was_heard() {
        let said = heard(&[("🎉", 1.0), ("Uni", 1.0), ("FFI,", 1.0), ("Howalski", 0.4)]);
        let written = write(&said, &terms());
        assert_eq!(written.text, "🎉 UniFFI, Kowalski");
        let units: Vec<u16> = written.text.encode_utf16().collect();
        let found: Vec<(String, &str)> = written
            .changes
            .iter()
            .map(|change| {
                let start = change.start as usize;
                let term = &units[start..start + change.length as usize];
                (String::from_utf16(term).unwrap(), change.heard.as_str())
            })
            .collect();
        let wanted = [("UniFFI", "Uni FFI"), ("Kowalski", "Howalski")];
        assert_eq!(found, wanted.map(|(term, heard)| (term.to_owned(), heard)));
    }

    #[test]
    fn parts_that_dont_fit_the_text_count_as_sure() {
        let mut odd = heard(&[("ask", 0.1), ("Howalski", 0.1), ("now", 0.1)]);
        odd.parts.pop();
        assert_eq!(write(&odd, &terms()).changes, []);
    }

    #[test]
    fn nothing_a_chat_or_an_engine_says_breaks_it() {
        let odd = [
            "",
            " ",
            "\u{0}",
            "ß",
            "İSTANBUL",
            "ﬃFFI",
            "🎉🎉🎉🎉",
            "a\u{301}B",
            "...",
            "ÄÖÜaB",
        ];
        let terms: Vec<Term> = [Kind::Own, Kind::Specific, Kind::Name]
            .into_iter()
            .flat_map(|kind| odd.map(|text| Term::new(text, kind)))
            .collect();
        for text in odd {
            of_texts([text]);
            let said = heard(&[(text, 0.0), (text, f32::NAN), ("x", 2.0)]);
            write(&said, &terms);
        }
    }
}
