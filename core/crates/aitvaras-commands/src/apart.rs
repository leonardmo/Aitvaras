//! Files a command for a server names in parts: a `cd` and then the name, the
//! folder in an option, a variable, what `find` finds, a copy into a folder.
//! Collected while the command is scanned and put together once at its end, so
//! the order doesn't matter (a loop runs a line after a `cd` further down) and
//! the work has a limit.

use std::collections::HashSet;

use crate::ServerRisk;
use crate::scan::Scan;
use crate::server::{
    HOME, MAX_FOLDERS, SECURITY_FILES, SYSTEM_SECRETS, fits, holds, is_secret_part,
    is_security_file, may_be, resolved,
};
use crate::words::Word;

/// Arguments that are kept, and those that are tried in a folder. More can't
/// be read.
const MAX_ARGS: usize = 20_000;
const MAX_TRIED: usize = 60_000;
const MAX_VARIABLES: usize = 64;
/// Values tried for one argument with variables.
const MAX_VALUES: usize = 16;

/// One program with its arguments, or a file it reads or writes.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Use {
    Program(String, Vec<String>),
    Reads(String),
    Writes(String),
}

/// What `find` looks for, and where.
#[derive(Debug)]
struct Finds {
    roots: Vec<String>,
    names: Vec<String>,
}

#[derive(Debug, Default)]
pub(crate) struct Apart {
    /// Where the command goes, as written.
    folders: Vec<String>,
    variables: Vec<(String, String)>,
    finds: Vec<Finds>,
    /// `xargs` gives a program more than its arguments say.
    xargs: bool,
    uses: Vec<Use>,
    seen: HashSet<Use>,
    args: usize,
    too_much: bool,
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

    pub(crate) fn variable(&mut self, name: &str, value: &str) {
        if self.variables.len() >= MAX_VARIABLES {
            self.too_much = true;
        } else {
            self.variables.push((name.to_owned(), value.to_owned()));
        }
    }

    /// Folders in the options of any program, those that start another one
    /// included: `tar -C`, `env --chdir=`, `sudo -D`.
    pub(crate) fn folder_options(&mut self, words: &[Word]) {
        self.xargs |=
            (words.iter()).any(|word| matches!(crate::words::program(word), "xargs" | "parallel"));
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
            "find" => {
                let roots = (texts.iter())
                    .take_while(|arg| !arg.starts_with(['-', '(', '!']))
                    .map(|&root| root.to_owned())
                    .collect();
                let names = (texts.windows(2))
                    .filter(|pair| matches!(pair[0], "-name" | "-iname"))
                    .map(|pair| pair[1].to_owned())
                    .collect();
                if self.finds.len() < MAX_FOLDERS {
                    self.finds.push(Finds { roots, names });
                } else {
                    self.too_much = true;
                }
            }
            _ => {}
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

    /// What `text` can be with the variables of the command, itself left out.
    fn values(&self, text: &str) -> Vec<String> {
        let mut values = vec![text.to_owned()];
        // A variable's value may have another in it.
        let mut at = 0;
        while at < values.len() && values[at].contains('$') {
            for (name, value) in &self.variables {
                let now = values[at].clone();
                let with = put_in(&now, name, value);
                if with != now && with.len() < 4096 && !values.contains(&with) {
                    if values.len() > MAX_VALUES {
                        return values.split_off(1);
                    }
                    values.push(with);
                }
            }
            at += 1;
        }
        values.split_off(1)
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

/// `text` with `$name` and `${name}` replaced.
fn put_in(text: &str, name: &str, value: &str) -> String {
    let text = text.replace(&format!("${{{name}}}"), value);
    let sign = format!("${name}");
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(at) = rest.find(&sign) {
        let (before, after) = (&rest[..at], &rest[at + sign.len()..]);
        out.push_str(before);
        // `$F` isn't the start of `$FILE`.
        let longer = after.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
        out.push_str(if longer { &sign } else { value });
        rest = after;
    }
    out + rest
}

impl Finds {
    /// Whether it can find one of `files`, or something in one of them.
    fn finds(&self, files: &[&str], starts: &[String]) -> bool {
        let named = |file: &str| {
            let name = file.rsplit('/').next().unwrap_or_default();
            let inside: &[&str] = match name {
                "ssh" => &["sshd_config", "ssh_config", "ssh_host_ed25519_key"],
                ".ssh" => &["id_ed25519", "id_rsa", "id_ecdsa"],
                _ => &[],
            };
            self.names.is_empty()
                || (self.names.iter())
                    .any(|pattern| fits(pattern, name) || inside.iter().any(|n| fits(pattern, n)))
        };
        let from = |root: &String| {
            let mut roots = vec![resolved(root, None)];
            roots.extend(starts.iter().map(|start| resolved(root, Some(start))));
            roots
        };
        (self.roots.iter().flat_map(from)).any(|root| {
            files.iter().any(|file| {
                root.contains(file)
                    || may_be(&root, &[file])
                    || root.starts_with('/') && holds(&root, &[file]) && named(file)
            })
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
        let starts = apart.starts();
        let mut tried = 0;
        for one in std::mem::take(&mut apart.uses) {
            tried += match &one {
                Use::Program(_, texts) => (texts.len() + 1) * (starts.len() + 1),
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
                    for file in apart.values(file) {
                        self.reads(&file, None);
                    }
                }
                Use::Writes(file) => {
                    for start in &starts {
                        self.writes(file, Some(start));
                    }
                    for file in apart.values(file) {
                        self.writes(&file, None);
                    }
                }
                Use::Program(name, texts) => {
                    self.program_apart(&apart, &starts, name, texts, &mut tried);
                }
            }
        }
        if apart.too_much {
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
                *tried += texts.len() + 1;
                if *tried > MAX_TRIED {
                    self.risk(ServerRisk::Unreadable);
                    return;
                }
                let mut with = whole.clone();
                with[at] = &value;
                self.files(name, &with, None);
            }
        }
        self.copied_to(starts, name, &whole);
        // What `find` found is `{}`, or comes through `xargs`.
        if name != "find" && (apart.xargs || texts.iter().any(|text| text.contains("{}"))) {
            for finds in &apart.finds {
                self.found(finds, starts, name);
            }
        }
    }

    /// A copy into a folder keeps its name there: `cp x/sudoers /etc/`.
    fn copied_to(&mut self, starts: &[String], name: &str, texts: &[&str]) {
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
        let mut folders = vec![resolved(to, None)];
        folders.extend(starts.iter().map(|start| resolved(to, Some(start))));
        for arg in texts.iter().filter(|arg| **arg != to) {
            let base = arg.trim_end_matches('/').rsplit('/').next().unwrap_or(arg);
            if (folders.iter()).any(|folder| is_security_file(base, Some(folder))) {
                self.risk(ServerRisk::Security);
            }
        }
    }

    /// The rules about files for whatever `finds` gives the program.
    fn found(&mut self, finds: &Finds, starts: &[String], name: &str) {
        let keys = (finds.names.iter()).any(|pattern| fits(pattern, "authorized_keys"));
        if keys || finds.finds(SECURITY_FILES, starts) {
            self.files(name, &["/etc/ssh"], None);
        }
        // By their own name, wherever they are.
        for pattern in &finds.names {
            if is_secret_part(&pattern.to_lowercase()) {
                self.files(name, &[pattern.as_str()], None);
            }
        }
        for secret in SYSTEM_SECRETS {
            if finds.finds(&[secret], starts) {
                self.files(name, &[secret], None);
            }
        }
    }
}
