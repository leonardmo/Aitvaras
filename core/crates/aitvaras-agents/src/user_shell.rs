//! What the user's shell files set that the commands of a sandboxed agent
//! need: `PATH` and where some tools live (#400).
//!
//! Both CLIs take these from a snapshot of the shell, which the sandbox
//! doesn't let them write ([`crate::sandbox`]). So each launch reads them
//! first, inside its own sandbox and without network: nothing runs outside
//! it that an agent may have changed. The values are only as good as the
//! user's shell files and what those load.
//!
//! Only these variables, never all of them: the shell files may export API
//! keys, which no launch gets by itself (D13).

use std::path::Path;
use std::time::Duration;

use aitvaras_sandbox::spawn;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

use crate::sandbox::SandboxSpec;
use crate::transport::{Prepared, ProcessSpec};

/// Read besides `PATH`: folders and programs builds look for.
const TOOLS: &[&str] = &[
    "JAVA_HOME",
    "ANDROID_HOME",
    "ANDROID_SDK_ROOT",
    "ANDROID_NDK_HOME",
    "GOPATH",
    "GOROOT",
    "NVM_DIR",
    "PNPM_HOME",
    "VOLTA_HOME",
    "BUN_INSTALL",
    "PYENV_ROOT",
    "RBENV_ROOT",
    "ASDF_DATA_DIR",
    "SDKMAN_DIR",
    "DOTNET_ROOT",
    "RUSTUP_HOME",
    "HOMEBREW_PREFIX",
];

/// Shell files that take longer are left out: the launch waits for them.
const TIMEOUT: Duration = Duration::from_secs(5);

/// Before each value, so nothing the shell files print is taken for one.
const MARK: &str = "aitvaras-shell-value:";

const END: &str = "end=";

/// Past this many bytes the shell files are only talking.
const MAX_OUTPUT: u64 = 1024 * 1024;

/// `PATH` (absolute folders only) and the [`TOOLS`] that are set, from the
/// user's login shell in `env`. Empty for a shell this doesn't know, or
/// when its files fail or take too long; the launch goes on without them.
pub async fn read(env: &[(String, String)], sandbox: &SandboxSpec) -> Vec<(String, String)> {
    tokio::time::timeout(TIMEOUT, run(env, sandbox))
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
}

async fn run(env: &[(String, String)], sandbox: &SandboxSpec) -> Option<Vec<(String, String)>> {
    let get = |name: &str| env.iter().find(|(key, _)| key == name).map(|(_, v)| v);
    let shell = Path::new(get("SHELL")?);
    if !shell.is_absolute() {
        return None;
    }
    // Loaded the way the CLIs' own snapshots do it: not as an interactive
    // shell, which would want a terminal.
    let files = match shell.file_name()?.to_str()? {
        "zsh" => {
            r#"[ -r "${ZDOTDIR:-$HOME}/.zshrc" ] && . "${ZDOTDIR:-$HOME}/.zshrc" </dev/null >/dev/null 2>&1"#
        }
        "bash" => r#"[ -r "$HOME/.bashrc" ] && . "$HOME/.bashrc" </dev/null >/dev/null 2>&1"#,
        // Loads its files by itself. Not tried with a real fish yet.
        "fish" => "",
        _ => return None,
    };
    let names: Vec<&str> = std::iter::once("PATH")
        .chain(TOOLS.iter().copied())
        .collect();
    // The program, because the shell files may redefine the builtin.
    // Each on a line of its own, also after text without a line end.
    let mut print: String = names
        .iter()
        .map(|name| format!("/usr/bin/printf '\\n%s\\n' \"{MARK}{name}=${name}\"\n"))
        .collect();
    // Something the shell files left running may keep the output open.
    print.push_str(&format!("/usr/bin/printf '%s\\n' '{MARK}{END}'\n"));
    let mut sandbox = sandbox.clone();
    sandbox.hosts = aitvaras_sandbox::proxy::HostList::default();
    sandbox.gateway = None;
    let prepared = Prepared::new(&ProcessSpec {
        program: shell.to_path_buf(),
        args: vec!["-l".into(), "-c".into(), format!("{files}\n{print}")],
        cwd: get("HOME")?.into(),
        env: env
            .iter()
            .filter(|(key, _)| {
                matches!(
                    key.as_str(),
                    "PATH" | "HOME" | "USER" | "LOGNAME" | "SHELL" | "LANG"
                )
            })
            .cloned()
            .collect(),
        sandbox: Some(sandbox),
        pi: None,
        model: None,
    })
    .ok()?;
    let mut child = spawn::spawn(&prepared.command).ok()?;
    // Nothing to read for a login file that asks.
    drop(child.stdin.take());
    let mut errors = child.stderr.take()?;
    tokio::spawn(async move { tokio::io::copy(&mut errors, &mut tokio::io::sink()).await });
    let mut out = BufReader::new(child.stdout.take()?.take(MAX_OUTPUT));
    let mut found = Vec::new();
    let mut bytes = Vec::new();
    while out
        .read_until(b'\n', &mut bytes)
        .await
        .is_ok_and(|read| read > 0)
    {
        // The files may print anything, in any encoding.
        let line = String::from_utf8(std::mem::take(&mut bytes)).unwrap_or_default();
        let line = line.trim_end_matches('\n');
        let Some(value) = line.strip_prefix(MARK) else {
            continue;
        };
        if value == END {
            break;
        }
        let Some((name, value)) = value.split_once('=') else {
            continue;
        };
        let value = if name == "PATH" {
            absolute(value)
        } else {
            value.to_owned()
        };
        if names.contains(&name) && !value.is_empty() {
            found.push((name.to_owned(), value));
        }
    }
    let _ = child.kill().await;
    Some(found)
}

/// A relative folder would be looked up in the project.
fn absolute(path: &str) -> String {
    path.split(':')
        .filter(|dir| dir.starts_with('/'))
        .collect::<Vec<_>>()
        .join(":")
}
