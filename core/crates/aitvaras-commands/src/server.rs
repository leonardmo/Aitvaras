//! What a command does on one of the user's servers (D39): whether it only
//! looks, and which of the few things it does that always ask.
//!
//! Two different checks. **Looking** is an allow-list on the strict splitter
//! (`split.rs`), like the read check of this device: a program nobody
//! listed changes something. **What always asks** is a list over the walk the
//! warnings use (`scan.rs`), which looks into scripts, wrappers and loops; what
//! that walk can't follow is [`ServerRisk::Unreadable`] and asks as well.
//! The second is a seatbelt: a script on the server can do anything, and only
//! its name is seen.

use crate::place::Place;
use crate::reads::{self, Reads};
use crate::scan::{Code, OnServer, Scan, code, is_shell};
use crate::split::{self, Command, Word};
use crate::words;

/// Something on a server the user is always asked about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ServerRisk {
    WipesDisk,
    DeletesData,
    Restarts,
    Security,
    Secrets,
    SendsData,
    OtherComputer,
    /// Its form hides what it does.
    Unreadable,
}

impl ServerRisk {
    pub const ALL: [ServerRisk; 8] = [
        ServerRisk::WipesDisk,
        ServerRisk::DeletesData,
        ServerRisk::Restarts,
        ServerRisk::Security,
        ServerRisk::Secrets,
        ServerRisk::SendsData,
        ServerRisk::OtherComputer,
        ServerRisk::Unreadable,
    ];

    /// For the card: what can happen.
    pub fn words(self) -> &'static str {
        match self {
            ServerRisk::WipesDisk => "Wipes or formats a disk",
            ServerRisk::DeletesData => "Deletes data",
            ServerRisk::Restarts => "Restarts or shuts down",
            ServerRisk::Security => "Changes security settings",
            ServerRisk::Secrets => "Reads passwords or keys",
            ServerRisk::SendsData => "Sends data away",
            ServerRisk::OtherComputer => "Goes on to another computer",
            ServerRisk::Unreadable => "Aitvaras can't tell what it does",
        }
    }
}

/// What [`on_server`] made of a command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerCommand {
    /// Every part of it is known to only read.
    pub looks: bool,
    pub risks: Vec<ServerRisk>,
}

/// Judges a command that runs in `/bin/sh` on a server.
pub fn on_server(command: &str) -> ServerCommand {
    if crate::is_too_long(command) {
        return ServerCommand {
            looks: false,
            risks: vec![ServerRisk::Unreadable],
        };
    }
    if let Some(secrets) = looks(command) {
        return ServerCommand {
            looks: true,
            risks: secrets.then_some(ServerRisk::Secrets).into_iter().collect(),
        };
    }
    ServerCommand {
        looks: false,
        risks: Scan::on_server(command),
    }
}

// MARK: Looking

/// Whether `command` reads secrets, if it only looks.
fn looks(command: &str) -> Option<bool> {
    let parts = split::commands(command)?;
    let place = Place::default();
    let mut reads = Reads::new(&place);
    // Where relative paths start: the login's home.
    let mut folder = Some(HOME.to_owned());
    let mut secrets = false;
    for part in &parts {
        let part = without_sudo(part)?;
        if !part.redirects.iter().all(reads::redirect) {
            return None;
        }
        let (name, args) = part.program().1.split_first()?;
        if !name.is_fixed() || part.end == split::End::Background {
            return None;
        }
        if !listed(&name.text, args)? && !reads.command(&part) {
            return None;
        }
        secrets |= part.redirects.iter().any(|redirect| {
            redirect.operator == "<" && reveals(&redirect.to.text, folder.as_deref())
        });
        let texts: Vec<&str> = args.iter().map(|word| word.text.as_str()).collect();
        secrets |= reads_secrets(&name.text, &texts, folder.as_deref(), true);
        if matches!(name.text.as_str(), "cd" | "pushd" | "popd") {
            folder = match texts.as_slice() {
                [] => Some(HOME.to_owned()),
                [to] if !to.starts_with(['-', '+']) => Some(resolved(to, folder.as_deref())),
                _ => None,
            };
        }
    }
    (!parts.is_empty()).then_some(secrets)
}

/// The command `sudo -n …` runs; the same one without `sudo`.
fn without_sudo(command: &Command) -> Option<Command> {
    let (nots, words) = command.program();
    let mut words = words;
    if words
        .first()
        .is_some_and(|word| word.is_fixed() && word.text == "sudo")
    {
        words = &words[1..];
        if words.first().is_some_and(|word| word.text == "-n") {
            words = &words[1..];
        }
        // Any other option, or an assignment, isn't followed.
        if words
            .first()
            .is_none_or(|word| word.text.starts_with('-') || word.text.contains('='))
        {
            return None;
        }
    }
    let mut plain = command.clone();
    plain.words = command.words[..nots].iter().chain(words).cloned().collect();
    Some(plain)
}

/// Options a program may be given while it only looks.
struct Options {
    /// Short ones, alone or together (`-tlnp`).
    short: &'static str,
    /// Short ones with a value, attached or next.
    valued: &'static str,
    long: &'static [&'static str],
    /// Long ones with a value, after `=` or next.
    long_valued: &'static [&'static str],
}

const NONE: Options = Options {
    short: "",
    valued: "",
    long: &[],
    long_valued: &[],
};

impl Options {
    /// The words that are neither options nor their values. `None` with an
    /// option that isn't listed, or one a file name could turn into.
    fn operands<'w>(&self, args: &'w [Word]) -> Option<Vec<&'w str>> {
        let mut found = Vec::new();
        let mut at = 0;
        while let Some(word) = args.get(at) {
            at += 1;
            let text = word.text.as_str();
            if !word.is_fixed() {
                return None;
            }
            if let Some(long) = text.strip_prefix("--") {
                let (name, value) = match long.split_once('=') {
                    Some((name, _)) => (name, true),
                    None => (long, false),
                };
                if self.long_valued.contains(&name) {
                    at += usize::from(!value);
                } else if value || !self.long.contains(&name) {
                    return None;
                }
            } else if let Some(flags) = text.strip_prefix('-').filter(|flags| !flags.is_empty()) {
                for (index, flag) in flags.char_indices() {
                    if self.valued.contains(flag) {
                        at += usize::from(index + flag.len_utf8() == flags.len());
                        break;
                    }
                    if !self.short.contains(flag) {
                        return None;
                    }
                }
            } else {
                found.push(text);
            }
        }
        // A value that isn't there.
        (at <= args.len()).then_some(found)
    }
}

const SYSTEMCTL: Options = Options {
    short: "lar",
    valued: "ntpo",
    long: &[
        "no-pager",
        "full",
        "all",
        "failed",
        "plain",
        "no-legend",
        "user",
        "system",
        "recursive",
        "reverse",
        "after",
        "before",
        "quiet",
    ],
    long_valued: &["type", "state", "lines", "output", "property"],
};
const JOURNALCTL: Options = Options {
    short: "exrakqb",
    valued: "unptogSU",
    long: &[
        "no-pager",
        "list-boots",
        "disk-usage",
        "reverse",
        "catalog",
        "all",
        "dmesg",
        "utc",
        "no-hostname",
        "quiet",
        "user",
        "system",
        "boot",
        "no-full",
        "header",
    ],
    long_valued: &[
        "unit",
        "lines",
        "since",
        "until",
        "priority",
        "identifier",
        "output",
        "grep",
        "facility",
        "user-unit",
    ],
};
const DOCKER: Options = Options {
    short: "aqstl",
    valued: "nf",
    long: &[
        "all",
        "quiet",
        "no-trunc",
        "size",
        "no-stream",
        "timestamps",
        "latest",
        "services",
        "digests",
    ],
    long_valued: &[
        "format", "filter", "tail", "since", "until", "last", "status",
    ],
};
const COMPOSE: Options = Options {
    short: "",
    valued: "fp",
    long: &[],
    long_valued: &["file", "project-name", "project-directory", "profile"],
};
const KUBECTL: Options = Options {
    short: "Aw",
    valued: "nolc",
    long: &[
        "all-namespaces",
        "show-labels",
        "previous",
        "no-headers",
        "containers",
    ],
    long_valued: &[
        "namespace",
        "output",
        "selector",
        "tail",
        "since",
        "container",
        "sort-by",
    ],
};
const LIST: Options = Options {
    short: "abcdefghiklmnprstuvxACDEFHILNPSTUVW46",
    valued: "o",
    long: &[
        "all",
        "human-readable",
        "json",
        "bytes",
        "tree",
        "forest",
        "sort",
        "listening",
        "numeric",
        "tcp",
        "udp",
        "processes",
        "wide",
        "si",
        "total",
        "no-legend",
        "real",
        "pretty",
        "help",
        "version",
    ],
    long_valued: &["output", "type", "ppid", "pid", "columns"],
};

/// Whether the program only looks with these arguments, for those that aren't
/// on this device's own list of reads. `Some(false)`: the other list says.
/// `None`: never.
fn listed(name: &str, args: &[Word]) -> Option<bool> {
    let texts: Vec<&str> = args.iter().map(|word| word.text.as_str()).collect();
    let sub = |options: &Options, wanted: &[&str]| {
        options
            .operands(args)
            .is_some_and(|operands| operands.first().is_some_and(|sub| wanted.contains(sub)))
    };
    let plain = |options: &Options| options.operands(args).is_some();
    let looks = match name {
        // On the other list, and shows every variable, passwords among them.
        "printenv" => return None,
        "uptime" | "free" | "ps" | "who" | "w" | "last" | "ss" | "lsblk" | "lscpu" | "lsusb"
        | "lspci" | "nproc" | "arch" | "findmnt" | "netstat" | "vmstat" | "iostat" | "sensors"
        | "groups" | "getent" => plain(&LIST),
        "lsof" => plain(&Options {
            short: "nPltUi",
            valued: "pcu",
            ..NONE
        }),
        "hostname" => matches!(texts.as_slice(), [] | ["-f" | "-I" | "-i" | "-s" | "-d"]),
        "date" => texts
            .iter()
            .all(|arg| arg.starts_with('+') || matches!(*arg, "-u" | "-R" | "-Is")),
        "sleep" => matches!(texts.as_slice(), [time] if time.parse::<u32>().is_ok_and(|s| s <= 60)),
        "dmesg" => plain(&Options {
            short: "THkxu",
            valued: "l",
            long: &["ctime", "human", "nopager"],
            long_valued: &["level"],
        }),
        "top" => texts.contains(&"-b") || texts.contains(&"-bn1"),
        "tac" => args
            .iter()
            .all(|word| !word.text.starts_with('-') && !word.glob),
        // Only lines of a file: `sed` has commands that write and run.
        "sed" => matches!(args, [quiet, lines, files @ ..]
            if quiet.text == "-n" && lines.is_fixed() && is_line_range(&lines.text)
                && files.iter().all(|word| !word.text.starts_with('-') && !word.glob)),
        "systemctl" => {
            plain(&SYSTEMCTL)
                && (texts.contains(&"--failed")
                    || sub(
                        &SYSTEMCTL,
                        &[
                            "status",
                            "is-active",
                            "is-enabled",
                            "is-failed",
                            "list-units",
                            "list-unit-files",
                            "list-timers",
                            "list-sockets",
                            "list-dependencies",
                            "cat",
                            "show",
                        ],
                    ))
        }
        "journalctl" => plain(&JOURNALCTL),
        "docker" | "podman" => docker(args, &texts),
        "docker-compose" => compose(args),
        "zpool" => sub(&LIST, &["status", "list", "get"]),
        "zfs" => sub(&LIST, &["list", "get"]),
        "dpkg" => {
            matches!(texts.first(), Some(&("-l" | "-L" | "-s" | "-S" | "--list")))
                && args[1..]
                    .iter()
                    .all(|word| !word.text.starts_with('-') && !word.glob)
        }
        "apt" => {
            matches!(
                texts.first(),
                Some(&("list" | "show" | "policy" | "search"))
            ) && args.iter().all(|word| {
                word.is_fixed()
                    && !word.text.contains('=')
                    && !word.text.starts_with("-o")
                    && !word.text.starts_with("-c")
            })
        }
        "apt-cache" => {
            matches!(
                texts.first(),
                Some(&("show" | "policy" | "search" | "depends" | "rdepends"))
            ) && args
                .iter()
                .all(|word| word.is_fixed() && !word.text.starts_with('-'))
        }
        "rpm" => {
            matches!(texts.first(), Some(&("-qa" | "-qi" | "-ql" | "-q" | "-qf")))
                && args[1..]
                    .iter()
                    .all(|word| word.is_fixed() && !word.text.starts_with('-'))
        }
        "crontab" => matches!(texts.as_slice(), ["-l"] | ["-u", _, "-l"] | ["-l", "-u", _]),
        "ip" => ip(&texts) && args.iter().all(Word::is_fixed),
        "resolvectl" => matches!(texts.as_slice(), [] | ["status"] | ["query", _]),
        "ufw" => matches!(
            texts.as_slice(),
            ["status"] | ["status", "verbose" | "numbered"]
        ),
        "iptables" | "ip6tables" => {
            texts.iter().any(|arg| {
                arg.starts_with("-L")
                    || arg.starts_with("-S")
                    || arg.contains('L') && arg.starts_with("-n")
            }) && texts.iter().all(|arg| {
                matches!(
                    *arg,
                    "-L" | "-S"
                        | "-n"
                        | "-v"
                        | "-nL"
                        | "-nvL"
                        | "-Ln"
                        | "-Lnv"
                        | "-L-n"
                        | "--line-numbers"
                        | "-t"
                        | "nat"
                        | "filter"
                        | "mangle"
                        | "INPUT"
                        | "OUTPUT"
                        | "FORWARD"
                )
            })
        }
        "nft" => texts == ["list", "ruleset"],
        "smartctl" => {
            matches!(texts.as_slice(), ["-a" | "-A" | "-H" | "-i" | "-x", disk] if disk.starts_with("/dev/"))
                && args.iter().all(Word::is_fixed)
        }
        "nvidia-smi" | "ifconfig" | "mount" => texts.is_empty(),
        "timedatectl" | "hostnamectl" => matches!(texts.as_slice(), [] | ["status"]),
        "swapon" => texts == ["--show"],
        "kubectl" => sub(&KUBECTL, &["get", "describe", "logs", "version", "top"]),
        "nginx" => matches!(texts.as_slice(), ["-t" | "-T" | "-v" | "-V"]),
        "git" => git(args),
        _ => return Some(false),
    };
    looks.then_some(true)
}

/// `12p`, `1,40p`, `10,$p`.
fn is_line_range(text: &str) -> bool {
    let number = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    text.strip_suffix('p')
        .is_some_and(|range| match range.split_once(',') {
            Some((from, to)) => number(from) && (to == "$" || number(to)),
            None => number(range),
        })
}

fn docker(args: &[Word], texts: &[&str]) -> bool {
    match texts {
        ["compose", ..] => compose(&args[1..]),
        [
            "container" | "image" | "volume" | "network",
            "ls" | "inspect",
            ..,
        ] => DOCKER.operands(&args[2..]).is_some(),
        ["system", "df", ..] => DOCKER.operands(&args[2..]).is_some(),
        // Without it, it never ends. `-f` would follow.
        ["stats", ..] => texts.contains(&"--no-stream") && DOCKER.operands(&args[1..]).is_some(),
        ["logs", rest @ ..] => {
            !rest.iter().any(|arg| arg.starts_with("-f")) && DOCKER.operands(&args[1..]).is_some()
        }
        [
            "ps" | "images" | "version" | "info" | "port" | "top" | "inspect",
            ..,
        ] => DOCKER.operands(&args[1..]).is_some(),
        _ => false,
    }
}

fn compose(args: &[Word]) -> bool {
    // Its own options come first, those of what it does after that.
    let own = args.iter().position(|word| {
        matches!(
            word.text.as_str(),
            "ps" | "logs" | "ls" | "images" | "top" | "config" | "version"
        )
    });
    own.is_some_and(|at| {
        let after = &args[at + 1..];
        COMPOSE
            .operands(&args[..at])
            .is_some_and(|rest| rest.is_empty())
            && !(args[at].text == "logs" && after.iter().any(|word| word.text.starts_with("-f")))
            && DOCKER.operands(after).is_some()
    })
}

fn ip(texts: &[&str]) -> bool {
    let options = texts
        .iter()
        .take_while(|arg| arg.starts_with('-'))
        .collect::<Vec<_>>();
    let known = options.iter().all(|arg| {
        matches!(
            **arg,
            "-4" | "-6" | "-br" | "-brief" | "-j" | "-s" | "-c" | "-d"
        )
    });
    let thing = |name: &str| {
        matches!(
            name,
            "a" | "addr" | "address" | "l" | "link" | "r" | "route" | "n" | "neigh" | "rule"
        )
    };
    known
        && match &texts[options.len()..] {
            [name] => thing(name),
            [name, "show" | "list" | "ls"] => thing(name),
            [name, "show" | "list" | "ls", rest @ ..] => {
                thing(name) && matches!(rest, [_] | ["dev" | "table", _])
            }
            ["route" | "r", "get", _] => true,
            _ => false,
        }
}

/// Reading a repository, also in the folder of `-C`. Whoever set it up there
/// chose what its settings run.
fn git(args: &[Word]) -> bool {
    let mut rest = args;
    if let [first, folder, more @ ..] = rest
        && first.text == "-C"
        && folder.is_fixed()
    {
        rest = more;
    }
    let texts: Vec<&str> = rest.iter().map(|word| word.text.as_str()).collect();
    rest.iter().all(|word| !word.glob) && reads::git_reads(&texts)
}

// MARK: Secrets

/// The login's home on the server, whose real place nobody knows here.
const HOME: &str = "/~";

/// `path` from `folder`, without `.` and `..`. A path that isn't known stays
/// relative.
fn resolved(path: &str, folder: Option<&str>) -> String {
    let path = path
        .strip_prefix("$HOME")
        .or_else(|| path.strip_prefix("${HOME}"))
        .map(|rest| format!("{HOME}{rest}"))
        .unwrap_or_else(|| match path.strip_prefix('~') {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("{HOME}{rest}"),
            Some(rest) => format!("/home/{rest}"),
            None => path.to_owned(),
        });
    let whole = match folder {
        Some(folder) if !path.starts_with('/') => format!("{folder}/{path}"),
        _ => path,
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in whole.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    let start = if whole.starts_with('/') { "/" } else { "" };
    format!("{start}{}", parts.join("/"))
}

/// File names that are secrets themselves, for patterns to be tried on.
const SECRET_NAMES: &[&str] = &[
    "shadow",
    "gshadow",
    ".env",
    "id_rsa",
    "id_ed25519",
    "id_ecdsa",
    ".netrc",
    ".pgpass",
    ".git-credentials",
    "credentials",
    "secrets",
    "server.key",
    "privkey.pem",
    ".bash_history",
    "ssh_host_ed25519_key",
];

/// Whether one part of a path (in lower case) names a secret.
fn is_secret_part(part: &str) -> bool {
    let ends = |ends: &[&str]| ends.iter().any(|end| part.ends_with(end));
    if ends(&[".pub", ".example", ".sample", ".template", ".crt", ".md"]) {
        return false;
    }
    matches!(
        part,
        "shadow"
            | "shadow-"
            | "gshadow"
            | "gshadow-"
            | ".gnupg"
            | ".aws"
            | ".kube"
            | ".docker"
            | ".netrc"
            | ".pgpass"
            | ".my.cnf"
            | ".git-credentials"
            | ".npmrc"
            | ".pypirc"
            | ".env"
            | "environ"
            | "acme.json"
            | "wireguard"
            | ".bash_history"
            | ".zsh_history"
            | "kcore"
            | ".vault-token"
            | ".password-store"
            | "master.key"
    ) || part.starts_with(".env.")
        || part.starts_with("id_rsa")
        || part.starts_with("id_ed25519")
        || part.starts_with("id_ecdsa")
        || (part.starts_with("ssh_host_") && part.ends_with("_key"))
        || ends(&[
            ".env",
            ".pem",
            ".key",
            ".p12",
            ".pfx",
            ".kdbx",
            ".jks",
            ".keystore",
            ".keytab",
            "_history",
        ])
        || part.contains("secret")
        || part.contains("credential")
        || (part.contains("password") || part.contains("passwd"))
            && !matches!(part, "passwd" | "passwd-")
        || part.contains("token")
}

/// Whether reading `path` shows a password or a key.
fn reveals(path: &str, folder: Option<&str>) -> bool {
    let path = resolved(path, folder).to_lowercase();
    let mut above = String::new();
    let mut in_ssh = false;
    for part in path.split('/').filter(|part| !part.is_empty()) {
        // Everything in `.ssh` but what holds no key.
        if in_ssh
            && !(part.starts_with("known_hosts") || part == "config" || part == "authorized_keys")
            && !part.ends_with(".pub")
        {
            return true;
        }
        if part.contains(['*', '?', '[', '{']) {
            // Any file of a folder that has some, or a name that fits one.
            let all = part.chars().all(|c| c == '*');
            let may = SECRET_NAMES.iter().any(|name| fits(part, name));
            if part.contains(['[', '{']) || (may && (!all || holds_secrets(&above))) {
                return true;
            }
        } else if is_secret_part(part) {
            return true;
        }
        in_ssh = part == ".ssh";
        above.push('/');
        above.push_str(part);
    }
    false
}

/// Folders with passwords or keys somewhere in them, themselves ordinary.
fn holds_secrets(folder: &str) -> bool {
    matches!(
        folder,
        "" | "/"
            | "/etc"
            | "/root"
            | "/home"
            | "/~"
            | "/proc"
            | "/run"
            | "/etc/ssh"
            | "/etc/ssl"
            | "/etc/ssl/private"
            | "/etc/letsencrypt"
            | "/var"
            | "/var/lib"
    ) || folder.ends_with("/.ssh")
        || folder
            .strip_prefix("/home/")
            .is_some_and(|rest| !rest.contains('/'))
}

/// Whether a file could be called `name` for a pattern of `*` and `?`.
fn fits(pattern: &str, name: &str) -> bool {
    let (pattern, name): (Vec<char>, Vec<char>) =
        (pattern.chars().collect(), name.chars().collect());
    // Which positions of the pattern the name so far can be at.
    let mut at = vec![false; pattern.len() + 1];
    at[0] = true;
    let skip = |at: &mut Vec<bool>| {
        for (index, c) in pattern.iter().enumerate() {
            if at[index] && *c == '*' {
                at[index + 1] = true;
            }
        }
    };
    skip(&mut at);
    for c in name {
        let mut next = vec![false; pattern.len() + 1];
        for (index, p) in pattern.iter().enumerate() {
            if at[index] {
                next[index] |= *p == '*';
                next[index + 1] |= *p == '?' || *p == c;
            }
        }
        skip(&mut next);
        at = next;
    }
    at[pattern.len()]
}

/// Programs that say only a file's name, size or dates.
const NAMES_ONLY: &[&str] = &[
    "ls",
    "stat",
    "test",
    "[",
    "du",
    "df",
    "find",
    "which",
    "type",
    "basename",
    "dirname",
    "realpath",
    "readlink",
    "echo",
    "printf",
    "cd",
    "pushd",
    "mkdir",
    "touch",
    "systemctl",
    "tree",
    "chmod",
    "chown",
    "rm",
    "rmdir",
];
/// Programs that print what is in a file. Of others only the system's own
/// secrets count: moving an app's `.env` shows nothing.
const PRINTERS: &[&str] = &[
    "cat", "tac", "head", "tail", "less", "more", "bat", "nl", "od", "xxd", "hexdump", "strings",
    "base64", "base32", "cut", "sort", "uniq", "diff", "cmp", "comm", "paste", "fold", "rev",
    "grep", "egrep", "fgrep", "zgrep", "rg", "sed", "awk", "gawk", "jq", "yq", "column", "wc",
    "tr", "vi", "vim", "nano", "source", ".",
];

/// Whether `name` run with `args` shows passwords or keys. `sure`: every
/// argument is exactly what the program gets.
pub(crate) fn reads_secrets(name: &str, args: &[&str], folder: Option<&str>, sure: bool) -> bool {
    let has = |wanted: &[&str]| args.iter().any(|arg| wanted.contains(arg));
    let any = |parts: &[&str]| {
        args.iter()
            .any(|arg| parts.iter().any(|part| arg.to_lowercase().contains(part)))
    };
    match name {
        "printenv" | "pass" | "gopass" | "secret-tool" | "vault" | "bw" | "op" | "sops" => {
            return true;
        }
        "env" | "export" => return args.is_empty() || args == ["-p"],
        "jq" if any(&["env"]) => return true,
        "docker" | "podman" | "docker-compose" => {
            // Both print the variables a container was given.
            let inspects = has(&["inspect"])
                && !has(&["network", "volume", "image"])
                && (!any(&["{{"]) || any(&[".env", "json .config}", "json .}", ".config}"]));
            return inspects
                || (has(&["config"]) && !has(&["-q", "--quiet", "--services"]))
                || has(&["secret"]);
        }
        "kubectl" if any(&["secret"]) => return true,
        "gpg" if any(&["secret", "--decrypt"]) || has(&["-d"]) => return true,
        "wg" => return args.is_empty() || has(&["show", "showconf"]),
        "systemctl" if has(&["show"]) => {
            return !any(&["-p", "--property"]) || any(&["environment"]);
        }
        "getent" => return has(&["shadow", "gshadow"]),
        "ps" => {
            return args
                .first()
                .is_some_and(|arg| !arg.starts_with('-') && arg.contains('e'));
        }
        _ => {}
    }
    if NAMES_ONLY.contains(&name) {
        return false;
    }
    let printer = PRINTERS.contains(&name);
    let searches = matches!(name, "grep" | "egrep" | "fgrep" | "zgrep" | "rg");
    let mut pattern = searches || matches!(name, "sed" | "awk" | "gawk" | "jq" | "yq");
    let mut recursive = name == "rg";
    let mut files = Vec::new();
    for arg in args {
        if arg.len() > 1 && arg.starts_with('-') {
            recursive |= searches
                && (matches!(*arg, "--recursive" | "--dereference-recursive")
                    || !arg.starts_with("--") && arg.contains(['r', 'R']));
            // `--file=/etc/shadow`, `-f/etc/shadow`.
            let value = arg.split_once('=').map(|(_, value)| value);
            files.extend(value.or_else(|| arg.find('/').map(|at| &arg[at..])));
        } else if std::mem::take(&mut pattern) {
            let words = [
                "password",
                "passwd",
                "passwort",
                "secret",
                "token",
                "api_key",
                "apikey",
                "api-key",
                "credential",
                "private key",
            ];
            if searches && words.iter().any(|word| arg.to_lowercase().contains(word)) {
                return true;
            }
        } else {
            files.push(*arg);
        }
    }
    let whole = |file: &str| recursive && holds_secrets(&resolved(file, folder).to_lowercase());
    if recursive && files.is_empty() && folder.is_some_and(holds_secrets) {
        return true;
    }
    files.iter().any(|file| {
        // `$x` could be anything, but not every variable is worth a card.
        let known = sure || !file.contains('$') || file.starts_with("$HOME");
        if printer {
            whole(file) || reveals(file, folder) || (!known && is_secret_part(&file.to_lowercase()))
        } else {
            is_system_secret(&resolved(file, folder))
        }
    })
}

/// The secrets no program but the system's own has to touch.
fn is_system_secret(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or_default();
    path.starts_with("/etc/shadow")
        || path.starts_with("/etc/gshadow")
        || (path.contains("/.ssh/") && reveals(path, None))
        || (name.starts_with("ssh_host_") && name.ends_with("_key"))
        || path.contains("/.gnupg")
}

// MARK: What always asks

/// Programs whose names are looked for behind any other program too, as in
/// `nsenter … reboot`.
const HARD: &[&str] = &[
    "rm",
    "rmdir",
    "shred",
    "unlink",
    "dd",
    "wipefs",
    "blkdiscard",
    "shutdown",
    "reboot",
    "halt",
    "poweroff",
    "passwd",
    "chpasswd",
    "usermod",
    "useradd",
    "adduser",
    "userdel",
    "deluser",
    "visudo",
    "ssh",
    "scp",
    "sftp",
    "telnet",
    "nc",
    "ncat",
    "socat",
    "sh",
    "bash",
    "dash",
    "zsh",
    "python",
    "python3",
    "perl",
    "ruby",
    "node",
    "eval",
    "dropdb",
    "psql",
    "mysql",
    "mariadb",
    "sqlite3",
    "redis-cli",
    "mongosh",
    "mongo",
    "zfs",
    "zpool",
    "cryptsetup",
    "curl",
    "wget",
    "systemctl",
    "crontab",
];

/// Programs whose arguments are names of packages or text, not programs.
const TAKES_NAMES: &[&str] = &[
    "apt",
    "apt-get",
    "dnf",
    "yum",
    "pacman",
    "apk",
    "snap",
    "brew",
    "pip",
    "pip3",
    "npm",
    "zypper",
    "systemctl",
    "echo",
    "printf",
    "man",
    "which",
    "type",
    "whereis",
    "grep",
    "egrep",
    "fgrep",
    "rg",
    "ls",
    "cat",
    "stat",
    "cd",
    "mkdir",
    "touch",
    "cp",
    "mv",
    "ln",
    "chmod",
    "chown",
    "git",
    "test",
    "[",
    "tee",
    "rm",
    "journalctl",
    "pgrep",
    "pkill",
    "killall",
    "ps",
    "update-rc.d",
    "dpkg",
    "rpm",
    "find",
    "sed",
    "awk",
    "logger",
    "for",
];

/// Words that delete, whatever program they are given to.
const DELETING: &[&str] = &[
    "delete",
    "destroy",
    "purge",
    "wipe",
    "erase",
    "drop",
    "prune",
    "forget",
    "flushall",
    "flushdb",
    "rollback",
    "factory-reset",
    "uninstall",
    "obliterate",
    "labelclear",
];

/// Settings that decide who gets in.
const SECURITY_FILES: &[&str] = &[
    "authorized_keys",
    "/etc/ssh",
    "/etc/sudoers",
    "/etc/pam.d",
    "/etc/passwd",
    "/etc/shadow",
    "/etc/group",
    "/etc/ufw",
    "/etc/iptables",
    "/etc/nftables",
    "/etc/security",
    "/etc/crypttab",
    "/etc/fail2ban",
    "/etc/apparmor",
    "/etc/selinux",
    "/etc/firewalld",
    "/etc/hosts.allow",
    "/etc/hosts.deny",
];

pub(crate) fn is_security_file(path: &str) -> bool {
    let path = resolved(path, None);
    SECURITY_FILES.iter().any(|file| path.contains(file))
}

const SECURITY_SERVICES: &[&str] = &[
    "ssh",
    "sshd",
    "ufw",
    "firewalld",
    "nftables",
    "iptables",
    "fail2ban",
    "apparmor",
    "auditd",
    "crowdsec",
];

/// Whether `text` tells a database to delete something.
fn deletes_rows(text: &str) -> bool {
    let text = text.to_lowercase();
    text.split(|c: char| !c.is_alphanumeric() && c != '_')
        .any(|word| {
            matches!(
                word,
                "drop"
                    | "truncate"
                    | "delete"
                    | "flushall"
                    | "flushdb"
                    | "dropdatabase"
                    | "deletemany"
                    | "deleteone"
                    | "remove"
                    | "unlink"
                    | "del"
            )
        })
}

const DATABASES: &[&str] = &[
    "psql",
    "mysql",
    "mariadb",
    "sqlite3",
    "mongosh",
    "mongo",
    "redis-cli",
    "valkey-cli",
    "influx",
    "clickhouse-client",
    "duckdb",
    "sqlcmd",
];

/// A program that runs what comes after it, and where that starts.
fn runs_rest(name: &str, args: &[&str]) -> Option<usize> {
    let after = |valued: &str, mut at: usize| {
        while let Some(arg) = args.get(at).filter(|arg| arg.starts_with('-')) {
            at += 1 + usize::from(
                !arg.contains('=')
                    && (arg.starts_with("--")
                        && !matches!(
                            *arg,
                            "--privileged" | "--tty" | "--interactive" | "--detach" | "--no-TTY"
                        )
                        || words::takes_next(arg, valued)),
            );
        }
        at
    };
    let at = match (name, args) {
        ("docker" | "podman", ["exec", ..]) => after("uwe", 1) + 1,
        ("docker" | "podman", ["container", "exec", ..]) => after("uwe", 2) + 1,
        ("lxc-attach" | "kubectl" | "lxc" | "incus" | "machinectl" | "runuser", _) => {
            args.iter().position(|arg| *arg == "--")? + 1
        }
        ("chroot", _) => after("", 0) + 1,
        ("systemd-run", _) => after("upEM", 0),
        _ => return None,
    };
    (at < args.len()).then_some(at)
}

impl Scan<'_> {
    /// What always asks in `command`, for one that doesn't only look.
    fn on_server(command: &str) -> Vec<ServerRisk> {
        let place = Place::default();
        let mut scan = Scan::new(&place, None);
        scan.server = Some(OnServer::default());
        // Anywhere in it, a here-document for a database client included.
        let deletes = deletes_rows(command);
        let mut found = scan.run_on_server(command);
        if found.database && deletes {
            found.risks.insert(ServerRisk::DeletesData);
        }
        found.risks.into_iter().collect()
    }

    pub(crate) fn risk(&mut self, risk: ServerRisk) {
        if let Some(server) = &mut self.server {
            server.risks.insert(risk);
        }
    }

    /// The rules for one program on a server, besides the warnings' own.
    pub(crate) fn server_rules(&mut self, word: &words::Word, args: &[words::Word], fed: bool) {
        use ServerRisk::*;
        if self.server.is_none() {
            return;
        }
        let plain = |c: char| c.is_ascii_alphanumeric() || "_./+-[]:~".contains(c);
        if !word.literal || word.text.is_empty() || !word.text.chars().all(plain) {
            self.risk(Unreadable);
            return;
        }
        // Files anybody may have written a moment ago.
        let is_loose = |file: &str| {
            let file = resolved(file, None);
            ["/tmp/", "/var/tmp/", "/dev/shm/"]
                .iter()
                .any(|dir| file.starts_with(dir))
        };
        if is_loose(&word.text) {
            self.risk(Unreadable);
        }
        let name = words::program(word);
        let texts: Vec<&str> = args.iter().map(|arg| arg.text.as_str()).collect();
        let has = |wanted: &[&str]| texts.iter().any(|arg| wanted.contains(arg));

        match code(name, args) {
            Some(Code::Input) if !has(&["--version", "-V", "-v", "--help"]) => {
                self.risk(Unreadable)
            }
            Some(Code::Inline(script)) if !is_shell(name) || !script.literal => {
                self.risk(Unreadable);
            }
            Some(Code::File(file)) if is_loose(&file.text) || !file.literal => {
                self.risk(Unreadable)
            }
            _ => {}
        }
        match name {
            "eval" if args.iter().any(|arg| !arg.literal) => self.risk(Unreadable),
            "source" | "."
                if args
                    .first()
                    .is_some_and(|file| !file.literal || is_loose(&file.text)) =>
            {
                self.risk(Unreadable);
            }
            "echo" | "printf" => self.server_script(&texts.join("\n")),
            "awk" | "gawk" | "mawk"
                if texts.iter().any(|arg| {
                    arg.contains("system") || arg.contains("getline") || arg.contains('|')
                }) =>
            {
                self.risk(Unreadable)
            }

            "rm" | "rmdir" | "unlink" | "shred" => {
                let scratch = !fed
                    && !args.is_empty()
                    && args.iter().all(|arg| {
                        arg.literal
                            && (arg.text.starts_with('-') || {
                                let path = resolved(&arg.text, None);
                                path.starts_with("/tmp/") && !path.contains(['*', '?', '[', '{'])
                            })
                    });
                if !scratch {
                    self.risk(DeletesData);
                }
            }
            "truncate" | "srm" | "dropdb" | "lvremove" | "vgremove" | "pvremove" | "tmpreaper" => {
                self.risk(DeletesData)
            }
            "docker" | "podman" | "docker-compose" => {
                if has(&["rm", "prune"])
                    || (has(&["down"])
                        && texts.iter().any(|arg| matches!(*arg, "-v" | "--volumes")))
                {
                    self.risk(DeletesData);
                }
            }
            "crontab" if has(&["-r"]) => self.risk(DeletesData),
            "apt" | "apt-get" | "dnf" | "yum" | "pacman" | "apk" | "snap"
                if has(&["purge", "--purge"]) =>
            {
                self.risk(DeletesData)
            }
            "journalctl" if texts.iter().any(|arg| arg.starts_with("--vacuum")) => {
                self.risk(DeletesData)
            }

            "wipefs" | "blkdiscard" | "fdisk" | "sfdisk" | "sgdisk" | "gdisk" | "parted"
            | "mkswap" | "pvcreate" | "badblocks" | "hdparm" | "nvme" => self.risk(WipesDisk),
            "dd" | "tee" | "cp"
                if texts
                    .iter()
                    .any(|arg| is_disk(arg.strip_prefix("of=").unwrap_or(arg))) =>
            {
                self.risk(WipesDisk)
            }
            _ if name.starts_with("mkfs") || name.starts_with("mke2fs") => self.risk(WipesDisk),
            "zpool" if has(&["create", "add", "attach", "replace", "labelclear"]) => {
                self.risk(WipesDisk)
            }

            "shutdown" | "reboot" | "halt" | "poweroff" | "kexec" | "init" | "telinit"
            | "ipmitool" | "pm-suspend" => self.risk(Restarts),
            "systemctl" | "loginctl" => {
                if has(&[
                    "reboot",
                    "poweroff",
                    "halt",
                    "kexec",
                    "soft-reboot",
                    "suspend",
                    "hibernate",
                    "hybrid-sleep",
                    "rescue",
                    "emergency",
                    "isolate",
                    "default",
                    "exit",
                ]) {
                    self.risk(Restarts);
                }
                if has(&["-H", "--host"])
                    || texts
                        .iter()
                        .any(|arg| arg.starts_with("--host=") || arg.starts_with("-H"))
                {
                    self.risk(OtherComputer);
                }
                let service = |arg: &str| {
                    let arg = arg
                        .strip_suffix(".service")
                        .or(arg.strip_suffix(".socket"))
                        .unwrap_or(arg);
                    SECURITY_SERVICES.contains(&arg)
                };
                if has(&["stop", "disable", "mask", "kill"]) && texts.iter().any(|arg| service(arg))
                {
                    self.risk(Security);
                }
            }

            "passwd"
            | "chpasswd"
            | "usermod"
            | "useradd"
            | "adduser"
            | "userdel"
            | "deluser"
            | "groupadd"
            | "groupdel"
            | "groupmod"
            | "gpasswd"
            | "newusers"
            | "visudo"
            | "vipw"
            | "vigr"
            | "chage"
            | "ufw"
            | "iptables"
            | "ip6tables"
            | "iptables-restore"
            | "nft"
            | "firewall-cmd"
            | "setenforce"
            | "semanage"
            | "setsebool"
            | "aa-disable"
            | "aa-teardown"
            | "aa-complain"
            | "setcap"
            | "ssh-keygen"
            | "ssh-copy-id"
            | "ssh-add"
            | "ssh-import-id"
            | "cryptsetup"
            | "wg"
            | "wg-quick"
            | "update-crypto-policies"
            | "authselect"
            | "pam-auth-update" => {
                self.risk(Security);
            }
            "chmod" if texts.iter().any(|arg| is_open_mode(arg)) => self.risk(Security),

            "ssh" | "slogin" | "autossh" | "mosh" | "sshfs" | "ansible" | "ansible-playbook" => {
                self.risk(OtherComputer)
            }
            "scp" | "sftp" | "ftp" | "lftp" | "telnet" => {
                self.risk(OtherComputer);
                self.risk(SendsData);
            }
            "rsync" if texts.iter().any(|arg| arg.contains(':')) => self.risk(OtherComputer),
            "zfs" | "btrfs" if has(&["send"]) => self.risk(SendsData),
            _ => {}
        }
        if DATABASES.contains(&name)
            && let Some(server) = &mut self.server
        {
            server.database = true;
        }
        // `kubectl delete`, `zfs destroy`, `some-tool pool.dataset.delete`.
        if !PRINTERS.contains(&name)
            && !NAMES_ONLY.contains(&name)
            && !matches!(name, "git" | "logger")
        {
            let deletes = texts.iter().take(6).any(|arg| {
                !arg.contains(['/', ' '])
                    && arg
                        .trim_start_matches('-')
                        .split(['.', ':', '='])
                        .any(|part| DELETING.contains(&part.to_lowercase().as_str()))
            });
            if deletes {
                self.risk(DeletesData);
            }
        }
        if !matches!(name, "cd" | "echo" | "printf") {
            let reads = PRINTERS.contains(&name) || NAMES_ONLY.contains(&name);
            let writes = !reads
                || matches!(
                    name,
                    "chmod" | "chown" | "rm" | "sed" | "vi" | "vim" | "nano" | "touch"
                );
            if writes && texts.iter().any(|arg| is_security_file(arg)) {
                self.risk(Security);
            }
        }
        if reads_secrets(name, &texts, None, false) {
            self.risk(Secrets);
        }

        if let Some(at) = runs_rest(name, &texts) {
            self.command(&args[at..]);
        } else if !TAKES_NAMES.contains(&name) && !DATABASES.contains(&name) {
            let behind = args
                .iter()
                .position(|arg| HARD.contains(&words::program(arg)));
            if let Some(at) = behind {
                self.command(&args[at..]);
            }
        }
    }

    /// Text the command puts into a file that is run later.
    pub(crate) fn server_script(&mut self, text: &str) {
        let first = text.trim_start().lines().next().unwrap_or_default();
        let runs = first.strip_prefix("#!");
        if runs.is_some_and(|program| !program.trim_end().ends_with("sh")) {
            // Written in something else.
            self.risk(ServerRisk::Unreadable);
        } else if runs.is_some() || self.server.as_ref().is_some_and(|server| server.script) {
            self.script(text);
        }
    }

    /// A file the command writes to.
    pub(crate) fn server_writes(&mut self, file: &words::Word) {
        if is_disk(&file.text) {
            self.risk(ServerRisk::WipesDisk);
        }
        if file.text.contains("sysrq-trigger") {
            self.risk(ServerRisk::Restarts);
        }
        if is_security_file(&file.text) {
            self.risk(ServerRisk::Security);
        }
    }
}

fn is_disk(path: &str) -> bool {
    [
        "/dev/sd",
        "/dev/nvme",
        "/dev/vd",
        "/dev/hd",
        "/dev/xvd",
        "/dev/md",
        "/dev/dm-",
        "/dev/mapper/",
        "/dev/disk",
        "/dev/zvol",
        "/dev/mmcblk",
    ]
    .iter()
    .any(|disk| resolved(path, None).starts_with(disk))
}

/// Modes that give a program its owner's rights, or everyone everything.
fn is_open_mode(mode: &str) -> bool {
    let digits = mode.len() == 4 && mode.bytes().all(|b| b.is_ascii_digit());
    (digits && mode.starts_with(['2', '4', '6', '7']))
        || (mode.contains(['+', '=']) && !mode.contains('/') && mode.contains('s'))
}
