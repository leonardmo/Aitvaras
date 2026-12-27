//! A git server for tests: one bare repository on a loopback port over
//! git's plain HTTP protocol, which lets everybody, nobody or only half of
//! it through.

use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

/// What the server does with requests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Access {
    #[default]
    Open,
    /// It lets nobody read.
    Refused,
    /// The connection ends in the middle of the repository's objects.
    CutOff,
    /// It answers what it has, but holds the objects back until it's
    /// [`Access::Open`].
    Slow,
}

#[derive(Debug)]
struct State {
    dir: tempfile::TempDir,
    access: Mutex<Access>,
    requests: Mutex<Vec<String>>,
    held: Mutex<usize>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs git without the settings of whoever runs the tests.
pub fn git(folder: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(folder)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.org"])
        .args(["-c", "init.defaultBranch=main"])
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// Stops when dropped.
#[derive(Debug)]
pub struct FakeGitServer {
    port: u16,
    state: Arc<State>,
    task: JoinHandle<()>,
}

impl FakeGitServer {
    /// Serves what `folder`, a checkout, has committed.
    pub async fn start(folder: &Path) -> Self {
        let dir = tempfile::tempdir().expect("a folder");
        let bare = dir.path().join("site.git");
        let to = bare.to_string_lossy().into_owned();
        git(folder, &["clone", "-q", "--bare", ".", &to]);
        git(&bare, &["update-server-info"]);
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("a loopback port");
        let port = listener.local_addr().expect("its address").port();
        let state = Arc::new(State {
            dir,
            access: Mutex::default(),
            requests: Mutex::default(),
            held: Mutex::default(),
        });
        let shared = state.clone();
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let state = shared.clone();
                tokio::spawn(async move {
                    let _ = serve(stream, &state).await;
                });
            }
        });
        FakeGitServer { port, state, task }
    }

    pub fn address(&self) -> String {
        format!("http://127.0.0.1:{}/site.git", self.port)
    }

    /// The same with a user name and a password in it.
    pub fn address_with(&self, user: &str, password: &str) -> String {
        format!("http://{user}:{password}@127.0.0.1:{}/site.git", self.port)
    }

    pub fn set(&self, access: Access) {
        *lock(&self.state.access) = access;
    }

    /// The paths asked for so far.
    pub fn requests(&self) -> Vec<String> {
        lock(&self.state.requests).clone()
    }

    /// How many connections still wait while it's [`Access::Slow`].
    pub fn held(&self) -> usize {
        *lock(&self.state.held)
    }
}

impl Drop for FakeGitServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve(mut stream: TcpStream, state: &State) -> std::io::Result<()> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0u8];
        if stream.read(&mut byte).await? == 0 || head.len() > 16_384 {
            return Ok(());
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let path = head.split(' ').nth(1).unwrap_or_default();
    let path = path.split('?').next().unwrap_or_default().to_owned();
    lock(&state.requests).push(path.clone());
    let objects = path.contains("/objects/");
    let access = || *lock(&state.access);
    if objects && access() == Access::Slow {
        *lock(&state.held) += 1;
        let mut gone = false;
        while !gone && access() == Access::Slow {
            let mut byte = [0u8];
            tokio::select! {
                read = stream.read(&mut byte) => gone = !matches!(read, Ok(1..)),
                () = tokio::time::sleep(std::time::Duration::from_millis(10)) => {}
            }
        }
        *lock(&state.held) -= 1;
        if gone {
            return Ok(());
        }
    }
    let file = PathBuf::from(path.trim_start_matches('/'));
    let inside = file
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    let body = match access() {
        Access::Refused => None,
        _ if inside => std::fs::read(state.dir.path().join(file)).ok(),
        _ => None,
    };
    let Some(body) = body else {
        let status = if access() == Access::Refused {
            403
        } else {
            404
        };
        let text =
            format!("HTTP/1.1 {status} No\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
        return stream.write_all(text.as_bytes()).await;
    };
    let head = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\ncontent-length: {}\r\n\
         connection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    let end = if objects && access() == Access::CutOff {
        body.len() / 2
    } else {
        body.len()
    };
    stream.write_all(&body[..end]).await?;
    stream.shutdown().await
}
