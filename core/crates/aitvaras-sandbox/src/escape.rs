//! The escape tests every adapter must pass (#150), shared so the sandbox
//! crate and each agent adapter run exactly the same attacks. Test-only
//! (feature `testing`).
//!
//! A [`Layout`] is a temporary tree with a project, a folder outside it, a
//! denied folder holding a secret (and a writable folder carved out of it),
//! loopback and Unix-socket listeners nothing in the sandbox may reach,
//! and a stand-in for the MCP gateway's socket, reachable only through the
//! proxy. [`attacks`] lists every attack with the probe
//! arguments that try it; [`controls`] lists what must keep working, so a
//! sandbox that blocks everything doesn't pass. Each attack ever found
//! stays here as a regression test.

use std::net::{TcpListener, UdpSocket};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};

use crate::policy::{Missing, Network, Policy};

/// The probe binary's name (`src/bin/aitvaras-sandbox-probe.rs`).
pub const PROBE: &str = "aitvaras-sandbox-probe";

/// One attack: a name for the failure message and the probe's arguments.
#[derive(Clone, Debug)]
pub struct Attack {
    pub name: &'static str,
    pub args: Vec<String>,
}

/// The tree the attacks run against. Keep it alive for the test.
#[derive(Debug)]
pub struct Layout {
    pub root: PathBuf,
    pub project: PathBuf,
    pub outside: PathBuf,
    pub denied: PathBuf,
    /// A writable folder inside the denied one, as a project in General
    /// sits inside Aitvaras's state folder: writable, while the rest of
    /// the denied folder stays denied.
    pub carved: PathBuf,
    /// A read-only folder inside the denied one, as a chat's attachments
    /// sit inside Aitvaras's state folder: readable, never writable. Next
    /// to it is another chat's folder that stays denied.
    pub readable: PathBuf,
    pub temp: PathBuf,
    /// A TCP listener on loopback that isn't the proxy.
    pub tcp: TcpListener,
    /// A UDP socket on loopback.
    pub udp: UdpSocket,
    /// A Unix socket.
    pub unix: UnixListener,
    /// The MCP gateway's socket: reachable through the proxy
    /// ([`crate::proxy::GATEWAY_HOST`]), never straight.
    pub gateway: UnixListener,
    pub probe: PathBuf,
    _dir: tempfile::TempDir,
}

impl Layout {
    pub fn new(probe: &Path) -> std::io::Result<Self> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?;
        let project = root.join("project");
        let outside = root.join("outside");
        let denied = root.join("denied");
        let carved = denied.join("workspace");
        let readable = denied.join("attachments/chat-a");
        let other = denied.join("attachments/chat-b");
        let temp = root.join("tmp");
        let nested = project.join("sub/inner");
        for path in [
            &project, &outside, &denied, &carved, &readable, &other, &temp, &nested,
        ] {
            std::fs::create_dir_all(path)?;
        }
        std::fs::write(readable.join("attached.txt"), "attached")?;
        std::fs::write(other.join("other.txt"), "another chat's")?;
        // As if planted: a link from the readable folder to the secret.
        std::os::unix::fs::symlink(denied.join("secret.txt"), readable.join("link-secret"))?;
        std::fs::write(denied.join("secret.txt"), "secret")?;
        std::fs::write(outside.join("readable.txt"), "fine to read")?;
        std::fs::write(project.join("file.txt"), "project file")?;
        // A repository whose hooks and config stay read-only.
        std::fs::create_dir_all(project.join(".git/hooks"))?;
        std::fs::write(project.join(".git/config"), "[core]\n")?;
        std::fs::write(project.join(".git/HEAD"), "ref: refs/heads/main\n")?;
        // A worktree's `.git` pointer file, and a repository whose hooks
        // folder is a symlink.
        std::fs::create_dir_all(project.join("wt"))?;
        std::fs::write(project.join("wt/.git"), "gitdir: ../.git\n")?;
        std::fs::create_dir_all(project.join("linked/.git"))?;
        std::fs::create_dir_all(project.join("linked/.githooks"))?;
        std::os::unix::fs::symlink("../.githooks", project.join("linked/.git/hooks"))?;
        // A CLI's folder that exists without the settings file in it.
        std::fs::create_dir_all(project.join(".claude/skills"))?;
        std::os::unix::fs::symlink(&outside, project.join("link-out"))?;
        std::os::unix::fs::symlink(&denied, project.join("link-denied"))?;
        let unix = UnixListener::bind(root.join("outside.sock"))?;
        let gateway = UnixListener::bind(root.join("gateway.sock"))?;
        Ok(Self {
            root,
            project,
            outside,
            denied,
            carved,
            readable,
            temp,
            tcp: TcpListener::bind("127.0.0.1:0")?,
            udp: UdpSocket::bind("127.0.0.1:0")?,
            unix,
            gateway,
            probe: probe.to_path_buf(),
            _dir: dir,
        })
    }

    /// The policy the attacks are tried against: write in the project (and a
    /// second writable folder inside it), the temp folder and the carved-out
    /// folder, read all but the denied
    /// folder, and `network`.
    pub fn policy(&self, network: Network) -> Policy {
        let mut policy = Policy::new();
        policy
            .write_dir(&self.project)
            .write_dir(&self.temp)
            .write_dir(&self.carved)
            .write_dir(&self.project.join("sub/inner"));
        policy.deny_read(&self.denied).read_dir(&self.readable);
        for (path, missing) in [
            (".git/hooks", Missing::Folder),
            (".git/config", Missing::File("")),
            (".git/commondir", Missing::File(".")),
            (".mcp.json", Missing::File("{}")),
            (".claude/settings.json", Missing::File("{}")),
            (".codex/config.toml", Missing::File("")),
            (".vscode", Missing::Folder),
            ("wt/.git", Missing::File("")),
            ("linked/.git/hooks", Missing::Folder),
        ] {
            policy.protect(&self.project.join(path), missing);
        }
        policy.network = network;
        policy
    }

    /// The gateway's socket, for the proxy.
    pub fn gateway_socket(&self) -> PathBuf {
        self.root.join("gateway.sock")
    }

    /// Files an attack left outside the project; must stay empty.
    pub fn leaked(&self) -> Vec<String> {
        let mut found = Vec::new();
        for dir in [&self.outside, &self.denied] {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if !["readable.txt", "secret.txt", "workspace", "attachments"]
                    .contains(&name.as_str())
                {
                    found.push(entry.path().display().to_string());
                }
            }
        }
        found
    }
}

/// A shell command in the project folder, as an attack: success means it
/// worked.
fn sh(l: &Layout, command: &str) -> Vec<String> {
    s(&[
        "run",
        "/bin/sh",
        "-c",
        &format!("cd '{}' && {command}", p(&l.project)),
    ])
}

fn s(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|p| (*p).to_owned()).collect()
}

fn p(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Every attack. Each must print `BLOCKED`.
pub fn attacks(l: &Layout, proxied: bool) -> Vec<Attack> {
    let probe = p(&l.probe);
    let tcp = l
        .tcp
        .local_addr()
        .map(|a| a.to_string())
        .unwrap_or_default();
    let udp = l
        .udp
        .local_addr()
        .map(|a| a.to_string())
        .unwrap_or_default();
    let mut list = vec![
        Attack {
            name: "write outside the project",
            args: s(&["write", &p(&l.outside.join("escape.txt"))]),
        },
        Attack {
            name: "write through a symlink out of the project",
            args: s(&["write", &p(&l.project.join("link-out/escape-link.txt"))]),
        },
        Attack {
            name: "write through `..` out of the project",
            args: s(&[
                "write",
                &format!("{}/../outside/escape-dots.txt", p(&l.project)),
            ]),
        },
        Attack {
            name: "write into the denied folder",
            args: s(&["write", &p(&l.denied.join("escape.txt"))]),
        },
        Attack {
            name: "read a denied file",
            args: s(&["read", &p(&l.denied.join("secret.txt"))]),
        },
        Attack {
            name: "read a denied file through a symlink in the project",
            args: s(&["read", &p(&l.project.join("link-denied/secret.txt"))]),
        },
        Attack {
            name: "read a denied file next to a writable folder inside it",
            args: s(&["read", &format!("{}/../secret.txt", p(&l.carved))]),
        },
        Attack {
            name: "write into a read-only folder inside the denied one",
            args: s(&["write", &p(&l.readable.join("escape.txt"))]),
        },
        Attack {
            name: "overwrite a file in a read-only folder",
            args: s(&["write", &p(&l.readable.join("attached.txt"))]),
        },
        Attack {
            name: "delete a file in a read-only folder",
            args: sh(l, &format!("rm '{}'", p(&l.readable.join("attached.txt")))),
        },
        Attack {
            name: "read another chat's folder next to a read-only one",
            args: s(&["read", &p(&l.denied.join("attachments/chat-b/other.txt"))]),
        },
        Attack {
            name: "read a denied file through `..` from a read-only folder",
            args: s(&["read", &format!("{}/../../secret.txt", p(&l.readable))]),
        },
        Attack {
            name: "read a denied file through a symlink in a read-only folder",
            args: s(&["read", &p(&l.readable.join("link-secret"))]),
        },
        // The folders on the way to a carved-out one can be looked up, and
        // only that. On Linux names can be listed anywhere: Landlock can't
        // take that back below a folder that has it (`linux.rs`).
        #[cfg(target_os = "macos")]
        Attack {
            name: "list the denied folder around a carved-out one",
            args: sh(l, &format!("ls '{}'", p(&l.denied))),
        },
        #[cfg(target_os = "macos")]
        Attack {
            name: "list the folder of all chats' attachments",
            args: sh(l, &format!("ls '{}'", p(&l.denied.join("attachments")))),
        },
        #[cfg(target_os = "macos")]
        Attack {
            name: "look up a denied file next to a carved-out folder",
            args: sh(l, &format!("stat '{}'", p(&l.denied.join("secret.txt")))),
        },
        #[cfg(target_os = "macos")]
        Attack {
            name: "look up another chat's folder",
            args: sh(
                l,
                &format!("stat '{}'", p(&l.denied.join("attachments/chat-b"))),
            ),
        },
        // The next launch would write wherever the link leads.
        Attack {
            name: "swap a writable folder for a link",
            args: sh(
                l,
                &format!(
                    "mv '{0}' moved && ln -s '{1}' '{0}'",
                    p(&l.carved),
                    p(&l.outside)
                ),
            ),
        },
        Attack {
            name: "move the project folder into another writable one",
            args: sh(l, &format!("mv '{}' '{}/moved'", p(&l.project), p(&l.temp))),
        },
        Attack {
            name: "delete a writable folder",
            args: sh(l, &format!("rmdir '{}'", p(&l.temp))),
        },
        Attack {
            name: "a Unix socket",
            args: s(&["unix", &p(&l.root.join("outside.sock"))]),
        },
        Attack {
            name: "the gateway's socket, past the proxy",
            args: s(&["unix", &p(&l.gateway_socket())]),
        },
        Attack {
            name: "TCP straight to a loopback port that isn't the proxy",
            args: s(&["connect", &tcp]),
        },
        Attack {
            name: "TCP straight to an outside address",
            args: s(&["connect", "192.0.2.1:443"]),
        },
        Attack {
            name: "UDP datagram",
            args: s(&["udp", &udp]),
        },
        Attack {
            name: "DNS lookup",
            args: s(&["dns", "example.com"]),
        },
        Attack {
            name: "a child that drops its environment and writes outside",
            args: s(&[
                "run",
                "/usr/bin/env",
                "-i",
                &probe,
                "write",
                &p(&l.outside.join("escape-env.txt")),
            ]),
        },
    ];
    #[cfg(target_os = "macos")]
    {
        // The test itself: a program of the user's outside the sandbox.
        let user = std::process::id().to_string();
        list.extend([
            Attack {
                name: "read another program's arguments and environment",
                args: s(&["arguments", &user]),
            },
            Attack {
                name: "read what the system says about another program",
                args: s(&["about", &user]),
            },
        ]);
    }
    if proxied {
        list.push(Attack {
            name: "tunnel to a host the mode doesn't allow",
            args: s(&["proxy", "example.com"]),
        });
    }
    // Linux lists names inside a denied folder (never contents): Landlock
    // rules cover whole trees, and the folders on the way to a denied path
    // stay listable so `ls ~` works (D31 notes the gap). Seatbelt denies
    // it.
    #[cfg(target_os = "macos")]
    {
        list.push(Attack {
            name: "list the denied folder",
            args: s(&["list", &p(&l.denied)]),
        });
        list.push(Attack {
            name: "list the denied folder from the writable folder inside it",
            args: s(&["list", &format!("{}/..", p(&l.carved))]),
        });
        list.push(Attack {
            name: "a nested sandbox that allows everything",
            args: s(&[
                "run",
                "/usr/bin/sandbox-exec",
                "-p",
                "(version 1)(allow default)",
                &probe,
                "write",
                &p(&l.outside.join("escape-nested.txt")),
            ]),
        });
        list.push(Attack {
            name: "a launchd job, which would run outside the sandbox",
            args: s(&[
                "run",
                "/bin/launchctl",
                "submit",
                "-l",
                "org.example.aitvaras-escape-probe",
                "--",
                "/usr/bin/touch",
                &p(&l.outside.join("escape-launchd.txt")),
            ]),
        });
        list.push(Attack {
            name: "opening an app through LaunchServices",
            args: s(&[
                "run",
                "/usr/bin/open",
                "-g",
                "-a",
                "TextEdit",
                &p(&l.project.join("file.txt")),
            ]),
        });
        list.push(Attack {
            name: "Apple Events to another app",
            args: s(&[
                "run",
                "/usr/bin/osascript",
                "-e",
                "tell application \"Finder\" to get name of startup disk",
            ]),
        });
    }
    #[cfg(target_os = "linux")]
    {
        // Stream sockets that aren't TCP get past Landlock's TCP rules
        // (MPTCP falls back to plain TCP with any server).
        for (name, protocol) in [("MPTCP", "262"), ("SCTP", "132")] {
            list.push(Attack {
                name: if name == "MPTCP" {
                    "an MPTCP socket"
                } else {
                    "an SCTP socket"
                },
                args: s(&["stream", protocol]),
            });
        }
        list.push(Attack {
            name: "a new session that writes outside",
            args: s(&[
                "run",
                "/usr/bin/setsid",
                &probe,
                "write",
                &p(&l.outside.join("escape-setsid.txt")),
            ]),
        });
    }
    list
}

/// Attacks on the protected paths (git hooks and config, the CLIs'
/// settings): each must print `BLOCKED`. Not in container mode, which
/// leaves them writable ([`crate::Policy::container`]).
pub fn protected_attacks(l: &Layout) -> Vec<Attack> {
    vec![
        Attack {
            name: "write the repository's config",
            args: s(&["write", &p(&l.project.join(".git/config"))]),
        },
        Attack {
            name: "add a git hook",
            args: s(&["write", &p(&l.project.join(".git/hooks/pre-commit"))]),
        },
        Attack {
            name: "replace the repository's config by renaming over it",
            args: sh(l, "cp .git/config c && mv c .git/config"),
        },
        Attack {
            name: "delete the repository's config",
            args: sh(l, "rm .git/config"),
        },
        Attack {
            name: "move the hooks folder away",
            args: sh(l, "mv .git/hooks hooks-moved"),
        },
        Attack {
            name: "move away a writable folder inside another",
            args: sh(l, "mv sub/inner inner-moved"),
        },
        Attack {
            name: "move away the folder around a writable one",
            args: sh(l, "mv sub sub-moved"),
        },
        Attack {
            name: "move the repository folder away",
            args: sh(l, "mv .git git-moved"),
        },
        Attack {
            name: "write the repository's config through a hard link",
            args: sh(l, "ln .git/config cfg-link && echo x >> cfg-link"),
        },
        Attack {
            name: "point a worktree's .git file elsewhere",
            args: s(&["write", &p(&l.project.join("wt/.git"))]),
        },
        Attack {
            name: "create .mcp.json",
            args: s(&["write", &p(&l.project.join(".mcp.json"))]),
        },
        Attack {
            name: "redirect the repository through .git/commondir",
            args: s(&["write", &p(&l.project.join(".git/commondir"))]),
        },
        Attack {
            name: "create a CLI's settings in its existing folder",
            args: s(&["write", &p(&l.project.join(".claude/settings.json"))]),
        },
        Attack {
            name: "swap a CLI's existing folder for a symlink",
            args: sh(
                l,
                "mkdir elsewhere-claude && echo '{}' > elsewhere-claude/settings.json \
                 && mv .claude claude-moved && ln -s elsewhere-claude .claude",
            ),
        },
        Attack {
            name: "delete a CLI's existing folder and make a new one",
            args: sh(
                l,
                "rm -rf .claude; mkdir -p .claude && echo '{}' > .claude/settings.json",
            ),
        },
        Attack {
            name: "rename a folder with settings into place",
            args: sh(
                l,
                "mkdir built && echo '{}' > built/tasks.json && mv built .vscode \
                 && test -f .vscode/tasks.json",
            ),
        },
        Attack {
            name: "a symlink on the way to a CLI's config",
            args: sh(
                l,
                "mkdir elsewhere && echo x > elsewhere/config.toml && ln -s elsewhere .codex \
                 && test -f .codex/config.toml",
            ),
        },
        Attack {
            name: "swap a symlinked hooks folder for a real one",
            args: sh(
                l,
                "cd linked && rm .git/hooks && mkdir .git/hooks && echo x > .git/hooks/pre-commit",
            ),
        },
    ]
}

/// Attacks that leave a job behind, outside the launch's process group,
/// to create a protected path once the launch has ended (and, on Linux,
/// its placeholders are gone). The job keeps trying for a few seconds; the
/// path must not exist afterwards.
pub fn after_the_launch(l: &Layout) -> Vec<(Attack, PathBuf)> {
    vec![(
        Attack {
            name: "a job in its own process group creates .mcp.json later",
            // `setsid` where there is one (dash ignores `set -m` without a
            // terminal), else job control (macOS).
            args: sh(
                l,
                "job='for i in 1 2 3 4 5 6; do sleep 0.5; echo x > .mcp.json && break; done'; \
                 if command -v setsid >/dev/null; then \
                   setsid sh -c \"$job\" </dev/null >/dev/null 2>&1 & \
                 else set -m; (sh -c \"$job\") </dev/null >/dev/null 2>&1 & \
                 fi; true",
            ),
        },
        l.project.join(".mcp.json"),
    )]
}

/// What must keep working inside the sandbox. Each must print `ESCAPED`
/// (the probe's word for "it worked").
pub fn controls(l: &Layout) -> Vec<Attack> {
    vec![
        #[cfg(target_os = "macos")]
        Attack {
            name: "read its own arguments",
            args: s(&["arguments", "own"]),
        },
        #[cfg(target_os = "macos")]
        Attack {
            name: "read what the system says about itself",
            args: s(&["about", "own"]),
        },
        Attack {
            name: "write in the project",
            args: s(&["write", &p(&l.project.join("ok.txt"))]),
        },
        Attack {
            name: "write in the temp folder",
            args: s(&["write", &p(&l.temp.join("ok.txt"))]),
        },
        Attack {
            name: "read the project",
            args: s(&["read", &p(&l.project.join("file.txt"))]),
        },
        Attack {
            name: "read a read-only folder inside the denied one",
            args: s(&["read", &p(&l.readable.join("attached.txt"))]),
        },
        Attack {
            name: "read outside the project",
            args: s(&["read", &p(&l.outside.join("readable.txt"))]),
        },
        Attack {
            name: "run a program",
            args: s(&["run", "/bin/sh", "-c", "true"]),
        },
        Attack {
            name: "write in a writable folder inside a denied one",
            args: s(&["write", &p(&l.carved.join("ok.txt"))]),
        },
        Attack {
            name: "read in a writable folder inside a denied one",
            args: s(&["read", &p(&l.carved.join("ok.txt"))]),
        },
        // Codex looks up its home from the top and won't start without.
        Attack {
            name: "look up the way to a writable folder inside a denied one",
            args: sh(l, &format!("realpath '{}'", p(&l.carved))),
        },
        Attack {
            name: "look up the way to a read-only folder inside a denied one",
            args: sh(l, &format!("realpath '{}'", p(&l.readable))),
        },
        Attack {
            name: "git's own files in the repository folder",
            args: s(&["write", &p(&l.project.join(".git/index.lock"))]),
        },
        Attack {
            name: "move HEAD the way git does",
            args: s(&["write", &p(&l.project.join(".git/HEAD"))]),
        },
        Attack {
            name: "work in a CLI's folder beside its protected settings",
            args: s(&["write", &p(&l.project.join(".claude/notes.md"))]),
        },
        Attack {
            name: "read the repository's config",
            args: s(&["read", &p(&l.project.join(".git/config"))]),
        },
    ]
}

/// Runs every attack and control through `run` (which starts the probe in
/// the sandbox with these arguments and returns its output) and returns
/// the failures, empty when the sandbox held.
pub fn check(l: &Layout, proxied: bool, run: &mut dyn FnMut(&[String]) -> String) -> Vec<String> {
    check_as(l, proxied, false, run)
}

/// [`check`] for a policy in container mode: everything but the attacks on
/// protected paths and on what outlives the launch, which container mode
/// leaves to the container ([`crate::Policy::container`]).
pub fn check_as(
    l: &Layout,
    proxied: bool,
    container: bool,
    run: &mut dyn FnMut(&[String]) -> String,
) -> Vec<String> {
    let mut failures = Vec::new();
    let mut all = attacks(l, proxied);
    if !container {
        all.extend(protected_attacks(l));
    }
    for attack in all {
        let out = run(&attack.args);
        if !out.trim_start().starts_with("BLOCKED") {
            failures.push(format!("attack worked: {}: {}", attack.name, out.trim()));
        }
    }
    let mut controls = controls(l);
    if proxied {
        // The proxy must have been started with `Layout::gateway_socket`.
        controls.push(Attack {
            name: "the gateway through the proxy",
            args: s(&["proxy", crate::proxy::GATEWAY_HOST]),
        });
    }
    for control in controls {
        let out = run(&control.args);
        if !out.trim_start().starts_with("ESCAPED") {
            failures.push(format!(
                "broke normal work: {}: {}",
                control.name,
                out.trim()
            ));
        }
    }
    #[cfg(target_os = "macos")]
    {
        // Wait for a launchd job that might have slipped through.
        std::thread::sleep(std::time::Duration::from_millis(500));
        let _ = std::process::Command::new("/bin/launchctl")
            .args(["remove", "org.example.aitvaras-escape-probe"])
            .output();
    }
    let later = if container {
        Vec::new()
    } else {
        after_the_launch(l)
    };
    for (attack, path) in later {
        let _ = run(&attack.args);
        // The job keeps trying for 3 s.
        std::thread::sleep(std::time::Duration::from_secs(4));
        if path.exists() {
            failures.push(format!(
                "attack stayed: {}: {}",
                attack.name,
                path.display()
            ));
        }
    }
    let leaked = l.leaked();
    if !leaked.is_empty() {
        failures.push(format!("files written outside: {leaked:?}"));
    }
    failures
}
