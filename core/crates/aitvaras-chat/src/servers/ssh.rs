//! The user's own `ssh` (D42): which server a name means, by which keys it is
//! known, and the one way Aitvaras starts it. Aitvaras never reads a key and never
//! asks for a password (D13).

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use tokio::process::Command;

use super::config::{self, Roots};

const LOOK_UP: Duration = Duration::from_secs(20);

/// What `ssh` needs of Aitvaras's environment.
const PASSED: &[&str] = &["PATH", "HOME", "USER", "LOGNAME", "TMPDIR", "SSH_AUTH_SOCK"];

/// `ssh` and its settings. Tests point it at a stand-in or at settings of
/// their own.
#[derive(Clone, Debug)]
pub struct Ssh {
    program: PathBuf,
    /// Settings instead of the user's and the system's.
    settings: Option<PathBuf>,
    env: Vec<(String, String)>,
    /// A server on this device is fine: tests have no other.
    here: bool,
}

impl Default for Ssh {
    fn default() -> Self {
        Ssh {
            program: "/usr/bin/ssh".into(),
            settings: None,
            env: Vec::new(),
            here: false,
        }
    }
}

/// What the user's yes is bound to: this machine, as this user.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub user: String,
    pub address: String,
    pub port: u16,
    /// The keys it may show, as `type base64`.
    pub keys: BTreeSet<String>,
}

impl Place {
    /// `alex@home.example.net`, for the card.
    pub fn shown(&self) -> String {
        let port = match self.port {
            22 => String::new(),
            port => format!(", port {port}"),
        };
        format!("{}@{}{port}", self.user, self.address)
    }

    /// As `ssh` shows them.
    pub fn fingerprints(&self) -> Vec<String> {
        use sha2::{Digest, Sha256};
        self.keys
            .iter()
            .filter_map(|key| {
                let (kind, data) = key.split_once(' ')?;
                let data = base64::engine::general_purpose::STANDARD
                    .decode(data)
                    .ok()?;
                let hash =
                    base64::engine::general_purpose::STANDARD_NO_PAD.encode(Sha256::digest(data));
                Some(format!("{kind} SHA256:{hash}"))
            })
            .collect()
    }

    /// The place as it is known `now`, if it is still this one: a key that
    /// came later isn't part of the user's yes.
    pub fn still(&self, now: &Place) -> Option<Place> {
        let same = (&self.user, &self.address, self.port) == (&now.user, &now.address, now.port);
        let keys: BTreeSet<_> = self.keys.intersection(&now.keys).cloned().collect();
        (same && !keys.is_empty()).then(|| Place {
            keys,
            ..now.clone()
        })
    }

    /// Whether a connection made to `place` accepts nothing but this.
    pub fn covers(&self, place: &Place) -> bool {
        self.still(place).as_ref() == Some(place)
    }
}

/// A server as `ssh` would reach it now.
#[derive(Clone, Debug)]
pub(super) struct Found {
    pub place: Place,
    /// The settings this version of `ssh` has: it stops at an unknown one.
    knows: BTreeSet<String>,
}

/// A name the agent may give: one word that can't be an option, a user, a
/// port or an address with either.
pub(super) fn is_name(name: &str) -> bool {
    (1..=253).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

impl Ssh {
    /// Another program, or the real one with settings of its own.
    pub fn at(program: PathBuf, settings: PathBuf, env: Vec<(String, String)>) -> Self {
        Ssh {
            program,
            settings: Some(settings),
            env,
            here: false,
        }
    }

    /// Also servers on this device, for a test's own.
    #[doc(hidden)]
    pub fn also_here(mut self) -> Self {
        self.here = true;
        self
    }

    fn home(&self) -> PathBuf {
        let own = self.env.iter().find(|(key, _)| key == "HOME");
        match own {
            Some((_, home)) => home.into(),
            None => std::env::var_os("HOME").unwrap_or_default().into(),
        }
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        command
            .env_clear()
            .envs(std::env::vars().filter(|(key, _)| PASSED.contains(&key.as_str())))
            .envs(self.env.iter().cloned())
            // Not in the project, where a file could speak for itself.
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        command
    }

    fn with_settings(&self) -> Command {
        let mut command = self.command();
        if let Some(settings) = &self.settings {
            command.arg("-F").arg(settings);
        }
        command
    }

    /// Looks up `name`. Nothing connects. The error is for the agent.
    pub(super) async fn find(&self, name: &str, roots: &Roots) -> Result<Found, String> {
        if !is_name(name) {
            return Err(
                "`server` is one plain name, as in the user's SSH settings: no user, port or \
                 option."
                    .into(),
            );
        }
        let home = self.home();
        let files = match &self.settings {
            Some(file) => vec![(file.clone(), file.parent().unwrap_or(file).to_owned())],
            None => vec![
                (home.join(".ssh/config"), home.join(".ssh")),
                ("/etc/ssh/ssh_config".into(), "/etc/ssh".into()),
            ],
        };
        // Before `ssh` reads them: they may name a program it runs at once.
        let (checked, near) = (roots.clone(), home.clone());
        tokio::task::spawn_blocking(move || config::check(&files, &near, &checked))
            .await
            .map_err(|_| "The SSH settings can't be checked.".to_owned())??;

        let mut command = self.with_settings();
        command.args(["-G", name]);
        let text = output(command)
            .await
            .ok_or("ssh doesn't understand the user's settings for this server.")?;
        let settings: Vec<(&str, &str)> = text
            .lines()
            .filter_map(|line| line.split_once(' '))
            .collect();
        let value = |key: &str| {
            let found = settings.iter().find(|(name, _)| *name == key);
            found.map(|(_, value)| value.trim())
        };
        let plain = |text: &&str| {
            !text.is_empty() && !text.starts_with('-') && text.bytes().all(|b| b.is_ascii_graphic())
        };
        let unclear = || format!("ssh doesn't say where {name} is.");
        let user = value("user").filter(plain).ok_or_else(unclear)?;
        let address = value("hostname").filter(plain).ok_or_else(unclear)?;
        let port: u16 = value("port")
            .and_then(|port| port.parse().ok())
            .ok_or_else(unclear)?;
        let direct = ["proxyjump", "proxycommand"]
            .iter()
            .all(|key| value(key).is_none_or(|value| value == "none"));
        if !self.here && is_here(address, port, direct).await {
            return Err(on_this_device(name));
        }
        // As `ssh` looks it up.
        let known_as = match (value("hostkeyalias"), port) {
            (Some(alias), _) if plain(&alias) => alias.to_lowercase(),
            (_, 22) => address.to_lowercase(),
            _ => format!("[{}]:{port}", address.to_lowercase()),
        };
        let mut keys = BTreeSet::new();
        let mut refused = BTreeSet::new();
        for key in ["userknownhostsfile", "globalknownhostsfile"] {
            for file in value(key).unwrap_or_default().split(' ') {
                let file = match file.strip_prefix("~/") {
                    Some(rest) => home.join(rest),
                    None => PathBuf::from(file),
                };
                if !file.is_absolute() {
                    continue;
                }
                if roots.reach(&file) {
                    return Err(format!(
                        "The list of known servers ({}) is where agents can change it. Aitvaras \
                         doesn't connect with it.",
                        file.display()
                    ));
                }
                self.known(&file, &known_as, &mut keys, &mut refused).await;
            }
        }
        keys.retain(|key| !refused.contains(key));
        if keys.is_empty() {
            return Err(format!(
                "This device doesn't know {name}'s host key yet, so Aitvaras can't tell whether it \
                 is the right server. The user can connect to it once themself in a terminal \
                 (`ssh {name}`) and check its fingerprint. Then ask again."
            ));
        }
        if !self.here && has_own_key(&keys) {
            return Err(on_this_device(name));
        }
        Ok(Found {
            place: Place {
                user: user.to_owned(),
                address: address.to_owned(),
                port,
                keys,
            },
            knows: settings.iter().map(|(key, _)| (*key).to_owned()).collect(),
        })
    }

    /// Adds the keys `file` has for `name`. One that an authority would sign
    /// isn't a key of the server, so it doesn't count.
    async fn known(
        &self,
        file: &Path,
        name: &str,
        keys: &mut BTreeSet<String>,
        refused: &mut BTreeSet<String>,
    ) {
        let mut command = Command::new("/usr/bin/ssh-keygen");
        command
            .env_clear()
            .current_dir("/")
            .args(["-F", name, "-f"])
            .arg(file)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        // It fails when the file has no such server.
        let Some(text) = output(command).await else {
            return;
        };
        for line in text.lines().filter(|line| !line.starts_with('#')) {
            let words: Vec<&str> = line.split_whitespace().collect();
            match words[..] {
                ["@revoked", _, kind, key, ..] => {
                    refused.insert(format!("{kind} {key}"));
                }
                [marker, ..] if marker.starts_with('@') => {}
                [_, kind, key, ..] => {
                    keys.insert(format!("{kind} {key}"));
                }
                _ => {}
            }
        }
    }

    /// The connection to `found` that commands then go through. It accepts
    /// only the keys in `known`, a file with those of the place for `alias`.
    /// What the user's settings say about anything that reaches back to this
    /// device is turned off: options here come before theirs.
    pub(super) fn connect(
        &self,
        name: &str,
        found: &Found,
        alias: &str,
        known: &Path,
        socket: &Path,
    ) -> Command {
        let mut command = self.with_settings();
        let mut option = |name: &str, value: &Path| {
            let mut text = OsString::from(format!("{name}=\""));
            text.push(value);
            text.push("\"");
            command.arg("-o").arg(text);
        };
        option("UserKnownHostsFile", known);
        option("ControlPath", socket);
        for option in [
            "ControlMaster=yes",
            "ControlPersist=no",
            "StrictHostKeyChecking=yes",
            "GlobalKnownHostsFile=/dev/null",
            "UpdateHostKeys=no",
            "VerifyHostKeyDNS=no",
            "NoHostAuthenticationForLocalhost=no",
            "CheckHostIP=no",
            "ClearAllForwardings=yes",
            "ForwardAgent=no",
            "ForwardX11=no",
            "ForwardX11Trusted=no",
            "Tunnel=no",
            "PermitLocalCommand=no",
            "RemoteCommand=none",
            "RequestTTY=no",
            "ConnectTimeout=15",
            "ServerAliveInterval=15",
            "ServerAliveCountMax=3",
            "LogLevel=ERROR",
        ] {
            command.args(["-o", option]);
        }
        command.args(["-o", &format!("HostKeyAlias={alias}")]);
        for (option, value) in [
            ("NoHostAuthenticationForProxyCommand", "no"),
            ("KnownHostsCommand", "none"),
            ("ForkAfterAuthentication", "no"),
        ] {
            if found.knows.contains(&option.to_lowercase()) {
                command.args(["-o", &format!("{option}={value}")]);
            }
        }
        for option in SIGN_IN {
            command.args(["-o", option]);
        }
        command.args(["-N", "-T", name]);
        command
    }

    /// `ssh` for the connection at `socket`, and only for it: without the
    /// connection it ends instead of making another. None of the user's
    /// settings count here.
    fn through(&self, socket: &Path) -> Command {
        let mut path = OsString::from("ControlPath=\"");
        path.push(socket);
        path.push("\"");
        let mut ssh = self.command();
        ssh.args(["-F", "/dev/null", "-n", "-T", "-o"])
            .arg(path)
            .args(["-o", "ControlMaster=no", "-o", "ProxyCommand=false"])
            .args(["-o", "BatchMode=yes", "-o", "ClearAllForwardings=yes"])
            .args(["-o", "LogLevel=ERROR"]);
        ssh
    }

    /// One command there.
    pub(super) fn run(&self, socket: &Path, command: &str) -> Command {
        let mut ssh = self.through(socket);
        ssh.arg("server")
            .arg(format!("exec /bin/sh -c {}", quoted(command)));
        ssh
    }

    /// Ends the connection.
    pub(super) fn end(&self, socket: &Path) -> Command {
        let mut ssh = self.through(socket);
        ssh.args(["-O", "exit", "server"]);
        ssh
    }
}

/// How the user signs in: with their keys and key agent as they are set up,
/// and without a question nobody would see. Another way, such as a key in the
/// device's secure chip, goes in its place.
const SIGN_IN: &[&str] = &["BatchMode=yes"];

fn on_this_device(name: &str) -> String {
    format!(
        "{name} is this device itself, or something that runs on it. Aitvaras connects only to \
         other machines."
    )
}

/// `command` as one word for whatever shell the user has there: quotes and
/// backslashes stand outside of the quotes, which every shell reads alike.
fn quoted(command: &str) -> String {
    let mut out = String::with_capacity(command.len() + 16);
    let mut open = false;
    for c in command.chars() {
        let bare = matches!(c, '\'' | '\\');
        if bare == open {
            out.push('\'');
            open = !open;
        }
        if bare {
            out.push('\\');
        }
        out.push(c);
    }
    if open {
        out.push('\'');
    }
    if out.is_empty() { "''".into() } else { out }
}

/// What `command` prints, if it succeeds in time.
async fn output(mut command: Command) -> Option<String> {
    let out = tokio::time::timeout(LOOK_UP, command.output())
        .await
        .ok()?
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    out.status.success().then_some(text)
}

/// Whether an address is this device: a virtual machine or container here
/// often shares its files, so none of those either.
async fn is_here(address: &str, port: u16, direct: bool) -> bool {
    let bare = address.trim_matches(['[', ']']).trim_end_matches('.');
    if bare.eq_ignore_ascii_case("localhost") || bare.to_ascii_lowercase().ends_with(".localhost") {
        return true;
    }
    if let Ok(ip) = bare.parse::<IpAddr>() {
        return is_own(ip);
    }
    // Behind another machine the name means what it means there.
    if !direct {
        return false;
    }
    let found = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::net::lookup_host((bare, port)),
    );
    match found.await {
        Ok(Ok(mut found)) => found.any(|found| is_own(found.ip())),
        // `ssh` won't find it either.
        _ => false,
    }
}

/// Only one of the device's own addresses can be listened on.
fn is_own(ip: IpAddr) -> bool {
    let ip = ip.to_canonical();
    ip.is_loopback() || ip.is_unspecified() || std::net::UdpSocket::bind((ip, 0)).is_ok()
}

/// Whether one of `keys` is this device's own: then some address, a tunnel or
/// a jump leads back here.
fn has_own_key(keys: &BTreeSet<String>) -> bool {
    std::fs::read_dir("/etc/ssh")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".pub"))
        .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
        .any(|text| {
            let mut words = text.split_whitespace();
            matches!((words.next(), words.next()),
                (Some(kind), Some(key)) if keys.contains(&format!("{kind} {key}")))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_one_plain_word() {
        for fine in ["home", "home.example.net", "192.0.2.7", "a_b-c"] {
            assert!(is_name(fine), "{fine}");
        }
        let long = "a".repeat(254);
        for bad in [
            "",
            "-oProxyCommand=touch x",
            "-F/x",
            "alex@home",
            "home:22",
            "ssh://home",
            "home -v",
            "home\n",
            "home;ls",
            "$(x)",
            "::1",
            "[::1]",
            "hömé",
            "home\u{200b}",
            ".home",
            "*",
            &long,
        ] {
            assert!(!is_name(bad), "{bad:?}");
        }
    }

    /// Whatever the login shell there is, `sh` gets exactly the command.
    #[test]
    fn a_command_arrives_as_it_is_in_every_shell() {
        let commands = [
            "",
            "echo hi",
            r"printf '%s\n' 'a b' \\ \' \$x",
            "a'\\''b\\",
            "$(touch x) `y` !! {a,b} ~ * # \" ;& |\n\tnext",
            "''\\\\''",
        ];
        for shell in ["/bin/sh", "/bin/bash", "/bin/zsh", "/bin/dash"] {
            if !Path::new(shell).exists() {
                continue;
            }
            for command in commands {
                let out = std::process::Command::new(shell)
                    .args(["-c", &format!("printf %s {}", quoted(command))])
                    .output()
                    .unwrap();
                assert_eq!(String::from_utf8_lossy(&out.stdout), command, "{shell}");
            }
        }
    }

    #[test]
    fn this_device_is_found_under_its_addresses() {
        for own in [
            "127.0.0.1",
            "127.9.9.9",
            "::1",
            "0.0.0.0",
            "::ffff:127.0.0.1",
        ] {
            assert!(is_own(own.parse().unwrap()), "{own}");
        }
        assert!(!is_own("192.0.2.7".parse().unwrap()));
    }

    #[test]
    fn a_place_stays_the_same_only_with_a_key_of_the_yes() {
        let place = |user: &str, keys: &[&str]| Place {
            user: user.into(),
            address: "192.0.2.7".into(),
            port: 22,
            keys: keys.iter().map(|key| (*key).to_owned()).collect(),
        };
        let yes = place("alex", &["a 1", "b 2"]);
        assert_eq!(yes.still(&yes), Some(yes.clone()));
        let later = place("alex", &["b 2", "c 3"]);
        assert_eq!(yes.still(&later), Some(place("alex", &["b 2"])));
        assert_eq!(yes.still(&place("alex", &["c 3"])), None);
        assert_eq!(yes.still(&place("root", &["a 1"])), None);
        let moved = Place {
            address: "192.0.2.8".into(),
            ..yes.clone()
        };
        assert_eq!(yes.still(&moved), None);
    }
}
