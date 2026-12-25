//! The Pi that ships with Aitvaras (D32; `docs/features/local-models.md`,
//! "Shipping and updating"). `pi/release.json` pins it: the build unpacks
//! that release file and nothing else (`scripts/pi-bundle.sh`), and the core
//! looks only where the build and the installers put it. A Pi the user
//! installed is never used.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// The licenses of Pi and of what is compiled into it.
pub const NOTICES: &str = include_str!("../pi/NOTICES.txt");

/// The pinned version, which the gate and the adapter are tested with.
pub fn version() -> &'static str {
    static VERSION: LazyLock<String> = LazyLock::new(|| {
        serde_json::from_str::<serde_json::Value>(include_str!("../pi/release.json"))
            .ok()
            .and_then(|pin| pin["version"].as_str().map(str::to_owned))
            .unwrap_or_default()
    });
    &VERSION
}

/// The folder of Pi `version` in [`library`].
pub fn folder_name(version: &str) -> String {
    format!("pi-{version}")
}

/// Where a server's install keeps what comes with the program `exe`:
/// `lib/aitvarasd` next to its `bin` folder, in the archive, the `.deb` and
/// the image alike.
pub fn library(exe: &Path) -> Option<PathBuf> {
    Some(exe.parent()?.parent()?.join("lib/aitvarasd"))
}

/// Where Pi belongs for the program `exe`. In the Mac app that is its
/// resources. On a server the folder has the version in its name, so the
/// old and the new program each find their own during an update.
pub fn place(exe: &Path) -> Option<PathBuf> {
    let folder = exe.parent()?;
    if folder.ends_with("Contents/MacOS") {
        return Some(folder.parent()?.join("Resources/pi/pi"));
    }
    Some(library(exe)?.join(folder_name(version())).join("pi"))
}

/// The bundled Pi of the program `exe`, if it is there.
pub fn bundled_with(exe: &Path) -> Option<PathBuf> {
    place(exe).filter(|program| is_program(program))
}

/// The Pi that came with this copy of Aitvaras; `None` in a build made
/// without it (`make pi`).
pub fn bundled() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    bundled_with(&exe.canonicalize().unwrap_or(exe))
}

fn is_program(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn program(path: &Path, mode: u32) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn the_pin_names_a_tested_version_and_a_file_for_every_platform() {
        let numbers: Vec<u32> = version().split('.').map(|n| n.parse().unwrap()).collect();
        let (a, b, c) = crate::probe::minimum_version(crate::AgentKind::Pi);
        assert!(numbers >= vec![a, b, c]);
        let pin: serde_json::Value =
            serde_json::from_str(include_str!("../pi/release.json")).unwrap();
        for target in ["macos-aarch64", "linux-x86_64", "linux-aarch64"] {
            let hash = pin["files"][target]["sha256"].as_str().unwrap();
            assert!(hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()));
        }
        assert!(
            NOTICES
                .lines()
                .any(|line| line == format!("Pi {}", version()))
        );
    }

    #[test]
    fn only_the_pi_that_came_with_this_program_is_found() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let server = root.join("srv/bin/aitvarasd");
        let app = root.join("Aitvaras.app/Contents/MacOS/Aitvaras");
        for exe in [&server, &app] {
            assert_eq!(bundled_with(exe), None);
        }
        // Next to the program, on a PATH, and another version.
        program(&root.join("srv/bin/pi"), 0o755);
        program(&root.join("srv/lib/aitvarasd/pi-0.0.1/pi"), 0o755);
        program(&root.join("Aitvaras.app/Contents/MacOS/pi"), 0o755);
        for exe in [&server, &app] {
            assert_eq!(bundled_with(exe), None);
        }
        let own = root.join(format!("srv/lib/aitvarasd/pi-{}/pi", version()));
        program(&own, 0o644);
        assert_eq!(bundled_with(&server), None, "it can't be started");
        program(&own, 0o755);
        assert_eq!(bundled_with(&server), Some(own.clone()));
        let in_app = root.join("Aitvaras.app/Contents/Resources/pi/pi");
        program(&in_app, 0o755);
        assert_eq!(bundled_with(&app), Some(in_app));
        // A link in its place leads to somebody else's.
        std::fs::remove_file(&own).unwrap();
        std::os::unix::fs::symlink(root.join("srv/bin/pi"), &own).unwrap();
        assert_eq!(bundled_with(&server), None);
    }
}
