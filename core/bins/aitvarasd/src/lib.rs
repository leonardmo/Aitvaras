//! `aitvarasd`, the headless peer (D5): the core without a UI, run as a
//! systemd user service on Linux. Its library half exists for the tests.

pub mod daemon;
pub mod install;
pub mod probe;
pub mod qr;
pub mod state;
pub mod update;
pub mod updater;

/// This build's version. The release workflow sets `AITVARASD_VERSION` to
/// the release tag, so the server carries the same version as the apps of
/// that release; local builds use the crate version.
pub const VERSION: &str = match option_env!("AITVARASD_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};
