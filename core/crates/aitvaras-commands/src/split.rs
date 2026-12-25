//! Splits a command into its programs and their words, for the read check
//! (`reads.rs`).
//!
//! Not the tree-sitter grammar the warnings use: that one reads bash as
//! people write it and guesses at the rest, and where it and the shell
//! disagree about where a word, a comment or a redirect ends, a command
//! could hide. This knows only what bash, zsh and sh all read the same way:
//! simple commands joined by `;`, newlines, `&`, `&&`, `||` and `|`, with
//! quotes, comments and redirects. Everything else is `None`: expansions,
//! substitutions, parentheses (zsh runs code from glob qualifiers), here-
//! documents, control characters, `{name}>`.

/// The most programs in one command.
const MAX_COMMANDS: usize = 1000;

/// One word, without its quotes and escapes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Word {
    pub(crate) text: String,
    /// The shell may expand it to other words: file names, or `{a,b}`.
    pub(crate) glob: bool,
    /// It has an unquoted `{`, whose words the command itself chooses.
    pub(crate) brace: bool,
    /// It starts with an unquoted `~` or `=` (zsh: the path of a program),
    /// or has a `~` after `=` or `:`, which becomes a path.
    pub(crate) path: bool,
    /// Some of it was quoted or escaped.
    quoted: bool,
}

impl Word {
    /// Whether the program gets exactly `text`.
    pub(crate) fn is_fixed(&self) -> bool {
        !self.glob && !self.path
    }

    /// The `!` that turns the result around. A quoted one is a program's
    /// name: what follows are its arguments.
    fn is_not(&self) -> bool {
        self.text == "!" && !self.quoted
    }
}

/// `2>/dev/null`: the operator without its descriptor, and where to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Redirect {
    pub(crate) operator: &'static str,
    pub(crate) to: Word,
}

impl Command {
    /// How many `!` it starts with, and the program with its arguments.
    pub(crate) fn program(&self) -> (usize, &[Word]) {
        let nots = self.words.iter().take_while(|word| word.is_not()).count();
        (nots, &self.words[nots..])
    }
}

/// What follows a program.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum End {
    /// `;`, a new line or nothing: the next one runs after it.
    #[default]
    Next,
    /// `&&`
    And,
    /// `||`
    Or,
    /// `|`
    Pipe,
    /// `&`
    Background,
}

/// One program with its arguments.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Command {
    pub(crate) words: Vec<Word>,
    pub(crate) redirects: Vec<Redirect>,
    pub(crate) end: End,
    /// It has `&>`. dash reads that as `&` and `>`, so a word after it would
    /// be another program there.
    closed: bool,
}

impl Command {
    fn is_empty(&self) -> bool {
        self.words.is_empty() && self.redirects.is_empty()
    }
}

/// Every program `source` runs, or `None` when any part isn't understood.
pub(crate) fn commands(source: &str) -> Option<Vec<Command>> {
    if source
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
    {
        return None;
    }
    let mut split = Split {
        chars: source.chars().collect(),
        at: 0,
    };
    let mut done = Vec::new();
    let mut command = Command::default();
    // After `&&`, `||` or `|`, a command has to follow.
    let mut joined = false;
    loop {
        let continued = split.blanks();
        let Some(c) = split.peek(0) else { break };
        // zsh opens `{name} \` and `>file` on the next line as `{name}>file`,
        // and `#` isn't certainly a comment there.
        if continued && matches!(c, '<' | '>' | '#') {
            return None;
        }
        match c {
            '\n' => {
                split.at += 1;
                if command.is_empty() {
                    continue;
                }
                joined = false;
            }
            '&' if split.peek(1) == Some('>') => {
                let redirect = split.redirect()?;
                command.redirects.push(redirect);
                command.closed = true;
                continue;
            }
            ';' | '&' | '|' => {
                if command.is_empty() {
                    return None;
                }
                split.at += 1;
                command.end = match c {
                    '|' => End::Pipe,
                    '&' => End::Background,
                    _ => End::Next,
                };
                if c != ';' && split.peek(0) == Some(c) {
                    split.at += 1;
                    command.end = if c == '&' { End::And } else { End::Or };
                } else if c == '|' && split.peek(0) == Some('&') {
                    split.at += 1;
                }
                joined = c == '|' || command.end == End::And;
                split.operator_ends()?;
            }
            '#' => {
                while split.peek(0).is_some_and(|c| c != '\n') {
                    split.at += 1;
                }
                continue;
            }
            '<' | '>' => {
                let redirect = split.redirect()?;
                command.redirects.push(redirect);
                continue;
            }
            _ => {
                let word = split.word()?;
                if matches!(split.peek(0), Some('<' | '>')) {
                    // `{name}>file` sets a variable.
                    if word.text.ends_with('}') {
                        return None;
                    }
                    let digits = word.text.chars().all(|c| c.is_ascii_digit());
                    if digits && !word.quoted {
                        // `12>file`: a descriptor in bash, an argument in zsh.
                        if word.text.len() > 1 {
                            return None;
                        }
                        let redirect = split.redirect()?;
                        command.redirects.push(redirect);
                        continue;
                    }
                }
                // bash reads a `!` after a redirect as a program's name.
                let late = word.is_not()
                    && !command.redirects.is_empty()
                    && command.words.iter().all(Word::is_not);
                if command.closed || late {
                    return None;
                }
                command.words.push(word);
                continue;
            }
        }
        done.push(std::mem::take(&mut command));
        if done.len() > MAX_COMMANDS {
            return None;
        }
    }
    if !command.is_empty() {
        done.push(command);
    } else if joined {
        return None;
    }
    Some(done)
}

struct Split {
    chars: Vec<char>,
    at: usize,
}

impl Split {
    fn peek(&self, ahead: usize) -> Option<char> {
        self.chars.get(self.at + ahead).copied()
    }

    /// Skips blanks and joined lines. Whether it ended right after a
    /// backslash and a newline.
    fn blanks(&mut self) -> bool {
        let mut continued = false;
        loop {
            match (self.peek(0), self.peek(1)) {
                (Some(' ' | '\t'), _) => {
                    self.at += 1;
                    continued = false;
                }
                (Some('\\'), Some('\n')) => {
                    self.at += 2;
                    continued = true;
                }
                _ => return continued,
            }
        }
    }

    /// `None` when a joined line continues the operator before it: bash reads
    /// `&`, a backslash, a newline and `>` as `&>`.
    fn operator_ends(&self) -> Option<()> {
        let mut ahead = 0;
        while self.peek(ahead) == Some('\\') && self.peek(ahead + 1) == Some('\n') {
            ahead += 2;
        }
        let continued = ahead > 0 && matches!(self.peek(ahead), Some('&' | '|' | ';' | '<' | '>'));
        (!continued).then_some(())
    }

    /// The operator and the one word it takes. What follows that word is an
    /// argument of the program again.
    fn redirect(&mut self) -> Option<Redirect> {
        let operator = match (self.peek(0)?, self.peek(1), self.peek(2)) {
            ('&', Some('>'), Some('>')) => "&>>",
            ('&', Some('>'), _) => "&>",
            ('>', Some('>'), _) => ">>",
            ('>', Some('|'), _) => ">|",
            ('>', Some('&'), _) => ">&",
            ('>', ..) => ">",
            ('<', Some('&'), _) => "<&",
            ('<', ..) => "<",
            _ => return None,
        };
        self.at += operator.len();
        self.operator_ends()?;
        self.blanks();
        if self.peek(0) == Some('#') {
            return None;
        }
        // Also ends `<<`, `<>`, `<(` and the like: no word starts there.
        let to = self.word()?;
        Some(Redirect { operator, to })
    }

    fn word(&mut self) -> Option<Word> {
        let from = self.at;
        let mut word = Word::default();
        while let Some(c) = self.peek(0) {
            // Nothing before it, or only empty quotes.
            let start = word.text.is_empty();
            match c {
                ' ' | '\t' | '\n' | ';' | '&' | '|' | '<' | '>' => break,
                '`' | '(' | ')' => return None,
                '\'' => {
                    self.at += 1;
                    word.quoted = true;
                    while self.peek(0)? != '\'' {
                        word.text.extend(self.peek(0));
                        self.at += 1;
                    }
                }
                '"' => {
                    self.at += 1;
                    word.quoted = true;
                    self.string(&mut word.text)?;
                }
                '\\' => {
                    self.at += 1;
                    let next = self.peek(0)?;
                    if next == '\n' {
                        // Only at a word's end, with a blank after it: shells
                        // disagree about what a joined word is.
                        if word.text.ends_with('}') || !matches!(self.peek(1), Some(' ' | '\t')) {
                            return None;
                        }
                    } else {
                        word.quoted = true;
                        word.text.push(next);
                    }
                }
                // A lone `$` at the end (`grep foo$ file`).
                '$' if matches!(self.peek(1), None | Some(' ' | '\t' | '\n')) => {
                    word.text.push('$');
                }
                '$' => return None,
                _ => {
                    word.brace |= c == '{';
                    // `^` and `#` are patterns with zsh's EXTENDED_GLOB. A
                    // later `^` keeps the word's start, so it matters only in
                    // an option: `HEAD^` stays plain.
                    word.glob |= matches!(c, '*' | '?' | '[' | '{' | '#')
                        || (c == '^' && (start || word.text.starts_with('-')));
                    word.path |= start && matches!(c, '~' | '=');
                    // bash also expands `X=~/a` where it is an argument, and
                    // after a `:` in it.
                    word.path |= c == '~' && word.text.ends_with(['=', ':']);
                    word.text.push(c);
                }
            }
            self.at += 1;
        }
        if self.at == from {
            return None;
        }
        if !word.quoted {
            // The command `[`, and `=` and `==` in a test.
            word.glob &= word.text != "[";
            word.path &= !matches!(word.text.as_str(), "=" | "==");
        }
        Some(word)
    }

    /// The inside of a double-quoted string, up to its closing quote.
    fn string(&mut self, text: &mut String) -> Option<()> {
        loop {
            let c = self.peek(0)?;
            let next = self.peek(1);
            match c {
                '"' => return Some(()),
                '`' => return None,
                // Only where every shell keeps the `$`, as in a pattern's
                // end (`"foo$"`). zsh expands `$+x`, `$=x`, `$^x` and more.
                '$' if matches!(next, Some('"' | ' ' | '|' | ')' | '/' | '.' | ',')) => {
                    text.push('$');
                }
                '$' if next == Some('\\') && self.peek(2) != Some('\n') => text.push('$'),
                '$' => return None,
                '\\' => match next? {
                    '\n' => self.at += 1,
                    next @ ('"' | '\\' | '$' | '`') => {
                        text.push(next);
                        self.at += 1;
                    }
                    _ => text.push('\\'),
                },
                c => text.push(c),
            }
            self.at += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words of each command, or `None`.
    fn words(source: &str) -> Option<Vec<Vec<String>>> {
        Some(
            commands(source)?
                .into_iter()
                .map(|command| command.words.into_iter().map(|word| word.text).collect())
                .collect(),
        )
    }

    fn some(expected: &[&[&str]]) -> Option<Vec<Vec<String>>> {
        Some(
            expected
                .iter()
                .map(|words| words.iter().map(|word| (*word).to_owned()).collect())
                .collect(),
        )
    }

    #[test]
    fn words_end_where_the_shell_ends_them() {
        for (source, expected) in [
            ("a 'b c'\"d\"\\ e", &[&["a", "b cd e"][..]][..]),
            ("a # b; c\nd", &[&["a"], &["d"]]),
            ("a ''#; b", &[&["a", "#"], &["b"]]),
            ("a \\ #; b", &[&["a", " #"], &["b"]]),
            ("a b\\\n c \\\n d", &[&["a", "b", "c", "d"]]),
            ("a \"x\\\"\\n$\" y$", &[&["a", "x\"\\n$", "y$"]]),
            ("a 2>/dev/null b < in c", &[&["a", "b", "c"]]),
            ("a x2>/dev/null", &[&["a", "x2"]]),
            (
                "a &&\n\n b || c | d & e",
                &[&["a"], &["b"], &["c"], &["d"], &["e"]],
            ),
            ("\n a;\n", &[&["a"]]),
        ] {
            assert_eq!(words(source), some(expected), "{source}");
        }
    }

    #[test]
    fn what_shells_read_differently_is_refused() {
        for source in [
            "a 'b",
            "a \"b",
            "a \\",
            "a $b",
            "a \"$b\"",
            "a \"$[b]\"",
            "a \"$+b\"",
            "a `b`",
            "a $'b'",
            "a $\"b\"",
            "a *(e:b:)",
            "a =(b)",
            "(a)",
            "a <<b",
            "a <<<b",
            "a <>b",
            "a <(b)",
            "a >",
            "a > # b",
            "a {b}>c",
            "a {b}<c",
            "a 12>b",
            "a;;",
            "; a",
            "a &&",
            "a | | b",
            "a |",
            "&& a",
            "a\rb",
            "a\u{b}b",
            "a\0",
            "a \\\n#b",
            "a \"$\\\n(b)\"",
            "a &\\\n>b",
            "a &\\\n& b",
            "a |\\\n| b",
            "a >\\\n>b",
            "a b\\\nc",
            "a 1\\\n>b",
            "a {b} \\\n>c",
            "a {b}\\\n c",
            "a &>b c",
            "a &>>b c",
        ] {
            assert_eq!(commands(source), None, "{source}");
        }
    }
}
