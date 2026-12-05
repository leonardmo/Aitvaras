//! `aitvarasd`, the headless peer (D5): the core without a UI, run as a
//! systemd user service on Linux. Its library half exists for the tests.

pub mod daemon;
pub mod install;
pub mod probe;
pub mod qr;
pub mod state;
pub mod update;
pub mod updater;
