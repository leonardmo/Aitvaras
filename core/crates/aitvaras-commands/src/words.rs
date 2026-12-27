//! A command's words, as the shell would pass them on.

use std::collections::HashMap;
use std::path::Path;

use tree_sitter::Node;

/// Programs that fetch something from the internet.
const DOWNLOADERS: &[&str] = &[
    "curl", "wget", "aria2c", "fetch", "http", "https", "xh", "xhs",
];

#[derive(Clone, Debug, Default)]
pub(crate) struct Word {
    /// Without quotes and escapes. Unknown expansions stay as written.
    pub(crate) text: String,
    /// Whether all of `text` is known.
    pub(crate) literal: bool,
    /// Holds the output of another command.
    pub(crate) substitution: bool,
    /// Holds something downloaded (`$(curl …)`, `<(curl …)`).
    pub(crate) downloaded: bool,
}

/// What known variables expand to.
pub(crate) struct Known<'a> {
    pub(crate) home: Option<&'a Path>,
    pub(crate) cwd: Option<&'a Path>,
}

impl Known<'_> {
    fn get(&self, name: &str) -> Option<String> {
        let path = match name {
            "HOME" => self.home,
            "PWD" => self.cwd,
            _ => None,
        };
        path.map(|path| path.to_string_lossy().into_owned())
    }
}

pub(crate) fn text<'a>(node: Node<'_>, source: &'a str) -> &'a str {
    source.get(node.byte_range()).unwrap_or_default()
}

/// Named children, in order.
pub(crate) fn children<'t>(node: Node<'t>) -> Vec<Node<'t>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
}

/// The nodes below (and including) `node`, without recursion. Bounded, so
/// looking into every level of deeply nested input stays cheap.
pub(crate) fn descendants<'t>(node: Node<'t>) -> impl Iterator<Item = Node<'t>> {
    let mut open = vec![node];
    std::iter::from_fn(move || {
        let node = open.pop()?;
        open.extend(children(node).into_iter().rev());
        Some(node)
    })
    .take(500)
}

/// The words of a `command` node: its name, then its arguments.
pub(crate) fn of_command(command: Node<'_>, source: &str, known: &Known<'_>) -> Vec<Word> {
    shallow(command, source, known, word)
}

/// Words that follow a redirect (`rm 2>/dev/null -rf x`), by the `command`
/// node they belong to: they are the program's, but the grammar puts them into
/// the redirect. Found once for the whole tree, so long input stays cheap.
pub(crate) fn late(root: Node<'_>, source: &str, known: &Known<'_>) -> HashMap<usize, Vec<Word>> {
    let mut found: HashMap<usize, Vec<Word>> = HashMap::new();
    let mut open = vec![root];
    while let Some(node) = open.pop() {
        let below = children(node);
        // The line of a here-document is read another way
        // (`without_here_documents`): the grammar mixes up what is on it.
        if below.iter().any(|node| node.kind() == "heredoc_redirect") {
            open.extend(node.child_by_field_name("body"));
            continue;
        }
        if node.kind() == "redirected_statement"
            && let Some(command) = last_command(node)
        {
            let mut words = Vec::new();
            for redirect in &below {
                if redirect.kind() == "file_redirect" {
                    after_redirect(*redirect, source, known, &mut words);
                }
            }
            if !words.is_empty() {
                // An outer redirect comes first here, but later in the text.
                let entry = found.entry(command.id()).or_default();
                words.append(entry);
                *entry = words;
            }
        }
        open.extend(below);
    }
    found
}

/// The command a redirect behind `node` belongs to: the last one.
fn last_command(node: Node<'_>) -> Option<Node<'_>> {
    let mut node = node;
    loop {
        node = match node.kind() {
            "command" => return Some(node),
            "redirected_statement" => node.child_by_field_name("body")?,
            "pipeline" | "list" | "negated_command" => children(node).pop()?,
            _ => return None,
        };
    }
}

/// Adds the words in a redirect that are the program's: all but the first,
/// which says where to.
fn after_redirect(redirect: Node<'_>, source: &str, known: &Known<'_>, words: &mut Vec<Word>) {
    let mut cursor = redirect.walk();
    let mut found = redirect
        .children_by_field_name("destination", &mut cursor)
        .filter(Node::is_named);
    // `2>&-rm`: closed, then a word.
    if let Some(to) = found.next()
        && text(redirect, source).contains('&')
        && let Some(rest) = text(to, source).strip_prefix('-')
        && !rest.is_empty()
    {
        words.push(Word {
            text: rest.to_owned(),
            ..Word::default()
        });
    }
    words.extend(found.map(|late| word(late, source, known)));
}

/// `source` with each here-document as a here-string, which means the same:
/// `bash <<'E' | tail` with its body becomes `bash <<<'body' | tail`. The
/// grammar mixes up what else is on the line where one starts, up to losing
/// commands. `None` without one.
pub(crate) fn without_here_documents(root: Node<'_>, source: &str) -> Option<String> {
    let mut starts = Vec::new();
    let mut open = vec![root];
    while let Some(node) = open.pop() {
        if node.kind() == "heredoc_start" {
            starts.push(node.byte_range());
        }
        open.extend(children(node));
    }
    starts.sort_by_key(|start| start.start);
    let mut out = String::new();
    // What of `source` is in `out`, and where the bodies of this line begin.
    let mut done = 0;
    let mut line_end = 0;
    let mut bodies = 0;
    for start in starts {
        let before = source.get(done..start.start);
        let Some((before, operator)) = before.and_then(|before| {
            before
                .rsplit_once("<<")
                .filter(|(_, o)| o.trim_matches([' ', '\t', '-']).is_empty())
        }) else {
            // In the body of the one before.
            continue;
        };
        if done > 0 && start.start > line_end {
            // On a later line: the bodies before are done.
            if start.start < bodies {
                continue;
            }
            let lines = source.get(done..line_end).unwrap_or_default();
            out.push_str(lines);
            out.push('\n');
            out.push_str(source.get(bodies..start.start)?.rsplit_once("<<")?.0);
        } else {
            out.push_str(before);
        }
        let written = source.get(start.clone())?;
        // The grammar takes a `;` right after it for a part.
        let end = written
            .find([';', '&', '|', ')', '>', '<'])
            .unwrap_or(written.len());
        let name: String = written[..end]
            .chars()
            .filter(|c| !matches!(c, '\'' | '"' | '\\'))
            .collect();
        done = start.start + end;
        if done > line_end {
            line_end = source[done..]
                .find('\n')
                .map_or(source.len(), |at| done + at);
            bodies = (line_end + 1).min(source.len());
        }
        let mut body = String::new();
        for line in source[bodies..].split_inclusive('\n') {
            bodies += line.len();
            let line = if operator.starts_with('-') {
                line.trim_start_matches('\t')
            } else {
                line
            };
            if line.trim_end_matches('\n') == name {
                break;
            }
            body.push_str(line);
        }
        out.push_str("<<<'");
        out.push_str(&body.replace('\'', r"'\''"));
        out.push_str("' ");
    }
    if out.is_empty() {
        return None;
    }
    out.push_str(source.get(done..line_end)?);
    out.push('\n');
    out.push_str(source.get(bodies..)?);
    Some(out)
}

fn shallow(
    command: Node<'_>,
    source: &str,
    known: &Known<'_>,
    word: fn(Node<'_>, &str, &Known<'_>) -> Word,
) -> Vec<Word> {
    children(command)
        .into_iter()
        .filter_map(|child| match child.kind() {
            "variable_assignment"
            | "file_redirect"
            | "herestring_redirect"
            | "heredoc_redirect"
            | "comment" => None,
            "command_name" => child.named_child(0).map(|name| word(name, source, known)),
            _ => Some(word(child, source, known)),
        })
        .collect()
}

pub(crate) fn word(node: Node<'_>, source: &str, known: &Known<'_>) -> Word {
    let mut word = plain(node, source, known);
    for inner in descendants(node) {
        match inner.kind() {
            "command_substitution" | "process_substitution" => word.substitution = true,
            "command" if word.substitution => {
                word.downloaded |= is_downloader(inner, source, known);
            }
            _ => {}
        }
    }
    word
}

/// A word without a look into its substitutions.
fn plain(node: Node<'_>, source: &str, known: &Known<'_>) -> Word {
    let mut word = Word {
        literal: true,
        ..Word::default()
    };
    // A home folder only at the start, and only outside quotes.
    let first = if node.kind() == "concatenation" {
        node.named_child(0).unwrap_or(node)
    } else {
        node
    };
    let mut skip = 0;
    if first.kind() == "word" {
        let raw = text(first, source);
        if raw == "~" || raw.starts_with("~/") {
            match known.get("HOME") {
                Some(home) => word.text.push_str(&home),
                // Nowhere in particular, but certainly not the project.
                None => word.text.push_str("/~"),
            }
            skip = 1;
        } else if raw.starts_with('~') {
            word.text.push_str("/home/");
            skip = 1;
        }
    }
    render(node, source, known, skip, &mut word);
    word
}

/// Appends what `node` stands for. `skip` bytes at its start are done.
fn render(node: Node<'_>, source: &str, known: &Known<'_>, skip: usize, word: &mut Word) {
    let raw = text(node, source).get(skip..).unwrap_or_default();
    match node.kind() {
        "word" => unescape(raw, &mut word.text),
        "raw_string" => {
            let inner = raw.strip_prefix('\'').unwrap_or(raw);
            word.text
                .push_str(inner.strip_suffix('\'').unwrap_or(inner));
        }
        "ansi_c_string" => {
            let inner = raw.strip_prefix("$'").unwrap_or(raw);
            ansi_c(inner.strip_suffix('\'').unwrap_or(inner), &mut word.text);
        }
        "simple_expansion" | "expansion" => {
            let name = raw.trim_start_matches(['$', '{']).trim_end_matches('}');
            match known.get(name) {
                Some(value) => word.text.push_str(&value),
                None => {
                    word.literal = false;
                    word.text.push_str(raw);
                }
            }
        }
        "command_substitution" if matches!(raw, "$(pwd)" | "`pwd`") && known.cwd.is_some() => {
            word.text.push_str(&known.get("PWD").unwrap_or_default());
        }
        "command_substitution" | "process_substitution" | "arithmetic_expansion" => {
            // The commands inside are looked at on their own.
            word.literal = false;
            word.text.push_str("$()");
        }
        "string" | "translated_string" | "concatenation" => {
            // By position rather than child by child: the grammar leaves
            // out some of the text between expansions.
            let quoted = node.kind() != "concatenation";
            let mut at = node.start_byte() + skip;
            let end = node.end_byte();
            for child in children(node) {
                if child.kind() == "string_content" {
                    continue;
                }
                let from = child.start_byte().max(at);
                between(source.get(at..from).unwrap_or_default(), quoted, word);
                let done = at.saturating_sub(child.start_byte());
                // Strings nest at most as concatenation → string.
                render(child, source, known, done, word);
                at = child.end_byte().max(at);
            }
            between(source.get(at..end).unwrap_or_default(), quoted, word);
        }
        _ => {
            word.literal &= !raw.contains(['$', '`']);
            unescape(raw, &mut word.text);
        }
    }
}

/// Text between the expansions of a string.
fn between(raw: &str, quoted: bool, word: &mut Word) {
    if !quoted {
        unescape(raw, &mut word.text);
        return;
    }
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {}
            '\\' => match chars.peek() {
                Some('"' | '\\' | '$' | '`') => word.text.extend(chars.next()),
                Some('\n') => {
                    chars.next();
                }
                _ => word.text.push('\\'),
            },
            c => word.text.push(c),
        }
    }
}

fn unescape(raw: &str, out: &mut String) {
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
        } else if let Some(next) = chars.next()
            && next != '\n'
        {
            out.push(next);
        }
    }
}

fn ansi_c(raw: &str, out: &mut String) {
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('x') => {
                let mut code = 0;
                let mut digits = 0;
                while digits < 2
                    && let Some(digit) = chars.peek().and_then(|c| c.to_digit(16))
                {
                    code = code * 16 + digit;
                    digits += 1;
                    chars.next();
                }
                out.extend(char::from_u32(code).filter(|c| *c != '\0'));
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
}

/// A program's name without its folder.
pub(crate) fn program(word: &Word) -> &str {
    word.text.rsplit('/').next().unwrap_or_default()
}

fn is_downloader(command: Node<'_>, source: &str, known: &Known<'_>) -> bool {
    stripped(&shallow(command, source, known, plain))
        .words
        .first()
        .is_some_and(|name| DOWNLOADERS.contains(&program(name)))
}

/// Whether a download runs anywhere in `node`.
pub(crate) fn downloads(node: Node<'_>, source: &str, known: &Known<'_>) -> bool {
    descendants(node)
        .filter(|inner| inner.kind() == "command")
        .any(|inner| is_downloader(inner, source, known))
}

/// A command without the programs that only start another one.
pub(crate) struct Stripped<'w> {
    /// What finally runs: its name, then its arguments.
    pub(crate) words: &'w [Word],
    /// It runs with admin rights.
    pub(crate) admin: bool,
    /// More arguments come from its input (`xargs`).
    pub(crate) fed: bool,
    /// The whole command is one string in its first word (`env -S`).
    pub(crate) split: bool,
}

/// A program that runs its arguments as a command.
struct Wrapper {
    /// Short options that take a value.
    short: &'static str,
    /// Long options that take a value, when not given with `=`.
    long: &'static [&'static str],
    /// Arguments before the command.
    skip: usize,
}

fn wrapper(name: &str) -> Option<Wrapper> {
    let (short, long, skip): (&str, &[&str], usize) = match name {
        "sudo" => (
            "ughpCrtUDTR",
            &["--user", "--group", "--host", "--prompt", "--chdir"],
            0,
        ),
        "doas" => ("uC", &[], 0),
        "run0" | "pkexec" => ("u", &["--user"], 0),
        "env" | "genv" => ("uCPS", &["--unset", "--chdir"], 0),
        "nice" | "gnice" => ("n", &["--adjustment"], 0),
        "time" | "gtime" => ("fo", &[], 0),
        "timeout" | "gtimeout" => ("ks", &["--kill-after", "--signal"], 1),
        "xargs" | "gxargs" => (
            "InPLdEsaJRS",
            &[
                "--max-args",
                "--max-procs",
                "--delimiter",
                "--arg-file",
                "--replace",
            ],
            0,
        ),
        "exec" => ("a", &[], 0),
        "caffeinate" => ("tw", &[], 0),
        "stdbuf" => ("ioe", &[], 0),
        "ionice" => ("cnp", &[], 0),
        "arch" => ("e", &[], 0),
        "flock" => ("wE", &[], 1),
        "npx" | "bunx" | "pnpx" => ("p", &["--package"], 0),
        "nohup" | "command" | "builtin" | "setsid" | "noglob" | "nocorrect" | "busybox"
        | "unbuffer" | "chronic" => ("", &[], 0),
        _ => return None,
    };
    Some(Wrapper { short, long, skip })
}

pub(crate) fn stripped(words: &[Word]) -> Stripped<'_> {
    let mut out = Stripped {
        words,
        admin: false,
        fed: false,
        split: false,
    };
    while let Some(first) = out.words.first() {
        let name = program(first);
        let Some(wrapper) = wrapper(name) else { break };
        out.admin |= matches!(name, "sudo" | "doas" | "run0" | "pkexec");
        out.fed |= matches!(name, "xargs" | "gxargs");
        let mut at = 1;
        while let Some(arg) = out.words.get(at).map(|word| word.text.as_str()) {
            if arg == "--" {
                at += 1;
                break;
            }
            if name == "command" && matches!(arg, "-v" | "-V") {
                // Only asks what would run.
                out.words = &[];
                return out;
            }
            if name.ends_with("env") && matches!(arg, "-S" | "--split-string") {
                out.words = &out.words[(at + 1).min(out.words.len())..];
                out.split = true;
                return out;
            }
            if let Some(long) = arg.strip_prefix("--") {
                at += 1 + usize::from(!long.contains('=') && wrapper.long.contains(&arg));
            } else if arg.len() > 1 && arg.starts_with('-') {
                at += 1 + usize::from(takes_next(arg, wrapper.short));
            } else if matches!(name, "env" | "genv" | "sudo") && is_assignment(arg) {
                at += 1;
            } else {
                break;
            }
        }
        out.words = out.words.get(at + wrapper.skip..).unwrap_or_default();
    }
    out
}

/// Whether the option cluster `arg` ends in an option whose value is the
/// next argument (`-u name`, but not `-uname`).
pub(crate) fn takes_next(arg: &str, with_value: &str) -> bool {
    let Some(arg) = arg.strip_prefix('-') else {
        return false;
    };
    arg.find(|c| with_value.contains(c))
        .is_some_and(|at| arg[at..].chars().count() == 1)
}

fn is_assignment(arg: &str) -> bool {
    arg.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}
