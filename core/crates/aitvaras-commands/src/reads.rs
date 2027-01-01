//! Whether a command only reads (D14, D33): Aitvaras answers those itself,
//! without a card and without the reviewer.
//!
//! An allow-list, strict on purpose: a command counts as a read only when
//! every part of it is understood. `split.rs` takes it apart, strictly: no
//! substitutions, assignments, here-documents, subshells, functions or
//! loops. Each program is a known reader, called without the options that
//! write, run other programs or change the shell: `printf` and `test` are
//! part of the shell, and set variables or calculate (`printf -v`,
//! `test -v`), which runs code inside an array index even in single quotes.
//! `tests/shells.rs` runs what counts as a read in real shells.
//! Output may go only to `/dev/null` or another descriptor. Git
//! counts only in the project's own repository, whose config and hooks
//! the sandbox protects (D31); in another repository, `git status` runs
//! whatever that repository's config names (`core.fsmonitor`). Anything
//! else, broken input included, is not a read: it costs a card or a
//! review, never a missed one.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::place::{Place, normal};
use crate::split::{self, Command, End, Redirect, Word};

/// Programs that only read and print, whatever their arguments. Before
/// adding one, check every shell's builtin of that name as well: one that
/// takes a variable's name or a number may run code.
const READERS: &[&str] = &[
    "basename",
    "cat",
    "cmp",
    "comm",
    "cut",
    "df",
    "diff",
    "dirname",
    "du",
    "echo",
    "false",
    "head",
    "id",
    "jq",
    "ls",
    "md5sum",
    "nl",
    "od",
    "printenv",
    "pwd",
    "readlink",
    "realpath",
    "seq",
    "sha1sum",
    "sha256sum",
    "shasum",
    "tail",
    "tr",
    "true",
    "type",
    "uname",
    "wc",
    "which",
    "whoami",
];

/// What `test` and `[` may be given besides plain operands: questions about
/// files and text, `-a` and `-o`. Not `-v` and `-R`, which look a variable up.
const TEST_ALLOWED: &[&str] = &[
    "-a", "-b", "-c", "-d", "-e", "-f", "-g", "-h", "-k", "-n", "-o", "-p", "-r", "-s", "-u", "-w",
    "-x", "-z", "-G", "-L", "-N", "-O", "-S", "-nt", "-ot", "-ef",
];

/// Comparisons of two numbers. Shells may calculate with their operands.
const TEST_NUMBERS: &[&str] = &["-eq", "-ne", "-lt", "-le", "-gt", "-ge"];

/// What `find` may be given: tests, operators and printing to its output.
/// An allow-list, because Claude Code's shell runs bfs for `find`, which
/// has actions of its own (`-rm`), and anything not listed may be one.
const FIND_ALLOWED: &[&str] = &[
    "-L",
    "-H",
    "-P",
    "-name",
    "-iname",
    "-path",
    "-ipath",
    "-wholename",
    "-iwholename",
    "-regex",
    "-iregex",
    "-regextype",
    "-lname",
    "-ilname",
    "-type",
    "-xtype",
    "-maxdepth",
    "-mindepth",
    "-newer",
    "-mtime",
    "-mmin",
    "-atime",
    "-amin",
    "-ctime",
    "-cmin",
    "-size",
    "-empty",
    "-perm",
    "-user",
    "-group",
    "-uid",
    "-gid",
    "-nouser",
    "-nogroup",
    "-links",
    "-inum",
    "-samefile",
    "-readable",
    "-writable",
    "-executable",
    "-print",
    "-print0",
    "-printf",
    "-ls",
    "-prune",
    "-quit",
    "-not",
    "-a",
    "-o",
    "-and",
    "-or",
    "-true",
    "-false",
    "-depth",
    "-follow",
    "-xdev",
    "-mount",
    "-noleaf",
];

/// `sort`'s short flags that take no value, and those whose value follows
/// (`-k2`, `-t,`); `-o` (write a file) and `-T` aren't among them.
const SORT_FLAGS: &str = "bdfgiMhnRrVcCmsuz";
const SORT_VALUED: &str = "ktS";

/// `sort`'s long options, without a value or with one after `=`.
const SORT_LONG: &[&str] = &[
    "--reverse",
    "--numeric-sort",
    "--unique",
    "--human-numeric-sort",
    "--ignore-case",
    "--version-sort",
    "--general-numeric-sort",
    "--month-sort",
    "--random-sort",
    "--stable",
    "--zero-terminated",
    "--check",
    "--merge",
    "--dictionary-order",
    "--ignore-leading-blanks",
    "--key",
    "--field-separator",
    "--buffer-size",
];

/// Long options that run a program or write a file, per program. Matched
/// with every abbreviation the program would accept (`--out` for
/// `--output`).
const RG_RUNS: &[&str] = &["--pre", "--hostname-bin"];
const GREP_RUNS: &[&str] = &["--filter", "--save-config", "--pager", "--view", "--config"];

/// Shells a command may name by path: the system's own.
const SYSTEM_BIN: &[&str] = &["/bin/", "/usr/bin/"];

/// How deep `bash -c "bash -c …"` is followed.
const MAX_DEPTH: usize = 4;

/// Git subcommands that only read, whatever their arguments (except
/// [`GIT_WRITING`]).
const GIT_READS: &[&str] = &[
    "blame",
    "cat-file",
    "describe",
    "diff",
    "grep",
    "log",
    "ls-files",
    "ls-tree",
    "merge-base",
    "rev-parse",
    "shortlog",
    "show",
    "status",
];

/// Options of git's reading subcommands that write a file or start a
/// program: `--output`, an external diff, a pager for `git grep`. Matched
/// with every abbreviation git would accept.
const GIT_WRITING: &[&str] = &["--output", "--ext-diff", "--open-files-in-pager"];

/// Whether `command` only reads, run from `place`.
pub fn is_read(command: &str, place: &Place) -> bool {
    read(command, place).is_some()
}

/// For a command that only reads, whether a word of it may lead outside the
/// project. `None` for any other command.
pub(crate) fn read(command: &str, place: &Place) -> Option<bool> {
    let mut reads = Reads::new(place);
    reads.script(command).then_some(reads.outside)
}

/// Like [`is_read`], for a command given as separate arguments. A shell
/// running one script (`bash -lc "…"`, as Codex sends commands) is judged
/// by that script.
pub fn is_read_args<S: AsRef<str>>(args: &[S], place: &Place) -> bool {
    let args: Vec<&str> = args.iter().map(AsRef::as_ref).collect();
    if let [shell, flag, script] = args.as_slice()
        && system_shell(shell)
        && matches!(*flag, "-c" | "-lc")
    {
        return is_read(script, place);
    }
    let quoted: Vec<String> = args
        .iter()
        .map(|arg| format!("'{}'", arg.replace('\'', r"'\''")))
        .collect();
    is_read(&quoted.join(" "), place)
}

/// Shell syntax, and every builtin that isn't known to leave the shell as it
/// is: they can hide another command, end the shell or change how it finds
/// folders. After one, nothing is certain. `tests/shells.rs` asks each shell
/// for its builtins, so a new one can't be missed.
const SHELL_WORDS: &[&str] = &[
    "-",
    ".",
    "[[",
    "]]",
    "alias",
    "autoload",
    "bg",
    "bind",
    "bindkey",
    "break",
    "builtin",
    "bye",
    "caller",
    "cap",
    "case",
    "chdir",
    "clone",
    "command",
    "compadd",
    "comparguments",
    "compcall",
    "compctl",
    "compdescribe",
    "compfiles",
    "compgen",
    "compgroups",
    "complete",
    "compopt",
    "compquote",
    "compset",
    "comptags",
    "comptry",
    "compvalues",
    "continue",
    "coproc",
    "declare",
    "dirs",
    "disable",
    "disown",
    "do",
    "done",
    "echotc",
    "echoti",
    "elif",
    "else",
    "emulate",
    "enable",
    "end",
    "esac",
    "eval",
    "exec",
    "exit",
    "export",
    "fc",
    "fg",
    "fi",
    "float",
    "for",
    "foreach",
    "function",
    "functions",
    "getcap",
    "getln",
    "getopts",
    "hash",
    "help",
    "history",
    "if",
    "integer",
    "jobs",
    "let",
    "limit",
    "local",
    "log",
    "logout",
    "mapfile",
    "nocorrect",
    "noglob",
    "print",
    "private",
    "pushln",
    "r",
    "read",
    "readarray",
    "readonly",
    "rehash",
    "repeat",
    "return",
    "sched",
    "select",
    "set",
    "setcap",
    "setopt",
    "shift",
    "shopt",
    "source",
    "suspend",
    "then",
    "time",
    "times",
    "trap",
    "ttyctl",
    "typeset",
    "ulimit",
    "umask",
    "unalias",
    "unfunction",
    "unhash",
    "unlimit",
    "unset",
    "unsetopt",
    "until",
    "vared",
    "wait",
    "while",
    "zcompile",
    "zformat",
    "zftp",
    "zle",
    "zmodload",
    "zparseopts",
    "zprof",
    "zpty",
    "zregexparse",
    "zselect",
    "zsocket",
    "zstat",
    "zstyle",
    "ztcp",
    "{",
    "}",
];

/// Programs that are part of the shell and can change it, although some of
/// their forms are reads. Never on a project's list.
const HALF_READS: &[&str] = &["cd", "pushd", "popd"];

/// The commands that have to be on the project's list for `command` to run
/// without a card: every part that isn't a read, as [`exact`] writes it.
/// `None` where the list can't cover it (local-models.md, "The list of
/// allowed commands").
pub(crate) fn needs(command: &str, place: &Place) -> Option<Vec<String>> {
    if crate::is_too_long(command) || place.start()? != normal(place.folder.as_deref()?) {
        return None;
    }
    let mut reads = Reads {
        place,
        moved: false,
        depth: 1,
        outside: false,
    };
    let mut needed = Vec::new();
    let mut before = End::Next;
    for part in split::commands(command)? {
        let piped = std::mem::replace(&mut before, part.end) == End::Pipe;
        if part.end == End::Background {
            return None;
        }
        if reads.command(&part) {
            continue;
        }
        // What feeds it decides what it does (`cat x.sql | sqlite3 app.db`).
        if reads.moved || piped || !part.redirects.iter().all(output) {
            return None;
        }
        let exact = exact(part.program().1)?;
        if !needed.contains(&exact) {
            needed.push(exact);
        }
    }
    (!needed.is_empty()).then_some(needed)
}

/// Whether `command` is `entry` and nothing else.
pub(crate) fn is_only(command: &str, entry: &str) -> bool {
    split::commands(command).is_some_and(|parts| {
        matches!(parts.as_slice(), [part] if part.redirects.is_empty()
            && part.end == End::Next
            && exact(&part.words).as_deref() == Some(entry))
    })
}

/// A program with its arguments, written in one way however it was quoted.
/// This text is what the user sees, what is stored and what is compared.
/// `None` for a word the shell would change, for shell syntax and builtins,
/// for a program named by its path, and for characters that could be taken
/// for others: only printable ASCII is certain to look like what it is.
fn exact(words: &[Word]) -> Option<String> {
    let (name, args) = words.split_first()?;
    let text = name.text.as_str();
    let plain = text.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.+".contains(&b));
    if !plain
        || SHELL_WORDS.contains(&text)
        || HALF_READS.contains(&text)
        || builtin(text, args).is_some()
        || !words.iter().all(|word| {
            word.is_fixed() && word.text.bytes().all(|b| b == b' ' || b.is_ascii_graphic())
        })
    {
        return None;
    }
    let words: Vec<String> = words.iter().map(|word| quoted(&word.text)).collect();
    Some(words.join(" "))
}

/// `text` as one word every shell reads the same, in quotes if it needs them.
fn quoted(text: &str) -> String {
    let plain = !text.is_empty()
        && !text.starts_with('=')
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.+/:=@%,".contains(&b));
    if plain {
        text.to_owned()
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    }
}

/// The redirects a listed command may have: none from or to a file.
fn output(to: &Redirect) -> bool {
    to.operator != "<" && to.operator != "<&" && redirect(to)
}

/// The folders a shell may be in, `None` for one that isn't known.
type Folders = BTreeSet<Option<PathBuf>>;

/// Whether a shell is certainly in the project folder after `command`,
/// whichever of its parts run and succeed. Never for a command that isn't a
/// plain list of programs.
pub(crate) fn certainly_in_project(command: &str, place: &Place) -> bool {
    let folder = place.folder.as_deref().map(normal);
    let Some(commands) = split::commands(command) else {
        return false;
    };
    let plain = commands.iter().all(|command| {
        command
            .program()
            .1
            .split_first()
            .is_some_and(|(name, args)| {
                // Not `{cd,src}`, nor an assignment, which may set `CDPATH`.
                let text = name.text.as_str();
                name.is_fixed()
                && !text.contains('=')
                && !SHELL_WORDS.contains(&text)
                // These set a variable in other forms (`printf -v CDPATH`).
                && builtin(text, args).unwrap_or(true)
            })
    });
    if !plain {
        return false;
    }
    // Claude Code keeps the folder a command ends in only if that exits with 0
    // in time, but calls other ends a success too, such as a `grep` that finds
    // nothing. So only a plain `cd` brings a shell back.
    let only_cd = |command: &Command| command.program().1[0].text == "cd";
    if place.moved && !commands.iter().all(only_cd) {
        return false;
    }
    // `&` takes the whole `cd a && b` before it along.
    let background = commands
        .iter()
        .any(|command| command.end == End::Background);
    // Where the shell is when the last command succeeded, and when it failed.
    let mut worked: Folders = [place.start()].into();
    let mut failed = Folders::new();
    let mut before = End::Next;
    for command in &commands {
        let from: Folders = match before {
            End::And => std::mem::take(&mut worked),
            End::Or => std::mem::take(&mut failed),
            End::Next | End::Pipe | End::Background => {
                let mut all = std::mem::take(&mut worked);
                all.append(&mut failed);
                all
            }
        };
        let piped = before == End::Pipe || command.end == End::Pipe;
        before = command.end;
        let (nots, program) = command.program();
        let (mut to, mut stay) = (from.clone(), from.clone());
        if let Some((name, args)) = program.split_first()
            && matches!(name.text.as_str(), "cd" | "pushd" | "popd")
        {
            // In a pipe or the background it may move only a copy.
            if background || piped {
                return false;
            }
            let target = match args {
                // Not `cd -`, nor zsh's `cd +1`, a folder it was in before.
                [to] if name.text == "cd" && to.is_fixed() && !to.text.starts_with(['-', '+']) => {
                    Some(to.text.as_str())
                }
                _ => None,
            };
            to = from.iter().map(|from| enter(target?, from)).collect();
            // The folder above and the project's are there.
            let there = target.is_some_and(|target| {
                target.split('/').all(|part| part == "..")
                    // Not through a folder that may be missing (`/project/x/..`).
                    || (target.starts_with('/')
                        && !target.split('/').any(|part| part == "..")
                        && folder == Some(normal(Path::new(target))))
            });
            if there && command.redirects.is_empty() {
                stay.clear();
            }
        }
        if nots % 2 == 1 {
            std::mem::swap(&mut to, &mut stay);
        }
        worked.append(&mut to);
        failed.append(&mut stay);
        // A chain of `cd`s has too many ways to end.
        if worked.len() + failed.len() > 64 {
            return false;
        }
    }
    worked.append(&mut failed);
    folder.is_some() && worked == [folder].into()
}

/// Where `cd target` leads from `from`.
fn enter(target: &str, from: &Option<PathBuf>) -> Option<PathBuf> {
    if target.starts_with('/') {
        return Some(normal(Path::new(target)));
    }
    from.as_ref().map(|from| normal(&from.join(target)))
}

/// For the builtins that only read in some forms: whether this is one.
fn builtin(name: &str, args: &[Word]) -> Option<bool> {
    Some(match name {
        "printf" => printf(args),
        "test" => test(args),
        "[" => args
            .split_last()
            .is_some_and(|(last, args)| last.is_fixed() && last.text == "]" && test(args)),
        "stat" => args.iter().all(stat_allows),
        _ => return None,
    })
}

pub(crate) struct Reads<'a> {
    place: &'a Place,
    /// A `cd` came before: where git runs isn't known any more.
    moved: bool,
    /// Shells in shells so far.
    depth: usize,
    /// A word may lead outside the project.
    outside: bool,
}

impl<'a> Reads<'a> {
    pub(crate) fn new(place: &'a Place) -> Self {
        Reads {
            place,
            moved: false,
            depth: 0,
            outside: false,
        }
    }

    /// Whether all of `command` only reads.
    fn script(&mut self, command: &str) -> bool {
        if command.trim().is_empty()
            || command.len() > crate::MAX_COMMAND
            || self.depth >= MAX_DEPTH
        {
            return false;
        }
        let Some(commands) = split::commands(command) else {
            return false;
        };
        self.depth += 1;
        let read = !commands.is_empty() && commands.iter().all(|command| self.command(command));
        self.depth -= 1;
        read
    }

    pub(crate) fn command(&mut self, command: &Command) -> bool {
        if !command.redirects.iter().all(redirect) {
            return false;
        }
        let Some((name, words)) = command.program().1.split_first() else {
            return false;
        };
        if !name.is_fixed() {
            return false;
        }
        let files = command.redirects.iter().map(|redirect| &redirect.to);
        self.outside |= words.iter().chain(files).any(|word| self.leaves(word));
        let args: Vec<&str> = words.iter().map(|word| word.text.as_str()).collect();
        // A shell running one script, as Codex sends every command
        // (`/bin/zsh -lc '…'`): judged by the script.
        if system_shell(&name.text)
            && let [flag, script] = args.as_slice()
            && matches!(*flag, "-c" | "-lc")
        {
            return words.iter().all(Word::is_fixed) && self.script(script);
        }
        // A path could be anything the agent put there.
        if name.text.contains('/') {
            return false;
        }
        // Globs could expand to a file named like an option
        // (`--output=x`); only programs without such options take them.
        let globbed = words.iter().any(|word| word.glob);
        match name.text.as_str() {
            "cd" | "pushd" | "popd" => {
                self.moved = true;
                // Home, or a folder from before.
                self.outside |= args.iter().all(|arg| arg.starts_with(['-', '+']));
                true
            }
            "grep" | "egrep" | "fgrep" => words.iter().all(grep_allows),
            name if let Some(reads) = builtin(name, words) => reads,
            name if READERS.contains(&name) => true,
            _ if globbed => false,
            "find" => args.iter().all(|arg| {
                !arg.starts_with('-')
                    || FIND_ALLOWED.contains(arg)
                    // A value such as `-mtime -7`.
                    || arg[1..].starts_with(|c: char| c.is_ascii_digit())
            }),
            "sort" => args.iter().all(|arg| sort_allows(arg)),
            "rg" => !args.iter().any(|arg| long_option(arg, RG_RUNS)),
            "git" => {
                self.outside |= args
                    .iter()
                    .any(|arg| matches!(*arg, "--global" | "--system"));
                self.git(&args)
            }
            _ => false,
        }
    }

    /// Whether `word` may be a path outside the project, on the safe side:
    /// it isn't known which words are paths.
    fn leaves(&self, word: &Word) -> bool {
        if self.place.folder.is_none() {
            return false;
        }
        let text = word.text.as_str();
        // `{/etc,x}`, or `.*`, which may be `..`.
        if word.path
            || (word.brace && text.contains(['/', '~']))
            || (word.glob && text.split('/').any(|part| part.starts_with('.')))
        {
            return true;
        }
        // `--file=../x` and `-f../x` too.
        let value = text.split_once('=').map(|(_, value)| value);
        let attached = text
            .strip_prefix('-')
            .and_then(|option| option.find(['/', '.']).map(|at| &option[at..]));
        let start = self.place.start();
        [Some(text), value, attached]
            .into_iter()
            .flatten()
            .any(|text| {
                (self.moved && text.split('/').any(|part| part == ".."))
                    || self.place.leaves(
                        &crate::words::Word {
                            text: text.to_owned(),
                            literal: true,
                            ..Default::default()
                        },
                        start.as_deref(),
                    )
            })
    }

    fn git(&self, args: &[&str]) -> bool {
        // Only in the project's own repository (see the module).
        let home = self.place.folder.as_deref().map(normal);
        if self.moved || home.is_none() || self.place.start() != home {
            return false;
        }
        git_reads(args)
    }
}

/// Whether git with `args` only reads the repository.
pub(crate) fn git_reads(args: &[&str]) -> bool {
    let mut rest = args;
    // Global options that change nothing: no `-C`, `-c` or `--git-dir`.
    while let Some((first, tail)) = rest.split_first()
        && matches!(*first, "--no-pager" | "-P" | "--no-optional-locks")
    {
        rest = tail;
    }
    let Some((sub, args)) = rest.split_first() else {
        return false;
    };
    if args.iter().any(|arg| {
        long_option(arg, GIT_WRITING)
            // `-O<program>`, alone or bundled (`-lO…`).
            || (*sub == "grep" && arg.starts_with('-') && !arg.starts_with("--") && arg.contains('O'))
    }) {
        return false;
    }
    match *sub {
        sub if GIT_READS.contains(&sub) => true,
        // Listing only: a name would create a branch or tag.
        "branch" => args.iter().all(|arg| {
            matches!(
                *arg,
                "-a" | "-r"
                    | "-v"
                    | "-vv"
                    | "--all"
                    | "--remotes"
                    | "--list"
                    | "--show-current"
                    | "--merged"
                    | "--no-merged"
            )
        }),
        "tag" => args.is_empty() || matches!(args.first(), Some(&"-l" | &"--list")),
        "remote" => args.is_empty() || args == ["-v"],
        "stash" => args == ["list"],
        "config" => matches!(
            args.first(),
            Some(&"--get" | &"--get-all" | &"--get-regexp" | &"--list" | &"-l")
        ),
        _ => false,
    }
}

/// Only to `/dev/null`, to another descriptor, or from a file.
pub(crate) fn redirect(redirect: &Redirect) -> bool {
    let to = redirect.to.text.as_str();
    match redirect.operator {
        "<" => {
            // bash opens a connection for these.
            !redirect.to.glob && !to.starts_with("/dev/tcp/") && !to.starts_with("/dev/udp/")
        }
        ">&" | "<&" => to == "-" || (to.len() == 1 && to.starts_with(|c: char| c.is_ascii_digit())),
        _ => redirect.to.is_fixed() && to == "/dev/null",
    }
}

/// Whether `grep` with `word` only reads. Where `grep` is ugrep, some
/// options run a program, and `---FILE` loads a config.
///
/// A bare `*` stays allowed, though a file may be named like an option:
/// the system's `grep` has none that runs a program, and Claude Code's
/// (ugrep) refuses to run when such a file exists.
fn grep_allows(word: &Word) -> bool {
    let text = word.text.as_str();
    if word.glob {
        // The command itself would write the option (`{--filter=x,y}`).
        if word.brace && text.starts_with('{') {
            return false;
        }
        // Up to its `=`, an option's name has to be plain (`--include=*.rs`).
        let name = text
            .split(['*', '?', '[', '{', '#', '^'])
            .next()
            .unwrap_or(text);
        if text.starts_with('-') && !name.contains('=') {
            return false;
        }
    }
    !long_option(text, GREP_RUNS) && !text.starts_with("---")
}

/// Whether `printf` with `words` only prints: a known format, without `-v`
/// and `%n`, which set a variable. zsh calculates the arguments of number
/// formats, so those have to be plain numbers.
fn printf(words: &[Word]) -> bool {
    let (marked, words) = match words.split_first() {
        Some((first, rest)) if first.is_fixed() && first.text == "--" => (true, rest),
        _ => (false, words),
    };
    let Some((format, args)) = words.split_first() else {
        return false;
    };
    if !format.is_fixed() || (!marked && format.text.starts_with('-')) {
        return false;
    }
    let Some(numbers) = conversions(&format.text) else {
        return false;
    };
    // The format is used again until no argument is left.
    !numbers.contains(&true)
        || args
            .iter()
            .zip(numbers.iter().cycle())
            .all(|(arg, number)| arg.is_fixed() && (!number || is_number(&arg.text)))
}

/// For each argument `format` takes, whether it is a number. `None` with a
/// conversion that isn't known, or a width taken from an argument (`%*d`).
fn conversions(format: &str) -> Option<Vec<bool>> {
    let mut found = Vec::new();
    let mut chars = format.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            // Only escapes known to stay text: zsh makes a `%` of `\u0025`
            // before it reads the format.
            chars
                .next()
                .filter(|c| r#"\abcefnrtvx"'01234567"#.contains(*c))?;
            continue;
        }
        if c != '%' {
            continue;
        }
        let kind = chars.find(|c| !matches!(c, '-' | '+' | ' ' | '#' | '.' | '0'..='9'))?;
        match kind {
            '%' => {}
            's' | 'b' | 'c' | 'q' => found.push(false),
            'd' | 'i' | 'o' | 'u' | 'x' | 'X' | 'e' | 'E' | 'f' | 'F' | 'g' | 'G' => {
                found.push(true);
            }
            _ => return None,
        }
    }
    Some(found)
}

/// Digits, with a sign and a fraction at most.
fn is_number(text: &str) -> bool {
    let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, "0"));
    [whole, fraction]
        .iter()
        .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether `test` with `words` only looks (see [`TEST_ALLOWED`]).
fn test(words: &[Word]) -> bool {
    let number = |at: Option<usize>| {
        at.and_then(|at| words.get(at))
            .is_some_and(|word| is_number(&word.text))
    };
    words.iter().enumerate().all(|(at, word)| {
        let text = word.text.as_str();
        if word.glob {
            false
        } else if TEST_NUMBERS.contains(&text) {
            number(at.checked_sub(1)) && number(Some(at + 1))
        } else if text == "-t" {
            number(Some(at + 1))
        } else {
            // `=~` keeps its match in variables.
            text != "=~"
                && (!text.starts_with('-') || TEST_ALLOWED.contains(&text) || is_number(text))
        }
    })
}

/// Whether `stat` with `word` only prints: zsh's own `stat` (`zsh/stat`)
/// fills a variable with `-A` and `-H`.
fn stat_allows(word: &Word) -> bool {
    if word.glob && word.text.starts_with(['-', '*', '?', '[', '{', '^']) {
        return false;
    }
    match word.text.strip_prefix('-') {
        Some(flags) if !flags.starts_with('-') => !flags
            .chars()
            // Their value may follow directly (`-f%A`).
            .take_while(|flag| !matches!(flag, 'c' | 'f'))
            .any(|flag| matches!(flag, 'A' | 'H')),
        _ => true,
    }
}

/// Whether `arg` is one of `options` or an abbreviation of one, as
/// getopt_long and git accept them (`--out=x` for `--output`).
fn long_option(arg: &str, options: &[&str]) -> bool {
    let Some(name) = arg
        .split('=')
        .next()
        .filter(|n| n.starts_with("--") && n.len() > 2)
    else {
        return false;
    };
    options
        .iter()
        .any(|option| option.starts_with(name) || name.starts_with(option))
}

/// Whether `sort` with `arg` only reads (see [`SORT_FLAGS`]).
fn sort_allows(arg: &str) -> bool {
    if let Some(long) = arg.strip_prefix("--") {
        let name = long.split('=').next().unwrap_or(long);
        return long.is_empty() || SORT_LONG.contains(&format!("--{name}").as_str());
    }
    let Some(flags) = arg.strip_prefix('-').filter(|f| !f.is_empty()) else {
        return true;
    };
    for flag in flags.chars() {
        if SORT_VALUED.contains(flag) {
            return true;
        }
        if !SORT_FLAGS.contains(flag) {
            return false;
        }
    }
    true
}

/// A shell whose quoting is bash's, by bare name or in a system folder,
/// never one the project ships. Not fish or ksh: the same text splits
/// differently there (fish reads `\'` inside single quotes as a quote), so
/// the bash grammar can't judge their scripts.
fn system_shell(name: &str) -> bool {
    let bare = SYSTEM_BIN
        .iter()
        .find_map(|bin| name.strip_prefix(bin))
        .unwrap_or(name);
    matches!(bare, "sh" | "bash" | "dash" | "zsh")
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn place() -> Place {
        Place {
            folder: Some(Path::new("/work/project").to_owned()),
            cwd: None,
            moved: false,
            home: Some(Path::new("/home/user").to_owned()),
        }
    }

    #[test]
    fn reads() {
        for command in [
            "ls -la",
            "cat README.md | head -20",
            "grep -rn 'fn main' src 2>/dev/null",
            "find . -name '*.rs' -type f",
            "find . -mtime -7 -print",
            "sort -k2 -t, -rn data.csv",
            "sort --key=2 --unique names.txt",
            "/bin/zsh -lc 'ls -la'",
            "bash -c 'git status'",
            "git status",
            "git --no-pager log --oneline -5",
            "git diff HEAD~1 -- src/lib.rs",
            "git branch -a",
            "wc -l src/*.rs",
            "rg -n TODO src",
            "sort -u names.txt",
            "cd src && ls",
            "echo done; pwd",
            "cat < notes.txt",
            "ls 2>&1 | wc -l",
            "ls>/dev/null 2>&1",
            "cat README.md &>/dev/null",
            "ls -la \\\n  src",
            "ls src\\\n  2>/dev/null \\\n  | head -3 \\\n  && ls",
            "ls src |\n  head -3 # don't",
            "! grep -q x y",
            r"printf '%s\n' text",
            r"printf '%s\n' src/*.rs *.md",
            r"printf '%-10s %5d %05.1f%%\n' name 7 3.25 other -8 1",
            r"printf 'done\n'",
            r"printf '\033[1m%s\033[0m' x",
            r"printf -- '--- %s ---\n' title",
            "printf '%b' 'a\\tb'",
            "test -f file",
            "test -d src && ls src",
            "test ! -e x -o -s y",
            "test a = b",
            "test 3 -gt 2",
            "test -t 1",
            "[ -d dir ]",
            "[ -d dir ] && echo yes || echo no",
            "[ -n text ] && [ 1 -lt 2 ]",
            "[ a == b ]",
            "/bin/zsh -lc '[ -d dir ] && ls dir'",
            "stat -f %A file",
            "stat -c '%A %n' file",
            "stat -f%A src/*.rs",
            "grep -rn TODO --include=*.rs --include=*.{ts,js} .",
            "grep -n foo *.md",
            "grep -E \"foo$|bar$\" file",
            "grep foo$ file",
            "rg -n TODO -g'*.rs'",
            "git diff HEAD^",
            "git log HEAD~3..HEAD",
            "type ls; which cargo",
        ] {
            assert!(is_read(command, &place()), "{command}");
        }
    }

    #[test]
    fn not_reads() {
        for command in [
            "",
            "rm -rf src",
            "ls > files.txt",
            "echo x >> notes.md",
            "cat $(which ls)",
            "cat `ls`",
            "ls <(curl example.invalid)",
            "X=1 ls",
            "find . -name '*.tmp' -delete",
            "find . -name x -rm",
            "find . -fprint out",
            "sort --out=x in.txt",
            "sort --compress=sh -S 1 in.txt",
            "sort -T /tmp -o x in",
            "git grep -lO'rm -rf .' x",
            "git grep --open=touch x",
            "git grep --open-files=touch x",
            "git diff --out=x",
            "rg --pr=x TODO",
            "grep --filt=x y",
            "/bin/zsh -lc 'rm -rf src'",
            "./bash -lc ls",
            r#"fish -c "echo 'a\' b' ; rm -rf src ; echo 'x #'""#,
            r#"/bin/zsh -lc "fish -c \"echo 'a\\' b' ; rm -rf src\"""#,
            "ksh -c ls",
            "grep ---evil.cfg x",
            "grep --config=evil.cfg x",
            "bash -c 'bash -c \"bash -c \\\"bash -c ls\\\"\"'",
            "find . -exec sh -c 'rm {}' \\;",
            "find *",
            "sort -o out.txt in.txt",
            "sort -uo out.txt in.txt",
            "rg --pre ./x TODO",
            "rg *",
            "git -C libs/inner status",
            "git -c core.pager=sh log",
            "git branch new-branch",
            "git tag v1",
            "git diff --output=x",
            "git grep -Ovim x",
            "git push",
            "cd libs/inner && git status",
            "./ls",
            "/tmp/cat x",
            "sed -i s/a/b/ x",
            "awk '{system(\"rm x\")}' f",
            "xargs rm < list",
            "(ls)",
            "for f in *; do cat $f; done",
            "f() { ls; }; f",
            "cat <<EOF\nx\nEOF",
            "ls $DIR",
            "ls ${DIR:=x}",
            "if true; then rm x; fi",
            "cat < /dev/tcp/example.invalid/80",
            "echo \"$(rm x)\"",
            "ls | tee files.txt",
            "ls; cd libs; git status",
            // Sets a variable; an array index in its name runs code.
            "printf -v 'a[$(touch x)]' x",
            "printf -va x",
            "printf -v PATH /tmp",
            "printf '-v' PATH /tmp",
            "printf {-v,PATH} /tmp",
            "printf * x",
            "printf",
            "printf '%n' 'a[$(touch x)]'",
            "printf '%s%n' abc PATH",
            "printf '%1$n' PATH",
            "printf '%ln' PATH",
            "printf -- '%n' PATH",
            // Calculates its argument in zsh.
            "printf '%d' 'a[$(touch x)]'",
            "printf '%d' PATH=5",
            "printf '%s %d' x 1 y PATH=5",
            "printf '%d' *",
            "printf '%*s' PATH=5 x",
            "printf '%.*f' PATH=5 1",
            "printf '%(%s)T' PATH=5",
            "printf '%",
            // zsh turns these into `%` before it reads the format.
            r"printf '\u0025d' 'a[$(touch x)]'",
            r"printf '\U00000025d' 'a[$(touch x)]'",
            // dash reads `&>` as `&` and `>`.
            "ls &>/dev/null rm x",
            "dash -c 'echo x &>/dev/null rm x'",
            "sh -c 'echo x &>>/dev/null rm x'",
            // bash joins an operator across lines.
            "find . &\\\n>/dev/null echo -delete",
            "find . &\\\n\\\n>/dev/null echo -delete",
            "ls {PATH} \\\n>/dev/null",
            "git diff --o^x",
            "git diff ''^x",
            "grep x --fil^y=z",
            "test -v 'a[$(touch x)]'",
            "test ! -v 'a[$(touch x)]'",
            "test x -a -v 'a[$(touch x)]'",
            "[ -v 'a[$(touch x)]' ]",
            "'[' -v 'a[$(touch x)]' ]",
            "test -R 'a[$(touch x)]'",
            "test -t 'a[$(touch x)]'",
            "test -t PATH=5",
            "test 'a[$(touch x)]' -eq 0",
            "[ 0 -lt 'a[$(touch x)]' ]",
            "test abc '=~' b",
            "test x -pcre-match b",
            "test -f *",
            "test {-v,PATH}",
            "[ -d dir",
            "[[ -d dir ]]",
            "[[ -v 'a[$(touch x)]' ]]",
            "[[ 'a[$(touch x)]' -eq 0 ]]",
            "stat -A PATH file",
            "stat -LH PATH file",
            "stat -tA PATH file",
            "stat *",
            // Opens a descriptor and sets a variable to its number.
            "ls {PATH}>/dev/null",
            "ls {fd}<file",
            "ls {fd}>&1",
            // Words after a redirect belong to the program.
            "find . < /dev/null -delete",
            "find . 2>/dev/null -delete",
            "sort in < /dev/null -o out",
            "printf < in -v PATH x",
            "< in > out",
            "< in",
            // Where a comment, a word or a line really ends.
            r"ls \ #; rm x",
            "ls ''#; rm x",
            "ls a\rrm x",
            "find . -del\\\nete",
            "ls \"$\\\n(rm x)\"",
            "cat < \"/dev/tcp/example.invalid/80\"",
            r"cat < /dev/\tcp/example.invalid/80",
            "cat <> new",
            "cat <<< x",
            "ls >& files.txt",
            "ls 12>/dev/null",
            // zsh runs code from glob qualifiers, and more kinds of `$`.
            "ls *(e:'rm x':)",
            "ls *(#qe:'rm x':)",
            "ls =(rm x)",
            "echo \"$[a[\\$(rm x)]]\"",
            "echo \"$+x\"",
            "echo \"$=x\"",
            "grep x {--filter=sh,y}",
            "grep x --{filter=sh,y}",
            "grep x --fil*",
            "git log ^main",
            "l{s,x}",
            "bash -c {ls,x}",
        ] {
            assert!(!is_read(command, &place()), "{command}");
        }
    }

    #[test]
    fn git_only_where_its_config_is_protected() {
        let mut moved = place();
        moved.moved = true;
        assert!(!is_read("git status", &moved));
        assert!(is_read("ls", &moved));
        let mut elsewhere = place();
        elsewhere.cwd = Some(Path::new("/work/project/libs/inner").to_owned());
        assert!(!is_read("git status", &elsewhere));
        assert!(!is_read("git status", &Place::default()));
    }

    #[test]
    fn a_shell_running_one_script_is_judged_by_it() {
        assert!(is_read_args(&["bash", "-lc", "ls -la"], &place()));
        assert!(!is_read_args(&["bash", "-lc", "rm -rf x"], &place()));
        assert!(is_read_args(&["git", "status"], &place()));
        assert!(!is_read_args(&["bash", "script.sh"], &place()));
        assert!(!is_read_args(&["./bash", "-lc", "ls"], &place()));
        assert!(!is_read_args(&["/work/project/zsh", "-c", "ls"], &place()));
        assert!(is_read_args(&["/bin/zsh", "-lc", "ls"], &place()));
    }

    #[test]
    fn a_long_command_is_not_a_read() {
        let long = vec!["ls"; 3000].join(" && ");
        assert!(!is_read(&long, &place()));
    }
}
