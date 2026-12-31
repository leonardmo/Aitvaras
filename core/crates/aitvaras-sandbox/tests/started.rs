//! macOS: what Aitvaras starts can't see other programs, ends with what it
//! belongs to, and never acts under Aitvaras's privacy grants.
#![cfg(target_os = "macos")]
// Helpers unwrap like the tests do (clippy.toml only covers #[test] fns).
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use aitvaras_sandbox::disclaim::{Environment, disclaim};
use aitvaras_sandbox::spawn::{Child, Command, Own, spawn};
use aitvaras_sandbox::{Policy, wrap};
use tokio::io::AsyncReadExt;

const PROBE: &str = env!("CARGO_BIN_EXE_aitvaras-sandbox-probe");

struct Place {
    _dir: tempfile::TempDir,
    dir: PathBuf,
}

fn place() -> Place {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap();
    Place {
        _dir: dir,
        dir: path,
    }
}

impl Place {
    /// `script`, in a sandbox that may write here or outside of any.
    fn command(&self, script: &str, sandboxed: bool) -> Command {
        let word = Own::word().unwrap();
        let args = ["-c".to_owned(), script.to_owned()];
        let mut command = Command {
            program: "/bin/sh".into(),
            args: args.to_vec(),
            cwd: self.dir.clone(),
            env: vec![("PATH".into(), "/usr/bin:/bin".into())],
            own: Own::Environment(word.clone()),
        };
        if sandboxed {
            let mut policy = Policy::new();
            policy.write_dir(&self.dir);
            policy.mark = Some(word.clone());
            (command.program, command.args) = wrap(&policy, &command.program, &args).unwrap();
            command.own = Own::Sandbox(word);
        }
        command
    }

    /// The process that wrote its number into `file`, once it did.
    async fn number(&self, file: &str) -> i32 {
        let start = Instant::now();
        loop {
            let said = std::fs::read_to_string(self.dir.join(file)).unwrap_or_default();
            if let Ok(pid) = said.trim().parse() {
                return pid;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "no {file}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

fn lives(pid: i32) -> bool {
    let args = ["-o", "stat=", "-p", &pid.to_string()];
    let state = std::process::Command::new("/bin/ps").args(args).output();
    let state = String::from_utf8(state.unwrap().stdout).unwrap();
    // One that was killed is listed for a moment longer, as exiting.
    !state.trim().is_empty() && !state.contains(['E', 'Z'])
}

async fn output(child: &mut Child) -> String {
    let mut out = String::new();
    let mut stdout = child.stdout.take().unwrap();
    stdout.read_to_string(&mut out).await.unwrap();
    out
}

/// Leaves one of each behind: a program that isn't Apple's, in a group of
/// its own, and one of Apple's in a session of its own.
fn leaves() -> String {
    format!(
        "'{PROBE}' leave other; /usr/bin/perl -MPOSIX -e 'fork and exit; POSIX::setsid(); \
         fork and exit; open(my $f, \">\", \"apple\"); print $f $$; close $f; sleep 60' \
         >/dev/null 2>&1; while ! [ -s other ] || ! [ -s apple ]; do sleep 0.05; done; "
    )
}

/// Attack: a program that left its command's group outlives it, on every way
/// a command ends.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_a_command_started_outlives_it() {
    for sandboxed in [true, false] {
        for end in ["done", "failed", "killed", "dropped", "itself"] {
            let place = place();
            let then = match end {
                "done" => "echo said",
                "failed" => "echo said; exit 3",
                "itself" => "kill -9 0",
                _ => "sleep 60",
            };
            let command = place.command(&(leaves() + then), sandboxed);
            let mut child = spawn(&command).unwrap();
            let pids = [place.number("other").await, place.number("apple").await];
            let what = format!("{end}, sandboxed: {sandboxed}");
            match end {
                "killed" => drop(child.kill().await.unwrap()),
                "dropped" => drop(child),
                "itself" => drop(child.wait().await.unwrap()),
                _ => {
                    assert_eq!(output(&mut child).await, "ESCAPED left\nsaid\n", "{what}");
                    let code = if end == "done" { 0 } else { 3 };
                    assert_eq!(child.wait().await.unwrap().code(), Some(code), "{what}");
                }
            }
            for (pid, whose) in pids.into_iter().zip(["other", "apple"]) {
                assert!(!lives(pid), "{whose} after {what}");
            }
        }
    }
}

/// Attack: a program that dropped the command's environment, but stayed in its
/// group, outlives it.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_in_a_commands_group_outlives_it() {
    let leave = [
        // Without the word, and not Apple's.
        format!("/usr/bin/env -i '{PROBE}' stay number >/dev/null 2>&1 &"),
        // With it, but Apple's and started by one that isn't and that is
        // gone: macOS doesn't show its environment.
        format!("'{PROBE}' starts /bin/sh -c 'echo $$ > number; exec sleep 60' >/dev/null 2>&1 &"),
    ];
    for leave in leave {
        for end in ["true", "kill -9 $PPID", "kill -9 0", "sleep 60"] {
            let place = place();
            let script = format!("{leave} while ! [ -s number ]; do sleep 0.05; done; {end}");
            let mut child = spawn(&place.command(&script, false)).unwrap();
            let pid = place.number("number").await;
            if end == "sleep 60" {
                child.kill().await.unwrap();
            } else {
                child.wait().await.unwrap();
            }
            assert!(!lives(pid), "{script}");
        }
    }
}

/// The shell that stays with a command outside the sandbox changes nothing the
/// command does or says.
#[tokio::test(flavor = "multi_thread")]
async fn a_command_outside_behaves_as_without_a_watcher() {
    let place = place();
    for (script, out, err, code) in [
        ("cat; echo e >&2; exit 3", "in\n", "e\n", 3),
        // Signals to its own group, a common way to clean up.
        (
            "trap '' TERM; kill 0; sleep 0.3; echo cleaned",
            "cleaned\n",
            "",
            0,
        ),
        ("trap 'kill 0' EXIT; echo ok", "ok\n", "", 0),
        (
            "trap 'echo asked; exit 4' TERM; kill -- -$$",
            "asked\n",
            "",
            4,
        ),
        ("kill -9 0", "", "", 137),
        ("kill -SEGV $$", "", "", 139),
        (
            "(sleep 0.5; kill -CONT 0) & kill -STOP $$; echo on",
            "on\n",
            "",
            0,
        ),
        ("exec >&- 2>&-; sleep 0.2; exit 5", "", "", 5),
        ("exec /usr/bin/true", "", "", 0),
        ("(echo x >&3) 2>/dev/null || echo closed", "closed\n", "", 0),
    ] {
        let mut command = place.command(script, false);
        // The shell that stays runs nothing the environment names.
        let hidden = place.dir.join("hidden");
        std::fs::write(&hidden, "echo ran > ran\n").unwrap();
        let hidden = hidden.display().to_string();
        command.env.push(("BASH_ENV".into(), hidden));
        let mut child = spawn(&command).unwrap();
        let mut stdin = child.stdin.take().unwrap();
        // One that is over already takes no input.
        let _ = tokio::io::AsyncWriteExt::write_all(&mut stdin, b"in\n").await;
        drop(stdin);
        let mut stderr = child.stderr.take().unwrap();
        let mut said = String::new();
        let (stdout, _) = tokio::join!(output(&mut child), stderr.read_to_string(&mut said));
        assert_eq!((stdout.as_str(), said.as_str()), (out, err), "{script}");
        assert_eq!(child.wait().await.unwrap().code(), Some(code), "{script}");
        assert!(!place.dir.join("ran").exists());
    }
}

/// The end of one command never reaches another's programs, not even with the
/// other's word among its arguments.
#[tokio::test(flavor = "multi_thread")]
async fn another_commands_programs_stay() {
    for sandboxed in [true, false] {
        let (first, second) = (place(), place());
        let mut stays = spawn(&first.command(&(leaves() + "sleep 60"), sandboxed)).unwrap();
        let pids = [first.number("other").await, first.number("apple").await];
        let ends = second.command(&(leaves() + "true"), sandboxed);
        let (Own::Environment(word) | Own::Sandbox(word)) = &ends.own else {
            panic!("no word");
        };
        let named = format!("AITVARAS_COMMAND={word}");
        let mut bystander = std::process::Command::new(PROBE)
            .args(["stay", "/dev/null", &named])
            .spawn()
            .unwrap();
        assert!(spawn(&ends).unwrap().wait().await.unwrap().success());
        for pid in pids {
            assert!(lives(pid), "sandboxed: {sandboxed}");
        }
        assert!(bystander.try_wait().unwrap().is_none());
        bystander.kill().unwrap();
        bystander.wait().unwrap();
        stays.kill().await.unwrap();
    }
}

/// An app the command opened is the user's: macOS gives it the command's
/// environment, and it stays all the same, with what it started.
#[tokio::test(flavor = "multi_thread")]
async fn an_opened_app_stays() {
    let place = place();
    let contents = place.dir.join("Example.app/Contents");
    std::fs::create_dir_all(contents.join("MacOS")).unwrap();
    let id = Own::word().unwrap();
    std::fs::write(
        contents.join("Info.plist"),
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict>\
             <key>CFBundleIdentifier</key><string>invalid.example.a{id}</string>\
             <key>CFBundleExecutable</key><string>example</string>\
             <key>CFBundlePackageType</key><string>APPL</string>\
             <key>LSBackgroundOnly</key><true/></dict></plist>"
        ),
    )
    .unwrap();
    std::fs::copy(PROBE, contents.join("MacOS/example")).unwrap();
    let app = place.dir.join("app");
    let script = format!(
        "/usr/bin/open -g -n ./Example.app --args stay '{0}'; \
         while ! [ -s '{0}' ]; do sleep 0.05; done",
        app.display()
    );
    let mut child = spawn(&place.command(&script, false)).unwrap();
    let pid = place.number("app").await;
    let ended = child.wait().await.unwrap();
    let stayed = lives(pid);
    let _ = std::process::Command::new("/bin/kill")
        .args(["-9", &pid.to_string()])
        .status();
    assert!(ended.success() && stayed);
}

/// Attack: two launches with the very same rules are still two sandboxes.
#[tokio::test(flavor = "multi_thread")]
async fn a_launch_cant_read_another_launch() {
    let place = place();
    let mut policy = Policy::new();
    policy.write_dir(&place.dir);
    let launch = |args: &[&str]| {
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        let (program, args) = wrap(&policy, Path::new(PROBE), &args).unwrap();
        spawn(&Command {
            program,
            args,
            cwd: place.dir.clone(),
            env: vec![("AITVARAS_MCP_TOKEN".into(), "a secret".into())],
            own: Own::Group,
        })
        .unwrap()
    };
    let mut other = launch(&["stay", "number"]);
    let pid = place.number("number").await.to_string();
    for look in ["arguments", "about"] {
        let said = output(&mut launch(&[look, &pid])).await;
        assert!(said.starts_with("BLOCKED"), "{look}: {said}");
        // Without a sandbox it is there to be read, so the test sees it.
        let open = std::process::Command::new(PROBE)
            .args([look, &pid])
            .output();
        let open = String::from_utf8(open.unwrap().stdout).unwrap();
        assert!(open.starts_with("ESCAPED"), "{look}: {open}");
    }
    other.kill().await.unwrap();
}

fn said(mut command: std::process::Command) -> String {
    let out = command.output().unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// Attack: a program Aitvaras starts acts as Aitvaras, microphone included.
#[test]
fn a_disclaimed_command_answers_for_itself() {
    let ours = std::process::Command::new(PROBE);
    let of = |mut command: std::process::Command| {
        command.arg("responsible");
        command
    };
    let inherited = said(of(ours));
    for environment in [Environment::Inherited, Environment::Cleared] {
        let mut command = of(std::process::Command::new(PROBE));
        if environment == Environment::Cleared {
            command.env_clear();
        }
        disclaim(&mut command, environment).unwrap();
        let child = command
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let itself = format!("INFO {}\n", child.id());
        let out = child.wait_with_output();
        assert_eq!(String::from_utf8(out.unwrap().stdout).unwrap(), itself);
        assert_ne!(itself.trim(), inherited);
    }
}

/// It starts as it would have otherwise.
#[test]
fn a_disclaimed_command_keeps_everything_else() {
    let place = place();
    let link = place.dir.join("probe");
    std::os::unix::fs::symlink(PROBE, &link).unwrap();
    let start = |environment, disclaimed: bool| {
        let mut command = std::process::Command::new("probe");
        if environment == Environment::Cleared {
            command.env_clear();
        }
        command
            .args(["started", "GIVEN", "", "a b"])
            .current_dir(&place.dir)
            .env("PATH", format!("/nowhere:{}", place.dir.display()))
            .env("GIVEN", "a = b")
            .env_remove("HOME");
        if disclaimed {
            disclaim(&mut command, environment).unwrap();
        }
        said(command)
    };
    for environment in [Environment::Inherited, Environment::Cleared] {
        let plain = start(environment, false);
        assert_eq!(start(environment, true), plain);
        let folder = place.dir.display();
        assert_eq!(plain, format!("INFO GIVEN||a b in {folder} with a = b"));
    }
    // Inherited is inherited, cleared is cleared.
    let mut home = std::process::Command::new(PROBE);
    home.args(["started", "HOME"]);
    disclaim(&mut home, Environment::Inherited).unwrap();
    assert!(!said(home).ends_with("nothing"));
    let mut none = std::process::Command::new(PROBE);
    none.args(["started", "HOME"]).env_clear();
    disclaim(&mut none, Environment::Cleared).unwrap();
    assert!(said(none).ends_with("nothing"));
}

/// What can't start says why, as before; a script without a `#!` line runs.
#[test]
fn a_disclaimed_command_that_cant_start_says_so() {
    let place = place();
    let missing = &mut std::process::Command::new("no-such-program-anywhere");
    let error = disclaim(missing, Environment::Inherited).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    let mut gone = std::process::Command::new(place.dir.join("gone"));
    disclaim(&mut gone, Environment::Inherited).unwrap();
    let error = gone.spawn().unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    let script = place.dir.join("script");
    std::fs::write(&script, "echo ran \"$1\"\n").unwrap();
    let mut refused = std::process::Command::new(&script);
    disclaim(&mut refused, Environment::Inherited).unwrap();
    let error = refused.spawn().unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(&script, mode).unwrap();
    let mut runs = std::process::Command::new(&script);
    runs.arg("a b");
    disclaim(&mut runs, Environment::Inherited).unwrap();
    assert_eq!(said(runs), "ran a b");
}
