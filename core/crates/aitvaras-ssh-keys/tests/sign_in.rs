//! The real `ssh` and a throwaway `sshd` on this device: a server lets in what
//! was approved and nothing else, and the login key answers only Aitvaras's own
//! `ssh`.
#![allow(clippy::unwrap_used)]
#![cfg(unix)]

use std::collections::BTreeSet;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aitvaras_ssh_keys::agent::{Agent, LoginKey, MemoryKey};
use aitvaras_ssh_keys::certificate::{Allows, Draft, Request, check};
use aitvaras_ssh_keys::{Approver, ServerId};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};

const SSHD: &str = "/usr/sbin/sshd";

struct Server {
    child: Child,
    port: u16,
    user: String,
    keys: BTreeSet<String>,
    dir: tempfile::TempDir,
    phone: SigningKey,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn now() -> u64 {
    (SystemTime::now().duration_since(UNIX_EPOCH).unwrap()).as_secs()
}

/// `None` where no `sshd` is installed.
fn server() -> Option<Server> {
    if !Path::new(SSHD).exists() {
        return None;
    }
    // Short: a socket's path has about 100 bytes.
    let dir = tempfile::Builder::new()
        .prefix("ak")
        .tempdir_in("/tmp")
        .unwrap();
    let host = dir.path().join("host");
    let made = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-C", "", "-f"])
        .arg(&host)
        .status();
    assert!(made.unwrap().success());
    let public = std::fs::read_to_string(host.with_extension("pub")).unwrap();
    let keys = BTreeSet::from([public.trim().to_owned()]);
    let whoami = Command::new("id").arg("-un").output().unwrap();
    let user = String::from_utf8(whoami.stdout).unwrap().trim().to_owned();
    let phone = SigningKey::from_slice(&[7; 32]).unwrap();
    let line = approver(&phone).line(&ServerId::new(&user, &keys), "Pixel");
    std::fs::write(dir.path().join("authorized_keys"), line + "\n").unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = port.local_addr().unwrap().port();
    let at = dir.path().display();
    let config = dir.path().join("config");
    std::fs::write(
        &config,
        format!(
            "ListenAddress 127.0.0.1\nPort {port}\nHostKey {at}/host\nPidFile none\n\
             AuthorizedKeysFile {at}/authorized_keys\nStrictModes no\nUsePAM no\n\
             PasswordAuthentication no\nKbdInteractiveAuthentication no\n"
        ),
    )
    .unwrap();
    let child = Command::new(SSHD)
        .arg("-D")
        .arg("-f")
        .arg(&config)
        .arg("-E")
        .arg(dir.path().join("log"))
        .spawn()
        .unwrap();
    for _ in 0..200 {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    Some(Server {
        child,
        port,
        user,
        keys,
        dir,
        phone,
    })
}

fn approver(key: &SigningKey) -> Approver {
    Approver::from_point(key.verifying_key().to_sec1_point(false).as_bytes()).unwrap()
}

/// What one sign-in tries.
struct Try<'a> {
    id: ServerId,
    allows: Allows,
    /// The host keys the agent is told.
    hosts: BTreeSet<String>,
    signed_at: u64,
    args: &'a [&'a str],
    command: &'a str,
}

impl Server {
    fn usual(&self) -> Try<'static> {
        Try {
            id: ServerId::new(&self.user, &self.keys),
            allows: Allows::Time { seconds: 3600 },
            hosts: self.keys.clone(),
            signed_at: now(),
            args: &[],
            command: "echo in",
        }
    }

    fn agent(&self, name: &str, what: &Try<'_>) -> (Agent, PathBuf) {
        let login: Arc<dyn LoginKey> = Arc::new(MemoryKey::new().unwrap());
        let request = Request::new(what.id.clone(), &login.public(), what.allows.clone()).unwrap();
        let draft = Draft::new(request.clone(), approver(&self.phone), what.signed_at).unwrap();
        let signature: Signature = self.phone.sign(&draft.to_sign().unwrap());
        let text = draft.finish(signature.to_der().as_bytes()).unwrap();
        let checked = check(&text, &request, &[approver(&self.phone)], what.signed_at).unwrap();
        let folder = self.dir.path().join(name);
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&folder)
            .unwrap();
        let socket = folder.join("s");
        let agent = Agent::open(
            &socket,
            login,
            &checked.certificate,
            &self.user,
            &what.hosts,
        );
        (agent.unwrap(), socket)
    }

    fn ssh(&self, socket: &Path, what: &Try<'_>) -> Command {
        let mut ssh = Command::new("/usr/bin/ssh");
        ssh.args(["-F", "/dev/null", "-T", "-n", "-p", &self.port.to_string()])
            .arg("-o")
            .arg(format!("IdentityAgent={}", socket.display()))
            .args(["-o", "IdentityFile=none", "-o", "BatchMode=yes"])
            .args(["-o", "StrictHostKeyChecking=no"])
            .args(["-o", "UserKnownHostsFile=/dev/null", "-o", "LogLevel=ERROR"])
            .args(what.args)
            .args([&format!("{}@127.0.0.1", self.user), what.command])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        ssh
    }

    async fn sign_in(&self, name: &str, what: Try<'_>) -> Output {
        let (agent, socket) = self.agent(name, &what);
        let child = self.ssh(&socket, &what).spawn().unwrap();
        agent.only(child.id());
        let out = tokio::task::spawn_blocking(|| child.wait_with_output());
        let out = tokio::time::timeout(Duration::from_secs(20), out).await;
        out.unwrap().unwrap().unwrap()
    }
}

fn said(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_server_lets_in_what_was_approved() {
    let Some(server) = server() else { return };
    let out = server.sign_in("usual", server.usual()).await;
    assert_eq!(said(&out), "in", "{out:?}");

    // Attack 6: a certificate for another server or user.
    let elsewhere = Try {
        id: ServerId::new("root", &server.keys),
        ..server.usual()
    };
    let out = server.sign_in("elsewhere", elsewhere).await;
    assert!(!out.status.success() && said(&out).is_empty(), "{out:?}");

    // One that ended.
    let ended = Try {
        signed_at: now() - 7200,
        ..server.usual()
    };
    let out = server.sign_in("ended", ended).await;
    assert!(!out.status.success() && said(&out).is_empty(), "{out:?}");

    // Attack 15: whatever is asked for, the signed command runs.
    let one = Try {
        allows: Allows::Command {
            command: "echo 'the signed' \"one\"".into(),
        },
        command: "echo another",
        ..server.usual()
    };
    let out = server.sign_in("one", one).await;
    assert_eq!(said(&out), "the signed one", "{out:?}");

    // Attack 5: no forwarding.
    let forwards = Try {
        args: &["-W", "127.0.0.1:1"],
        command: "",
        ..server.usual()
    };
    let (agent, socket) = server.agent("forwards", &forwards);
    let mut ssh = Command::new("/usr/bin/ssh");
    ssh.args(["-F", "/dev/null", "-p", &server.port.to_string()])
        .args(["-W", &format!("127.0.0.1:{}", server.port), "-o"])
        .arg(format!("IdentityAgent={}", socket.display()))
        .args(["-o", "IdentityFile=none", "-o", "BatchMode=yes"])
        .args(["-o", "StrictHostKeyChecking=no"])
        .args(["-o", "UserKnownHostsFile=/dev/null"])
        .arg(format!("{}@127.0.0.1", server.user))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = ssh.spawn().unwrap();
    agent.only(child.id());
    let out = tokio::task::spawn_blocking(|| child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    assert!(said(&out).is_empty(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("prohibited"),
        "{out:?}"
    );
}

/// Attack 11: another program at the agent's socket, another server, and the
/// same `ssh` a second time.
#[tokio::test(flavor = "multi_thread")]
async fn the_login_key_answers_only_its_own_ssh_and_server() {
    let Some(server) = server() else { return };
    let what = server.usual();
    let (agent, socket) = server.agent("others", &what);
    agent.only(std::process::id());
    let listed = tokio::process::Command::new("ssh-add")
        .arg("-l")
        .env("SSH_AUTH_SOCK", &socket)
        .output()
        .await
        .unwrap();
    assert!(!listed.status.success(), "{listed:?}");
    let other = server.ssh(&socket, &what);
    let out = tokio::process::Command::from(other).output().await.unwrap();
    assert!(!out.status.success() && said(&out).is_empty(), "{out:?}");

    let other_host = Try {
        hosts: BTreeSet::from([aitvaras_key()]),
        ..server.usual()
    };
    let out = server.sign_in("stranger", other_host).await;
    assert!(!out.status.success() && said(&out).is_empty(), "{out:?}");

    // Only the socket is there, for nobody else, and it goes with the agent.
    let folder = socket.parent().unwrap();
    let files: Vec<_> = std::fs::read_dir(folder).unwrap().collect();
    assert_eq!(files.len(), 1);
    let mode = std::fs::metadata(folder).unwrap().permissions().mode();
    assert_eq!(mode & 0o077, 0);
    drop(agent);
    assert!(!socket.exists());
}

fn aitvaras_key() -> String {
    MemoryKey::new().unwrap().public().to_openssh().unwrap()
}
