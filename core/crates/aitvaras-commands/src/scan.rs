//! Walks a parsed command and applies the rules to every program it runs.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

use aitvaras_model::{CommandWarning, Computers};
use tree_sitter::{Node, Parser};

use crate::place::Place;
use crate::ssh::{self, Calls};
use crate::words::{self, Known, Word, children, descendants, program, stripped, text};

/// Rewriting here-documents once is enough, unless the grammar misses some.
const MAX_REWRITES: usize = 3;
/// How deep scripts in scripts (`sh -c "sh -c …"`) are followed.
const MAX_DEPTH: usize = 16;

/// How many programs are looked at. No real command comes close; input
/// made to be slow stops here.
const MAX_PROGRAMS: usize = 3000;

pub(crate) struct Scan<'a> {
    pub(crate) place: &'a Place,
    /// The current folder, while it's known.
    pub(crate) cwd: Option<PathBuf>,
    /// Files this command downloaded so far.
    downloads: BTreeSet<PathBuf>,
    found: BTreeSet<CommandWarning>,
    /// Words after redirects in the script being looked at.
    late: HashMap<usize, Vec<Word>>,
    /// How often in a row its here-documents were rewritten.
    rewrites: usize,
    /// It runs `ssh`, and also in what an `ssh` call runs.
    pub(crate) ssh: bool,
    pub(crate) ssh_within: bool,
    /// Inside what an `ssh` call runs, wherever that is.
    pub(crate) in_ssh: bool,
    /// Inside a command another computer runs.
    pub(crate) elsewhere: bool,
    /// It does something on D30's fixed list, which always asks in Auto.
    pub(crate) always_asks: bool,
    depth: usize,
    programs: usize,
}

/// What a scan found in one command.
pub(crate) struct Found {
    pub(crate) warnings: Vec<CommandWarning>,
    pub(crate) cwd: Option<PathBuf>,
    pub(crate) always_asks: bool,
}

/// What an interpreter runs.
pub(crate) enum Code<'w> {
    /// Code in an argument (`sh -c "…"`).
    Inline(&'w Word),
    /// A script file.
    File(&'w Word),
    /// What it reads from its input.
    Input,
}

enum Step<'t> {
    Visit(Node<'t>),
    /// A subshell ended: back to the folder before it.
    Return(Option<PathBuf>),
}

impl<'a> Scan<'a> {
    pub(crate) fn new(place: &'a Place) -> Self {
        Scan {
            place,
            cwd: place.start(),
            downloads: BTreeSet::new(),
            found: BTreeSet::new(),
            late: HashMap::new(),
            rewrites: 0,
            ssh: false,
            ssh_within: false,
            in_ssh: false,
            elsewhere: false,
            always_asks: false,
            depth: 0,
            programs: 0,
        }
    }

    /// What the command does: its warnings, the folder the shell is in
    /// afterwards, and whether it is on the fixed list. `whole`: nothing of
    /// it was cut off.
    pub(crate) fn run(mut self, command: &str, whole: bool) -> Found {
        if !command.trim().is_empty()
            && let Some(cwd) = self.cwd.clone()
            && self.place.is_outside(&cwd)
        {
            self.warn(CommandWarning::OutsideProject);
        }
        self.script(command);
        let cwd = self.cwd.clone();
        let computers = self.computers(command, whole);
        Found {
            warnings: self
                .found
                .into_iter()
                .chain(
                    (!computers.is_empty())
                        .then(|| CommandWarning::OtherComputer(Computers::new(computers))),
                )
                .collect(),
            cwd,
            always_asks: self.always_asks,
        }
    }

    /// The other computers it goes to, `None` for one without a name.
    fn computers(&mut self, command: &str, whole: bool) -> Vec<Option<String>> {
        if self.place.folder.is_none() {
            return Vec::new();
        }
        let calls = match ssh::calls(command) {
            Calls::Certain(calls) if whole => calls,
            Calls::Unsure => return vec![None],
            _ => return self.ssh.then_some(None).into_iter().collect(),
        };
        let mut computers = Vec::new();
        for call in calls {
            // Again, since the grammar loses words after a redirect.
            self.in_ssh = true;
            self.elsewhere = call.computer.is_some();
            self.cwd = None;
            if call.computer.is_none() {
                self.warn(CommandWarning::OutsideProject);
            }
            self.script(&call.command);
            computers.extend(call.computer.map(Some));
        }
        // What an `ssh` goes on to isn't named.
        computers.extend(self.ssh_within.then_some(None));
        computers
    }

    pub(crate) fn warn(&mut self, warning: CommandWarning) {
        // Files a command on another computer touches aren't this one's.
        if self.elsewhere && warning == CommandWarning::OutsideProject {
            return;
        }
        self.found.insert(warning);
    }

    /// Scans shell code.
    pub(crate) fn script(&mut self, source: &str) {
        if self.depth >= MAX_DEPTH {
            return;
        }
        let mut parser = Parser::new();
        if parser
            .set_language(&tree_sitter_bash::LANGUAGE.into())
            .is_err()
        {
            return;
        }
        // The grammar's scanner calls C's `isdigit` on any character after a
        // `{`, which reads out of bounds for non-ASCII ones on Linux. It
        // gets a copy without them; all text comes from `source`.
        let mut ascii: Vec<u8> = source
            .bytes()
            .map(|byte| if byte.is_ascii() { byte } else { b'x' })
            .collect();
        // It reads at most one word after `2>&-`, but all after `2>&1`.
        for at in 2..ascii.len() {
            if ascii[at] == b'-' && ascii[at - 1] == b'&' && matches!(ascii[at - 2], b'<' | b'>') {
                ascii[at] = b'1';
            }
        }
        let Some(tree) = parser.parse(&ascii, None) else {
            return;
        };
        self.depth += 1;
        // Besides the reading below, which also sees what a here-document
        // itself runs.
        if self.rewrites < MAX_REWRITES
            && let Some(plain) = words::without_here_documents(tree.root_node(), source)
        {
            self.rewrites += 1;
            let before = (self.cwd.clone(), self.downloads.clone());
            self.script(&plain);
            (self.cwd, self.downloads) = before;
            self.rewrites -= 1;
        }
        // Where the shell is by then isn't known yet.
        let known = Known {
            cwd: None,
            ..self.known()
        };
        let late = words::late(tree.root_node(), source, &known);
        let late = std::mem::replace(&mut self.late, late);
        // An explicit stack: a chain of commands nests one level per link,
        // and deep nesting must not exhaust the thread's stack.
        let mut steps = vec![Step::Visit(tree.root_node())];
        while let Some(step) = steps.pop() {
            if self.programs > MAX_PROGRAMS {
                break;
            }
            match step {
                Step::Return(cwd) => self.cwd = cwd,
                Step::Visit(node) => {
                    if matches!(
                        node.kind(),
                        "subshell" | "command_substitution" | "process_substitution"
                    ) {
                        steps.push(Step::Return(self.cwd.clone()));
                    }
                    self.visit(node, source);
                    steps.extend(children(node).into_iter().rev().map(Step::Visit));
                }
            }
        }
        self.late = late;
        self.depth -= 1;
    }

    fn visit(&mut self, node: Node<'_>, source: &str) {
        match node.kind() {
            "command" => {
                let words = self.words(node, source);
                let input = children(node)
                    .into_iter()
                    .find(|child| child.kind() == "herestring_redirect");
                if let Some(input) = input {
                    self.input(&words, &self.herestring(input, source));
                }
                self.command(&words);
            }
            "pipeline" => self.pipeline(node, source),
            "file_redirect" => {
                self.redirect(node, source);
            }
            "redirected_statement" => self.redirected(node, source),
            "heredoc_redirect" => {
                // `cat <<EOF | sh`: the rest of the line is in here.
                let body = children(node)
                    .into_iter()
                    .find(|child| child.kind() == "heredoc_body");
                let next = children(node)
                    .into_iter()
                    .find(|child| matches!(child.kind(), "command" | "pipeline" | "list"));
                if let (Some(body), Some(next)) = (body, next)
                    && let Some(command) = descendants(next).find(|n| n.kind() == "command")
                {
                    self.input(&self.words(command, source), text(body, source));
                }
            }
            _ => {}
        }
    }

    fn words(&self, command: Node<'_>, source: &str) -> Vec<Word> {
        let mut words = words::of_command(command, source, &self.known());
        words.extend(self.late.get(&command.id()).into_iter().flatten().cloned());
        words
    }

    fn known(&self) -> Known<'_> {
        Known {
            home: self.place.home.as_deref(),
            cwd: self.cwd.as_deref(),
        }
    }

    fn herestring(&self, node: Node<'_>, source: &str) -> String {
        node.named_child(0)
            .map(|word| words::word(word, source, &self.known()).text)
            .unwrap_or_default()
    }

    /// One program and its arguments.
    pub(crate) fn command(&mut self, words: &[Word]) {
        self.programs += 1;
        if self.depth > MAX_DEPTH || self.programs > MAX_PROGRAMS {
            return;
        }
        let command = stripped(words);
        if command.admin {
            self.warn(CommandWarning::AdminRights);
        }
        let Some((name, args)) = command.words.split_first() else {
            return;
        };
        if command.split {
            let rest: Vec<&str> = command.words.iter().map(|w| w.text.as_str()).collect();
            self.script(&rest.join(" "));
            return;
        }
        // `$(curl …)` or a file downloaded just before, run directly.
        if name.downloaded || (name.text.contains('/') && self.was_downloaded(name)) {
            self.warn(CommandWarning::RunsDownload);
        }
        let name = program(name);
        self.depth += 1;
        self.rules(name, args, command.fed);
        self.depth -= 1;
    }

    /// Text a command reads as its input: code, if it's a shell.
    fn input(&mut self, words: &[Word], body: &str) {
        let command = stripped(words);
        if let Some((name, args)) = command.words.split_first()
            && is_shell(program(name))
            && matches!(code(program(name), args), Some(Code::Input))
        {
            // A script of its own, with its own here-documents.
            let rewrites = std::mem::take(&mut self.rewrites);
            self.script(body);
            self.rewrites = rewrites;
        }
    }

    /// `curl … | sh`, and `echo "…" | sh`.
    fn pipeline(&mut self, node: Node<'_>, source: &str) {
        let mut downloaded = false;
        let mut printed: Option<String> = None;
        for stage in children(node) {
            let commands: Vec<Vec<Word>> = descendants(stage)
                .filter(|n| n.kind() == "command")
                .map(|n| self.words(n, source))
                .collect();
            for words in &commands {
                self.programs += 1;
                let command = stripped(words);
                let Some((name, args)) = command.words.split_first() else {
                    continue;
                };
                if matches!(code(program(name), args), Some(Code::Input)) {
                    if downloaded {
                        self.warn(CommandWarning::RunsDownload);
                    }
                    if let Some(printed) = &printed {
                        self.input(words, printed);
                    }
                }
                // `cat notes | ssh host`.
                if program(name) == "ssh" && node.start_byte() < stage.start_byte() {
                    self.warn(CommandWarning::SendsData);
                }
            }
            downloaded |= words::downloads(stage, source, &self.known());
            printed = match commands.as_slice() {
                [words] if matches!(words.first().map(program), Some("echo" | "printf")) => {
                    let text: Vec<&str> = words[1..].iter().map(|w| w.text.as_str()).collect();
                    Some(text.join(" "))
                }
                // `cat <<<"…" | sh`.
                [words] if matches!(words.first().map(program), Some("cat" | "tee")) => {
                    descendants(stage)
                        .find(|node| node.kind() == "herestring_redirect")
                        .map(|node| self.herestring(node, source))
                }
                _ => None,
            };
        }
    }

    fn redirected(&mut self, node: Node<'_>, source: &str) {
        let Some(body) = node.child_by_field_name("body") else {
            return;
        };
        // The last command gets the input.
        let reader = descendants(body).filter(|n| n.kind() == "command").last();
        let reader = match reader {
            Some(reader) => self.words(reader, source),
            None => Vec::new(),
        };
        for child in children(node) {
            match child.kind() {
                "heredoc_redirect" => {
                    let body = children(child)
                        .into_iter()
                        .find(|child| child.kind() == "heredoc_body");
                    if let Some(body) = body {
                        self.input(&reader, text(body, source));
                    }
                }
                "herestring_redirect" => {
                    self.input(&reader, &self.herestring(child, source));
                }
                "file_redirect" => {
                    let destination = child.child_by_field_name("destination");
                    if let Some(destination) = destination
                        && text(child, source).contains('>')
                        && words::downloads(body, source, &self.known())
                    {
                        let file = words::word(destination, source, &self.known());
                        self.downloaded(&file.text);
                    }
                }
                _ => {}
            }
        }
    }

    fn redirect(&mut self, node: Node<'_>, source: &str) {
        let Some(destination) = node.child_by_field_name("destination") else {
            return;
        };
        let file = words::word(destination, source, &self.known());
        if file.text.starts_with("/dev/tcp/") || file.text.starts_with("/dev/udp/") {
            self.warn(CommandWarning::SendsData);
        } else if destination.kind() != "process_substitution" {
            self.path(&file);
        }
    }

    /// A path the command works on.
    pub(crate) fn path(&mut self, word: &Word) {
        if self.place.leaves(word, self.cwd.as_deref()) {
            self.warn(CommandWarning::OutsideProject);
        }
    }

    /// Remembers a file that came from the internet.
    pub(crate) fn downloaded(&mut self, file: &str) {
        let path = self.resolved(file);
        self.downloads.insert(path);
    }

    pub(crate) fn was_downloaded(&self, word: &Word) -> bool {
        self.downloads.contains(&self.resolved(&word.text))
    }

    fn resolved(&self, file: &str) -> PathBuf {
        let path = match &self.cwd {
            Some(cwd) => cwd.join(file),
            None => PathBuf::from(file),
        };
        crate::place::normal(&path)
    }
}

pub(crate) fn is_shell(name: &str) -> bool {
    matches!(
        name,
        "sh" | "bash" | "zsh" | "dash" | "ksh" | "ash" | "fish" | "rbash"
    )
}

/// What an interpreter runs, or `None` for any other program.
pub(crate) fn code<'w>(name: &str, args: &'w [Word]) -> Option<Code<'w>> {
    let shell = is_shell(name);
    let versioned = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    if !shell
        && !matches!(
            versioned,
            "python" | "node" | "ruby" | "perl" | "php" | "osascript" | "deno" | "bun" | "lua"
        )
    {
        return None;
    }
    let mut at = 0;
    while let Some(word) = args.get(at) {
        let arg = word.text.as_str();
        if arg == "-" || arg == "/dev/stdin" {
            return Some(Code::Input);
        }
        if let Some(long) = arg.strip_prefix("--") {
            if matches!(long, "eval" | "print" | "command") {
                return args.get(at + 1).map(Code::Inline);
            }
            at += 1 + usize::from(matches!(long, "rcfile" | "init-file" | "require"));
        } else if arg.len() > 1 && arg.starts_with(['-', '+']) {
            let flags = &arg[1..];
            if shell {
                if flags.contains('c') {
                    // Options may still come between (`-c -e "…"`).
                    return args[at + 1..]
                        .iter()
                        .find(|word| !word.text.starts_with('-'))
                        .map(Code::Inline);
                }
                if flags.contains('s') {
                    return Some(Code::Input);
                }
                at += 1 + usize::from(takes_option_name(flags));
            } else {
                if flags.ends_with(['c', 'e', 'r']) {
                    return args.get(at + 1).map(Code::Inline);
                }
                if versioned == "python" && flags.ends_with('m') {
                    return None;
                }
                at += 1;
            }
        } else if matches!(versioned, "deno" | "bun") && arg == "run" {
            at += 1;
        } else {
            return Some(Code::File(word));
        }
    }
    Some(Code::Input)
}

/// `set -o`-style flags whose value is the next argument (`-eo pipefail`).
fn takes_option_name(flags: &str) -> bool {
    flags.ends_with(['o', 'O'])
}
