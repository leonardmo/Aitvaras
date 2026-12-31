//! Files a command for a server names in parts: a `cd` and then the name, the
//! folder in an option, a variable, what `find` finds, a copy into a folder.
//! Collected while the command is scanned and put together once at its end, so
//! the order doesn't matter (a loop runs a line after a `cd` further down) and
//! the work has a limit.

use std::collections::HashSet;

use crate::ServerRisk;
use crate::scan::Scan;
use crate::server::{
    HOME, MAX_FOLDERS, SECURITY_FILES, SYSTEM_SECRETS, fits, holds, is_key_folder, is_secret_part,
    is_security_file, may_be, resolved,
};
use crate::words::Word;

/// Arguments that are kept, and those that are tried in a folder. More can't
/// be read.
const MAX_ARGS: usize = 20_000;
const MAX_TRIED: usize = 60_000;
/// Letters gone over to put values in.
const MAX_WORK: usize = 20_000_000;
/// Braces that are looked into in one argument.
const MAX_BRACES: usize = 64;
const MAX_VARIABLES: usize = 128;
/// Values tried for one argument with variables.
const MAX_VALUES: usize = 128;

/// One program with its arguments, or a file it reads or writes.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Use {
    Program(String, Vec<String>),
    Reads(String),
    Writes(String),
}

/// A program that lists files, for another one to work on: `find`, `ls`, or
/// an `echo` before `xargs`.
#[derive(Debug, Default)]
struct Lists {
    /// Where, as written, and then every place that can be.
    roots: Vec<String>,
    /// What the names must fit. Empty: any.
    names: Vec<String>,
    /// Also what is further down.
    deep: bool,
    /// Starts where the command does, hidden files included.
    here: bool,
}

#[derive(Debug, Default)]
pub(crate) struct Apart {
    /// Where the command goes, as written.
    folders: Vec<String>,
    variables: Vec<(String, String)>,
    lists: Vec<Lists>,
    /// The words after an `xargs`: those programs get more than they say.
    xargs: HashSet<String>,
    /// The names of its own functions.
    functions: HashSet<String>,
    /// A `read` puts something into variables.
    reads: bool,
    uses: Vec<Use>,
    seen: HashSet<Use>,
    args: usize,
    too_much: bool,
    /// Something had more values than were tried.
    cut: std::cell::Cell<bool>,
    /// The letters gone over so far to put values in.
    work: std::cell::Cell<usize>,
}

impl Apart {
    fn folder(&mut self, to: &str) {
        // `grep -C 3` is no folder.
        if !to.is_empty()
            && !to.bytes().all(|b| b.is_ascii_digit())
            && !self.folders.iter().any(|known| known == to)
        {
            self.folders.push(to.to_owned());
            self.too_much |= self.folders.len() > MAX_FOLDERS;
        }
    }

    pub(crate) fn function(&mut self, name: &str) {
        self.functions.insert(name.to_owned());
    }

    /// What its functions and `sh -c` get is `$1` and so on in them.
    fn arguments(&mut self) {
        let mut given = Vec::new();
        for one in &self.uses {
            let Use::Program(name, texts) = one else {
                continue;
            };
            let args = if self.functions.contains(name) {
                &texts[..]
            } else if name == "set" && texts.first().is_some_and(|arg| arg == "--") {
                &texts[1..]
            } else if crate::scan::is_shell(name)
                && let Some(code) = texts.iter().position(|arg| {
                    arg.starts_with('-') && !arg.starts_with("--") && arg.ends_with('c')
                })
            {
                // After the code comes `$0`.
                texts.get(code + 3..).unwrap_or_default()
            } else {
                continue;
            };
            for (at, arg) in args.iter().enumerate().take(MAX_VARIABLES / 4) {
                // Any may come first, after a `shift`.
                let names = [
                    (at + 1).to_string(),
                    "1".to_owned(),
                    "@".to_owned(),
                    "*".to_owned(),
                ];
                for name in names {
                    if !given.contains(&(name.clone(), arg.clone())) {
                        given.push((name, arg.clone()));
                    }
                }
            }
        }
        for (name, value) in given {
            self.variable(&name, &value);
        }
    }

    pub(crate) fn variable(&mut self, name: &str, value: &str) {
        // `F[0]=a` and `F=(a b)`.
        let name = name.split('[').next().unwrap_or(name);
        let list = value.strip_prefix('(').and_then(|v| v.strip_suffix(')'));
        let values: Vec<&str> = match list {
            Some(list) => (list.split_whitespace())
                .map(|value| value.trim_matches(['"', '\'']))
                .collect(),
            None => vec![value],
        };
        // `S="ssh web"; for s in $S`
        let words = values.iter().flat_map(|value| value.split_whitespace());
        let words: Vec<&str> = words.filter(|word| !values.contains(word)).collect();
        let words = if words.len() > MAX_FOLDERS {
            &[]
        } else {
            &words[..]
        };
        for value in values.iter().chain(words) {
            if self.variables.len() >= MAX_VARIABLES {
                self.too_much = true;
                return;
            }
            self.variables.push((name.to_owned(), (*value).to_owned()));
        }
    }

    /// Folders in the options of any program, those that start another one
    /// included: `tar -C`, `env --chdir=`, `sudo -D`.
    pub(crate) fn folder_options(&mut self, words: &[Word]) {
        if let Some(at) = (words.iter())
            .position(|word| matches!(crate::words::program(word), "xargs" | "parallel"))
        {
            let after = words[at + 1..].iter().take(MAX_FOLDERS);
            (self.xargs).extend(after.map(|word| crate::words::program(word).to_owned()));
        }
        let sudo = words
            .iter()
            .any(|word| crate::words::program(word) == "sudo");
        for (at, word) in words.iter().enumerate() {
            let text = word.text.as_str();
            let long = ["--directory", "--chdir", "--cwd"];
            let short = |arg: &str| arg == "-C" || sudo && arg == "-D";
            if long.contains(&text) || short(text) {
                if let Some(to) = words.get(at + 1) {
                    self.folder(&to.text);
                }
            } else if let Some((option, to)) = text.split_once('=')
                && long.contains(&option)
            {
                self.folder(to);
            } else if let Some(to) = text.get(2..)
                && short(&text[..2])
            {
                self.folder(to);
            }
        }
    }

    pub(crate) fn program(&mut self, name: &str, texts: &[&str]) {
        match name {
            "cd" | "pushd" => {
                if let Some(to) = texts.iter().find(|to| !to.starts_with(['-', '+'])) {
                    self.folder(to);
                }
            }
            "read" | "mapfile" | "readarray" => self.reads = true,
            "printf" if texts.first() == Some(&"-v") => {
                for value in texts.iter().skip(2) {
                    self.variable(texts[1], value);
                }
            }
            _ => {}
        }
        // `${F:=/etc/x}` sets it as well.
        for (name, value) in texts.iter().flat_map(|text| defaults(text)) {
            self.variable(&name, &value);
        }
        if let Some(lists) = Lists::of(name, texts) {
            if self.lists.len() < MAX_FOLDERS {
                self.lists.push(lists);
            } else {
                self.too_much = true;
            }
        }
        let texts = texts.iter().map(|&text| text.to_owned()).collect();
        self.keep(Use::Program(name.to_owned(), texts));
    }

    pub(crate) fn redirect(&mut self, file: &str, writes: bool) {
        self.keep(if writes {
            Use::Writes(file.to_owned())
        } else {
            Use::Reads(file.to_owned())
        });
    }

    fn keep(&mut self, one: Use) {
        self.args += match &one {
            Use::Program(_, texts) => texts.len() + 1,
            _ => 1,
        };
        if self.args > MAX_ARGS {
            self.too_much = true;
        } else if self.seen.insert(one.clone()) {
            self.uses.push(one);
        }
    }

    /// What `text` can be with the variables of the command and its braces
    /// (`{a,b}`), itself left out.
    fn values(&self, text: &str) -> Vec<String> {
        let mut values = vec![text.to_owned()];
        // A variable's value may have another in it.
        let mut at = 0;
        while at < values.len() {
            let now = values[at].clone();
            at += 1;
            if !now.contains(['$', '{']) {
                continue;
            }
            // Each variable goes over the text again.
            let work = self.work.get() + now.len() * (self.variables.len() + 1);
            self.work.set(work);
            if work > MAX_WORK {
                self.cut.set(true);
                break;
            }
            let mut more = braces(&now);
            if now.matches('{').count() > MAX_BRACES {
                self.cut.set(true);
            }
            more.extend(
                defaults(&now)
                    .into_iter()
                    .flat_map(|(name, value)| put_in(&now, &name, &value)),
            );
            if now.contains('$') {
                let with = |(name, value): &(String, String)| put_in(&now, name, value);
                more.extend(self.variables.iter().flat_map(with));
            }
            for with in more {
                if with.len() < 4096 && !values.contains(&with) {
                    if values.len() > MAX_VALUES {
                        self.cut.set(true);
                        return values.split_off(1);
                    }
                    values.push(with);
                }
            }
        }
        values.split_off(1)
    }

    /// Whether the program gets names in `text` that another one lists.
    fn is_fed(&self, text: &str) -> bool {
        if text.contains("{}") {
            return true;
        }
        if !text.contains('$') {
            return false;
        }
        let positional = |text: &str| {
            text.split('$').skip(1).any(|rest| {
                let rest = rest.strip_prefix('{').unwrap_or(rest);
                rest.starts_with(|c: char| c.is_ascii_digit() || c == '@' || c == '*')
            })
        };
        let mut values = self.values(text);
        values.push(text.to_owned());
        values.iter().any(|value| {
            // Not a date in the middle of a name.
            value.trim() == "$()"
                || value.ends_with("/$()")
                || value.replace("$()", "").contains('$')
                    && (self.reads || !self.xargs.is_empty() || positional(value))
        })
    }

    /// Every folder a relative path can start in: any `cd` may fail, or move
    /// only a copy of the shell.
    fn starts(&mut self) -> Vec<String> {
        let mut starts = vec![HOME.to_owned()];
        let mut to = self.folders.clone();
        to.extend(self.folders.iter().flat_map(|folder| self.values(folder)));
        for to in to {
            for start in starts.clone() {
                let folder = resolved(&to, Some(&start));
                if !starts.contains(&folder) {
                    starts.push(folder);
                }
            }
            if starts.len() > MAX_FOLDERS {
                self.too_much = true;
                starts.truncate(MAX_FOLDERS);
                break;
            }
        }
        // Only where the command goes itself: without a `cd` nothing is new.
        if !self.folders.iter().any(|to| resolved(to, None) == HOME) {
            starts.remove(0);
        }
        starts
    }
}

/// Where the brace that opens at `from` closes, and the commas of its own.
fn closes(text: &str, from: usize) -> Option<(usize, Vec<usize>)> {
    let mut depth = 0;
    let mut commas = Vec::new();
    for (at, c) in text[from..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' if depth == 1 => return Some((from + at, commas)),
            '}' => depth -= 1,
            ',' if depth == 1 => commas.push(from + at),
            _ => {}
        }
    }
    None
}

/// The words the shell makes of the first `{a,b}` or `{1..3}`.
fn braces(text: &str) -> Vec<String> {
    let mut from = 0;
    if text.matches('{').count() > MAX_BRACES {
        return Vec::new();
    }
    while let Some(at) = text[from..].find('{').map(|at| at + from) {
        let Some((end, commas)) = closes(text, at) else {
            return Vec::new();
        };
        from = at + 1;
        if text[..at].ends_with('$') {
            from = end;
            continue;
        }
        let with = |one: &str| format!("{}{one}{}", &text[..at], &text[end + 1..]);
        if !commas.is_empty() {
            let mut start = at + 1;
            let mut words = Vec::new();
            for comma in commas.into_iter().chain([end]) {
                words.push(with(&text[start..comma]));
                start = comma + 1;
            }
            return words;
        }
        if text[at..end].contains("..") {
            return vec![with("*")];
        }
    }
    Vec::new()
}

/// The variables with a default in `text`: `${F:-x}`, `${F:=x}`.
fn defaults(text: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for (at, _) in text.match_indices("${").take(MAX_BRACES) {
        let Some((end, _)) = closes(text, at + 1) else {
            continue;
        };
        let inside = &text[at + 2..end];
        let until =
            (inside.find(|c: char| !c.is_ascii_alphanumeric() && c != '_')).unwrap_or(inside.len());
        let (name, rest) = inside.split_at(until);
        let rest = rest.strip_prefix(':').unwrap_or(rest);
        if let Some(value) = rest.strip_prefix(['-', '=', '+'])
            && !name.is_empty()
        {
            found.push((name.to_owned(), value.to_owned()));
        }
    }
    found
}

/// What `${F…}` makes of the value of `F`: `%.bak`, `/a/b`. Any file of its
/// folder, where that takes more than comparing letters.
fn changed(value: &str, how: &str) -> Option<String> {
    let cut = |c: char| how.trim_start_matches(c);
    if how == "%.*" {
        return value.rsplit_once('.').map(|(start, _)| start.to_owned());
    }
    if how == "##*/" {
        return value.rsplit_once('/').map(|(_, name)| name.to_owned());
    }
    if how.contains(['*', '?', '[', '$']) {
        let (folder, _) = value.rsplit_once('/')?;
        return Some(format!("{folder}/*"));
    }
    match how.chars().next()? {
        '%' => value.strip_suffix(cut('%')).map(str::to_owned),
        '#' => value.strip_prefix(cut('#')).map(str::to_owned),
        '/' => {
            let (from, to) = cut('/').split_once('/').unwrap_or((cut('/'), ""));
            let from = from.trim_start_matches(['#', '%']);
            (!from.is_empty()).then(|| value.replace(from, to))
        }
        _ => None,
    }
}

/// What `text` can be with `name` put in for `$name`, `${name}` and what
/// changes it: with the value as it is, and changed.
fn put_in(text: &str, name: &str, value: &str) -> Vec<String> {
    let mut found = vec![put_one(text, name, value, false)];
    let other = put_one(text, name, value, true);
    if other != found[0] {
        found.push(other);
    }
    found
}

fn put_one(text: &str, name: &str, value: &str, change: bool) -> String {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let sign = format!("${name}");
    let brace = format!("${{{name}");
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        if rest.starts_with(&brace) && !rest[brace.len()..].starts_with(word) {
            let closed = closes(rest, 1);
            let Some((end, how)) =
                closed.and_then(|(end, _)| Some((end, rest.get(brace.len()..end)?)))
            else {
                // It never closes, and no later one does.
                break;
            };
            match changed(value, how).filter(|_| change) {
                Some(value) => out.push_str(&value),
                None => out.push_str(value),
            }
            rest = &rest[end + 1..];
        // `$F` isn't the start of `$FILE`.
        } else if rest.starts_with(&sign) && !rest[sign.len()..].starts_with(word) {
            out.push_str(value);
            rest = &rest[sign.len()..];
        } else {
            out.push('$');
            rest = &rest[1..];
        }
    }
    out + rest
}

impl Lists {
    fn of(name: &str, texts: &[&str]) -> Option<Lists> {
        let operands = || {
            (texts.iter())
                .filter(|arg| !arg.starts_with('-'))
                .flat_map(|arg| arg.split_whitespace())
                .map(str::to_owned)
        };
        let short = |flags: &[char]| {
            (texts.iter())
                .any(|arg| arg.starts_with('-') && !arg.starts_with("--") && arg.contains(flags))
        };
        let mut lists = Lists::default();
        match name {
            "find" => {
                let mut at = 0;
                while let Some(arg) = texts.get(at) {
                    match *arg {
                        "-D" => at += 2,
                        "-H" | "-L" | "-P" | "--" => at += 1,
                        arg if arg.starts_with("-O") => at += 1,
                        _ => break,
                    }
                }
                let tests = &texts[at.min(texts.len())..];
                let until = (tests.iter())
                    .position(|arg| arg.starts_with(['-', '(', '!']))
                    .unwrap_or(tests.len());
                let (roots, tests) = tests.split_at(until);
                lists.roots = roots.iter().map(|&root| root.to_owned()).collect();
                let named = |tests: &[&str]| {
                    (tests.windows(2))
                        .filter(|pair| matches!(pair[0], "-name" | "-iname"))
                        .map(|pair| pair[1].to_owned())
                        .collect::<Vec<_>>()
                };
                // `! -name x` and `-name x -o -type f` find others, too.
                let any = tests.iter().any(|arg| matches!(*arg, "!" | "-not"))
                    || (tests.split(|arg| matches!(*arg, "-o" | "-or" | ",")))
                        .any(|part| named(part).is_empty());
                if !any {
                    lists.names = named(tests);
                }
                lists.deep = true;
                lists.here = true;
            }
            "fd" | "fdfind" | "locate" | "tree" => {
                lists.roots = operands().collect();
                lists.deep = true;
            }
            "grep" | "egrep" | "fgrep" | "zgrep" | "rg"
                if short(&['l', 'L']) || texts.iter().any(|arg| arg.starts_with("--files")) =>
            {
                // The first is the pattern.
                let given = short(&['e', 'f']) || texts.contains(&"--files");
                lists.roots = operands().skip(usize::from(!given)).collect();
                lists.deep = true;
            }
            "ls" | "du" | "realpath" | "readlink" | "dirname" => {
                lists.roots = operands().collect();
            }
            // Not a message: `echo done`.
            "echo" | "printf" => {
                lists.roots = operands().collect();
                return (!lists.roots.is_empty()).then_some(lists);
            }
            _ => return None,
        }
        if lists.roots.is_empty() {
            lists.roots.push(".".to_owned());
        }
        Some(lists)
    }

    /// Whether it can list `file`, or something in it.
    fn has(&self, file: &str) -> bool {
        let name = file.rsplit('/').next().unwrap_or_default();
        let inside: &[&str] = match name {
            "ssh" => &["sshd_config", "ssh_config", "ssh_host_ed25519_key"],
            ".ssh" => &["id_ed25519", "id_rsa", "id_ecdsa"],
            _ => &[],
        };
        let named = self.names.is_empty()
            || (self.names.iter())
                .any(|pattern| fits(pattern, name) || inside.iter().any(|n| fits(pattern, n)));
        let above = file.rsplit_once('/').map_or("", |(above, _)| above);
        named
            // What a relative one is, the folders the command goes to say.
            && self.roots.iter().filter(|root| root.starts_with('/')).any(|root| {
                let root = root.trim_end_matches('/');
                root.ends_with(file)
                    || may_be(root, &[file])
                    || root == above
                    || self.deep && (root.is_empty() || holds(root, &[file]))
            })
    }
}

impl Scan<'_> {
    /// The rules about files again, for the names the command puts together.
    pub(crate) fn put_together(&mut self) {
        let Some(server) = &mut self.server else {
            return;
        };
        let mut apart = std::mem::take(&mut server.apart);
        apart.arguments();
        let starts = apart.starts();
        let mut tried = 0;
        let mut lists = std::mem::take(&mut apart.lists);
        for list in &mut lists {
            let mut roots = std::mem::take(&mut list.roots);
            let values: Vec<String> = roots.iter().flat_map(|root| apart.values(root)).collect();
            roots.extend(values);
            tried += roots.len() * (starts.len() + 1);
            if tried > MAX_TRIED {
                apart.too_much = true;
                break;
            }
            for root in roots {
                list.roots.push(resolved(&root, None));
                let from = starts.iter().map(|start| resolved(&root, Some(start)));
                list.roots.extend(from);
                if list.here && apart.folders.is_empty() {
                    list.roots.push(resolved(&root, Some(HOME)));
                }
            }
            list.roots.sort();
            list.roots.dedup();
        }
        apart.lists = lists;
        for one in std::mem::take(&mut apart.uses) {
            tried += match &one {
                Use::Program(_, texts) => (texts.len() + 1) * (starts.len() + 1),
                Use::Reads(file) | Use::Writes(file) if file.contains(['$', '{']) => {
                    (starts.len() + 1) * MAX_VALUES
                }
                _ => starts.len() + 1,
            };
            if tried > MAX_TRIED {
                apart.too_much = true;
                break;
            }
            match &one {
                Use::Reads(file) => {
                    for start in &starts {
                        self.reads(file, Some(start));
                    }
                    for value in apart.values(file) {
                        self.reads(&value, None);
                        for start in &starts {
                            self.reads(&value, Some(start));
                        }
                    }
                    if apart.is_fed(file) {
                        self.listed(&apart, None, false, &mut tried);
                    }
                }
                Use::Writes(file) => {
                    for start in &starts {
                        self.writes(file, Some(start));
                    }
                    for value in apart.values(file) {
                        self.writes(&value, None);
                        for start in &starts {
                            self.writes(&value, Some(start));
                        }
                    }
                    if apart.is_fed(file) {
                        self.listed(&apart, None, true, &mut tried);
                    }
                }
                Use::Program(name, texts) => {
                    self.program_apart(&apart, &starts, name, texts, &mut tried);
                }
            }
        }
        if apart.too_much || apart.cut.get() {
            self.risk(ServerRisk::Unreadable);
        }
    }

    fn program_apart(
        &mut self,
        apart: &Apart,
        starts: &[String],
        name: &str,
        texts: &[String],
        tried: &mut usize,
    ) {
        let whole: Vec<&str> = texts.iter().map(String::as_str).collect();
        for start in starts {
            self.files(name, &whole, Some(start));
        }
        // Each value in its place, the others as they are.
        for (at, text) in texts.iter().enumerate() {
            for value in apart.values(text) {
                *tried += (texts.len() + 1) * (starts.len() + 1);
                if *tried > MAX_TRIED {
                    self.risk(ServerRisk::Unreadable);
                    return;
                }
                let mut with = whole.clone();
                with[at] = &value;
                // Every rule, not only those about files: `systemctl stop $S`.
                let words: Vec<Word> = std::iter::once(name)
                    .chain(with.iter().copied())
                    .map(Word::fixed)
                    .collect();
                self.command(&words);
                for start in starts {
                    self.files(name, &with, Some(start));
                }
            }
        }
        self.copied_to(apart, starts, name, &whole, tried);
        if apart.xargs.contains(name) || texts.iter().any(|text| apart.is_fed(text)) {
            self.listed(apart, Some((name, whole.as_slice())), false, tried);
        }
    }

    /// A copy into a folder keeps its name there: `cp x/sudoers /etc/`.
    fn copied_to(
        &mut self,
        apart: &Apart,
        starts: &[String],
        name: &str,
        texts: &[&str],
        tried: &mut usize,
    ) {
        if !matches!(name, "cp" | "mv" | "install" | "ln" | "rsync") {
            return;
        }
        let given = texts.iter().enumerate().find_map(|(at, arg)| match *arg {
            "-t" | "--target-directory" => texts.get(at + 1).copied(),
            arg => (arg.strip_prefix("--target-directory=")).or(arg.strip_prefix("-t")),
        });
        let Some(to) = given.or(texts.last().copied()) else {
            return;
        };
        let mut folders = Vec::new();
        for to in std::iter::once(to.to_owned()).chain(apart.values(to)) {
            folders.push(resolved(&to, None));
            folders.extend(starts.iter().map(|start| resolved(&to, Some(start))));
        }
        for arg in texts.iter().filter(|arg| **arg != to) {
            for arg in std::iter::once((*arg).to_owned()).chain(apart.values(arg)) {
                *tried += folders.len();
                if *tried > MAX_TRIED {
                    self.risk(ServerRisk::Unreadable);
                    return;
                }
                let base = arg.trim_end_matches('/').rsplit('/').next().unwrap_or(&arg);
                if (folders.iter()).any(|folder| is_security_file(base, Some(folder))) {
                    self.risk(ServerRisk::Security);
                }
            }
        }
    }

    /// The rules about files for whatever another program lists for this one:
    /// a program, or a file it reads or writes.
    fn listed(
        &mut self,
        apart: &Apart,
        program: Option<(&str, &[&str])>,
        writes: bool,
        tried: &mut usize,
    ) {
        for lists in &apart.lists {
            *tried += lists.roots.len() * (lists.names.len() + 1) + 1;
            if *tried > MAX_TRIED {
                self.risk(ServerRisk::Unreadable);
                return;
            }
            let mut files: Vec<String> = Vec::new();
            if lists.names.is_empty() {
                files.extend(lists.roots.iter().cloned());
            }
            // In a folder that is protected itself, by the whole path.
            for root in lists.roots.iter().filter(|root| root.starts_with('/')) {
                let protected = is_security_file(root, None) || is_key_folder(root);
                let root = root.trim_end_matches('/');
                if lists.names.is_empty() && (lists.deep || protected) {
                    files.push(format!("{root}/*"));
                    if root.ends_with("/.ssh") {
                        files.push(format!("{root}/authorized_keys"));
                    }
                }
                if protected {
                    files.extend(lists.names.iter().map(|name| format!("{root}/{name}")));
                }
            }
            // By their own name, wherever they are.
            files.extend((lists.names.iter()).filter_map(|pattern| {
                let known = is_secret_part(&pattern.trim_end_matches('*').to_lowercase())
                    || is_secret_part(&pattern.to_lowercase())
                    || pattern.starts_with('.') && pattern != ".*" && fits(pattern, ".ssh");
                known.then(|| pattern.clone())
            }));
            let keys = (lists.names.iter()).any(|pattern| fits(pattern, "authorized_keys"));
            if keys || SECURITY_FILES.iter().any(|file| lists.has(file)) {
                files.push("/etc/ssh".to_owned());
            }
            for secret in SYSTEM_SECRETS.iter().filter(|secret| lists.has(secret)) {
                let key = if secret.ends_with(".ssh") {
                    "/id_ed25519"
                } else {
                    ""
                };
                files.push(format!("{secret}{key}"));
            }
            for file in files {
                match program {
                    // Among its own arguments: the first one of `grep` is a
                    // pattern, the last one of `cp` where it goes.
                    Some((name, texts)) => {
                        *tried += texts.len();
                        if *tried > MAX_TRIED {
                            self.risk(ServerRisk::Unreadable);
                            return;
                        }
                        let mut with = texts.to_vec();
                        let last = !matches!(name, "cp" | "mv" | "scp" | "rsync" | "install");
                        with.insert(if last { with.len() } else { 0 }, &file);
                        self.files(name, &with, None);
                        // And in its place: `/etc/{}`, `{}/deploy`.
                        if texts.iter().any(|text| text.contains("{}")) {
                            *tried += texts.len();
                            let put: Vec<String> = (texts.iter())
                                .map(|text| text.replace("{}", &file))
                                .collect();
                            let put: Vec<&str> = put.iter().map(String::as_str).collect();
                            self.files(name, &put, None);
                        }
                    }
                    None if writes => self.writes(&file, None),
                    None => self.reads(&file, None),
                }
            }
        }
    }
}
