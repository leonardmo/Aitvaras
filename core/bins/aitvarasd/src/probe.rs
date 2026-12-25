//! Setup probe: which agent CLIs this machine has, and the official install
//! command for each missing one (`docs/ARCHITECTURE.md`, "Server peer").

use std::path::{Path, PathBuf};

use aitvaras_peer::ToolProbe;

struct Known {
    name: &'static str,
    install: Option<&'static str>,
    docs: &'static str,
}

/// The CLIs agents use, with their makers' own install instructions.
const KNOWN: &[Known] = &[
    Known {
        name: "claude",
        install: Some("curl -fsSL https://claude.ai/install.sh | bash"),
        docs: "https://code.claude.com/docs/en/setup",
    },
    Known {
        name: "codex",
        install: Some("npm install -g @openai/codex"),
        docs: "https://github.com/openai/codex",
    },
    Known {
        name: "gh",
        // Distribution-specific; the official page has one per system.
        install: None,
        docs: "https://github.com/cli/cli/blob/trunk/docs/install_linux.md",
    },
];

/// Probes `PATH` plus the per-user folders installers use, which a systemd
/// user service's `PATH` often lacks.
pub fn probe(path: Option<&std::ffi::OsStr>, home: Option<&Path>) -> Vec<ToolProbe> {
    let mut dirs: Vec<PathBuf> = path
        .map(|p| std::env::split_paths(p).collect())
        .unwrap_or_default();
    if let Some(home) = home {
        dirs.push(home.join(".local/bin"));
        dirs.push(home.join(".npm-global/bin"));
    }
    KNOWN
        .iter()
        .map(|k| {
            let found = dirs.iter().any(|d| is_executable(&d.join(k.name)));
            ToolProbe {
                name: k.name.to_owned(),
                found,
                install: if found {
                    None
                } else {
                    k.install.map(str::to_owned)
                },
                docs: k.docs.to_owned(),
                models: Vec::new(),
            }
        })
        .collect()
}

/// [`probe`] for this process's environment.
pub fn probe_here() -> Vec<ToolProbe> {
    let path = std::env::var_os("PATH");
    let home = std::env::var_os("HOME").map(PathBuf::from);
    probe(path.as_deref(), home.as_deref())
}

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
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

/// The version of the Pi that came with this server, once it has started
/// here; the error says what is wrong.
pub fn pi() -> Result<String, String> {
    use aitvaras_agents::{pi_release, probe::version};
    let program = pi_release::bundled().ok_or(
        "missing in this install. Run the release's install.sh again, or switch on \"Update on \
         its own\" for this server",
    )?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    // An empty home folder, so nothing of the user's own Pi is read.
    let home = tempfile::tempdir().map_err(|e| format!("no temporary folder: {e}"))?;
    let env = [("HOME".to_owned(), home.path().display().to_string())];
    match runtime.block_on(version(&program, &env)) {
        Some(found) if found == pi_release::version() => Ok(found),
        Some(found) => Err(format!("it is {found}, not {}", pi_release::version())),
        None => Err(format!("{} doesn't start here", program.display())),
    }
}

/// Whether each found CLI is signed in, through the device page's own
/// check (`InstalledLogins`); `None` where the check couldn't run.
pub fn sign_ins() -> Vec<(&'static str, Option<&'static str>)> {
    use aitvaras_agents::login::LoginCli;
    use aitvaras_viewmodels::logins::{InstalledLogins, LoginRunner, SignInState};
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return Vec::new();
    };
    let logins = InstalledLogins::from_environment();
    LoginCli::ALL
        .iter()
        .map(|cli| {
            let state = runtime.block_on(logins.check(*cli, None)).state;
            let word = match state {
                SignInState::SignedIn => Some("signed in"),
                SignInState::SignedOut => {
                    Some("signed out: aitvarasd login, or Sign In on the Mac")
                }
                SignInState::ApiKey => Some("API key"),
                SignInState::Missing => None,
                SignInState::Unknown => Some("sign-in couldn't be checked"),
            };
            (cli.program(), word)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_clis_come_with_their_install_command() {
        let empty = tempfile::tempdir().expect("dir");
        let probes = probe(Some(empty.path().as_os_str()), None);
        assert_eq!(probes.len(), 3);
        assert!(probes.iter().all(|p| !p.found));
        let claude = probes.iter().find(|p| p.name == "claude").expect("claude");
        assert!(
            claude
                .install
                .as_deref()
                .is_some_and(|c| c.contains("claude.ai/install.sh"))
        );
        let gh = probes.iter().find(|p| p.name == "gh").expect("gh");
        assert!(gh.install.is_none() && gh.docs.starts_with("https://"));
    }

    #[cfg(unix)]
    #[test]
    fn found_in_path_or_the_users_local_bin_and_only_if_executable() {
        use std::os::unix::fs::PermissionsExt;
        let bin = tempfile::tempdir().expect("dir");
        let home = tempfile::tempdir().expect("dir");
        let codex = bin.path().join("codex");
        std::fs::write(&codex, "#!/bin/sh\n").expect("write");
        std::fs::set_permissions(&codex, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        // Not executable: doesn't count.
        std::fs::write(bin.path().join("gh"), "").expect("write");
        let local = home.path().join(".local/bin");
        std::fs::create_dir_all(&local).expect("dir");
        let claude = local.join("claude");
        std::fs::write(&claude, "#!/bin/sh\n").expect("write");
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).expect("chmod");

        let probes = probe(Some(bin.path().as_os_str()), Some(home.path()));
        let found: Vec<(&str, bool)> = probes.iter().map(|p| (p.name.as_str(), p.found)).collect();
        assert_eq!(found, [("claude", true), ("codex", true), ("gh", false)]);
        assert!(probes[0].install.is_none());
    }
}
