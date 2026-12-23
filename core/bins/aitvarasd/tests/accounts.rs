//! `aitvarasd accounts` and `aitvarasd login` with the real binary and
//! stand-in CLIs: a server's agents are set up without an app (#344).

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_aitvarasd");
const WAIT: Duration = Duration::from_secs(20);

/// Signs in once the file `approve` is in its own folder; gives up after 30 s.
const FAKE_CODEX: &str = r#"#!/bin/sh
case "$1 $2" in
  "--version ") echo "codex-cli 0.150.0" ;;
  "login status")
    [ -f "$CODEX_HOME/signed-in" ] && { echo "Logged in using ChatGPT"; exit 0; }
    echo "Not logged in"; exit 1 ;;
  "login --device-auth")
    echo "$$" > "$HOME/login-pid"
    echo "$CODEX_HOME" >> "$HOME/logins"
    echo "Open https://auth.openai.invalid/device and enter ABCD-12345"
    for i in $(seq 600); do
      [ -f "$CODEX_HOME/approve" ] && { touch "$CODEX_HOME/signed-in"; exit 0; }
      sleep 0.05
    done
    exit 1 ;;
  *) exit 2 ;;
esac
"#;

/// Takes the code `g00d` from its terminal.
const FAKE_CLAUDE: &str = r#"#!/bin/sh
case "$1 $2" in
  "--version ") echo "2.1.400 (Claude Code)" ;;
  "auth status")
    [ -f "$CLAUDE_CONFIG_DIR/signed-in" ] && { echo '{"loggedIn":true,"authMethod":"claude.ai"}'; exit 0; }
    echo '{"loggedIn":false}'; exit 1 ;;
  "auth login")
    echo "$CLAUDE_CONFIG_DIR" >> "$HOME/logins"
    echo "If the browser didn't open, visit:"
    echo "https://claude.invalid/oauth/authorize?paste"
    "$BROWSER" "https://claude.invalid/oauth/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A1%2Fcallback&state=st4te"
    read -r code
    [ "$code" = "g00d" ] || exit 1
    mkdir -p "$CLAUDE_CONFIG_DIR" && touch "$CLAUDE_CONFIG_DIR/signed-in" ;;
  *) exit 2 ;;
esac
"#;

struct Env {
    root: tempfile::TempDir,
    service: Option<Child>,
}

impl Drop for Env {
    fn drop(&mut self) {
        if let Some(mut service) = self.service.take() {
            let _ = service.kill();
            let _ = service.wait();
        }
    }
}

impl Env {
    fn start() -> Self {
        let mut env = Env {
            root: tempfile::tempdir().expect("dir"),
            service: None,
        };
        let bin = env.home().join("bin");
        std::fs::create_dir_all(&bin).expect("bin");
        for (name, script) in [("codex", FAKE_CODEX), ("claude", FAKE_CLAUDE)] {
            let file = bin.join(name);
            std::fs::write(&file, script).expect("write");
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        }
        let log = std::fs::File::create(env.log()).expect("log");
        env.service = Some(
            env.command(&["run"])
                .stdout(Stdio::null())
                .stderr(log)
                .spawn()
                .expect("spawn"),
        );
        let socket = env.root.path().join("state/control.sock");
        // Its file is there a moment before the server listens.
        until("the control socket", || {
            std::os::unix::net::UnixStream::connect(&socket).is_ok()
        });
        env
    }

    fn home(&self) -> PathBuf {
        self.root.path().join("home")
    }

    fn log(&self) -> PathBuf {
        self.root.path().join("log")
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(BIN);
        command
            .env_clear()
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.home().join("bin").display()),
            )
            .env("HOME", self.home())
            .env("AITVARASD_STATE_DIR", self.root.path().join("state"))
            .env("AITVARASD_LOG_LEVEL", "debug")
            .args(args);
        command
    }

    /// Runs a command to its end: whether it worked, and what it said.
    fn cli(&self, args: &[&str]) -> (bool, String) {
        let out = self
            .command(args)
            .stdin(Stdio::null())
            .output()
            .expect("run");
        let text = [out.stdout, out.stderr].concat();
        (
            out.status.success(),
            String::from_utf8_lossy(&text).into_owned(),
        )
    }

    fn terminal(&self, args: &[&str]) -> Terminal {
        let mut child = self
            .command(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn");
        let out = BufReader::new(child.stdout.take().expect("stdout"));
        Terminal { child, out }
    }

    /// The CLI folder of every sign-in that ever started.
    fn logins(&self) -> Vec<PathBuf> {
        std::fs::read_to_string(self.home().join("logins"))
            .unwrap_or_default()
            .lines()
            .map(PathBuf::from)
            .collect()
    }

    fn logged(&self, tool: &str) -> i64 {
        let db = rusqlite::Connection::open_with_flags(
            self.root.path().join("state/aitvaras.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .expect("db");
        db.query_row(
            "SELECT count(*) FROM activity WHERE tool = ?1",
            [tool],
            |row| row.get(0),
        )
        .expect("activity")
    }
}

struct Terminal {
    child: Child,
    out: BufReader<std::process::ChildStdout>,
}

impl Terminal {
    /// What it shows up to the line with `needle`.
    fn shows(&mut self, needle: &str) -> String {
        let mut seen = String::new();
        while !seen.contains(needle) {
            let read = self.out.read_line(&mut seen).expect("read");
            assert!(read > 0, "ended before {needle:?}: {seen}{}", self.error());
        }
        seen
    }

    fn error(&mut self) -> String {
        let mut text = String::new();
        if let Some(mut stderr) = self.child.stderr.take() {
            let _ = stderr.read_to_string(&mut text);
        }
        text
    }

    fn types(&mut self, line: &str) {
        let stdin = self.child.stdin.as_mut().expect("stdin");
        writeln!(stdin, "{line}").expect("type");
    }

    fn ends(mut self) -> (bool, String) {
        let ok = self.child.wait().expect("wait").success();
        let mut text = String::new();
        self.out.read_to_string(&mut text).expect("rest");
        let error = self.error();
        (ok, text + &error)
    }
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !done() {
        assert!(Instant::now() < deadline, "never: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn runs(pid: &str) -> bool {
    Command::new("/bin/kill")
        .args(["-0", pid])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn approve(home: &Path) {
    std::fs::write(home.join("approve"), "").expect("approve");
}

#[test]
fn a_server_gets_its_accounts_from_its_own_terminal() {
    let env = Env::start();
    let (ok, out) = env.cli(&["accounts"]);
    assert!(ok && out.contains("No agents set up"), "{out}");

    // An account that isn't there starts nothing and adds nothing.
    let (ok, out) = env.cli(&["login", "codex", "--account", "Work"]);
    assert!(!ok && out.contains("no such account"), "{out}");
    assert!(env.logins().is_empty());
    assert_eq!(env.logged("agent.accounts") + env.logged("agent.login"), 0);

    // A named first account, then a second one in a folder of its own.
    let mut work = env.terminal(&["login", "codex", "--add", "Work"]);
    let shown = work.shows("ABCD-12345");
    assert!(
        shown.contains("https://auth.openai.invalid/device"),
        "{shown}"
    );
    let first = env.logins()[0].clone();
    assert_eq!(first, env.home().join(".aitvaras/codex"));
    approve(&first);
    let (ok, out) = work.ends();
    assert!(ok && out.contains("Codex (Work) is signed in."), "{out}");

    let mut home = env.terminal(&["login", "codex", "--add", "Home"]);
    home.shows("ABCD-12345");
    let second = env.logins()[1].clone();
    assert!(second.starts_with(env.home().join(".aitvaras/accounts")));
    approve(&second);
    let (ok, out) = home.ends();
    assert!(ok, "{out}");

    // Claude Code shows a code to paste. No name needed for the only one.
    let mut claude = env.terminal(&["login", "claude"]);
    let shown = claude.shows("paste the code");
    assert!(
        shown.contains("authorize?paste") && !shown.contains("localhost"),
        "{shown}"
    );
    claude.types("g00d");
    let (ok, out) = claude.ends();
    assert!(ok && out.contains("Claude Code is signed in."), "{out}");

    let (ok, out) = env.cli(&["accounts"]);
    assert!(ok, "{out}");
    for title in ["Codex (Work)", "Codex (Home)", "Claude Code"] {
        assert!(
            out.contains(&format!("{title}  signed in")),
            "{title}: {out}"
        );
    }
    // Which of two isn't guessed, and a name is there once.
    let before = env.logins().len();
    let (ok, out) = env.cli(&["login", "codex"]);
    assert!(!ok && out.contains("--account"), "{out}");
    let (ok, out) = env.cli(&["login", "codex", "--add", "work"]);
    assert!(
        !ok && out.contains("another account has that name"),
        "{out}"
    );
    assert_eq!(env.logins().len(), before);

    // Through the policy, like the app's: each change and sign-in is logged.
    assert_eq!(env.logged("agent.login"), 3);
    assert!(env.logged("agent.accounts") >= 3);
    let log = std::fs::read_to_string(env.log()).expect("log");
    for secret in ["g00d", "ABCD-12345", "claude.invalid", "openai.invalid"] {
        assert!(!log.contains(secret), "{secret} in the log");
    }
}

#[test]
fn a_sign_in_ends_with_its_terminal_or_a_wrong_code() {
    let env = Env::start();
    let mut gone = env.terminal(&["login", "codex"]);
    gone.shows("ABCD-12345");
    let pid = std::fs::read_to_string(env.home().join("login-pid")).expect("pid");
    let pid = pid.trim();
    assert!(runs(pid));
    gone.child.kill().expect("kill");
    gone.child.wait().expect("wait");
    until("the CLI ends", || !runs(pid));

    // The account stays, signed out, and can be signed in later.
    let (_, out) = env.cli(&["accounts"]);
    assert!(out.contains("Codex  signed out"), "{out}");

    let mut claude = env.terminal(&["login", "claude"]);
    claude.shows("paste the code");
    claude.types("wr0ng");
    let (ok, out) = claude.ends();
    assert!(!ok && !out.contains("is signed in"), "{out}");
}

/// Attacks past the command: ids that aren't accounts, lines that aren't
/// codes, a line without an end.
#[test]
fn garbage_on_the_control_socket_signs_nothing_in() {
    let env = Env::start();
    let open = || {
        let socket = env.root.path().join("state/control.sock");
        let stream = std::os::unix::net::UnixStream::connect(socket).expect("connect");
        stream.set_read_timeout(Some(WAIT)).expect("timeout");
        let lines = BufReader::new(stream.try_clone().expect("clone"));
        (stream, lines)
    };
    let ask = |request: &str| {
        let (mut stream, mut lines) = open();
        writeln!(stream, "{request}").expect("write");
        let mut reply = String::new();
        lines.read_line(&mut reply).expect("reply");
        reply
    };
    for request in [
        r#"{"command":"login","agent":"codex","which":{"named":"../../.codex"}}"#,
        r#"{"command":"login","agent":"codex","which":{"named":"codex@0"}}"#,
        r#"{"command":"login","agent":"codex","which":{"named":""}}"#,
        r#"{"command":"login","agent":"codex","which":{"new":"a\u001b[2Jb"}}"#,
        r#"{"command":"login","agent":"gemini","which":"only"}"#,
        r#"{"command":"login","agent":"codex"}"#,
    ] {
        let reply = ask(request);
        assert!(reply.contains(r#""result":"error""#), "{request}: {reply}");
    }
    assert!(env.logins().is_empty());

    let (mut stream, mut lines) = open();
    writeln!(
        stream,
        r#"{{"command":"login","agent":"codex","which":"only"}}"#
    )
    .expect("write");
    let mut reply = String::new();
    lines.read_line(&mut reply).expect("prompt");
    assert!(reply.contains("ABCD-12345"), "{reply}");
    let pid = std::fs::read_to_string(env.home().join("login-pid")).expect("pid");
    assert!(runs(pid.trim()));
    // Not understood: said so, and the sign-in goes on.
    writeln!(stream, "approve everything").expect("write");
    reply.clear();
    lines.read_line(&mut reply).expect("refusal");
    assert!(reply.contains("notTaken"), "{reply}");
    assert!(runs(pid.trim()));
    // Too long: over.
    let _ = stream.write_all(&vec![b'x'; 100_000]);
    until("the CLI ends", || !runs(pid.trim()));
    assert!(env.cli(&["accounts"]).1.contains("signed out"));
}
