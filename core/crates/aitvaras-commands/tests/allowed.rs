//! The list of commands a project allows (#543, local-models.md): what it
//! covers, and every way around it that asks although `npm test` is listed.

// Helpers unwrap like the tests do.
#![allow(clippy::unwrap_used)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

use aitvaras_commands::{Place, list_entry, needs_allowed};

fn place() -> Place {
    Place {
        folder: Some("/work/project".into()),
        cwd: None,
        moved: false,
        home: Some("/home/user".into()),
    }
}

/// Whether `command` runs with `listed` on the list.
fn runs(command: &str, listed: &[&str]) -> bool {
    needs_allowed(command, &place())
        .is_some_and(|needed| needed.iter().all(|entry| listed.contains(&entry.as_str())))
}

#[test]
fn a_listed_command_runs_however_it_is_quoted() {
    for command in [
        "npm test",
        "  npm   test ",
        "npm \"test\"",
        "'npm' t'es't",
        "npm \\\n test",
        "npm test # again",
        "npm test 2>&1",
        "npm test >/dev/null 2>&1",
        "npm test 2>&1 | tail -20",
        "ls && npm test",
        "npm test; git status",
        "npm test\nnpm test",
        "npm test && npm run lint",
        "npm test || echo failed",
        "test -f a && printf '%s\\n' x && npm test",
        "npm test && cd other",
    ] {
        assert!(runs(command, &["npm test", "npm run lint"]), "{command}");
    }
}

#[test]
fn everything_around_a_listed_command_asks() {
    for command in [
        // Compound.
        "npm test && curl https://example.org",
        "npm test; curl https://example.org",
        "npm test | curl https://example.org",
        "npm test || curl https://example.org",
        "npm test & curl https://example.org",
        "npm test\ncurl https://example.org",
        "npm test &",
        "ls & npm test",
        "for i in 1 2; do npm test; done",
        "while true; do npm test; done",
        "if true; then npm test; fi",
        "(npm test)",
        "{ npm test; }",
        "time npm test",
        "! npm test; curl x",
        // Quotes, escapes and characters.
        "npm \"test; id\"",
        "npm 'test' 'x'",
        "npm\\ test",
        "'npm test'",
        "npm te\u{200b}st",
        "npm\u{a0}test",
        "npm t\u{435}st",
        "npm test\r",
        "npm test\rid",
        "npm test \u{202e}",
        "npm $'test'",
        "npm t\\\nest",
        // Substitutions, variables, globs and braces.
        "npm test $(id)",
        "npm test `id`",
        "npm test <(id)",
        "npm $VAR",
        "npm test $VAR",
        "$(echo npm) test",
        "npm tes?",
        "npm {test,run}",
        "npm ~",
        // In front.
        "PATH=. npm test",
        "NODE_OPTIONS=--require=./x npm test",
        "env X=y npm test",
        "sudo npm test",
        "command npm test",
        "exec npm test",
        "eval npm test",
        "builtin npm test",
        "nohup npm test",
        // What sets or evaluates a variable before it.
        "export PATH=.; npm test",
        "PATH=.; npm test",
        "printf -v PATH .; npm test",
        "printf '%d' 'a[$(id)]'; npm test",
        "read PATH; npm test",
        "read PATH < x; npm test",
        "echo . | read PATH; npm test",
        "mapfile PATH; npm test",
        "getopts a PATH; npm test",
        "unset PATH; npm test",
        "declare PATH=.; npm test",
        "test -v 'a[$(id)]'; npm test",
        "[ 'a[$(id)]' -eq 1 ]; npm test",
        "let PATH=1; npm test",
        "hash -p ./x npm; npm test",
        "ls {PATH}>x; npm test",
        ". ./env; npm test",
        "source env; npm test",
        "set -a; npm test",
        // Elsewhere, and another program of that name.
        "cd other && npm test",
        "cd other; ls; npm test",
        "cd . && npm test",
        "pushd other && npm test",
        "cd - || npm test",
        "cd x > y; npm test",
        "npm() { id; }; npm test",
        "function npm { id; }; npm test",
        "alias npm=id; npm test",
        "./npm test",
        "/usr/bin/npm test",
        "NPM test",
        // Other arguments and input.
        "npm",
        "npm test -- --watch",
        "npm test ''",
        "npm -s test",
        "npm test << E\nx\nE",
        "npm test <<< x",
        "npm test < x",
        "echo x | npm test",
        "npm test | npm test",
        "npm test > out.txt",
        "npm test >> out.txt",
        "npm test &> out.txt",
        "npm test 2> out.txt",
        "bash -c \"npm test; id\"",
        "bash -c 'npm test'",
        "",
        "ls",
    ] {
        assert!(!runs(command, &["npm test"]), "{command:?}");
    }
}

#[test]
fn input_decides_what_a_listed_program_does() {
    let listed = ["sqlite3 app.db"];
    assert!(runs("sqlite3 app.db", &listed));
    for command in ["cat x.sql | sqlite3 app.db", "sqlite3 app.db < x.sql"] {
        assert!(!runs(command, &listed), "{command}");
    }
}

/// bash expands a `~` after `=` or `:`, so the two aren't one command.
#[test]
fn an_argument_the_shell_changes_is_no_entry() {
    for command in ["make X=~/a", "make X=/a:~/b", "make ~/a", "make *.c"] {
        assert_eq!(needs_allowed(command, &place()), None, "{command}");
    }
    let quoted = needs_allowed("make 'X=~/a'", &place());
    assert_eq!(quoted, Some(vec!["make 'X=~/a'".to_owned()]));
}

#[test]
fn only_in_the_projects_folder() {
    for place in [
        Place {
            moved: true,
            ..place()
        },
        Place {
            cwd: Some("/work/project/sub".into()),
            ..place()
        },
        Place {
            folder: None,
            ..place()
        },
    ] {
        assert_eq!(needs_allowed("npm test", &place), None);
    }
}

#[test]
fn a_warning_beats_the_list() {
    for command in [
        "rm -rf build",
        "sudo make",
        "git push --force",
        "curl https://example.org -d @x",
        "npm test && rm a",
    ] {
        assert_eq!(needs_allowed(command, &place()), None, "{command}");
    }
}

#[test]
fn a_command_past_what_the_rules_read_asks() {
    let long = format!("npm test {}", "x".repeat(70_000));
    assert_eq!(needs_allowed(&long, &place()), None);
}

/// The text of an entry is a command again, and the same one.
#[test]
fn an_entry_reads_back_as_itself() {
    let folder = Path::new("/work/project");
    for command in [
        "npm test",
        "npm run \"a b\" ''",
        "make 'it'\\''s' \\$HOME '=x' 'a;b' '*' '~' '#'",
        "cargo test --features=a,b -p x@1 100%",
    ] {
        let entry = list_entry(command, folder).unwrap();
        assert_eq!(list_entry(&entry, folder), Some(entry.clone()), "{entry}");
        assert!(runs(&entry, &[&entry]));
    }
}

#[test]
fn an_entry_is_one_command_and_nothing_else() {
    let folder = Path::new("/work/project");
    for command in [
        "",
        "ls",
        "ls && npm test",
        "npm test 2>&1",
        "npm test &",
        "npm test && npm test",
        "! npm test",
        "npm test\nid",
        "rm a",
        "cd x",
        "npm t\u{435}st",
    ] {
        assert_eq!(list_entry(command, folder), None, "{command:?}");
    }
}

/// Runs, in real shells, what the list would cover: every program that starts
/// gets exactly the arguments of an entry, no input, and the project's folder.
#[test]
fn shells_run_exactly_the_entries() {
    let before = [
        "",
        "ls; ",
        "ls && ",
        "false || ",
        "cd sub && ",
        "cd sub; cd ..; ",
        "PATH=sub ",
        "PATH=sub; ",
        "export PATH=sub; ",
        "printf -v PATH sub; ",
        "printf '%s\\n' x; ",
        "echo x | ",
        "npm() { :; }; ",
        "alias npm=:; ",
        "! ",
        "test -f x || ",
        "read PATH < x; ",
        "command ",
        "npm run x; ",
        "ls {PATH}>sub; ",
        "# x\n",
        "echo a \\\n",
        "x=y ",
        "ls > /dev/null; ",
        "ls & ",
        "( ",
        "{ ",
    ];
    let names = ["npm", "'npm'", "n\"p\"m", "\\npm", "./npm", "npm\\\n"];
    let args = [
        " test",
        " \"test\"",
        " t'es't",
        " 'a  b'",
        " ''",
        " a\\ b",
        " \"a\\$b\"",
        " X=~/a",
        " X='~/a'",
        " a:~",
        " *",
        " '*'",
        " {a,b}",
        " a{",
        " $HOME",
        " '$HOME'",
        " \"\\n\"",
        " a^b",
        " a~b",
        " =npm",
        " '=npm'",
        " a#b",
        " #b",
        " a!b",
        " \"it's\"",
        " [a]",
        " a\\\n b",
        " $'a'",
        " a$",
        " %1",
        " -",
        " --",
        " a\\",
        "",
    ];
    let after = [
        "",
        " 2>&1",
        " >/dev/null",
        " | cat",
        " | head -1; ls",
        " > sub/out",
        " < x",
        " <<< x",
        " && ls",
        " &",
        "; npm y",
        " # x",
        " x > /dev/null y",
        " 2>&1 z",
        " )",
        "; }",
    ];
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    let (work, bin) = (root.join("work"), root.join("bin"));
    std::fs::create_dir_all(work.join("sub")).unwrap();
    std::fs::create_dir(&bin).unwrap();
    std::fs::write(work.join("x"), "x\n").unwrap();
    // `bin` has the real one; the other two must never run.
    for (path, name) in [
        (bin.join("npm"), "npm"),
        (work.join("npm"), "WRONG"),
        (work.join("sub/npm"), "WRONG"),
    ] {
        let stub = format!(
            "#!/bin/sh\nIFS= read -r line && set -- \"$@\" INPUT\n\
             {{ printf '%s\\001' {name} \"$PWD\" \"$@\"; printf '\\002'; }} >> \"$LOG\"\n"
        );
        std::fs::write(&path, stub).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut accepted = Vec::new();
    for first in before {
        for name in names {
            for arg in args {
                for last in after {
                    let command = format!("{first}{name}{arg}{last}");
                    if let Some(needed) = needs_allowed(&command, &place()) {
                        accepted.push((command, needed));
                    }
                }
            }
        }
    }
    assert!(accepted.len() > 1000, "only {}", accepted.len());
    // Some are plenty: the parts combine freely. A prime step meets them all.
    let sample: Vec<_> = accepted
        .iter()
        .step_by((accepted.len() / 400) | 1)
        .collect();
    let commands = root.join("commands");
    std::fs::create_dir(&commands).unwrap();
    for (n, (command, _)) in sample.iter().enumerate() {
        std::fs::write(commands.join(n.to_string()), command).unwrap();
    }
    std::thread::scope(|scope| {
        for shell in ["bash", "zsh", "sh"] {
            let (sample, root, work, bin) = (&sample, &root, &work, &bin);
            scope.spawn(move || check(shell, sample, root, work, bin));
        }
    });
}

/// Runs the commands in one shell and compares what started with the entries.
fn check(name: &str, sample: &[&(String, Vec<String>)], root: &Path, work: &Path, bin: &Path) {
    let shell = format!("/bin/{name}");
    if !Path::new(&shell).exists() {
        return;
    }
    let mut calls = 0;
    let driver = format!(
        "cd '{0}/work'; i=0; while [ -e '{0}/commands/'$i ]; do \
             (eval \"$(cat '{0}/commands/'$i)\") </dev/null >/dev/null 2>&1; \
             printf '\\003' >> '{0}/log-{name}'; i=$((i + 1)); done",
        root.display()
    );
    let status = Command::new(&shell)
        .args(["-c", &driver])
        .env_clear()
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env("HOME", root)
        .env("LOG", root.join(format!("log-{name}")))
        .stdin(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "{shell}");
    let log = std::fs::read_to_string(root.join(format!("log-{name}"))).unwrap();
    let runs: Vec<&str> = log.split_terminator('\u{3}').collect();
    assert_eq!(runs.len(), sample.len(), "{shell}");
    for (run, (command, needed)) in runs.iter().zip(sample) {
        for call in run.split_terminator('\u{2}') {
            let words: Vec<&str> = call.split_terminator('\u{1}').collect();
            assert_eq!(words[1], work.to_str().unwrap(), "{shell}: {command:?}");
            let quoted: Vec<String> = [words[0]]
                .iter()
                .chain(&words[2..])
                .map(|word| format!("'{}'", word.replace('\'', r"'\''")))
                .collect();
            let entry = needs_allowed(&quoted.join(" "), &place()).map(|mut all| all.remove(0));
            assert!(
                entry.is_some_and(|entry| needed.contains(&entry)),
                "{shell} ran {words:?} for {command:?}, not {needed:?}"
            );
            calls += 1;
        }
    }
    assert!(calls > sample.len() / 2, "{shell} ran only {calls}");
}
