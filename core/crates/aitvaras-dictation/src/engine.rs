//! The speech engine's process, one per recording. It starts with the
//! recording, so the model is usually loaded when the user stops speaking,
//! and it ends with it, so nothing keeps the memory.
//!
//! What it is asked and answers:
//! - its one argument is the model's file;
//! - it writes `ready` and a line's end once the model is loaded;
//! - it reads the number of bytes (8, little-endian) and the sound from its
//!   input. An input that ends before that means nobody waits any more;
//! - it writes one line of JSON, `{"text": "…"}`, and ends.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

pub const READY: &str = "ready";
/// More text than anyone says in the longest recording.
const MAX_ANSWER: u64 = 4 << 20;

/// What the engine answers.
#[derive(Debug, Serialize, Deserialize)]
pub struct Answer {
    pub text: String,
}

/// How to start it.
#[derive(Clone, Debug)]
pub struct Engine {
    pub program: PathBuf,
    /// Before the model's file. For tests.
    pub args: Vec<String>,
    /// Folders it must not read, but for its own and the model's. Only a Mac
    /// can enforce that; on Android it has the app's own rights.
    pub private: Vec<PathBuf>,
    /// How long loading the model may take.
    pub loading: Duration,
}

/// It ended, gave no answer in time or answered something else. Never with
/// what it said: that could be the user's words.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum EngineError {
    #[error("The speech engine isn't part of this copy of Aitvaras.")]
    Missing,
    #[error("The speech engine stopped unexpectedly.")]
    Stopped,
    #[error("The speech engine took too long.")]
    Slow,
}

/// The engine with its model loaded.
#[derive(Debug)]
pub struct Loaded {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Engine {
    pub async fn load(&self, model: &Path) -> Result<Loaded, EngineError> {
        if !self.program.is_file() {
            return Err(EngineError::Missing);
        }
        let mut child = self
            .command(model)?
            .env_clear()
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| EngineError::Stopped)?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(EngineError::Stopped);
        };
        let mut output = BufReader::new(output);
        let mut line = String::new();
        let mut start = (&mut output).take(READY.len() as u64 + 1);
        tokio::time::timeout(self.loading, start.read_line(&mut line))
            .await
            .map_err(|_| EngineError::Slow)?
            .map_err(|_| EngineError::Stopped)?;
        if line.trim_end() != READY {
            return Err(EngineError::Stopped);
        }
        Ok(Loaded {
            child,
            input,
            output,
        })
    }

    fn command(&self, model: &Path) -> Result<Command, EngineError> {
        let mut args = self.args.clone();
        args.push(model.to_string_lossy().into_owned());
        #[cfg(target_os = "macos")]
        let (program, args) = {
            let mut policy = aitvaras_sandbox::Policy::new();
            policy.network = aitvaras_sandbox::Network::Off;
            policy.gpu = true;
            for private in &self.private {
                policy.deny_read(private);
            }
            for folder in [self.program.parent(), model.parent()]
                .into_iter()
                .flatten()
            {
                policy.read_dir(folder);
            }
            aitvaras_sandbox::wrap(&policy, &self.program, &args)
                .map_err(|_| EngineError::Stopped)?
        };
        #[cfg(not(target_os = "macos"))]
        let program = &self.program;
        let mut command = Command::new(program);
        command.args(args);
        Ok(command)
    }
}

impl Loaded {
    /// The text of the sound in `file`, which may be empty.
    pub async fn transcribe(self, file: &Path, limit: Duration) -> Result<String, EngineError> {
        tokio::time::timeout(limit, self.answer(file))
            .await
            .map_err(|_| EngineError::Slow)?
            .map_err(|_| EngineError::Stopped)
    }

    async fn answer(mut self, file: &Path) -> std::io::Result<String> {
        let sound = tokio::fs::File::open(file).await?;
        // A sample cut in half at the end is left out.
        let bytes = sound.metadata().await?.len() / 2 * 2;
        self.input.write_all(&bytes.to_le_bytes()).await?;
        tokio::io::copy(&mut sound.take(bytes), &mut self.input).await?;
        self.input.flush().await?;
        let mut line = Vec::new();
        (&mut self.output)
            .take(MAX_ANSWER)
            .read_until(b'\n', &mut line)
            .await?;
        let answer: Answer = serde_json::from_slice(&line)?;
        // Killed if it doesn't end by itself.
        let _ = tokio::time::timeout(Duration::from_secs(1), self.child.wait()).await;
        Ok(answer.text.trim().to_owned())
    }
}
