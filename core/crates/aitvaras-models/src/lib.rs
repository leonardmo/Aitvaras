//! Model access (docs/features/local-models.md): the model servers the user
//! already runs, such as Ollama, LM Studio or llama.cpp.
//!
//! - [`place`]: where a server is, so that the user's word for one doesn't
//!   pass to whatever answers at its address in another network.
//! - [`probe`]: which models a server has. The context size is what the
//!   server reports, never a guess.
//! - [`trust`]: which of them count as local. Everything else counts as
//!   cloud (D4, D20).
//! - [`servers`]: this device's list, kept up to date while someone looks.
//! - [`endpoint`]: one model for one launch, at an address of its own.
//! - [`installed`]: the engine Aitvaras installs and runs itself, and its models.
//! - `sizes`: context sizes a server's list leaves out.
//! - `queue`: one line per model, the user's chats first.
//!
//! Whatever a server answers is outside content (D19): it is read narrowly,
//! and a part that doesn't fit is left out.

pub mod copies;
pub mod endpoint;
pub mod installed;
pub mod place;
pub mod probe;
mod queue;
pub mod servers;
mod sizes;
pub mod trust;

pub use endpoint::{ModelRoute, NoModel, Wanted};
pub use place::{Network, Place, SystemNetwork};
pub use probe::{Model, ServerKind};
pub use queue::Priority;
pub use servers::{ModelServers, Refused, ServerState};
pub use trust::{Coding, MIN_CODING_TOKENS, Trust};
