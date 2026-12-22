//! Builds that aren't a release (`scripts/server-version.sh`, #369): their
//! version says so, and the update check still orders them.

mod common;

use aitvarasd::update::verify_offer;
use common::*;

/// The release `running` is offered when `offered` is the newest one.
fn offer(running: &str, offered: &str) -> Option<String> {
    let key = TestKey::generate();
    let manifest = manifest(offered, &good_archive(offered));
    let signature = key.sign(&manifest);
    verify_offer(&key.public(), &manifest, &signature, running, &target())
        .expect("both versions parse")
        .map(|release| release.version)
}

#[test]
fn a_build_after_a_release_takes_only_the_next_one() {
    for running in ["0.1.0+7", "0.1.0+dev"] {
        assert_eq!(offer(running, "0.1.0"), None, "{running}");
        assert_eq!(offer(running, "0.0.9"), None, "{running}");
        assert_eq!(offer(running, "0.1.1").as_deref(), Some("0.1.1"));
    }
}

#[test]
fn a_build_without_a_version_does_not_pass_for_the_release() {
    if option_env!("AITVARASD_VERSION").is_none() {
        assert_ne!(aitvarasd::VERSION, env!("CARGO_PKG_VERSION"));
    }
    // `build-server-release.sh` and self-update want the same from both.
    assert_eq!(aitvarasd::VERSION, aitvaras_sandbox::VERSION);
}
