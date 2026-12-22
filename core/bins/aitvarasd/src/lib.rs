//! `aitvarasd`, the headless peer (D5): the core without a UI, run as a
//! systemd user service on Linux. Its library half exists for the tests.

pub mod accounts;
pub mod daemon;
pub mod install;
pub mod probe;
pub mod qr;
pub mod state;
pub mod update;
pub mod updater;

/// This build's version. The release workflow sets `AITVARASD_VERSION` to
/// the release tag, so the server carries the same version as the apps of
/// that release. Any other build gets `scripts/server-version.sh`'s number
/// (0.1.0+7: seven commits after v0.1.0) or, built without the variable,
/// `+dev`, so it can't pass for the release.
pub const VERSION: &str = match option_env!("AITVARASD_VERSION") {
    Some(v) => v,
    None => concat!(env!("CARGO_PKG_VERSION"), "+dev"),
};
