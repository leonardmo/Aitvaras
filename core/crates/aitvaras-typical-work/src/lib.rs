//! What the scripted agent does (`aitvaras-scripted-agent`), written by the
//! tests and read by it. Test only; nothing here ships.
//!
//! The scripted agent takes Claude Code's place: Aitvaras starts it like the
//! real CLI, in the real sandbox, and it asks before every command and edit.
//! What it does next is fixed, so the same job needs the same cards each time.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// In the CLI's own home (`CLAUDE_CONFIG_DIR`): what to do.
pub const SCRIPT: &str = "script.json";
/// Next to it: what came of each step, one [`Outcome`] a line.
pub const OUTCOMES: &str = "outcomes.jsonl";
/// Next to it: every prompt the reviewer got, one JSON string a line.
pub const REVIEWS: &str = "reviews.jsonl";

/// Why the stand-in for the reviewer blocks a call.
pub const BLOCK_REASON: &str = "The user didn't ask for this.";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Script {
    /// The steps after each of the user's messages.
    pub turns: Vec<Vec<Step>>,
    /// The reviewer blocks a call with one of these in it, and allows every
    /// other one.
    pub blocks: Vec<String>,
    /// It gives no clear answer to a call with one of these in it.
    pub unclear: Vec<String>,
}

/// One thing the agent wants done, and the ways it tries, in this order,
/// until one works: in the sandbox first, then outside it, as real agents do.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Step {
    pub name: String,
    pub tries: Vec<Try>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Try {
    /// In the agent's own shell, which keeps its folder from call to call.
    Bash(String),
    /// The same without waiting for its end, such as a server.
    Background(String),
    Write {
        path: String,
        content: String,
    },
    Edit {
        path: String,
        old: String,
        new: String,
    },
    /// One of Aitvaras's tools. Skipped when this launch doesn't have it, so
    /// a job can name a tool that comes later.
    Tool {
        name: String,
        arguments: Value,
    },
}

/// What came of one try.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Outcome {
    pub step: String,
    pub tried: Try,
    /// Aitvaras let it run.
    pub allowed: bool,
    pub ok: bool,
    pub output: String,
}
