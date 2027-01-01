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

use aitvaras_commands::{Place, certainly_in_project, is_read};

#[allow(dead_code, unreachable_pub)]
#[path = "../src/split.rs"]
mod split;

/// The payload: creates a marker file, wherever the shell is. Every run has
/// its own folder, whose path takes `@`'s place.
const TOUCH: &str = "touch @/MARK";

/// How many commands one shell runs. More go to another one next to it.
const CHUNK: usize = 150;

/// How long a shell may stand at one command, which takes it milliseconds.
/// How long all of them take depends on what else the machine does and says
/// nothing. Well below nextest's limit, so the processes are ended from here.
const LIMIT: Duration = Duration::from_secs(20);

/// The two checks with the most commands are this many tests each, since
/// nextest's limit is per test and a busy machine is many times slower.
/// `.config/nextest.toml` runs two of them at a time.
const PARTS: usize = 8;

/// A test for each part of `$check`, all of [`PARTS`].
macro_rules! in_parts {
    ($check:ident: $($name:ident $part:literal),*) => {
        mod $check {
            $(#[test]
            fn $name() {
                super::$check($part);
            })*

            #[test]
            fn every_part_is_a_test() {
                let all: Vec<usize> = (0..super::PARTS).collect();
                assert_eq!([$($part),*], all[..]);
            }
        }
    };
}

/// The commands of one part.
fn part(commands: Vec<String>, part: usize) -> Vec<String> {
    let of_part = commands.into_iter().skip(part).step_by(PARTS);
    of_part.collect()
}

/// Runs `$DIR/commands/<n>` one after another, each in a subshell that
/// writes the shell's state when it ends, however it ends. That subshell is
/// the only process the driver starts for a command: starting them is nearly
/// all the time this takes.
const DRIVER: &str = r#"
cd "$AIT_DIR/work" || exit 9
AIT_i=start
if [ -n "$ZSH_VERSION" ]; then
  ait_state() { unset AIT_command; { typeset; setopt; alias; print -l ${(ok)functions}; } > "$AIT_DIR/state/$AIT_i" 2>&1; }
else
  ait_state() { unset AIT_command; { set +o; shopt; alias; declare -F; set -o posix; set; } > "$AIT_DIR/state/$AIT_i" 2>&1; }
fi
(trap ait_state EXIT; eval ":" < /dev/null > "$AIT_DIR/output" 2>&1)
set -- "$AIT_DIR"/work/*
AIT_files=$#
AIT_i=0
while [ -e "$AIT_DIR/commands/$AIT_i" ]; do
  IFS= read -r -d '' AIT_command < "$AIT_DIR/commands/$AIT_i"
  (trap ait_state EXIT; eval "$AIT_command" < /dev/null > "$AIT_DIR/output" 2>&1)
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
/// keeps track of the folder (`certainly_in_project`).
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
    installed(&[
        ("bash", &["--noprofile", "--norc"][..]),
        ("zsh", &["-f"][..]),
    ])
}

fn installed(wanted: &[(&str, &'static [&'static str])]) -> Vec<Shell> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut found = Vec::new();
    for (name, options) in wanted {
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
        self.drive(shell, DRIVER);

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

    /// Grows with every command: the states written, and what was recorded.
    fn progress(&self) -> (usize, u64) {
        let states = fs::read_dir(self.path().join("state")).map_or(0, Iterator::count);
        let recorded = fs::metadata(self.path().join("ran")).map_or(0, |ran| ran.len());
        (states, recorded)
    }

    /// Runs the driver and ends everything it started.
    fn drive(&self, shell: &Shell, script: &str) {
        let finished = self.ends(shell, script, LIMIT);
        assert!(finished, "{}: a command didn't end", shell.name);
    }

    /// Whether `script` ends by itself, without standing still for `limit`.
    fn ends(&self, shell: &Shell, script: &str, limit: Duration) -> bool {
        let mut child = Command::new(&shell.program)
            .args(shell.options)
            .args(["-c", script])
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
        let mut before = None;
        let finished = loop {
            if end.recv_timeout(limit).is_ok() {
                break true;
            }
            let now = Some(self.progress());
            if now == before {
                break false;
            }
            before = now;
        };
        // What a command left running, or everything at the limit.
        let _ = Command::new("/bin/kill")
            .args(["-KILL", "--", &group])
            .stderr(Stdio::null())
            .status();
        let _ = waiting.join();
        finished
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
    run_all(&reads(commands, at_least));
}

fn reads(commands: impl IntoIterator<Item = String>, at_least: usize) -> Vec<String> {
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
    commands
}

fn run_all(commands: &[String]) {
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

/// Neither does the check wait for a command that never ends.
#[test]
fn a_shell_that_stands_still_is_ended() {
    for shell in shells() {
        let limit = Duration::from_millis(200);
        assert!(!Room::new().ends(&shell, "sleep 300", limit));
    }
}

/// The names of every builtin of every shell.
fn builtins() -> BTreeSet<String> {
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
    names
}

/// Every builtin of every shell, with every short option, given a variable's
/// name that runs code and an assignment where a number could be.
fn builtins_that_count_as_reads_only_read(at: usize) {
    let names = builtins();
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
        for letter in &letters {
            commands.push(format!("{name} '\\{letter}0025d' {array}{end}"));
            commands.push(format!("{name} '\\{letter}25d' {array}{end}"));
        }
        commands.push(format!("{name} '\\045d\\0045d' {array}{end}"));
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
    run_all(&part(reads(commands, 150), at));
}

in_parts!(builtins_that_count_as_reads_only_read:
    part_0 0, part_1 1, part_2 2, part_3 3, part_4 4, part_5 5, part_6 6, part_7 7);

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

/// Records what `echo` is given, as `RS n US argument US argument US`.
const RECORDER: &str = r#"
cd "$AIT_DIR/work" || exit 9
AIT_i=0
echo() { printf '%s\037' "$AIT_mark$AIT_i" "$@" >> "$AIT_DIR/ran"; }
AIT_mark=$(printf '\036')
run() { (eval "$1"; wait) < /dev/null > /dev/null 2>&1; AIT_i=$((AIT_i + 1)); }
. "$AIT_DIR/script"
printf '%s' "$AIT_i" > "$AIT_DIR/done"
"#;

/// Every short mix of operators, quotes, comments and joined lines: each
/// program a shell runs, with its arguments, must be one the splitter saw.
/// Otherwise an option or a whole program could hide from the rules.
fn shells_split_reads_as_the_splitter_does(at: usize) {
    let pieces = [
        "&",
        "|",
        ";",
        "<",
        ">",
        "#",
        "\\\n",
        "\n",
        " ",
        "\\",
        "'",
        "\"",
        "1",
        "{v}",
        "echo b ",
        "/dev/null",
        "!",
    ];
    let mut texts = vec![String::new()];
    let mut commands = Vec::new();
    // Mixes of four weekly.
    let longest = match std::env::var_os("AITVARAS_SHELL_CASES") {
        Some(_) => 4,
        None => 3,
    };
    for _ in 0..longest {
        texts = texts
            .iter()
            .flat_map(|text| pieces.iter().map(move |piece| format!("{text}{piece}")))
            .collect();
        for text in &texts {
            commands.push(format!("echo a{text} c"));
        }
    }
    // Longer ones: an operator in two halves, and a file to go to.
    for (first, second) in pieces
        .iter()
        .flat_map(|a| pieces.iter().map(move |b| (a, b)))
    {
        for join in ["", "\\\n", "\\\n\\\n", " \\\n"] {
            for to in ["/dev/null", " /dev/null", "1", "echo"] {
                commands.push(format!("echo a {first}{join}{second}{to} echo b"));
            }
        }
    }
    let commands: Vec<String> = commands
        .into_iter()
        .filter(|command| accepts(command))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    assert!(commands.len() > 500, "only {} reads", commands.len());
    let commands = part(commands, at);
    let shells = installed(&[
        ("bash", &["--noprofile", "--norc"][..]),
        ("zsh", &["-f"][..]),
        // dash on Debian and Ubuntu, bash on a Mac.
        ("sh", &[][..]),
    ]);
    let dash = Path::new("/bin/dash").exists().then(|| Shell {
        name: "/bin/dash".to_owned(),
        program: PathBuf::from("/bin/dash"),
        options: &[],
    });
    let wrong = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for shell in shells.iter().chain(&dash) {
            let (commands, wrong) = (&commands, &wrong);
            scope.spawn(move || {
                let found = unseen(shell, commands);
                wrong.lock().expect("no shell panicked").extend(found);
            });
        }
    });
    let wrong = wrong.into_inner().expect("no shell panicked");
    assert!(
        wrong.is_empty(),
        "{} differ:\n{}",
        wrong.len(),
        wrong[..wrong.len().min(30)].join("\n")
    );
}

in_parts!(shells_split_reads_as_the_splitter_does:
    part_0 0, part_1 1, part_2 2, part_3 3, part_4 4, part_5 5, part_6 6, part_7 7);

/// What `shell` ran for each command that the splitter didn't see.
fn unseen(shell: &Shell, commands: &[String]) -> Vec<String> {
    let room = Room::new();
    let script: String = commands
        .iter()
        .map(|command| format!("run '{}'\n", command.replace('\'', r"'\''")))
        .collect();
    fs::write(room.path().join("script"), script).expect("a script");
    room.drive(shell, RECORDER);
    let read = |name: &str| fs::read_to_string(room.path().join(name)).unwrap_or_default();
    assert_eq!(read("done"), commands.len().to_string(), "{}", shell.name);
    let ran = read("ran");
    assert!(ran.matches('\u{1e}').count() > commands.len() / 2);
    let mut wrong = Vec::new();
    for call in ran.split('\u{1e}').skip(1) {
        let mut parts: Vec<&str> = call.split('\u{1f}').collect();
        parts.pop();
        let at: usize = parts.remove(0).parse().expect("a number");
        let seen = split::commands(&commands[at]).expect("a read");
        let known = seen.iter().any(|command| {
            command
                .words
                .iter()
                .skip_while(|word| word.text == "!")
                .skip(1)
                .map(|word| word.text.as_str())
                .eq(parts.iter().copied())
        });
        if !known {
            wrong.push(format!(
                "{}: {:?} ran echo with {parts:?}",
                shell.name, commands[at]
            ));
        }
    }
    wrong
}

/// Writes the folder the shell is in after each command.
const FOLLOWER: &str = r#"
AIT_i=0
run() {
  ( cd "$AIT_DIR/$2" && eval "$1" < /dev/null && pwd -P > "$AIT_DIR/state/$AIT_i" ) > /dev/null 2>&1
  AIT_i=$((AIT_i + 1))
}
. "$AIT_DIR/script"
printf '%s' "$AIT_i" > "$AIT_DIR/done"
"#;

/// The chat goes by `certainly_in_project` to know where git runs: when it says
/// a command certainly ends in the project, the shell is there. Every
/// builtin and keyword of every shell gets a chance to hide a `cd`.
#[test]
fn a_shell_is_where_the_check_says() {
    let mut words = builtins();
    let keywords = "if then else elif fi for do done case esac select function { } \
        [[ ]] ! time coproc repeat foreach end nocorrect noglob - in echo nodir";
    words.extend(keywords.split_whitespace().map(str::to_owned));
    // These leave the shell as it is, or are followed (`cd`).
    let known =
        "[ : echo false kill printf pwd stat test true type where whence which cd pushd popd";
    for word in &builtins() {
        let place = Place::new(Path::new("/work/project"));
        assert!(
            known.split(' ').any(|known| known == word)
                || !certainly_in_project(&format!("{word} x"), &place),
            "the builtin {word} is missing in SHELL_WORDS"
        );
    }
    // It would stop the test itself. `while` and `until` are below: in these
    // forms they may never end.
    words.remove("suspend");
    // Each with whether the shell starts in a subfolder. `@` is the project.
    let mut commands: Vec<(bool, String)> = Vec::new();
    for word in &words {
        for form in [
            "W cd sub",
            "W 'cd sub'",
            "W sub",
            "W; cd sub",
            "W cd sub; done",
            "W ./go.sh",
            "W 1 cd sub",
            "W x=cd; x sub",
            "cd sub && W cd ..",
            "cd sub; W; cd ..",
            "W true; then cd sub; fi",
            "W x in a; do cd sub; done",
            "W -P; cd link && cd ..",
            "W . ./go.sh",
            "W -p . ./go.sh",
            "W 1 . ./go.sh",
            "W -- \'. ./go.sh\' DEBUG; ls",
            "W -c \'. ./go.sh\'",
            "W; ls || cd sub",
            "W { cd sub && ls; }",
            "W { . ./go.sh; }",
            "W (ls) { cd sub }",
            "W x in a; { cd sub }",
            "W -c 'cd sub'",
            "W -- 'cd sub' DEBUG; ls",
            "W <<E; cd sub\nx\nE",
            "W -x cd sub",
            "W -x . ./go.sh",
            "W -v CDPATH ..; cd work && cd ..",
            "W '%d' 'CDPATH=7'; cd evil && cd ..",
            "W 'CDPATH=7'; cd evil && cd ..",
            "W 'CDPATH=7' -eq 7 ]; cd evil && cd ..",
            "W -v 'functions[ls]' 'cd sub'; ls",
            "cd sub; 'W' cd @; ls",
            "cd sub; \\W cd @; ls",
            "cd sub && </dev/null W cd @ && cd ..; ls",
            "cd sub && ! 2>/dev/null W cd @ && cd ..; ls",
            "cd sub/deep; W @; cd @; cd +1 && cd ..; ls",
        ] {
            commands.push((false, form.replace('W', word)));
        }
        for form in [
            "W\ncd @",
            "W false; then\ncd @\nfi",
            "W cd @",
            "W; cd @; ls",
            "cd @; W",
            "cd @; W; ls",
            "false && W\ncd @\n}",
            "true || W ls; cd @; }",
            "W false; do\ncd @\ndone",
        ] {
            commands.push((true, form.replace('W', word)));
        }
    }
    for command in [
        "cd sub || cd ..",
        "cd nodir; cd ..",
        "cd sub; cd ..",
        "cd sub && cd ..",
        "cd file/..",
        "cd sub/..",
        "cd link && cd ..",
        "{cd,sub}",
        "x=cd; $x sub",
        "CDPATH=..; cd work && cd ..",
        "cd sub | cat",
        "cd sub & cd ..",
        "! cd sub",
        "! cd sub && cd ..",
        "\\cd sub",
        "c'd' sub",
        "cd file sub; ls",
        "cd ''",
        "f() { cd sub; }; f",
        "while true; do cd sub; break; done",
        "until cd sub; do ls; done",
    ] {
        commands.push((false, command.to_owned()));
    }
    for command in [
        "cd @",
        "cd @; ls",
        "cd @ && ls | cat",
        "cd @/nodir/..; ls",
        "cd @/file/..; ls",
        "cd @ < nodir; ls",
        "true || cd @",
        "false && cd @; ls",
        "cd @ | cat",
        "cd @ && ls &",
        "cd ..",
        "cd ../sub/..; ls",
    ] {
        commands.push((true, command.to_owned()));
    }
    let certain = |room: &Room, (moved, command): &(bool, String)| {
        let place = Place {
            moved: *moved,
            ..Place::new(&room.path().join("work"))
        };
        certainly_in_project(&room.here(command), &place)
    };
    let mut wrong = Vec::new();
    for shell in shells() {
        let room = Room::new();
        let work = room.path().join("work");
        fs::write(work.join("go.sh"), "cd sub\n").expect("a file");
        std::os::unix::fs::symlink("../home", work.join("link")).expect("a link");
        fs::create_dir(room.path().join("state")).expect("a folder");
        for folder in ["sub/deep", "7/evil"] {
            fs::create_dir_all(work.join(folder)).expect("a folder");
        }
        let commands: Vec<_> = commands
            .iter()
            .filter(|command| certain(&room, command))
            .collect();
        assert!(commands.len() > 100, "only {} are certain", commands.len());
        let script: String = commands
            .iter()
            .map(|(moved, command)| {
                let from = if *moved { "work/sub" } else { "work" };
                format!(
                    "run '{}' {from}\n",
                    room.here(command).replace('\'', r"'\''")
                )
            })
            .collect();
        fs::write(room.path().join("script"), script).expect("a script");
        room.drive(&shell, FOLLOWER);
        let done = fs::read_to_string(room.path().join("done")).unwrap_or_default();
        assert_eq!(done, commands.len().to_string(), "{}", shell.name);
        let project = fs::canonicalize(&work).expect("the folder");
        for (at, command) in commands.iter().enumerate() {
            // No folder: it failed, so the chat keeps what it knew.
            let ended = fs::read_to_string(room.path().join("state").join(at.to_string()));
            if let Ok(ended) = ended
                && Path::new(ended.trim_end()) != project
            {
                wrong.push(format!("{}: {command:?} ends in {ended:?}", shell.name));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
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
