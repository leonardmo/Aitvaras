//! How this copy of `aitvarasd` was installed, which decides who updates
//! it (D32): the archive install replaces its own binary; the `.deb` and
//! the container image only say which command to run.

use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallKind {
    /// The release archive in the service user's own folder.
    Archive,
    /// The `.deb`: the package manager owns `/usr/bin/aitvarasd`.
    Deb,
    /// The optional container image.
    Container,
}

pub fn detect(exe: &Path, root: &Path) -> InstallKind {
    if root.join(".dockerenv").exists() || root.join("run/.containerenv").exists() {
        InstallKind::Container
    } else if exe.starts_with(root.join("usr")) {
        InstallKind::Deb
    } else {
        InstallKind::Archive
    }
}

/// The command a person runs to update a `.deb` or image install.
pub fn manual_command(kind: InstallKind, version: &str) -> Option<String> {
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => other,
    };
    match kind {
        InstallKind::Archive => None,
        InstallKind::Deb => Some(format!(
            "curl -fLO {base}/download/v{version}/aitvarasd_{version}_{arch}.deb && sudo apt install ./aitvarasd_{version}_{arch}.deb",
            base = crate::update::RELEASES
        )),
        InstallKind::Container => {
            Some(format!("docker pull ghcr.io/leonardmo/aitvarasd:{version}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_each_install_kind() {
        let root = tempfile::tempdir().expect("dir");
        let r = root.path();
        assert_eq!(
            detect(&r.join("home/x/.local/lib/aitvarasd/bin/aitvarasd"), r),
            InstallKind::Archive
        );
        assert_eq!(detect(&r.join("usr/bin/aitvarasd"), r), InstallKind::Deb);
        std::fs::write(r.join(".dockerenv"), "").expect("write");
        assert_eq!(
            detect(&r.join("usr/bin/aitvarasd"), r),
            InstallKind::Container
        );
    }

    #[test]
    fn only_packaged_installs_get_a_command() {
        assert!(manual_command(InstallKind::Archive, "1.0.0").is_none());
        assert!(
            manual_command(InstallKind::Deb, "1.0.0").is_some_and(|c| c.contains("apt install"))
        );
        assert!(
            manual_command(InstallKind::Container, "1.0.0")
                .is_some_and(|c| c.contains("docker pull"))
        );
    }
}
