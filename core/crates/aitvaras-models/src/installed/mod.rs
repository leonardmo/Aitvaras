//! The engine Aitvaras installs and runs itself, and its models
//! (docs/features/local-models.md, "The engine Aitvaras installs").
//!
//! - [`pin`]: what may be downloaded. An engine or a model without a
//!   SHA-256 can't be written down, so none is ever fetched or started.
//! - [`download`]: fetches such a file; pausing keeps what is there.
//! - `unpack`: the engine's archive, unpacked again for every start.
//! - [`library`]: the models on this device.
//! - [`engine`]: runs one model at a time in the sandbox.

pub mod download;
pub mod engine;
pub mod library;
pub mod pin;
#[cfg(any(target_os = "android", test))]
mod roots;
pub mod system;
mod unpack;

pub use download::{DownloadError, Downloader, client_builder};
pub use engine::{Engine, EngineError, Lease};
pub use library::{Library, LibraryError, ModelState};
pub use pin::{EngineRelease, ModelFile, Sha256Hex};
pub use system::{System, ThisSystem};
