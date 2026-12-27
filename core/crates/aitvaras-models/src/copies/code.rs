//! A Mac's check that a downloaded program is its maker's: the code
//! signature, read by the system's own `codesign` (#637, D37). On Linux
//! the programs aren't code-signed, and the signed manifest is the check.

use std::path::Path;

use super::Cli;

/// Whether a program on the disk is its maker's.
pub trait CodeCheck: Send + Sync {
    /// `Err` says what is wrong, in a few words. Blocks.
    fn genuine(&self, cli: Cli, program: &Path) -> Result<(), String>;
}

/// The system's check.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemCodeCheck;

/// What a program's signature has to be: issued by Apple to this team as a
/// Developer ID. The teams are the ones the makers name (Anthropic's setup
/// documentation; Codex's own source).
///
/// Not "and notarized": a bare program can't carry its ticket, so
/// `codesign` would have to ask Apple about every new release, and
/// without the network a genuine one would count as false. The signed
/// manifest and the hash already say that the file is the release; this
/// says, offline, that the maker also signed it as a Mac program.
pub fn requirement(cli: Cli) -> String {
    let team = match cli {
        Cli::Claude => "Q6L2SF6YDW",
        Cli::Codex => "2DC432GLL2",
    };
    format!(
        "anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists \
         and certificate leaf[field.1.2.840.113635.100.6.1.13] exists \
         and certificate leaf[subject.OU] = \"{team}\""
    )
}

impl CodeCheck for SystemCodeCheck {
    #[cfg(target_os = "macos")]
    fn genuine(&self, cli: Cli, program: &Path) -> Result<(), String> {
        let wrong = || "the program's code signature".to_owned();
        // The system's own tool by its full path, with nothing inherited.
        let output = std::process::Command::new("/usr/bin/codesign")
            .args(["--verify", "--strict"])
            .arg(format!("-R={}", requirement(cli)))
            .arg(program)
            .env_clear()
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|_| wrong())?;
        output.status.success().then_some(()).ok_or_else(wrong)
    }

    #[cfg(not(target_os = "macos"))]
    fn genuine(&self, _cli: Cli, _program: &Path) -> Result<(), String> {
        Ok(())
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    /// The requirement names the maker's team, and nothing the Mac would
    /// have to ask Apple about.
    #[test]
    fn the_requirement_names_the_makers_team_and_needs_no_network() {
        let claude = requirement(Cli::Claude);
        assert!(claude.contains("certificate leaf[subject.OU] = \"Q6L2SF6YDW\""));
        assert!(claude.starts_with("anchor apple generic and "));
        assert!(requirement(Cli::Codex).contains("subject.OU] = \"2DC432GLL2\""));
        for cli in Cli::ALL {
            assert!(!requirement(cli).contains("notarized"));
            assert_ne!(requirement(cli), requirement(Cli::ALL[1 - cli as usize]));
        }
    }

    /// An unsigned file doesn't pass, nor a program with Apple's own
    /// signature, which is no Developer ID, nor a missing one.
    #[test]
    fn only_the_makers_signature_passes() {
        let folder = tempfile::tempdir().unwrap();
        let script = folder.path().join("claude");
        std::fs::write(&script, "#!/bin/sh\necho 9.9.9\n").unwrap();
        for cli in Cli::ALL {
            assert!(SystemCodeCheck.genuine(cli, &script).is_err());
            assert!(
                SystemCodeCheck
                    .genuine(cli, Path::new("/usr/bin/true"))
                    .is_err()
            );
            assert!(
                SystemCodeCheck
                    .genuine(cli, &folder.path().join("missing"))
                    .is_err()
            );
        }
    }
}
