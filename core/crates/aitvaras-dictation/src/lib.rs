//! Dictation (docs/features/voice-and-meetings.md, "Dictation"): what the user
//! says becomes text on the device they speak into.
//!
//! - [`Dictation`]: recordings on their way to text, and the speech model.
//! - `recordings`: their files, which only live until the text is there.
//! - [`engine`]: the speech engine, in a process of its own. It reads a large
//!   model file and the sound with native code, so a crash there ends that
//!   process and never the app.
//! - [`model`]: the one model file that may be loaded.
//! - [`terms`]: how the rare words of a chat are written.
//!
//! The sound never leaves this device. Neither sound nor text is ever written
//! to a log: errors here name what failed, never what was said.

mod dictation;
pub mod engine;
pub mod model;
mod pieces;
mod recordings;
pub mod terms;

pub use dictation::{
    Dictation, DictationError, MAX_SECONDS, ModelState, Problem, Recording, Setup, Stage, State,
};

/// Sound comes as 16-bit little-endian samples, one channel, this many a second.
pub const SAMPLE_RATE: u32 = 16_000;
/// Bytes in a second of it.
pub const BYTES_PER_SECOND: u64 = SAMPLE_RATE as u64 * 2;
