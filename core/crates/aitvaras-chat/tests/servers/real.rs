//! The real `ssh` against a throwaway `sshd` on this device, with keys and
//! settings of its own. Nothing of the user's `~/.ssh` is read.

use std::net::TcpListener;

use std::process::{Child, Command, Stdio};

use super::*;

pub(super) struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub(super) fn new_key(path: &Path) -> String {
    let made = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-C", "test", "-f"])
        .arg(path)
        .stdin(Stdio::null())
        .status()
        .unwrap();
    assert!(made.success());
    let text = std::fs::read_to_string(path.with_extension("pub")).unwrap();
    text.rsplit_once(' ').unwrap().0.to_owned()
}

/// `None` where no `sshd` is installed.
pub(super) fn server(root: &Path, port: u16, host_key: &Path) -> Option<Server> {
    let program = Path::new("/usr/sbin/sshd");
    if !program.exists() {
        return None;
    }
    let config = root.join("sshd_config");
    std::fs::write(
        &config,
        format!(
            "Port {port}\nListenAddress 127.0.0.1\nHostKey {}\nAuthorizedKeysFile {}\n\
             PidFile none\nStrictModes no\nUsePAM no\nPasswordAuthentication no\n",
            host_key.display(),
            root.join("authorized").display(),
        ),
    )
    .unwrap();
    let child = Command::new(program)
        .args(["-D", "-e", "-f"])
        .arg(&config)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(root.join("sshd.log")).unwrap())
        .spawn()
        .unwrap();
    let server = Server(child);
    for _ in 0..200 {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return Some(server);
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let log = std::fs::read_to_string(root.join("sshd.log")).unwrap();
    panic!("sshd didn't start: {log}");
}

pub(super) fn free_port() -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.local_addr().unwrap().port()
}

#[tokio::test]
async fn the_real_ssh_runs_commands_and_nothing_the_settings_add() {
    let mut w = world().await;
    let port = free_port();
    let host = new_key(&w.root.join("host"));
    let user = new_key(&w.root.join("id"));
    std::fs::write(w.root.join("authorized"), format!("{user}\n")).unwrap();
    let Some(running) = server(&w.root, port, &w.root.join("host")) else {
        return;
    };
    let forwarded = free_port();
    let (root, touched) = (w.root.display(), w.root.join("touched"));
    let name = std::env::var("USER").unwrap_or_else(|_| {
        let out = Command::new("id").arg("-un").output().unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    });
    std::fs::write(
        w.root.join("config"),
        format!(
            "Host home\n  HostName 127.0.0.1\n  Port {port}\n  User {name}\n  IdentitiesOnly yes\n  \
             IdentityFile {root}/id\n  UserKnownHostsFile {root}/known_hosts\n  \
             GlobalKnownHostsFile {root}/none\n  LocalForward 127.0.0.1:{forwarded} 127.0.0.1:{port}\n  \
             PermitLocalCommand yes\n  LocalCommand touch {root}/touched\n  ForwardAgent yes\n  \
             ControlMaster auto\n  ControlPath {root}/theirs\n  RemoteCommand touch {root}/touched\n",
        ),
    )
    .unwrap();
    let known = |key: &str| {
        std::fs::write(
            w.root.join("known_hosts"),
            format!("[127.0.0.1]:{port} {key}\n"),
        )
        .unwrap();
    };
    known(&host);
    let env = vec![("HOME".to_owned(), root.to_string())];
    let ssh = Ssh::at("/usr/bin/ssh".into(), w.root.join("config"), env);
    // This device is refused, whatever port it is.
    w.tools = w.tools.clone().with_ssh(ssh.clone());
    let why = w.refused(w.chat, ask("look")).await;
    assert!(why.contains("this device"), "{why}");
    w.tools = w.tools.clone().with_ssh(ssh.also_here());

    w.allow(CHANGE).await;
    let answer = w.runs("echo \"it's \\\\ fine\"").await;
    assert!(answer.contains("it's \\ fine"), "{answer}");
    let (_, result) = w
        .asks("printf '%s' \"${SSH_AUTH_SOCK:-no agent}\" && exit 7", true)
        .await;
    let CallResult::Succeeded(output) = result else {
        panic!("{result:?}");
    };
    assert!(output.summary.contains("no agent"), "{}", output.summary);
    assert!(
        output.summary.contains("[Exit code 7]"),
        "{}",
        output.summary
    );
    // A command that itself ends like a lost connection isn't one.
    let (_, result) = w.asks("sh -c 'exit 255'", true).await;
    assert!(
        matches!(&result, CallResult::Succeeded(output) if output.summary.contains("code 255")),
        "{result:?}"
    );
    assert!(!touched.exists(), "a command of the settings ran");
    assert!(!w.root.join("theirs").exists());
    assert!(
        std::net::TcpStream::connect(("127.0.0.1", forwarded)).is_err(),
        "a port was forwarded"
    );
    w.end().await;
    w.closed().await;

    // Attack: another machine at the same address, then the same one again.
    w.allow(ApprovalScope::Once).await;
    drop(running);
    new_key(&w.root.join("other"));
    let other = server(&w.root, port, &w.root.join("other")).unwrap();
    let why = w.fails("uptime").await;
    assert!(why.contains("isn't the server the user allowed"), "{why}");
    assert_eq!(w.area(), None);
    // The next question is about that, with both keys.
    let (card, _) = w.answers(w.chat, ask("look"), None).await;
    assert!(card.confirm.is_some_and(|confirm| confirm.warns));
    drop(other);

    // Without a list of known servers it is a new one, by the key it shows.
    std::fs::remove_file(w.root.join("known_hosts")).unwrap();
    let again = server(&w.root, port, &w.root.join("host")).unwrap();
    w.writes("Try again").await;
    let (card, result) = w
        .answers(w.chat, ask("look"), Some(ApprovalScope::Once))
        .await;
    assert_eq!(card.title, "Is “home” your server?");
    assert!(matches!(result, CallResult::Succeeded(_)), "{result:?}");
    w.allow(ApprovalScope::Once).await;
    w.runs("uptime").await;
    assert!(!w.root.join("known_hosts").exists());
    drop(again);
}
