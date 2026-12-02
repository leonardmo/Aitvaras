//! Line-based transport to an agent CLI.
//!
//! Both native protocols the adapters use (Claude stream-json, Codex
//! `app-server` JSON-RPC) are one JSON value per line over stdin/stdout. The
//! [`Transport`] trait is that and nothing more, so tests can replace the
//! process with a recorded session (`aitvaras-testkit`).

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;

use async_trait::async_trait;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::Mutex;

/// The longest line accepted from or sent to a CLI.
pub const MAX_LINE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum TransportError {
    #[error("could not start the CLI: {0}")]
    Spawn(std::io::Error),
    #[error("i/o: {0}")]
    Io(#[from] std::io::Error),
    #[error("line longer than {MAX_LINE_BYTES} bytes")]
    LineTooLong,
    #[error("the transport is closed")]
    Closed,
    /// Only test transports: the client wrote a frame the recording didn't
    /// expect. The message is a readable diff.
    #[error("unexpected frame: {0}")]
    Unexpected(String),
}

#[async_trait]
pub trait Transport: Send + Sync + std::fmt::Debug {
    /// Write one line (without the newline).
    async fn send_line(&self, line: &str) -> Result<(), TransportError>;
    /// The next line, or `None` once the CLI closed its output.
    ///
    /// Cancel-safe: dropping the future loses no data.
    async fn recv_line(&self) -> Result<Option<String>, TransportError>;
    /// Close stdin and stop the CLI. Idempotent.
    async fn close(&self);
    /// The exit code, once the CLI has exited.
    async fn exit_code(&self) -> Option<i32>;
}

/// What to start: an absolute executable, arguments, a working folder and
/// the complete child environment (nothing is inherited implicitly).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
}

/// A real CLI process.
#[derive(Debug)]
pub struct ProcessTransport {
    stdin: Mutex<Option<ChildStdin>>,
    stdout: Mutex<Lines<BufReader<ChildStdout>>>,
    child: Mutex<Child>,
    /// The last few KiB of stderr, kept only in memory for diagnostics.
    stderr_tail: Arc<Mutex<Vec<u8>>>,
}

const STDERR_TAIL_BYTES: usize = 8 * 1024;

impl ProcessTransport {
    pub fn spawn(spec: &ProcessSpec) -> Result<Self, TransportError> {
        let mut command = Command::new(&spec.program);
        command
            .args(&spec.args)
            .current_dir(&spec.cwd)
            .env_clear()
            .envs(spec.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command.spawn().map_err(TransportError::Spawn)?;
        let stdin = child.stdin.take();
        let stdout = child
            .stdout
            .take()
            .ok_or(TransportError::Closed)
            .map(|out| BufReader::new(out).lines())?;
        let stderr_tail = Arc::new(Mutex::new(Vec::new()));
        if let Some(mut stderr) = child.stderr.take() {
            let tail = Arc::clone(&stderr_tail);
            tokio::spawn(async move {
                let mut buffer = [0u8; 4096];
                while let Ok(read) = stderr.read(&mut buffer).await {
                    if read == 0 {
                        break;
                    }
                    let mut tail = tail.lock().await;
                    tail.extend_from_slice(&buffer[..read]);
                    let excess = tail.len().saturating_sub(STDERR_TAIL_BYTES);
                    tail.drain(..excess);
                }
            });
        }
        Ok(Self {
            stdin: Mutex::new(stdin),
            stdout: Mutex::new(stdout),
            child: Mutex::new(child),
            stderr_tail,
        })
    }

    /// The end of stderr, for a local diagnostics view. Never persisted.
    pub async fn stderr_tail(&self) -> String {
        String::from_utf8_lossy(&self.stderr_tail.lock().await).into_owned()
    }
}

#[async_trait]
impl Transport for ProcessTransport {
    async fn send_line(&self, line: &str) -> Result<(), TransportError> {
        if line.len() > MAX_LINE_BYTES {
            return Err(TransportError::LineTooLong);
        }
        let mut guard = self.stdin.lock().await;
        let stdin = guard.as_mut().ok_or(TransportError::Closed)?;
        stdin.write_all(line.as_bytes()).await?;
        stdin.write_all(b"\n").await?;
        stdin.flush().await?;
        Ok(())
    }

    async fn recv_line(&self) -> Result<Option<String>, TransportError> {
        let line = self.stdout.lock().await.next_line().await?;
        match line {
            Some(line) if line.len() > MAX_LINE_BYTES => Err(TransportError::LineTooLong),
            other => Ok(other),
        }
    }

    async fn close(&self) {
        self.stdin.lock().await.take();
        let mut child = self.child.lock().await;
        if child.try_wait().ok().flatten().is_none() {
            let _ = child.start_kill();
            let _ = child.wait().await;
        }
    }

    async fn exit_code(&self) -> Option<i32> {
        self.child
            .lock()
            .await
            .try_wait()
            .ok()
            .flatten()
            .and_then(|status| status.code())
    }
}
