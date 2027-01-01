//! The speech engine's process, one per recording. It starts with the
//! recording, so the model is usually loaded when the user stops speaking,
//! and it ends with it, so nothing keeps the memory.
//!
//! What it is asked and answers:
//! - its one argument is the model's file;
//! - it writes `ready` and a line's end once the model is loaded;
//! - then, as often as asked: it reads the number of bytes (8, little-endian)
//!   and a piece of sound from its input, and writes one line of JSON,
//!   `{"text": "…", "parts": [{"text": " Hel", "sure": 0.98}, …]}`. The parts
//!   make up the text, each with how sure the engine is of it, from 0 to 1.
//!   An answer without them is one that is sure;
//! - it ends with its input.
//!
//! `engine/main.cpp` is the real one, on whisper.cpp. Another engine only has
//! to do the same.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

use crate::pieces::Pieces;

pub const READY: &str = "ready";

/// The licenses of the engine and of the model, for the user to read.
pub const NOTICES: &str = include_str!("../engine/NOTICES.txt");
/// More text than anyone says in one piece.
const MAX_ANSWER: u64 = 1 << 20;

/// What the engine answers.
#[derive(Default, Serialize, Deserialize)]
pub struct Answer {
    pub text: String,
    #[serde(default)]
    pub parts: Vec<Part>,
}

#[derive(Serialize, Deserialize)]
pub struct Part {
    pub text: String,
    pub sure: f32,
}

/// Without what was said.
impl std::fmt::Debug for Answer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Answer")
    }
}

/// Without what was said.
impl std::fmt::Debug for Part {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Part")
    }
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
        let mut command = self.command(model)?;
        command
            .env_clear()
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        // It gets a finished recording, never the microphone.
        #[cfg(target_os = "macos")]
        aitvaras_sandbox::disclaim::disclaim(
            command.as_std_mut(),
            aitvaras_sandbox::disclaim::Environment::Cleared,
        )
        .map_err(|_| EngineError::Stopped)?;
        let mut child = command.spawn().map_err(|_| EngineError::Stopped)?;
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
            if let Some(cache) = shader_cache() {
                policy.write_dir(&cache);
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

/// Where macOS keeps the engine's compiled shaders, named after the identifier
/// in `engine/Info.plist`. Without it each start compiles them again, for
/// seconds. Nothing else uses the folder.
#[cfg(target_os = "macos")]
fn shader_cache() -> Option<PathBuf> {
    let caches = std::process::Command::new("/usr/bin/getconf")
        .arg("DARWIN_USER_CACHE_DIR")
        .output()
        .ok()?;
    let caches = PathBuf::from(String::from_utf8(caches.stdout).ok()?.trim_end());
    if !caches.is_absolute() {
        return None;
    }
    let own = caches.join("app.aitvaras.mac.dictate");
    std::fs::create_dir_all(&own).ok()?;
    Some(own)
}

impl Loaded {
    /// The text of the sound in `file`, which may be empty.
    pub async fn transcribe(self, file: &Path, limit: Duration) -> Result<Answer, EngineError> {
        tokio::time::timeout(limit, self.answer(file))
            .await
            .map_err(|_| EngineError::Slow)?
            .map_err(|_| EngineError::Stopped)
    }

    async fn answer(mut self, file: &Path) -> std::io::Result<Answer> {
        let mut pieces = Pieces::new(std::fs::File::open(file)?);
        let mut all = Answer::default();
        // Each is read from the disk in a few milliseconds.
        while let Some(piece) = pieces.next()? {
            self.input
                .write_all(&(piece.len() as u64).to_le_bytes())
                .await?;
            self.input.write_all(&piece).await?;
            self.input.flush().await?;
            let mut line = Vec::new();
            (&mut self.output)
                .take(MAX_ANSWER)
                .read_until(b'\n', &mut line)
                .await?;
            let answer: Answer = serde_json::from_slice(&line)?;
            let said = answer.text.trim();
            if !all.text.is_empty() && !said.is_empty() {
                all.text.push(' ');
                // The next one may begin without a space.
                all.parts.push(Part {
                    text: " ".to_owned(),
                    sure: 1.0,
                });
            }
            all.text.push_str(said);
            all.parts.extend(trimmed(answer.parts));
        }
        drop(self.input);
        // Killed if it doesn't end by itself.
        let _ = tokio::time::timeout(Duration::from_secs(1), self.child.wait()).await;
        Ok(all)
    }
}

/// The parts without the space around all of them, as the text is.
fn trimmed(mut parts: Vec<Part>) -> Vec<Part> {
    while let Some(first) = parts.first_mut() {
        first.text = first.text.trim_start().to_owned();
        if !first.text.is_empty() {
            break;
        }
        parts.remove(0);
    }
    while let Some(last) = parts.last_mut() {
        last.text = last.text.trim_end().to_owned();
        if !last.text.is_empty() {
            break;
        }
        parts.pop();
    }
    parts
}
