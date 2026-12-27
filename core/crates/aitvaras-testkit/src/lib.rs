//! Test fakes for the core (docs/TESTING.md, principle 2).
//!
//! - [`fakes`]: a manual clock, deterministic IDs, a recording notifier and
//!   fake tools for the store, policy and view models.
//! - [`fixture`]: recorded agent CLI sessions (JSON Lines).
//! - [`file_server`]: a download server that breaks off, repeats or lies.
//! - [`git_server`]: a git server that refuses or breaks off.
//! - [`replay::Replay`]: an in-process transport that plays a fixture.
//! - `aitvaras-replay`: the same as a real child process, for spawn, crash,
//!   exit and garbage-output tests.
//! - [`scenario`]: scripted sessions shared by the recorder and the tests.
//! - [`record`] and `aitvaras-record`: re-recording fixtures from the
//!   installed CLIs into sanitized files.
//! - [`model_server`]: a fake Ollama, LM Studio, llama.cpp or plain server.
//! - [`scripted_model`]: an OpenAI-compatible server that answers by a
//!   script, for agents on local models.
//! - [`tracker`] and `aitvaras-fake-tracker`: a fake MCP server with a
//!   browser sign-in.
//!
//! Simulated time is tokio's paused clock (`start_paused = true`): no test
//! sleeps on wall-clock time, and a stuck wait fails at once.

pub mod agent;
pub mod fakes;
pub mod file_server;
pub mod fixture;
pub mod git_server;
pub mod model_server;
pub mod record;
pub mod replay;
pub mod sanitize;
pub mod scenario;
pub mod scripted_model;
pub mod search_server;
pub mod sink;
pub mod tracker;

pub use agent::FakeAgent;
pub use fakes::{FakeTool, ManualClock, RecordingNotifier, SequentialIds};
pub use fixture::{Entry, Fixture};
pub use replay::{End, Replay};
pub use scripted_model::{Reply, ScriptedModel};
pub use sink::Sink;
