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

use std::path::PathBuf;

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

/// Options of `find` that delete, write or run something.
const FIND_ACTIONS: &[&str] = &[
    "-exec", "-execdir", "-ok", "-okdir", "-delete", "-fprint", "-fprint0", "-fprintf", "-fls",
];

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
/// program: `--output`, an external diff, a pager for `git grep`.
const GIT_WRITING: &[&str] = &["--output", "--ext-diff", "--open-files-in-pager"];

/// Whether `command` only reads, run from `place`.
pub fn is_read(command: &str, place: &Place) -> bool {
    if command.trim().is_empty() || command.len() > crate::MAX_COMMAND {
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
    if root.has_error() || !small(root) {
        return false;
    }
    let mut reads = Reads {
        place,
        source: command,
        moved: false,
    };
    root.kind() == "program" && children(root).into_iter().all(|node| reads.statement(node))
}

/// Like [`is_read`], for a command given as separate arguments. A shell
/// running one script (`bash -lc "…"`, as Codex sends commands) is judged
/// by that script.
pub fn is_read_args<S: AsRef<str>>(args: &[S], place: &Place) -> bool {
    let args: Vec<&str> = args.iter().map(AsRef::as_ref).collect();
    if let [shell, flag, script] = args.as_slice()
        && crate::scan::is_shell(shell.rsplit('/').next().unwrap_or(shell))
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
    source: &'a str,
    /// A `cd` came before: where git runs isn't known any more.
    moved: bool,
}

impl Reads<'_> {
    fn statement(&mut self, node: Node<'_>) -> bool {
        match node.kind() {
            "comment" => true,
            "command" => self.command(node),
            "pipeline" | "list" => children(node).into_iter().all(|n| self.statement(n)),
            "negated_command" => children(node).into_iter().all(|n| self.statement(n)),
            "redirected_statement" => children(node).into_iter().all(|child| {
                if child.kind() == "file_redirect" {
                    self.redirect(child)
                } else {
                    self.statement(child)
                }
            }),
            _ => false,
        }
    }

    /// Only to `/dev/null`, to another descriptor, or from a file.
    fn redirect(&self, node: Node<'_>) -> bool {
        let raw: String = text(node, self.source)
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

    fn command(&mut self, node: Node<'_>) -> bool {
        // Nothing but the program, its arguments and redirects.
        for child in children(node) {
            match child.kind() {
                "command_name" | "word" | "string" | "raw_string" | "concatenation" | "number" => {
                    if !plain_node(child) {
                        return false;
                    }
                }
                "file_redirect" => {
                    if !self.redirect(child) {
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
        let words = words::of_command(node, self.source, &known);
        if words.iter().any(|word| !word.literal || word.substitution) {
            return false;
        }
        let Some((name, args)) = words.split_first() else {
            return false;
        };
        // A path could be anything the agent put there.
        if name.text.contains('/') {
            return false;
        }
        let args: Vec<&str> = args.iter().map(|word| word.text.as_str()).collect();
        // Globs could expand to a file named like an option
        // (`--output=x`); only programs without such options take them.
        let globbed = children(node)
            .iter()
            .skip(1)
            .any(|n| is_glob(*n, self.source));
        match name.text.as_str() {
            "cd" | "pushd" | "popd" => {
                self.moved = true;
                true
            }
            name if READERS.contains(&name) => true,
            _ if globbed => false,
            "find" => !args.iter().any(|arg| FIND_ACTIONS.contains(arg)),
            "sort" => !args.iter().any(|arg| {
                arg.starts_with("--output")
                    || arg.starts_with("--compress-program")
                    || (arg.starts_with('-') && !arg.starts_with("--") && arg.contains('o'))
            }),
            "rg" => !args.iter().any(|arg| {
                arg.starts_with("--pre") && !arg.starts_with("--pre-glob")
                    || arg.starts_with("--hostname-bin")
            }),
            "git" => self.git(&args),
            _ => false,
        }
    }

    fn git(&self, args: &[&str]) -> bool {
        // Only in the project's own repository (see the module).
        let home = self.place.folder.as_deref().map(normal);
        if self.moved || home.is_none() || self.place.start() != home.map(PathBuf::from) {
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
            GIT_WRITING.iter().any(|option| arg.starts_with(option))
                || (*sub == "grep" && arg.starts_with("-O"))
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
    }

    #[test]
    fn a_long_command_is_not_a_read() {
        let long = vec!["ls"; 3000].join(" && ");
        assert!(!is_read(&long, &place()));
    }
}
