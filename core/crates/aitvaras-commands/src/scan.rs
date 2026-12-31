//! Walks a parsed command and applies the rules to every program it runs.

use std::collections::BTreeSet;
use std::path::PathBuf;

use aitvaras_model::{CommandWarning, Computer};
use tree_sitter::{Node, Parser};

use crate::place::Place;
use crate::reads;
use crate::server::ServerRisk;
use crate::ssh;
use crate::unclear;
use crate::words::{self, Known, Word, children, descendants, program, stripped, text};

/// How deep scripts in scripts (`sh -c "sh -c …"`) are followed.
const MAX_DEPTH: usize = 16;

/// How many programs are looked at. No real command comes close; input
/// made to be slow stops here.
const MAX_PROGRAMS: usize = 3000;
/// And words of programs on a server, all together.
const MAX_WORDS: usize = 100_000;

/// How much text of glued lines is read again, in bytes.
const MAX_GLUED: usize = 4 * crate::MAX_COMMAND;

pub(crate) struct Scan<'a> {
    pub(crate) place: &'a Place,
    /// The current folder, while it's known.
    pub(crate) cwd: Option<PathBuf>,
    /// Files this command downloaded so far.
    downloads: BTreeSet<PathBuf>,
    found: BTreeSet<CommandWarning>,
    /// Lines the grammar glued to another command, to read by themselves
    /// afterwards, with the folder and `elsewhere` there.
    glued: Vec<(String, Option<PathBuf>, bool)>,
    /// How much text that was so far, in bytes.
    glued_bytes: usize,
    in_glued: bool,
    /// The computer the whole command goes to, if that is certain.
    host: Option<String>,
    /// It runs on another computer: once, or in a way that has no name.
    on_other: Option<Computer>,
    /// Inside a command another computer runs.
    pub(crate) elsewhere: bool,
    /// It does something on D30's fixed list, which always asks in Auto.
    pub(crate) always_asks: bool,
    depth: usize,
    programs: usize,
    /// For a command on one of the user's servers (`server.rs`).
    pub(crate) server: Option<OnServer>,
}

/// What a scan for a server found.
#[derive(Debug, Default)]
pub(crate) struct OnServer {
    pub(crate) risks: BTreeSet<ServerRisk>,
    /// A database's own program runs somewhere in it.
    pub(crate) database: bool,
    /// It names a file that is run later: a script, or a schedule.
    pub(crate) script: bool,
    /// The words of all its programs.
    words: usize,
    /// What it names in parts, put together at the end (`apart.rs`).
    pub(crate) apart: crate::apart::Apart,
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
    pub(crate) fn new(place: &'a Place, host: Option<String>) -> Self {
        Scan {
            place,
            cwd: place.start(),
            downloads: BTreeSet::new(),
            found: BTreeSet::new(),
            glued: Vec::new(),
            glued_bytes: 0,
            in_glued: false,
            host,
            on_other: None,
            elsewhere: false,
            always_asks: false,
            depth: 0,
            programs: 0,
            server: None,
        }
    }

    /// Scans a command that runs on a server.
    pub(crate) fn run_on_server(mut self, command: &str) -> OnServer {
        if let Some(server) = &mut self.server {
            server.script = [".sh", "cron", "/bin/", "rc.local"]
                .iter()
                .any(|sign| command.contains(sign));
        }
        self.script(command);
        self.glued_lines();
        self.put_together();
        // Whatever was left out there could be anything.
        if self.programs > MAX_PROGRAMS {
            self.risk(ServerRisk::Unreadable);
        }
        self.server.take().unwrap_or_default()
    }

    /// What the command does: its warnings, the folder the shell is in
    /// afterwards, and whether it is on the fixed list.
    /// `whole`: `command` isn't cut off.
    pub(crate) fn run(mut self, command: &str, whole: bool) -> Found {
        if !command.trim().is_empty()
            && let Some(cwd) = self.cwd.clone()
            && self.place.is_outside(&cwd)
        {
            self.warn(CommandWarning::OutsideProject);
        }
        self.script(command);
        let cwd = self.cwd.take();
        self.glued_lines();
        // The strict check for reads knows every word of what it accepts, so
        // nothing is hidden there, whatever the grammar made of it: it takes
        // the `rm` of `ls 2>&- a rm b` for a program. Paths still count, also
        // those it lost.
        if whole
            && self.found.contains(&CommandWarning::Unclear)
            && let Some(outside) = reads::read(command, self.place)
        {
            self.found
                .retain(|warning| *warning == CommandWarning::OutsideProject);
            self.on_other = None;
            self.always_asks = false;
            if outside {
                self.found.insert(CommandWarning::OutsideProject);
            }
        }
        if let Some(computer) = self.on_other.take() {
            self.found.insert(CommandWarning::OtherComputer(computer));
        }
        Found {
            warnings: self.found.into_iter().collect(),
            cwd,
            always_asks: self.always_asks,
        }
    }

    /// Reads the glued lines, each as a script of its own. After everything
    /// else, so it only adds to what that found.
    fn glued_lines(&mut self) {
        self.in_glued = true;
        self.programs = 0;
        while let Some((line, cwd, elsewhere)) = self.glued.pop() {
            if self.programs > MAX_PROGRAMS {
                self.unclear();
                return;
            }
            self.cwd = cwd;
            self.elsewhere = elsewhere;
            self.script(&line);
        }
    }

    /// Keeps a glued line for [`Self::glued_lines`]. Bounded here, since the
    /// same text can come up again and again.
    fn read_later(&mut self, line: &str) {
        self.glued_bytes = self.glued_bytes.saturating_add(line.len());
        if self.glued_bytes > MAX_GLUED {
            self.unclear();
            return;
        }
        self.glued
            .push((line.to_owned(), self.cwd.clone(), self.elsewhere));
    }

    fn unclear(&mut self) {
        self.warn(CommandWarning::Unclear);
        self.always_asks = true;
    }

    /// Counts an `ssh` call, before what it runs. Returns what `elsewhere`
    /// was.
    pub(crate) fn enter_ssh(&mut self) -> bool {
        let before = self.elsewhere;
        // Taken by the first call: one inside it is another.
        let host = self.host.take();
        if host.as_deref().is_some_and(ssh::is_here) {
            self.warn(CommandWarning::OutsideProject);
            return before;
        }
        self.elsewhere = true;
        if self.place.folder.is_some() {
            self.on_other = Some(match self.on_other {
                None => Computer::new(host.as_deref()),
                Some(_) => Computer::default(),
            });
        }
        before
    }

    pub(crate) fn warn(&mut self, warning: CommandWarning) {
        // Files a command on another computer touches aren't this one's.
        if self.elsewhere && warning == CommandWarning::OutsideProject {
            return;
        }
        match warning {
            CommandWarning::DeletesFiles => self.risk(ServerRisk::DeletesData),
            CommandWarning::RunsDownload | CommandWarning::Unclear => {
                self.risk(ServerRisk::Unreadable);
            }
            CommandWarning::SendsData => self.risk(ServerRisk::SendsData),
            _ => {}
        }
        self.found.insert(warning);
    }

    /// Scans shell code.
    pub(crate) fn script(&mut self, source: &str) {
        if self.depth >= MAX_DEPTH {
            self.risk(ServerRisk::Unreadable);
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
        let ascii: Vec<u8> = source
            .bytes()
            .map(|byte| if byte.is_ascii() { byte } else { b'x' })
            .collect();
        let Some(tree) = parser.parse(&ascii, None) else {
            return;
        };
        if self.server.is_some() && tree.root_node().has_error() {
            self.risk(ServerRisk::Unreadable);
        }
        if unclear::is_unclear(tree.root_node(), source, self.in_glued) {
            self.unclear();
        }
        let mut glued = unclear::glued_lines(tree.root_node(), source);
        self.depth += 1;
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
                    if let Some(line) = glued.remove(&node.id()) {
                        self.read_later(line);
                    }
                    steps.extend(children(node).into_iter().rev().map(Step::Visit));
                }
            }
        }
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
            "variable_assignment" | "for_statement" => self.variable(node, source),
            "function_definition" => {
                if let (Some(name), Some(server)) =
                    (node.child_by_field_name("name"), &mut self.server)
                {
                    server.apart.function(text(name, source));
                }
            }
            // `read f <<< /etc/x`.
            "herestring_redirect" => {
                let given = self.herestring(node, source);
                if let Some(server) = &mut self.server {
                    server.apart.program("echo", &[&given]);
                }
            }
            "pipeline" => self.pipeline(node, source),
            "file_redirect" => self.redirect(node, source),
            "redirected_statement" => self.redirected(node, source),
            "heredoc_redirect" => {
                let body = children(node)
                    .into_iter()
                    .find(|child| child.kind() == "heredoc_body")
                    .map(|body| text(body, source));
                if let Some(body) = body {
                    self.server_script(body);
                }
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

    /// `F=/etc/x`, and what `for f in …` goes through.
    fn variable(&mut self, node: Node<'_>, source: &str) {
        if self.server.is_none() {
            return;
        }
        let field = if node.kind() == "for_statement" {
            "variable"
        } else {
            "name"
        };
        let mut cursor = node.walk();
        let values: Vec<String> = (node.children_by_field_name("value", &mut cursor))
            .map(|value| words::word(value, source, &self.known()).text)
            .collect();
        if let (Some(name), Some(server)) = (node.child_by_field_name(field), &mut self.server) {
            for value in values {
                server.apart.variable(text(name, source), &value);
            }
        }
    }

    fn words(&self, command: Node<'_>, source: &str) -> Vec<Word> {
        words::of_command(command, source, &self.known())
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
            self.risk(ServerRisk::Unreadable);
            return;
        }
        if let Some(server) = &mut self.server {
            server.words += words.len();
            // Each `sh` of `docker run sh sh sh …` may start the rest.
            if server.words > MAX_WORDS {
                self.programs = MAX_PROGRAMS + 1;
                self.risk(ServerRisk::Unreadable);
                return;
            }
            server.apart.folder_options(words);
        }
        let command = stripped(words);
        if command.admin {
            self.warn(CommandWarning::AdminRights);
        }
        let Some((name, args)) = command.words.split_first() else {
            // `env` alone prints every variable.
            if words.iter().any(|word| program(word) == "env") {
                self.risk(ServerRisk::Secrets);
            }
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
        self.depth += 1;
        self.server_rules(name, args, command.fed);
        self.rules(program(name), args, command.fed);
        self.depth -= 1;
    }

    /// Text a command reads as its input: code, if it's a shell.
    fn input(&mut self, words: &[Word], body: &str) {
        let command = stripped(words);
        if let Some((name, args)) = command.words.split_first()
            && is_shell(program(name))
            && matches!(code(program(name), args), Some(Code::Input))
        {
            self.script(body);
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
            if text(node, source).contains('>') {
                self.server_writes(&file);
            } else {
                self.server_reads(&file);
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Attack: glued lines in one statement, each kept with all the later ones.
    #[test]
    fn glued_lines_stay_bounded() {
        let command = format!("a|b|c\nx {} && ", "w".repeat(6000)).repeat(10) + "y >z";
        let place = Place::new(std::path::Path::new("/work/site"));
        let mut scan = Scan::new(&place, None);
        scan.script(&command);
        let kept: usize = scan.glued.iter().map(|(line, ..)| line.len()).sum();
        assert!(kept <= MAX_GLUED, "{kept} bytes kept");
        assert!(scan.found.contains(&CommandWarning::Unclear));
        assert!(scan.always_asks);
    }
}
