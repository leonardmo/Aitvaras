//! Whether a command only reads (D14, D33): Aitvaras answers those itself,
//! without a card and without the reviewer.
//!
//! An allow-list, strict on purpose: a command counts as a read only when
//! every part of it is understood. Each program is a known reader, called
//! without the options that write or run other programs, and there are no
//! substitutions, assignments, here-documents, subshells, functions or
//! loops. Output may go only to `/dev/null` or another descriptor. Git
//! counts only in the project's own repository, whose config and hooks
//! the sandbox protects (D31); in another repository, `git status` runs
//! whatever that repository's config names (`core.fsmonitor`). Anything
//! else, broken input included, is not a read: it costs a card or a
//! review, never a missed one.

use tree_sitter::{Node, Parser};

use crate::place::{Place, normal};
use crate::words::{self, Known, children, text};

/// The most nodes looked at; a longer command isn't a read.
const MAX_NODES: usize = 4000;

/// Programs that only read and print, whatever their arguments.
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
    "egrep",
    "false",
    "fgrep",
    "grep",
    "head",
    "id",
    "jq",
    "ls",
    "md5sum",
    "nl",
    "od",
    "printenv",
    "printf",
    "pwd",
    "readlink",
    "realpath",
    "seq",
    "sha1sum",
    "sha256sum",
    "shasum",
    "stat",
    "tail",
    "test",
    "tr",
    "true",
    "type",
    "uname",
    "wc",
    "which",
    "whoami",
    "[",
];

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
    let mut reads = Reads {
        place,
        moved: false,
        depth: 0,
    };
    reads.script(command)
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

/// Whether the tree has at most [`MAX_NODES`] nodes. Counted without the
/// cap of `words::descendants`, which is fine for warnings but would let
/// a long command hide its end here.
fn small(root: Node<'_>) -> bool {
    let mut open = vec![root];
    let mut seen = 0;
    while let Some(node) = open.pop() {
        seen += 1;
        if seen > MAX_NODES {
            return false;
        }
        let mut cursor = node.walk();
        open.extend(node.children(&mut cursor));
    }
    true
}

struct Reads<'a> {
    place: &'a Place,
    /// A `cd` came before: where git runs isn't known any more.
    moved: bool,
    /// Shells in shells so far.
    depth: usize,
}

impl Reads<'_> {
    /// Whether all of `command` only reads.
    fn script(&mut self, command: &str) -> bool {
        if command.trim().is_empty()
            || command.len() > crate::MAX_COMMAND
            || self.depth >= MAX_DEPTH
        {
            return false;
        }
        let mut parser = Parser::new();
        if parser
            .set_language(&tree_sitter_bash::LANGUAGE.into())
            .is_err()
        {
            return false;
        }
        // As in `Scan::script`: the grammar's scanner must not see non-ASCII.
        let ascii: Vec<u8> = command
            .bytes()
            .map(|byte| if byte.is_ascii() { byte } else { b'x' })
            .collect();
        let Some(tree) = parser.parse(&ascii, None) else {
            return false;
        };
        let root = tree.root_node();
        if root.has_error() || !small(root) || root.kind() != "program" {
            return false;
        }
        self.depth += 1;
        let read = children(root)
            .into_iter()
            .all(|node| self.statement(node, command));
        self.depth -= 1;
        read
    }

    fn statement(&mut self, node: Node<'_>, source: &str) -> bool {
        match node.kind() {
            "comment" => true,
            "command" => self.command(node, source),
            "pipeline" | "list" | "negated_command" => children(node)
                .into_iter()
                .all(|n| self.statement(n, source)),
            "redirected_statement" => children(node).into_iter().all(|child| {
                if child.kind() == "file_redirect" {
                    redirect(child, source)
                } else {
                    self.statement(child, source)
                }
            }),
            _ => false,
        }
    }

    fn command(&mut self, node: Node<'_>, source: &str) -> bool {
        // Nothing but the program, its arguments and redirects.
        for child in children(node) {
            match child.kind() {
                "command_name" | "word" | "string" | "raw_string" | "concatenation" | "number" => {
                    if !plain_node(child) {
                        return false;
                    }
                }
                "file_redirect" => {
                    if !redirect(child, source) {
                        return false;
                    }
                }
                _ => return false,
            }
        }
        let known = Known {
            home: self.place.home.as_deref(),
            cwd: None,
        };
        let words = words::of_command(node, source, &known);
        if words.iter().any(|word| !word.literal || word.substitution) {
            return false;
        }
        let Some((name, args)) = words.split_first() else {
            return false;
        };
        let args: Vec<&str> = args.iter().map(|word| word.text.as_str()).collect();
        // A shell running one script, as Codex sends every command
        // (`/bin/zsh -lc '…'`): judged by the script.
        if system_shell(&name.text)
            && let [flag, script] = args.as_slice()
            && matches!(*flag, "-c" | "-lc")
        {
            return self.script(script);
        }
        // A path could be anything the agent put there.
        if name.text.contains('/') {
            return false;
        }
        // Globs could expand to a file named like an option
        // (`--output=x`); only programs without such options take them.
        let globbed = children(node).iter().skip(1).any(|n| is_glob(*n, source));
        match name.text.as_str() {
            "cd" | "pushd" | "popd" => {
                self.moved = true;
                true
            }
            // ugrep (where `grep` is ugrep) also loads a config with `---FILE`.
            "grep" | "egrep" | "fgrep" => !args
                .iter()
                .any(|arg| long_option(arg, GREP_RUNS) || arg.starts_with("---")),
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
            "git" => self.git(&args),
            _ => false,
        }
    }

    fn git(&self, args: &[&str]) -> bool {
        // Only in the project's own repository (see the module).
        let home = self.place.folder.as_deref().map(normal);
        if self.moved || home.is_none() || self.place.start() != home {
            return false;
        }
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
}

/// Only to `/dev/null`, to another descriptor, or from a file.
fn redirect(node: Node<'_>, source: &str) -> bool {
    let raw: String = text(node, source)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let rest = raw.trim_start_matches(|c: char| c.is_ascii_digit());
    let to_null = [">", ">>", "&>", "&>>", ">|"]
        .iter()
        .any(|op| rest.strip_prefix(op) == Some("/dev/null"));
    let to_descriptor = [">&", "<&"].iter().any(|op| {
        rest.strip_prefix(op).is_some_and(|fd| {
            fd == "-" || (!fd.is_empty() && fd.chars().all(|c| c.is_ascii_digit()))
        })
    });
    let from_file = rest.strip_prefix('<').is_some_and(|file| {
        !file.is_empty()
            && !file.starts_with(['<', '>', '&', '('])
            && !file.starts_with("/dev/tcp/")
            && !file.starts_with("/dev/udp/")
            && plain(file)
    });
    to_null || to_descriptor || from_file
}

/// Whether an argument node holds no expansion or substitution of any kind.
fn plain_node(node: Node<'_>) -> bool {
    let mut open = vec![node];
    while let Some(node) = open.pop() {
        if !matches!(
            node.kind(),
            "command_name"
                | "word"
                | "string"
                | "raw_string"
                | "concatenation"
                | "number"
                | "string_content"
                | "\""
                | "'"
        ) && node.is_named()
        {
            return false;
        }
        let mut cursor = node.walk();
        open.extend(node.named_children(&mut cursor));
    }
    true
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

/// Whether redirect text is a plain file name.
fn plain(file: &str) -> bool {
    !file.contains(['$', '`', '(', ')', '*', '?', '['])
}

/// An unquoted argument the shell would expand as a pattern.
fn is_glob(node: Node<'_>, source: &str) -> bool {
    !matches!(node.kind(), "string" | "raw_string")
        && text(node, source).contains(['*', '?', '[', '{'])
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
