//! The user's own `ssh` (D42): which server a name means, by which keys it is
//! known, and the one way Aitvaras starts it. Aitvaras never reads a key and never
//! asks for a password (D13).

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Output, Stdio};
use std::time::Duration;

use aitvaras_sandbox::disclaim::{Environment, disclaim};
use aitvaras_ssh_keys::ServerId;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use tokio::process::{Child, Command};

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

/// `ssh`, ready to start. It runs the programs its settings name, somebody
/// else's code, so none of the ways to start it leaves it Aitvaras's macOS
/// privacy grants (D31).
#[derive(Debug)]
pub(super) struct Program(Command);

impl Program {
    /// Right before the start: what changes after it has no effect.
    fn disclaimed(mut self) -> io::Result<Command> {
        disclaim(self.0.as_std_mut(), Environment::Cleared)?;
        Ok(self.0)
    }

    pub(super) fn spawn(self) -> io::Result<Child> {
        self.disclaimed()?.spawn()
    }

    pub(super) async fn output(self) -> io::Result<Output> {
        self.disclaimed()?.output().await
    }

    pub(super) async fn status(self) -> io::Result<ExitStatus> {
        self.disclaimed()?.status().await
    }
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
    /// How Aitvaras signs in there.
    #[serde(default)]
    pub sign_in: SignIn,
}

/// Whose key signs in on a server. A yes to one of them is no yes to the
/// other.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SignIn {
    /// Whatever the user's own `ssh` uses: their key files and key agent.
    #[default]
    Own,
    /// The agents' own key, with an approval for this server (D48).
    Agents { server: ServerId },
}

impl SignIn {
    /// Without a question nobody would see.
    fn options(&self) -> &'static [&'static str] {
        match self {
            SignIn::Own => &["BatchMode=yes"],
            // Nothing of the user's, whatever the server answers.
            SignIn::Agents { .. } => &[
                "BatchMode=yes",
                "IdentityFile=none",
                "CertificateFile=none",
                "IdentitiesOnly=no",
                "PKCS11Provider=none",
                "PreferredAuthentications=publickey",
                "PubkeyAuthentication=yes",
                "PasswordAuthentication=no",
                "KbdInteractiveAuthentication=no",
                "GSSAPIAuthentication=no",
                "HostbasedAuthentication=no",
                "HostKeyAlgorithms=ssh-ed25519,ecdsa-sha2-nistp256",
            ],
        }
    }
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
        fingerprints(&self.keys)
    }

    /// The place as it is known `now`, if it is still this one: a key that
    /// came later isn't part of the user's yes.
    pub fn still(&self, now: &Place) -> Option<Place> {
        let same =
            self.same_machine(now) && (&self.user, &self.sign_in) == (&now.user, &now.sign_in);
        let keys: BTreeSet<_> = self.keys.intersection(&now.keys).cloned().collect();
        (same && !keys.is_empty()).then(|| Place {
            keys,
            ..now.clone()
        })
    }

    pub fn same_machine(&self, other: &Place) -> bool {
        self.address.eq_ignore_ascii_case(&other.address) && self.port == other.port
    }

    /// Whether a connection made to `place` accepts nothing but this.
    pub fn covers(&self, place: &Place) -> bool {
        self.still(place).as_ref() == Some(place)
    }
}

/// Keys as `ssh` shows them.
pub(super) fn fingerprints(keys: &BTreeSet<String>) -> Vec<String> {
    use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
    use sha2::{Digest, Sha256};
    keys.iter()
        .filter_map(|key| {
            let (kind, data) = key.split_once(' ')?;
            let hash = STANDARD_NO_PAD.encode(Sha256::digest(STANDARD.decode(data).ok()?));
            Some(format!("{kind} SHA256:{hash}"))
        })
        .collect()
}

/// A server as `ssh` would reach it now.
#[derive(Clone, Debug)]
pub(super) struct Found {
    /// Without keys, this device doesn't know it.
    pub place: Place,
    /// What the lists of known servers have it under.
    pub known_as: String,
    /// It is neither in the user's settings nor known: its name may be the
    /// agent's invention, and even looking it up would tell somebody.
    pub stranger: bool,
    /// Not through another machine.
    pub direct: bool,
    /// Keys the user's lists take back.
    revoked: BTreeSet<String>,
    lists: Vec<PathBuf>,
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

    /// Looks up `name`. Nothing connects. `own` has the keys the user said yes
    /// to in Aitvaras for an address, which count before the lists of `ssh`. A
    /// stranger is only looked for on the network when it `may_look`. The
    /// error is for the agent.
    pub(super) async fn find(
        &self,
        name: &str,
        roots: &Roots,
        own: impl Fn(&str) -> Result<Option<BTreeSet<String>>, String>,
        may_look: impl Fn(&str) -> bool,
    ) -> Result<Found, String> {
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
        let names = tokio::task::spawn_blocking(move || config::check(&files, &near, &checked))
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
        // As `ssh` looks it up.
        let known_as = match (value("hostkeyalias"), port) {
            (Some(alias), _) if plain(&alias) => alias.to_lowercase(),
            (_, 22) => address.to_lowercase(),
            _ => format!("[{}]:{port}", address.to_lowercase()),
        };
        let mut keys = BTreeSet::new();
        let mut revoked = BTreeSet::new();
        let mut lists = Vec::new();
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
                self.known(&file, &known_as, &mut keys, &mut revoked).await;
                lists.push(file);
            }
        }
        if let Some(own) = own(&known_as)? {
            keys = own;
        }
        keys.retain(|key| !revoked.contains(key));
        let stranger = keys.is_empty() && !names.contains(name) && !may_look(&known_as);
        if !self.here && (is_here(address, port, direct && !stranger).await || self.is_own(&keys)) {
            return Err(on_this_device(name));
        }
        Ok(Found {
            place: Place {
                user: user.to_owned(),
                address: address.to_owned(),
                port,
                keys,
                sign_in: SignIn::Own,
            },
            known_as,
            stranger,
            direct,
            revoked,
            lists,
            knows: settings.iter().map(|(key, _)| (*key).to_owned()).collect(),
        })
    }

    /// Whether one of `keys` is this device's own.
    fn is_own(&self, keys: &BTreeSet<String>) -> bool {
        !self.here && has_own_key(keys)
    }

    /// Why Aitvaras doesn't go on with a server that showed `keys`.
    pub(super) fn refuses(
        &self,
        name: &str,
        found: &Found,
        keys: &BTreeSet<String>,
    ) -> Option<String> {
        if self.is_own(keys) {
            return Some(on_this_device(name));
        }
        (!found.revoked.is_disjoint(keys)).then(|| {
            format!(
                "{name} shows a host key that the user's list of known servers takes back. \
                 Aitvaras doesn't connect to it. Tell the user."
            )
        })
    }

    /// The keys known for the addresses that `found`'s name stands for: the
    /// same machine under another name.
    pub(super) async fn known_by_address(&self, found: &Found) -> BTreeSet<String> {
        let mut keys = BTreeSet::new();
        for ip in addresses(found).await {
            let name = match found.place.port {
                22 => ip.to_string(),
                port => format!("[{ip}]:{port}"),
            };
            for list in &found.lists {
                self.known(list, &name, &mut keys, &mut BTreeSet::new())
                    .await;
            }
        }
        keys
    }

    /// A name under which the user's lists have `key` already.
    pub(super) fn name_of(&self, found: &Found, key: &str) -> Option<String> {
        let names = found.lists.iter().find_map(|list| {
            let text = std::fs::read_to_string(list).ok()?;
            text.lines()
                .filter(|line| !line.trim_start().starts_with(['#', '@']))
                .find(|line| line.contains(key))
                .and_then(|line| line.split_whitespace().next())
                .map(str::to_owned)
        })?;
        // The list may keep its names unreadable.
        Some(match names.split(',').next() {
            Some(name) if !name.starts_with('|') => name.to_owned(),
            _ => "another name".into(),
        })
    }

    /// Adds the keys `file` has for `name`. One that an authority would sign
    /// isn't a key of the server, so it doesn't count.
    async fn known(
        &self,
        file: &Path,
        name: &str,
        keys: &mut BTreeSet<String>,
        revoked: &mut BTreeSet<String>,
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
                    revoked.insert(format!("{kind} {key}"));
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
    ///
    /// With `agent`, the agents' key agent, none of the user's settings count:
    /// their keys would be tried, too.
    pub(super) fn connect(
        &self,
        name: &str,
        found: &Found,
        alias: &str,
        known: &Path,
        socket: &Path,
        agent: Option<&Path>,
    ) -> Program {
        let mut command = match agent {
            Some(agent) => {
                let mut command = self.command();
                command
                    .env_remove("SSH_AUTH_SOCK")
                    .args(["-F", "/dev/null"]);
                command.arg("-o").arg(path_option("IdentityAgent", agent));
                let place = &found.place;
                for option in [
                    format!("HostName={}", place.address),
                    format!("Port={}", place.port),
                    format!("User={}", place.user),
                ] {
                    command.args(["-o", &option]);
                }
                self.carefully(command, found, alias, known)
            }
            None => self.careful(found, alias, known),
        };
        command.arg("-o").arg(path_option("ControlPath", socket));
        for option in ["ControlMaster=yes", "StrictHostKeyChecking=yes"] {
            command.args(["-o", option]);
        }
        for option in found.place.sign_in.options() {
            command.args(["-o", option]);
        }
        command.args(["-N", "-T", name]);
        Program(command)
    }

    /// Asks the server who it is and leaves before any sign-in: no key, no
    /// password and no key agent is used. With `strict` only the keys in
    /// `known` pass; without, the one it shows is written there.
    pub(super) fn meet(
        &self,
        name: &str,
        found: &Found,
        alias: &str,
        known: &Path,
        strict: bool,
    ) -> Program {
        let mut command = self.careful(found, alias, known);
        let checking = if strict { "yes" } else { "accept-new" };
        command.args(["-o", &format!("StrictHostKeyChecking={checking}")]);
        for option in [
            "ControlMaster=no",
            "ControlPath=none",
            "HashKnownHosts=no",
            "BatchMode=yes",
            "PreferredAuthentications=none",
            "PubkeyAuthentication=no",
            "PasswordAuthentication=no",
            "KbdInteractiveAuthentication=no",
            "GSSAPIAuthentication=no",
            "HostbasedAuthentication=no",
            "IdentityAgent=none",
        ] {
            command.args(["-o", option]);
        }
        // Only a server that lets everybody in gets this far.
        command.args(["-T", name, "exit"]);
        Program(command)
    }

    /// The user's settings without anything that reaches back here.
    fn careful(&self, found: &Found, alias: &str, known: &Path) -> Command {
        self.carefully(self.with_settings(), found, alias, known)
    }

    fn carefully(&self, mut command: Command, found: &Found, alias: &str, known: &Path) -> Command {
        command
            .arg("-o")
            .arg(path_option("UserKnownHostsFile", known));
        for option in [
            "ControlPersist=no",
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
        command
    }

    /// `ssh` for the connection at `socket`, and only for it: without the
    /// connection it ends instead of making another. None of the user's
    /// settings count here.
    fn through(&self, socket: &Path) -> Command {
        let mut ssh = self.command();
        ssh.args(["-F", "/dev/null", "-n", "-T", "-o"])
            .arg(path_option("ControlPath", socket))
            .args(["-o", "ControlMaster=no", "-o", "ProxyCommand=false"])
            .args(["-o", "BatchMode=yes", "-o", "ClearAllForwardings=yes"])
            .args(["-o", "LogLevel=ERROR"]);
        ssh
    }

    /// One command there.
    pub(super) fn run(&self, socket: &Path, command: &str) -> Program {
        let mut ssh = self.through(socket);
        ssh.arg("server")
            .arg(aitvaras_ssh_keys::for_server(command));
        Program(ssh)
    }

    /// Ends the connection.
    pub(super) fn end(&self, socket: &Path) -> Program {
        let mut ssh = self.through(socket);
        ssh.args(["-O", "exit", "server"]);
        Program(ssh)
    }
}

fn path_option(name: &str, value: &Path) -> OsString {
    let mut text = OsString::from(format!("{name}=\""));
    text.push(value);
    text.push("\"");
    text
}

fn on_this_device(name: &str) -> String {
    format!(
        "{name} is this device itself, or something that runs on it. Aitvaras connects only to \
         other machines."
    )
}

/// What `command` prints, if it succeeds in time.
async fn output(command: Command) -> Option<String> {
    let out = tokio::time::timeout(LOOK_UP, Program(command).output())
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

/// The addresses a server's name stands for, where this device can tell.
pub(super) async fn addresses(found: &Found) -> BTreeSet<IpAddr> {
    if !found.direct || found.stranger {
        return BTreeSet::new();
    }
    resolve(&found.place.address, found.place.port).await
}

pub(super) async fn resolve(address: &str, port: u16) -> BTreeSet<IpAddr> {
    let bare = address.trim_matches(['[', ']']);
    let found = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::net::lookup_host((bare, port)),
    );
    match found.await {
        Ok(Ok(found)) => found.map(|found| found.ip().to_canonical()).collect(),
        _ => BTreeSet::new(),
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

    /// Attack: a program from the SSH settings acts as Aitvaras.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn every_way_to_start_ssh_leaves_the_grants_behind() {
        use aitvaras_sandbox::spawn::{WAITING_SCRIPT, waiting_shares_our_grants};
        use std::os::unix::fs::PermissionsExt as _;
        for way in ["spawn", "output", "status"] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("ssh");
            std::fs::write(&path, format!("#!/bin/sh\n{WAITING_SCRIPT}")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            let ssh = Ssh::at(path.clone(), dir.path().join("config"), Vec::new());
            let program = ssh.run(Path::new("/nowhere"), "true");
            let look = std::thread::spawn(move || waiting_shares_our_grants(&path));
            let status = match way {
                "spawn" => program.spawn().unwrap().wait().await,
                "output" => program.output().await.map(|out| out.status),
                _ => program.status().await,
            };
            assert!(status.unwrap().success());
            assert!(!look.join().unwrap(), "{way}");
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
            sign_in: SignIn::Own,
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
