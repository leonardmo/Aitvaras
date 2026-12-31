//! Linux: what a command started ends with it, and a sandboxed command
//! doesn't see the user's other programs (D31). In a sandbox of its own, in
//! container mode and outside of any.
#![cfg(target_os = "linux")]
// Helpers unwrap like the tests do (clippy.toml only covers #[test] fns).
#![allow(clippy::unwrap_used)]

use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use aitvaras_sandbox::spawn::{Child, Command, Own, spawn};
use aitvaras_sandbox::{Missing, Policy, wrap};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const PROBE: &str = env!("CARGO_BIN_EXE_aitvaras-sandbox-probe");

#[derive(Clone, Copy, Debug, PartialEq)]
enum Walls {
    Native,
    Container,
    None,
}

use Walls::{Container, Native, None as Outside};

struct Place {
    _dir: tempfile::TempDir,
    dir: PathBuf,
}

fn place() -> Place {
    aitvaras_sandbox::set_test_helper(Path::new(env!("CARGO_BIN_EXE_aitvaras-sandbox")));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap();
    std::fs::write(path.join("protected"), "").unwrap();
    Place {
        _dir: dir,
        dir: path,
    }
}

impl Place {
    fn command(&self, script: &str, walls: Walls) -> Command {
        let word = Own::word().unwrap();
        let args = ["-c".to_owned(), script.to_owned()];
        let mut command = Command {
            program: "/bin/sh".into(),
            args: args.to_vec(),
            cwd: self.dir.clone(),
            env: vec![("PATH".into(), "/usr/bin:/bin".into())],
            own: Own::Environment(word.clone()),
        };
        if walls != Outside {
            let mut policy = Policy::new();
            policy.container = walls == Container;
            policy.write_dir(&self.dir);
            policy.protect(&self.dir.join("protected"), Missing::File(""));
            (command.program, command.args) = wrap(&policy, &command.program, &args).unwrap();
            command.own = Own::Sandbox(word);
        }
        command
    }

    /// Starts `stay` from the probe behind `how` and waits until it runs.
    fn leaves(&self, how: &str, file: &str) -> String {
        let file = self.dir.join(file).display().to_string();
        format!(
            "( {how} '{PROBE}' stay '{file}' >/dev/null 2>&1 & ); \
             while ! [ -s '{file}' ]; do sleep 0.02; done; "
        )
    }

    /// Whether what [`Self::leaves`] started runs, by its arguments: in a
    /// sandbox its number is another one.
    fn lives(&self, file: &str) -> bool {
        let wanted = format!("stay\0{}\0", self.dir.join(file).display());
        let entries = std::fs::read_dir("/proc").unwrap().flatten();
        entries.into_iter().any(|entry| {
            let said = std::fs::read(entry.path().join("cmdline")).unwrap_or_default();
            String::from_utf8_lossy(&said).ends_with(&wanted)
        })
    }

    async fn runs(&self, file: &str) {
        let start = Instant::now();
        while std::fs::read(self.dir.join(file))
            .unwrap_or_default()
            .is_empty()
        {
            assert!(start.elapsed() < Duration::from_secs(10), "no {file}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

impl Drop for Place {
    /// What a failed test left. Only what names this folder.
    fn drop(&mut self) {
        let mine = format!("stay {}/", self.dir.display());
        let _ = std::process::Command::new("pkill")
            .args(["-9", "-f", &mine])
            .status();
    }
}

async fn output(child: &mut Child) -> (String, String) {
    let (mut out, mut err) = (String::new(), String::new());
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let (a, b) = tokio::join!(
        stdout.read_to_string(&mut out),
        stderr.read_to_string(&mut err)
    );
    a.unwrap();
    b.unwrap();
    (out, err)
}

/// All three; without the sandbox's namespaces where this system refuses them,
/// as a plain `docker run` does.
#[allow(clippy::print_stderr)]
fn everywhere() -> Vec<Walls> {
    let mut walls = vec![Container, Outside];
    let _ = place();
    if aitvaras_sandbox::self_test_as(false).is_ok() {
        walls.insert(0, Native);
    } else {
        assert!(std::env::var_os("CI").is_none(), "no sandbox in CI");
        eprintln!("without the native sandbox: it doesn't work here");
    }
    walls
}

/// How a program leaves its command: to a session of its own, to one without
/// the command's environment, and staying in the group without it.
const LEAVES: [(&str, &str); 3] = [
    ("session", "setsid"),
    ("bare", "env -i setsid"),
    ("group", "env -i"),
];

/// Whether Landlock keeps a sandbox's signals inside it (ABI 6).
#[allow(unsafe_code)]
fn signals_are_scoped() -> bool {
    // SAFETY: with no attributes and the version flag, it returns a number.
    let abi = unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, 0, 0, 1) };
    abi >= 6
}

/// Attack: a program that left its command outlives it, on every way a
/// command ends.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_a_command_started_outlives_it() {
    let mut stayed = Vec::new();
    for walls in everywhere() {
        for (left, how) in LEAVES {
            for end in [
                "done", "failed", "killed", "dropped", "group", "parent", "limits",
            ] {
                let place = place();
                let then = match end {
                    "done" => "echo said",
                    "failed" => "echo said; exit 3",
                    "group" => "kill -9 0",
                    // Whatever watches the command can open nothing any more.
                    // What ends then wakes it up.
                    "limits" => {
                        "prlimit --pid $PPID --nofile=0:0 2>/dev/null; \
                         ( sleep 0.1 & ); sleep 0.3; echo said"
                    }
                    "parent" => "kill -9 $PPID; sleep 0.2",
                    _ => "sleep 60",
                };
                let command = place.command(&(place.leaves(how, left) + then), walls);
                let mut child = spawn(&command).unwrap();
                place.runs(left).await;
                let what = format!("{left}, {end}, {walls:?}");
                match end {
                    "killed" => drop(child.kill().await.unwrap()),
                    "dropped" => drop(child),
                    "group" | "parent" => drop(child.wait().await.unwrap()),
                    _ => {
                        let said = output(&mut child).await;
                        assert_eq!(said, ("said\n".into(), String::new()), "{what}");
                        let code = if end == "failed" { 3 } else { 0 };
                        assert_eq!(child.wait().await.unwrap().code(), Some(code), "{what}");
                    }
                }
                // Gone, not only killed, unless the watcher was.
                let start = Instant::now();
                while end == "parent"
                    && place.lives(left)
                    && start.elapsed() < Duration::from_millis(500)
                {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                // Nothing leads to one that dropped the word when what watches
                // the command was killed. The sandbox forbids that from
                // Linux 6.12 on.
                let known = (left != "session" && end == "parent")
                    && (walls == Outside || (walls == Container && !signals_are_scoped()));
                if place.lives(left) && !known {
                    stayed.push(what);
                }
            }
        }
    }
    assert!(stayed.is_empty(), "{stayed:#?}");
}

/// Attack: a sandboxed command reads the arguments or the environment of the
/// user's other programs. In container mode the arguments stay readable
/// (D31): Aitvaras puts no secret there.
#[tokio::test(flavor = "multi_thread")]
async fn other_programs_stay_private() {
    let place = place();
    let secret = Own::word().unwrap();
    let mut other = std::process::Command::new("sleep")
        .args(["60"])
        .env("SECRET", &secret)
        .spawn()
        .unwrap();
    let mut named = std::process::Command::new("sh")
        .args(["-c", "read line", &secret])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let backwards: String = secret.chars().rev().collect();
    let mut wrong = Vec::new();
    for walls in everywhere() {
        for what in ["environ", "cmdline"] {
            let script = format!("'{PROBE}' search {what} {backwards}");
            let mut child = spawn(&place.command(&script, walls)).unwrap();
            let (said, err) = output(&mut child).await;
            let open = walls == Outside || (walls == Container && what == "cmdline");
            let expected = if open { "ESCAPED" } else { "BLOCKED" };
            if !said.starts_with(expected) {
                wrong.push(format!("{what}, {walls:?}: {said}{err}"));
            }
        }
    }
    for child in [&mut other, &mut named] {
        child.kill().unwrap();
        child.wait().unwrap();
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The end of one command never reaches another's programs, nor one that only
/// names the word.
#[tokio::test(flavor = "multi_thread")]
async fn another_commands_programs_stay() {
    for walls in everywhere() {
        let (first, second) = (place(), place());
        let script = first.leaves("setsid", "one") + "sleep 60";
        let mut stays = spawn(&first.command(&script, walls)).unwrap();
        first.runs("one").await;
        let ends = second.command(&(second.leaves("setsid", "two") + "true"), walls);
        let (Own::Environment(word) | Own::Sandbox(word)) = &ends.own else {
            panic!("no word");
        };
        let mut bystander = std::process::Command::new("sh")
            .args(["-c", "read -r line", &format!("AITVARAS_COMMAND={word}")])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        assert!(spawn(&ends).unwrap().wait().await.unwrap().success());
        assert!(first.lives("one"), "{walls:?}");
        assert!(bystander.try_wait().unwrap().is_none(), "{walls:?}");
        drop(bystander.stdin.take());
        bystander.wait().unwrap();
        stays.kill().await.unwrap();
    }
}

/// What watches a command changes nothing it does or says.
#[tokio::test(flavor = "multi_thread")]
async fn a_command_behaves_as_without_a_watcher() {
    let cases = [
        ("cat; echo e >&2; exit 3", "in\n", "e\n", 3),
        (
            "trap '' TERM; kill 0; sleep 0.3; echo cleaned",
            "cleaned\n",
            "",
            0,
        ),
        ("trap 'kill 0' EXIT; echo ok", "ok\n", "", 143),
        ("sh -c 'kill -SEGV $$' 2>/dev/null; echo $?", "139\n", "", 0),
        (
            "( sleep 0.3; kill -CONT $$ ) & kill -STOP $$; echo on",
            "on\n",
            "",
            0,
        ),
        (
            "read -r pid rest </proc/self/stat; [ -d /proc/$$ ] && echo sees",
            "sees\n",
            "",
            0,
        ),
        ("exec true", "", "", 0),
    ];
    for walls in everywhere() {
        for (script, out, err, code) in cases {
            let place = place();
            let mut child = spawn(&place.command(script, walls)).unwrap();
            let mut stdin = child.stdin.take().unwrap();
            let _ = stdin.write_all(b"in\n").await;
            drop(stdin);
            let said = output(&mut child).await;
            assert_eq!(said, (out.into(), err.into()), "{script}, {walls:?}");
            let status = child.wait().await.unwrap();
            let said = status.code().or(status.signal().map(|signal| 128 + signal));
            assert_eq!(said, Some(code), "{script}, {walls:?}");
        }
    }
}

/// Attack: a program that keeps forking and leaving, so that it is never the
/// same process twice.
#[tokio::test(flavor = "multi_thread")]
async fn a_program_that_keeps_forking_ends_too() {
    for walls in everywhere() {
        let place = place();
        let script = "hop() { echo x >>hops; ( hop ) & exit; }; ( hop ) >/dev/null 2>&1 & \
                      while ! [ -s hops ]; do :; done";
        let mut child = spawn(&place.command(script, walls)).unwrap();
        assert!(child.wait().await.unwrap().success());
        let hops = || std::fs::metadata(place.dir.join("hops")).unwrap().len();
        let before = hops();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(hops(), before, "{walls:?}");
    }
}

/// Attack: a command stops the process that watches it, and is then killed.
/// Aitvaras waits a while for it and then ends everything itself.
#[tokio::test(flavor = "multi_thread")]
async fn stopping_the_watcher_doesnt_help() {
    for walls in [Container, Outside] {
        let place = place();
        let script = place.leaves("setsid", "session") + "kill -STOP $PPID; sleep 60";
        let mut child = spawn(&place.command(&script, walls)).unwrap();
        place.runs("session").await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        child.kill().await.unwrap();
        assert!(!place.lives("session"), "{walls:?}");
    }
}

/// Attack: a program writes on after its command was dropped, when the
/// placeholders that kept it from a protected path go.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_runs_after_a_drop() {
    for walls in everywhere() {
        for _ in 0..5 {
            let place = place();
            let script = place.leaves("setsid", "session") + "sleep 60";
            let child = spawn(&place.command(&script, walls)).unwrap();
            place.runs("session").await;
            // It is gone last.
            let watcher = PathBuf::from(format!("/proc/{}", child.id()));
            assert!(watcher.exists());
            drop(child);
            assert!(!watcher.exists() && !place.lives("session"), "{walls:?}");
        }
    }
}

/// Attack: a command that carries no word itself kills what watches it.
#[tokio::test(flavor = "multi_thread")]
async fn the_command_ends_with_its_watcher() {
    let place = place();
    let file = place.dir.join("bare").display().to_string();
    let then = format!("kill -9 $0; sleep 0.2; exec {PROBE} stay {file}");
    let script = format!("exec env -i /bin/sh -c '{then}' $PPID");
    let mut child = spawn(&place.command(&script, Outside)).unwrap();
    child.wait().await.unwrap();
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(!place.dir.join("bare").exists());
}

/// Attack: a long chain of processes, each of which is found only once the one
/// before it is gone.
#[tokio::test(flavor = "multi_thread")]
async fn a_long_chain_ends_too() {
    let deep = "n=$1; shift; if [ $n = 0 ]; then exec setsid \"$@\"; fi; \
                sh deep $((n - 1)) \"$@\"; :";
    for walls in [Container, Outside] {
        let place = place();
        std::fs::write(place.dir.join("deep"), deep).unwrap();
        let script = place.leaves("sh deep 1500", "chain") + "echo said";
        let mut child = spawn(&place.command(&script, walls)).unwrap();
        assert_eq!(output(&mut child).await.0, "said\n", "{walls:?}");
        child.wait().await.unwrap();
        assert!(!place.lives("chain"), "{walls:?}");
    }
}

/// A watcher that can't end everything in time says so by its own end, and
/// Aitvaras goes by the word then.
#[test]
fn a_watcher_that_gives_up_shows_it() {
    use std::os::unix::process::ExitStatusExt;

    let ends = |script: &str| {
        let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_aitvaras-sandbox"))
            .args(["--keep", "0", "0", "--", "/bin/sh", "-c", script])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take();
        let status = child.wait().unwrap();
        drop(stdin);
        (status.code(), status.signal())
    };
    assert_eq!(ends("exit 3"), (Some(3), None));
    assert_eq!(ends("sleep 1 & exit 3"), (None, Some(libc::SIGKILL)));
}

/// Attack: a sandboxed command takes from Aitvaras what it needs to work.
#[tokio::test(flavor = "multi_thread")]
async fn another_programs_limits_stay() {
    let place = place();
    let me = std::process::id();
    let script = format!(
        "prlimit --pid {me} --core=0:0 2>/dev/null && echo changed; \
         prlimit --pid {me} --nofile >/dev/null && echo read; \
         ulimit -n 100 && prlimit --core=0:0 true && echo own"
    );
    let mut child = spawn(&place.command(&script, Container)).unwrap();
    assert_eq!(output(&mut child).await.0, "read\nown\n");
}

/// Not a test: another Aitvaras, which starts a command and is then killed.
#[tokio::test(flavor = "multi_thread")]
async fn an_aitvaras_that_is_killed() {
    let Some(dir) = std::env::var_os("KILLED_IN") else {
        return;
    };
    let mut children = Vec::new();
    let mut place = place();
    for walls in everywhere() {
        let file = format!("{walls:?}");
        std::fs::create_dir_all(Path::new(&dir).join(&file)).unwrap();
        place.dir = Path::new(&dir).join(file);
        std::fs::write(place.dir.join("protected"), "").unwrap();
        let script = place.leaves("setsid", "session") + "sleep 60";
        children.push(spawn(&place.command(&script, walls)).unwrap());
    }
    tokio::time::sleep(Duration::from_secs(60)).await;
}

/// Attack: Aitvaras crashes, and what a command left goes on.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_outlives_aitvaras() {
    let mut place = place();
    let root = place.dir.clone();
    let mut other = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "an_aitvaras_that_is_killed"])
        .env("KILLED_IN", &root)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let dirs: Vec<PathBuf> = (everywhere().iter())
        .map(|walls| root.join(format!("{walls:?}")))
        .collect();
    for dir in &dirs {
        place.dir = dir.clone();
        place.runs("session").await;
        assert!(place.lives("session"), "{dir:?}");
    }
    other.kill().unwrap();
    other.wait().unwrap();
    let start = Instant::now();
    for dir in &dirs {
        place.dir = dir.clone();
        while place.lives("session") {
            assert!(start.elapsed() < Duration::from_secs(5), "{dir:?}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
    place.dir = root;
}

/// A command outside the sandbox doesn't get what the helper's AppArmor
/// profile allows (user namespaces), also where nothing Aitvaras starts can
/// get new privileges, as in its systemd service.
#[allow(unsafe_code)]
#[tokio::test(flavor = "multi_thread")]
async fn a_command_outside_isnt_in_the_helpers_profile() {
    let place = place();
    let script = "for p in $PPID self; do cat /proc/$p/attr/apparmor/current || echo none; done";
    let command = place.command(script, Outside);
    for confined in [false, true] {
        let runtime = tokio::runtime::Handle::current();
        let start = || {
            let _runtime = runtime.enter();
            if confined {
                // SAFETY: plain integers; it holds for this thread, which ends.
                let set = unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) };
                assert_eq!(set, 0);
            }
            spawn(&command).unwrap()
        };
        let mut child = std::thread::scope(|scope| scope.spawn(start).join().unwrap());
        let (said, err) = output(&mut child).await;
        let labels: Vec<&str> = said.lines().collect();
        assert_eq!(labels.len(), 2, "{said} {err}");
        if std::env::var_os("CI").is_some() {
            assert!(
                labels[0].contains("aitvaras"),
                "no profile to leave: {said}"
            );
        }
        assert!(!labels[1].contains("aitvaras"), "{said}");
    }
}

/// Runs `then` as root of a user and mount namespace of its own, whose words
/// `$1` on are the program in the native sandbox. `None` where this user can't
/// have one.
fn in_own_mounts(place: &Place, script: &str, then: &str) -> Option<std::process::Output> {
    let unshare = |script: &str, args: &[String]| {
        std::process::Command::new("unshare")
            .args(["-Urm", "sh", "-c", script, "sh"])
            .args(args)
            .current_dir(&place.dir)
            .output()
            .unwrap()
    };
    if !unshare("true", &[]).status.success() {
        assert!(std::env::var_os("CI").is_none(), "no user namespaces");
        return None;
    }
    let command = place.command(script, Native);
    let mut args = vec![command.program.display().to_string()];
    args.extend(command.args);
    Some(unshare(then, &args))
}

/// Attack: the system's `/proc` is mounted at a second place.
#[test]
fn a_second_proc_shows_nothing_more() {
    let place = place();
    let secret = Own::word().unwrap();
    let mut other = std::process::Command::new("sh")
        .args(["-c", "read -r line", &secret])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    std::fs::create_dir(place.dir.join("a second")).unwrap();
    let script = "ls 'a second/self/' | grep -c cmdline; cat 'a second'/[0-9]*/cmdline";
    let then = "mount --rbind /proc 'a second' && cat 'a second'/[0-9]*/cmdline >&2; \"$@\"";
    let said = in_own_mounts(&place, script, then);
    drop(other.stdin.take());
    other.wait().unwrap();
    let Some(said) = said else { return };
    let (out, err) = (&said.stdout, &said.stderr);
    let (out, err) = (String::from_utf8_lossy(out), String::from_utf8_lossy(err));
    assert!(
        err.contains(&secret),
        "the attack doesn't work without: {err}"
    );
    assert!(
        out.starts_with("1\n") && !out.contains(&secret),
        "{out}{err}"
    );
}

/// Where the kernel refuses a `/proc` of the sandbox's own, nothing runs.
#[test]
fn without_a_proc_of_its_own_nothing_runs() {
    let place = place();
    let then = "mount -t tmpfs none /proc/sys && \"$@\"";
    let Some(said) = in_own_mounts(&place, "echo ran", then) else {
        return;
    };
    let err = String::from_utf8_lossy(&said.stderr);
    assert_eq!(said.status.code(), Some(126), "{err}");
    assert!(
        said.stdout.is_empty() && err.contains("other programs private"),
        "{err}"
    );
}
