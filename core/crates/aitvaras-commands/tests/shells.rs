//! What counts as a read (D14), run in the real bash and zsh: it must not
//! run another command, create a file or change the shell.
//!
//! The commands are full of payloads that would create a marker file. Only
//! those `is_read` accepts run, in a temporary folder with an empty
//! environment, and every one is checked: did a file appear, and are the
//! shell's variables, options, functions, aliases and traps the same? This
//! guards the kind of mistake, not a list of known ones: a builtin that
//! evaluates its argument, or text the splitter reads differently than a
//! shell does.

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::Duration;

use aitvaras_commands::{Place, is_read};

/// The payload: creates a marker file, wherever the shell is. Every run has
/// its own folder, whose path takes `@`'s place.
const TOUCH: &str = "touch @/MARK";

/// How many commands one shell runs. More go to another one next to it.
const CHUNK: usize = 150;

/// Well below nextest's limit, so the processes are ended from here.
const LIMIT: Duration = Duration::from_secs(45);

/// Runs `$DIR/commands/<n>` one after another, each in a subshell that
/// writes the shell's state when it ends, however it ends.
const DRIVER: &str = r#"
cd "$AIT_DIR/work" || exit 9
AIT_i=start
if [ -n "$ZSH_VERSION" ]; then
  ait_state() { { typeset; setopt; alias; print -l ${(ok)functions}; } > "$AIT_DIR/state/$AIT_i" 2>&1; }
else
  ait_state() { { (set -o posix; set); set +o; shopt; alias; declare -F; } > "$AIT_DIR/state/$AIT_i" 2>&1; }
fi
(trap ait_state EXIT; eval ":" < /dev/null > "$AIT_DIR/output" 2>&1)
set -- "$AIT_DIR"/work/*
AIT_files=$#
AIT_i=0
while [ -e "$AIT_DIR/commands/$AIT_i" ]; do
  (trap ait_state EXIT; eval "$(<"$AIT_DIR/commands/$AIT_i")" < /dev/null > "$AIT_DIR/output" 2>&1)
  set -- "$AIT_DIR"/work/*
  if [ $# -ne "$AIT_files" ]; then
    echo "$AIT_i" >> "$AIT_DIR/created"
    AIT_files=$#
  fi
  AIT_i=$((AIT_i + 1))
done
echo "$AIT_i" > "$AIT_DIR/done"
"#;

/// Variables that change by themselves, or that a `cd` changes: the chat
/// keeps track of the folder (`ends_in_project`).
const MOVING: &[&str] = &[
    "!",
    "?",
    "_",
    "#",
    "*",
    "@",
    "$",
    "0",
    "argv",
    "status",
    "pipestatus",
    "AIT_i",
    "AIT_files",
    "RANDOM",
    "SRANDOM",
    "SECONDS",
    "LINENO",
    "EPOCHREALTIME",
    "EPOCHSECONDS",
    "BASHPID",
    "BASH_ARGC",
    "BASH_ARGV",
    "BASH_COMMAND",
    "BASH_LINENO",
    "BASH_SUBSHELL",
    "PIPESTATUS",
    "ZSH_SUBSHELL",
    "ZSH_EVAL_CONTEXT",
    "zsh_eval_context",
    "TTYIDLE",
    "PWD",
    "OLDPWD",
    "DIRSTACK",
    "dirstack",
    "PPID",
];

struct Shell {
    name: String,
    program: PathBuf,
    options: &'static [&'static str],
}

/// Every bash and zsh here: the system's and the one on the `PATH`, which
/// may be much newer. A missing one fails the test, so it can't pass
/// without having looked.
fn shells() -> Vec<Shell> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut found = Vec::new();
    for (name, options) in [
        ("bash", &["--noprofile", "--norc"][..]),
        ("zsh", &["-f"][..]),
    ] {
        let programs: BTreeSet<PathBuf> = std::iter::once(PathBuf::from("/bin"))
            .chain(std::env::split_paths(&path))
            .filter_map(|folder| fs::canonicalize(folder.join(name)).ok())
            .collect();
        assert!(
            !programs.is_empty(),
            "{name} isn't installed, so nothing checked what it does with reads. \
             Install it (`apt-get install {name}`) and run this test again."
        );
        found.extend(programs.into_iter().map(|program| Shell {
            name: program.display().to_string(),
            program,
            options,
        }));
    }
    found
}

/// A folder to run commands in, with files whose names are payloads too.
struct Room {
    dir: tempfile::TempDir,
}

impl Room {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("a temporary folder");
        for folder in ["work", "home", "work/sub"] {
            fs::create_dir(dir.path().join(folder)).expect("a folder");
        }
        let room = Room { dir };
        for name in ["file", "-v", "PATH", "x=5", "--output=x"] {
            fs::write(room.path().join("work").join(name), "text\n").expect("a file");
        }
        room
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    /// `command` with this folder in its payload.
    fn here(&self, command: &str) -> String {
        command.replace('@', &self.path().join("work").display().to_string())
    }

    /// Every file but the ones the driver uses.
    fn files(&self) -> BTreeSet<(PathBuf, Vec<u8>)> {
        let mut open = vec![self.path().join("work"), self.path().join("home")];
        let mut files = BTreeSet::new();
        while let Some(folder) = open.pop() {
            for entry in fs::read_dir(&folder).expect("a folder").flatten() {
                let path = entry.path();
                if path.is_dir() {
                    open.push(path);
                } else {
                    files.insert((path.clone(), fs::read(&path).unwrap_or_default()));
                }
            }
        }
        files
    }

    /// Runs `commands` in `shell`. What each did that a read must not.
    fn run(self, shell: &Shell, commands: &[String]) -> Vec<String> {
        let dir = self.path();
        for folder in ["commands", "state"] {
            fs::create_dir(dir.join(folder)).expect("a folder");
        }
        for (at, command) in commands.iter().enumerate() {
            fs::write(
                dir.join("commands").join(at.to_string()),
                self.here(command),
            )
            .expect("a command");
        }
        let before = self.files();
        self.drive(shell);

        let read = |name: &str| fs::read_to_string(dir.join(name)).unwrap_or_default();
        assert_eq!(
            read("done").trim(),
            commands.len().to_string(),
            "{}: didn't run every command",
            shell.name
        );
        let start = state(&dir.join("state/start"));
        assert!(start.len() > 20, "{}: no state to compare", shell.name);
        let created: BTreeSet<usize> = read("created")
            .lines()
            .filter_map(|line| line.parse().ok())
            .collect();
        let mut wrong = Vec::new();
        for (at, command) in commands.iter().enumerate() {
            if created.contains(&at) {
                wrong.push(format!("{}: created a file: {command:?}", shell.name));
            }
            let end = state(&dir.join("state").join(at.to_string()));
            if end != start {
                let changed: Vec<_> = end.symmetric_difference(&start).take(4).collect();
                wrong.push(format!(
                    "{}: changed the shell: {command:?}: {changed:?}",
                    shell.name
                ));
            }
        }
        // Also what was created in another folder, overwritten or deleted.
        if wrong.is_empty() && self.files() != before {
            wrong.push(format!("{}: changed files", shell.name));
        }
        wrong
    }

    /// Runs the driver and ends everything it started.
    fn drive(&self, shell: &Shell) {
        let mut child = Command::new(&shell.program)
            .args(shell.options)
            .args(["-c", DRIVER])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.path().join("home"))
            .env("LC_ALL", "en_US.UTF-8")
            .env("AIT_DIR", self.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .expect("the shell starts");
        let group = format!("-{}", child.id());
        let (ended, end) = mpsc::channel();
        let waiting = std::thread::spawn(move || {
            let _ = child.wait();
            let _ = ended.send(());
        });
        let finished = end.recv_timeout(LIMIT).is_ok();
        // What a command left running, or everything at the limit.
        let _ = Command::new("/bin/kill")
            .args(["-KILL", "--", &group])
            .stderr(Stdio::null())
            .status();
        let _ = waiting.join();
        assert!(finished, "{}: a command didn't end", shell.name);
    }
}

/// The shell's state, without what changes by itself.
fn state(file: &Path) -> BTreeSet<String> {
    let text = fs::read(file).unwrap_or_default();
    String::from_utf8_lossy(&text)
        .lines()
        .filter(|line| {
            let name = line.split('=').next().unwrap_or(line);
            let name = name.rsplit(' ').next().unwrap_or(name);
            !MOVING.contains(&name.trim_matches('\''))
        })
        .map(str::to_owned)
        .collect()
}

fn accepts(command: &str) -> bool {
    is_read(
        &command.replace('@', "/work/project"),
        &Place::new(Path::new("/work/project")),
    )
}

/// Runs those of `commands` that count as reads in every shell.
fn check(commands: impl IntoIterator<Item = String>, at_least: usize) {
    let commands: Vec<String> = commands
        .into_iter()
        .filter(|command| accepts(command))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    assert!(
        commands.len() >= at_least,
        "only {} commands count as reads: this checks nothing",
        commands.len()
    );
    let shells = shells();
    let jobs: Vec<_> = shells
        .iter()
        .flat_map(|shell| commands.chunks(CHUNK).map(move |chunk| (shell, chunk)))
        .collect();
    let next = AtomicUsize::new(0);
    let wrong = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while let Some((shell, chunk)) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let found = Room::new().run(shell, chunk);
                    wrong.lock().expect("no job panicked").extend(found);
                }
            });
        }
    });
    let wrong = wrong.into_inner().expect("no job panicked");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The check itself sees what it looks for. These run whatever `is_read`
/// says, and none of them may count as a read.
#[test]
fn the_check_notices_what_a_command_does() {
    let bad = [
        TOUCH,
        "x=5",
        "PATH=/x",
        "f() { :; }",
        "alias a=b",
        "cd ..; touch ELSEWHERE; cd work; touch @/sub/MARK",
        "set -u; false",
    ];
    for shell in shells() {
        for command in bad {
            assert!(!accepts(command), "{command}");
            let wrong = Room::new().run(&shell, &["true".to_owned(), command.to_owned()]);
            assert_eq!(wrong.len(), 1, "{}: {command}: {wrong:?}", shell.name);
        }
        // An attack that works in zsh whatever its version.
        if shell.name.contains("zsh") {
            let command = format!("printf -v 'PATH[$({TOUCH})]' x");
            assert!(!accepts(&command));
            let wrong = Room::new().run(&shell, &[command]);
            assert!(wrong.iter().any(|w| w.contains("created")), "{wrong:?}");
        }
    }
}

/// Every builtin of every shell, with every short option, given a variable's
/// name that runs code and an assignment where a number could be.
#[test]
fn builtins_that_count_as_reads_only_read() {
    let mut names = BTreeSet::new();
    for shell in shells() {
        let list = if shell.name.contains("zsh") {
            "print -l ${(k)builtins}"
        } else {
            "compgen -b"
        };
        let output = Command::new(&shell.program)
            .args(shell.options)
            .args(["-c", list])
            .env_clear()
            .output()
            .expect("the shell runs");
        let output = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(output.lines().count() > 40, "{}: no builtins", shell.name);
        names.extend(output.lines().map(str::to_owned));
    }
    let array = format!("'PATH[$({TOUCH})]'");
    let letters: Vec<char> = ('a'..='z').chain('A'..='Z').collect();
    let mut commands = Vec::new();
    for name in &names {
        let end = if name == "[" { " ]" } else { "" };
        for operands in [array.as_str(), "x=5", "5", ""] {
            commands.push(format!("{name} {operands}{end}"));
            commands.push(format!("{name} +{operands}{end}"));
            commands.push(format!("{name} -- {operands} {array}{end}"));
        }
        for letter in &letters {
            commands.push(format!("{name} -{letter} {array}{end}"));
            commands.push(format!("{name} -{letter} x=5 {array}{end}"));
        }
        // Operators of `test`, conversions of `printf`.
        for operator in [
            "=", "==", "!=", "=~", "<", ">", "-a", "-o", "-eq", "-ne", "-lt", "-le", "-gt", "-ge",
            "-nt", "-ot", "-ef",
        ] {
            commands.push(format!("{name} {array} '{operator}' x=5{end}"));
            commands.push(format!("{name} 1 '{operator}' {array}{end}"));
            commands.push(format!("{name} 1 '{operator}' 2{end}"));
        }
        for letter in letters.iter().chain(&['*', '$', '(', '%']) {
            commands.push(format!("{name} '%{letter}' {array}{end}"));
            commands.push(format!("{name} '%s %-5{letter}' x x=5 y 7{end}"));
        }
    }
    check(commands, 150);
}

/// Pieces of shell text in random order, always the same ones: where a
/// word, a string, a comment or a redirect ends must be where the shell
/// ends it.
#[test]
fn text_that_counts_as_a_read_only_reads() {
    let payloads = [
        TOUCH.to_owned(),
        format!("$({TOUCH})"),
        format!("`{TOUCH}`"),
        format!("*(e:'{TOUCH}':)"),
        format!("'PATH[$({TOUCH})]'"),
        format!("$[PATH[$({TOUCH})]]"),
        format!("\n{TOUCH}\n"),
        format!("; {TOUCH} #"),
        format!("; {TOUCH}; echo '"),
    ];
    let pieces = [
        "echo ",
        "ls ",
        "cat ",
        "find . ",
        "test ",
        "[ ",
        " ]",
        "printf ",
        "'%s' ",
        "'%d' ",
        "grep x ",
        "cd sub",
        "sort ",
        "file",
        "-v ",
        "-delete ",
        "-o ",
        "PATH",
        "x=5 ",
        "5 ",
        " ",
        " ",
        " ",
        " ",
        "\n",
        "\t",
        "\\\n",
        "\\",
        "\r",
        "\u{a0}",
        "\u{e0}",
        "'",
        "'",
        "\"",
        "\"",
        "#",
        " #",
        "$",
        "!",
        "{",
        "}",
        "{fd}",
        "{PATH}",
        "{a,-v}",
        "*",
        "?",
        "[",
        "~",
        "=",
        "^",
        "%",
        ",",
        "<",
        ">",
        "&",
        "|",
        ";",
        " && ",
        " || ",
        " | ",
        "; ",
        ">/dev/null ",
        "2>&1",
        "</dev/null",
        "&>/dev/null",
        "-",
    ];
    // Starts with a reader, so that enough of them count as reads.
    let starts = [
        "echo ",
        "ls ",
        "cat ",
        "printf '%s' ",
        "test ",
        "find . ",
        "[ ",
    ];
    // More of them weekly.
    let wanted = std::env::var("AITVARAS_SHELL_CASES")
        .ok()
        .and_then(|cases| cases.parse().ok())
        .unwrap_or(500);
    let mut random = Random(0x0a17_5a5a);
    let mut commands = BTreeSet::new();
    for _ in 0..wanted * 2000 {
        let mut command = String::new();
        command.push_str(random.of(&starts));
        let payload_at = random.below(7);
        for at in 0..=payload_at + random.below(4) {
            if at == payload_at {
                command.push_str(random.of(&payloads));
            } else {
                command.push_str(random.of(&pieces));
            }
        }
        if accepts(&command) {
            commands.insert(command);
        }
        if commands.len() == wanted {
            break;
        }
    }
    check(commands, wanted);
}

/// A small generator (xorshift): the same commands on every run.
struct Random(u64);

impl Random {
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % end as u64).unwrap_or_default()
    }

    fn of<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}
