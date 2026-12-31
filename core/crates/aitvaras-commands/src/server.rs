//! What a command does on one of the user's servers (D42): whether it only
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
    /// Its form hides what it does. Not a harm by itself: the reviewer reads
    /// the whole text, and only what it can't read either asks (D42).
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

    /// Whether it asks the user whatever a reviewer says.
    pub fn always_asks(self) -> bool {
        self != ServerRisk::Unreadable
    }

    /// For the card: what can happen.
    pub fn words(self) -> &'static str {
        match self {
            ServerRisk::WipesDisk => "Wipes or formats a disk",
            ServerRisk::DeletesData => "Deletes data",
            ServerRisk::Restarts => "Restarts or shuts down the machine",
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

/// More folders than this aren't followed.
const MAX_FOLDERS: usize = 32;

/// Whether `command` reads secrets, if it only looks.
fn looks(command: &str) -> Option<bool> {
    let parts = split::commands(command)?;
    let place = Place::default();
    let mut reads = Reads::new(&place);
    // Where relative paths may start: the login's home, and wherever a `cd`
    // leads. All of them count, since a `cd` may fail or move only a copy.
    let mut folders = vec![HOME.to_owned()];
    let mut secrets = false;
    for part in &parts {
        let part = without_sudo(part)?;
        if !part.redirects.iter().all(reads::redirect) {
            return None;
        }
        let (name, args) = part.program().1.split_first()?;
        // Opening a device can do more than read it: the watchdog's restarts
        // the machine.
        let printed = PRINTERS.contains(&name.text.as_str()).then_some(args);
        let opened = (printed.into_iter().flatten()).chain(part.redirects.iter().map(|r| &r.to));
        if opened.clone().any(|file| {
            (folders.iter()).any(|folder| is_device(&resolved(&file.text, Some(folder))))
        }) {
            return None;
        }
        if !name.is_fixed() || part.end == split::End::Background {
            return None;
        }
        // What a shell in the shell does is for the other walk.
        if is_shell(name.text.rsplit('/').next()?)
            || !listed(&name.text, args)? && !reads.command(&part)
        {
            return None;
        }
        let texts: Vec<&str> = args.iter().map(|word| word.text.as_str()).collect();
        for folder in &folders {
            let folder = Some(folder.as_str());
            secrets |= part
                .redirects
                .iter()
                .any(|redirect| redirect.operator == "<" && reveals(&redirect.to.text, folder));
            secrets |= reads_secrets(&name.text, &texts, folder, true);
        }
        if matches!(name.text.as_str(), "cd" | "pushd")
            && let Some(to) = texts.iter().find(|to| !to.starts_with(['-', '+']))
        {
            for folder in folders.clone() {
                let to = resolved(to, Some(&folder));
                if !folders.contains(&to) {
                    folders.push(to);
                }
            }
            if folders.len() > MAX_FOLDERS {
                return None;
            }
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
const APT: Options = Options {
    short: "a",
    long: &[
        "installed",
        "upgradable",
        "upgradeable",
        "all-versions",
        "manual-installed",
        "names-only",
        "full",
    ],
    ..NONE
};
const ZPOOL: Options = Options {
    // Not `-c`, which runs scripts.
    short: "xvtPLpDsiegHj",
    valued: "oT",
    ..NONE
};
const ZFS: Options = Options {
    short: "rHpj",
    valued: "otsSd",
    ..NONE
};
const TOP: Options = Options {
    short: "bcHiS1",
    valued: "nupowd",
    ..NONE
};

/// The options of programs that look with any arguments besides. One list per
/// program: the same letter sets the time, reads a file or runs a program in
/// another.
fn looker(name: &str) -> Option<Options> {
    Some(match name {
        "arch" | "groups" => NONE,
        "nproc" => Options {
            long: &["all"],
            ..NONE
        },
        "uptime" => Options {
            short: "ps",
            long: &["pretty", "since"],
            ..NONE
        },
        "free" => Options {
            short: "bkmghlwt",
            long: &[
                "bytes", "kibi", "mebi", "gibi", "human", "si", "lohi", "wide", "total",
            ],
            ..NONE
        },
        "ps" => Options {
            short: "AadefFHjlMNTwyZLc",
            valued: "oOCGgpqstuU",
            long: &["forest", "no-headers", "headers"],
            long_valued: &[
                "sort", "format", "pid", "ppid", "user", "User", "group", "columns", "cols",
                "width", "tty", "sid",
            ],
        },
        "who" => Options {
            short: "abdHlmpqrstTuw",
            long: &["all", "boot", "heading", "count", "users"],
            ..NONE
        },
        "w" => Options {
            short: "hsfiou",
            ..NONE
        },
        "last" => Options {
            short: "adFiRwx0123456789",
            valued: "npst",
            ..NONE
        },
        "ss" => Options {
            short: "tuwxlnapeimosrHZ046SdO",
            valued: "fA",
            long: &[
                "tcp",
                "udp",
                "unix",
                "listening",
                "numeric",
                "all",
                "processes",
                "extended",
                "info",
                "memory",
                "options",
                "summary",
                "no-header",
                "ipv4",
                "ipv6",
            ],
            long_valued: &["family", "query"],
        },
        "lsblk" => Options {
            short: "abdfilmnprstzDJOPST",
            valued: "oexIw",
            long: &[
                "all",
                "bytes",
                "nodeps",
                "fs",
                "json",
                "noheadings",
                "list",
                "perms",
                "output-all",
                "pairs",
                "paths",
                "raw",
                "tree",
                "topology",
                "scsi",
            ],
            long_valued: &["output", "sort", "exclude", "include"],
        },
        "lscpu" => Options {
            short: "aBbcCJyepx",
            long: &[
                "all", "json", "extended", "parse", "online", "offline", "caches",
            ],
            ..NONE
        },
        "lsusb" => Options {
            short: "tv",
            valued: "sd",
            ..NONE
        },
        "lspci" => Options {
            short: "vnkmtDb",
            valued: "sd",
            ..NONE
        },
        "findmnt" => Options {
            short: "aADbceflJknPrRsuv",
            valued: "otOSTMd",
            long: &[
                "all",
                "json",
                "list",
                "df",
                "real",
                "pseudo",
                "raw",
                "tree",
                "noheadings",
                "bytes",
                "submounts",
                "verify",
            ],
            long_valued: &["output", "types", "source", "target", "mountpoint"],
        },
        "netstat" => Options {
            short: "tulnpaiersgoWwx46",
            long: &[
                "tcp",
                "udp",
                "listening",
                "numeric",
                "program",
                "programs",
                "all",
                "route",
                "interfaces",
                "statistics",
                "wide",
                "extend",
            ],
            ..NONE
        },
        "vmstat" => Options {
            short: "afmstwdDn",
            valued: "pS",
            long: &["wide", "stats", "disk", "slabs", "timestamp"],
            ..NONE
        },
        "iostat" => Options {
            short: "cdhkmNpstxyz",
            valued: "ojg",
            long: &["human", "pretty"],
            ..NONE
        },
        "sensors" => Options {
            short: "Aufj",
            ..NONE
        },
        _ => return None,
    })
}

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
    if let Some(options) = looker(name) {
        return plain(&options).then_some(true);
    }
    let looks = match name {
        // On the other list, and shows every variable, passwords among them.
        "printenv" => return None,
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
        "top" => texts.iter().any(|arg| arg.starts_with("-b")) && plain(&TOP),
        "tac" => args
            .iter()
            .all(|word| !word.text.starts_with('-') && !word.glob),
        // Only lines of a file: `sed` has commands that write and run.
        "sed" => matches!(args, [quiet, lines, files @ ..]
            if quiet.text == "-n" && lines.is_fixed() && is_line_range(&lines.text)
                && files.iter().all(|word| !word.text.starts_with('-') && !word.glob)),
        "systemctl" => SYSTEMCTL.operands(args).is_some_and(|operands| {
            // Alone, it lists the units.
            operands.first().is_none_or(|sub| {
                matches!(
                    *sub,
                    "status"
                        | "is-active"
                        | "is-enabled"
                        | "is-failed"
                        | "list-units"
                        | "list-unit-files"
                        | "list-timers"
                        | "list-sockets"
                        | "list-dependencies"
                        | "cat"
                        | "show"
                )
            })
        }),
        "journalctl" => plain(&JOURNALCTL),
        "docker" | "podman" => docker(args, &texts),
        "docker-compose" => compose(args),
        "zpool" => sub(&ZPOOL, &["status", "list", "get"]),
        "zfs" => sub(&ZFS, &["list", "get"]),
        "dpkg" => {
            matches!(texts.first(), Some(&("-l" | "-L" | "-s" | "-S" | "--list")))
                && args[1..]
                    .iter()
                    .all(|word| !word.text.starts_with('-') && !word.glob)
        }
        "apt" => sub(&APT, &["list", "show", "policy", "search"]),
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
        // Looking up a name sends it away, and it can be any text.
        "resolvectl" => matches!(texts.as_slice(), [] | ["status"]),
        "getent" => matches!(
            texts.as_slice(),
            [
                "passwd" | "group" | "shadow" | "gshadow" | "services" | "protocols",
                ..
            ]
        ),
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
        // `-o go-template-file=…` reads a file here.
        "kubectl" => {
            sub(&KUBECTL, &["get", "describe", "logs", "version", "top"])
                && !texts.iter().any(|arg| arg.contains("-file"))
        }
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
        // More words would go to `ps` in there, which can show variables.
        ["top", name] => args[1].is_fixed() && !name.starts_with('-'),
        [
            "ps" | "images" | "version" | "info" | "port" | "inspect",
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
    // Folders of them.
    ".ssh",
    ".gnupg",
    ".aws",
    ".kube",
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
            // What Docker keeps of a container, its variables included.
            | "config.v2.json"
            // Settings known to have a password in them.
            | "wp-config.php"
            | "rclone.conf"
            | "debian.cnf"
            | "hosts.yml"
            | "settings.xml"
            | "system-connections"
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
    // A whole disk or the memory has every file in it.
    if is_disk(&path, None)
        || path == "/dev/mem"
        || (path.starts_with("/proc/") && path.ends_with("/mem"))
    {
        return true;
    }
    // The addresses in it may have a token.
    if path.ends_with("/.git/config") {
        return true;
    }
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
                && !matches!(args.first(), Some(&("network" | "volume" | "image")))
                && !is_harmless_format(args);
            // Out of a container, where it can be read under another name.
            let copies = has(&["cp"])
                && args.iter().any(|arg| {
                    let inside = arg.split_once(':').filter(|(name, _)| !name.contains('/'));
                    inside.is_some_and(|(_, path)| reveals(path, None))
                })
                && !args.last().is_some_and(|to| to.contains(':'));
            return inspects
                || copies
                || (has(&["config"]) && !has(&["-q", "--quiet", "--services"]))
                || has(&["secret"]);
        }
        "kubectl" | "oc" if any(&["secret"]) => return true,
        "kubectl" | "oc" => return kubectl_reveals(args),
        "k3s" | "microk8s" if args.first() == Some(&"kubectl") => {
            return reads_secrets("kubectl", &args[1..], folder, sure);
        }
        "gpg" if any(&["secret", "--decrypt"]) || has(&["-d"]) => return true,
        "wg" => return args.is_empty() || has(&["show", "showconf"]),
        "systemctl" if has(&["show"]) => {
            let chosen = |arg: &&str| arg.starts_with("-p") || arg.starts_with("--property");
            return !args.iter().any(chosen) || any(&["environment"]);
        }
        "getent" => return has(&["shadow", "gshadow"]),
        "ps" => return any(&["environ"]) || shows_variables(args),
        // `echo $DB_PASSWORD`.
        "echo" | "printf" => {
            return args.iter().any(|arg| {
                arg.split('$')
                    .skip(1)
                    .any(|name| is_secret_part(&name.to_lowercase()))
            });
        }
        "git" => return git_reveals(args, folder),
        _ => {}
    }
    // `du --files0-from=x` says what is in the file.
    if NAMES_ONLY.contains(&name) && !any(&["0-from"]) {
        return false;
    }
    let printer = PRINTERS.contains(&name);
    let searches = matches!(name, "grep" | "egrep" | "fgrep" | "zgrep" | "rg");
    // The first word is a pattern or a script, unless an option has it.
    let given: &[char] = match name {
        "awk" | "gawk" | "jq" | "yq" => &['f'],
        _ => &['e', 'f'],
    };
    let given_apart = args.iter().any(|arg| match arg.strip_prefix("--") {
        Some(long) => ["reg", "file", "exp", "from"]
            .iter()
            .any(|name| long.starts_with(name)),
        None => arg.starts_with('-') && arg.contains(given),
    });
    let mut pattern =
        !given_apart && (searches || matches!(name, "sed" | "awk" | "gawk" | "jq" | "yq"));
    // Beginnings, so `pass(word|wd)` and `DB_PASS` count as well.
    let words = [
        "pass",
        "pwd",
        "secret",
        "token",
        "api_key",
        "apikey",
        "api-key",
        "api.key",
        "credential",
        "private",
    ];
    // Of a web server's settings and of a login log.
    let others = [
        "proxy_pass",
        "fastcgi_pass",
        "uwsgi_pass",
        "failed password",
        "passenger",
        "passive",
        "bypass",
    ];
    let has_word = |arg: &str| {
        let mut arg = arg.to_lowercase();
        for other in others {
            // Only whole: `proxy_password` is one again.
            let mut left = String::with_capacity(arg.len());
            let mut from = 0;
            for (at, _) in arg.match_indices(other) {
                let end = at + other.len();
                if !arg[end..].starts_with(|c: char| c.is_alphanumeric()) {
                    left.push_str(&arg[from..at]);
                    left.push(' ');
                    from = end;
                }
            }
            left.push_str(&arg[from..]);
            arg = left;
        }
        words.iter().any(|word| arg.contains(word))
    };
    let recursive = name == "rg"
        || searches
            && args.iter().any(|arg| {
                matches!(
                    *arg,
                    "--recursive" | "--dereference-recursive" | "--directories=recurse"
                ) || arg.starts_with('-') && !arg.starts_with("--") && arg.contains(['r', 'R'])
            });
    // The pattern is the first word, or the second after a number that belongs
    // to an option (`-A 3 password x`). One in an option may be anywhere.
    if searches || matches!(name, "jq" | "yq") {
        let plain: Vec<&str> = (args.iter().copied())
            .filter(|arg| !arg.starts_with('-'))
            .collect();
        let number = |arg: &str| arg.bytes().all(|b| b.is_ascii_digit());
        let first = plain.iter().take_while(|arg| number(arg)).count() + 1;
        if plain.iter().take(first).any(|arg| has_word(arg))
            || args.iter().any(|arg| {
                has_word(arg) && !arg.starts_with(['/', '~', '.']) && {
                    // The file, as in `cd /etc; grep root passwd`.
                    let file = *arg == "passwd" && pattern && !recursive;
                    !(file && args.last() == Some(arg))
                }
            })
        {
            return true;
        }
    }
    let mut files = Vec::new();
    for arg in args {
        if arg.len() > 1 && arg.starts_with('-') {
            // `--file=/etc/shadow`, `-f/etc/shadow`.
            let value = arg.split_once('=').map(|(_, value)| value);
            files.extend(value.or_else(|| arg.find('/').map(|at| &arg[at..])));
        } else if std::mem::take(&mut pattern) {
            // Not a file.
        } else {
            files.push(*arg);
        }
    }
    let whole = |file: &str| recursive && holds_secrets(&resolved(file, folder).to_lowercase());
    if recursive && files.is_empty() && folder.is_some_and(holds_secrets) {
        return true;
    }
    // One that fits every line of every file.
    let everything = |arg: &&str| arg.chars().filter(|c| c.is_alphanumeric()).count() < 2;
    let first = args.iter().find(|arg| !arg.starts_with('-'));
    if recursive && !given_apart && first.is_some_and(everything) {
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

/// Whether `docker inspect` is asked only for fields that hold no variables:
/// one format, of words that are all known.
fn is_harmless_format(args: &[&str]) -> bool {
    let mut rest = match args {
        ["inspect", rest @ ..] | ["container", "inspect", rest @ ..] => rest.iter(),
        _ => return false,
    };
    let mut formats = Vec::new();
    while let Some(arg) = rest.next() {
        match *arg {
            "-f" | "--format" => formats.push(rest.next().copied().unwrap_or_default()),
            "-s" | "--size" => {}
            // Any other option may hold another format (`-sf`).
            arg if arg.starts_with('-') => match arg.strip_prefix("--format=") {
                Some(format) => formats.push(format),
                None => return false,
            },
            _ => {}
        }
    }
    let &[format] = formats.as_slice() else {
        return false;
    };
    // `json` alone, or a table of something, is no template.
    if !format.contains("{{") {
        return false;
    }
    format.split("{{").skip(1).all(|part| {
        part.split_once("}}").is_some_and(|(action, _)| {
            action
                .replace(":=", " ")
                .split(|c: char| c.is_whitespace() || "(),|".contains(c))
                .filter(|word| !word.is_empty())
                .all(is_harmless_word)
        })
    })
}

fn is_harmless_word(word: &str) -> bool {
    const WORDS: &[&str] = &[
        "range", "end", "if", "else", "with", "json", "index", "len", "join", "print", "println",
        "printf", "eq", "ne", "and", "or", "not", "-",
    ];
    const FIELDS: &[&str] = &[
        "State",
        "Name",
        "Id",
        "ID",
        "Image",
        "Created",
        "RestartCount",
        "Platform",
        "Driver",
        "LogPath",
        "NetworkSettings",
        "Mounts",
        // Inside of those.
        "IPAddress",
        "Gateway",
        "MacAddress",
        "HostIp",
        "HostPort",
        "Source",
        "Destination",
        "Type",
        "Mode",
        "RW",
        "Status",
        "Health",
        "Key",
        "Value",
    ];
    const WHOLE: &[&str] = &[
        ".Config.Image",
        ".Config.Hostname",
        ".Config.User",
        ".HostConfig.NetworkMode",
        ".HostConfig.PortBindings",
        ".HostConfig.Memory",
        ".HostConfig.Privileged",
    ];
    if let Some(text) = word
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
    {
        return !text.contains(['"', '`']);
    }
    // Names and dots, and nothing glued to them.
    let name = |text: &str| {
        text.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.'))
    };
    if let Some(own) = word.strip_prefix('$') {
        // Holds what another of these words is. `$` alone is everything.
        return own.starts_with(|c: char| c.is_ascii_alphabetic()) && name(own);
    }
    if let Some(path) = word.strip_prefix('.') {
        let first = path.split('.').next().unwrap_or_default();
        return name(path)
            && (FIELDS.contains(&first)
                || WHOLE.contains(&word)
                || word.starts_with(".HostConfig.RestartPolicy"));
    }
    WORDS.contains(&word) || (!word.is_empty() && word.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether `ps` with `args` may show what variables programs were given: an `e`
/// among its options without a dash. When it doesn't understand those with a
/// dash, it reads all of them again as if they had none (`-auxe`).
fn shows_variables(args: &[&str]) -> bool {
    let mut value = false;
    // `-e` alone means every process. Next to these letters nothing fails.
    let (mut every, mut may_fail) = (false, false);
    for arg in args {
        if std::mem::take(&mut value) {
            // A user nobody has is read as options.
            if shows_as_options(arg) {
                return true;
            }
        } else if let Some(long) = arg.strip_prefix("--") {
            value = !long.contains('=')
                && !matches!(long, "forest" | "no-headers" | "headers" | "deselect");
        } else if let Some(flags) = arg.strip_prefix('-') {
            every |= flags.contains('e');
            may_fail |= !flags.chars().all(|c| "aAdeflFLHwjoT".contains(c));
            // The first one with a value has the rest, or the next word.
            let at = flags.find(|c| "oOCGgpqstuU".contains(c));
            value = at.is_some_and(|at| at + 1 == flags.len());
        } else if arg.contains('e') {
            return true;
        } else {
            value = arg.ends_with(['o', 'O', 'k', 'p', 'q', 't', 'U']);
        }
    }
    every && may_fail
}

/// Whether `ps` could take `text` for options without a dash, an `e` among them.
fn shows_as_options(text: &str) -> bool {
    let mut found = false;
    for c in text.chars() {
        match c {
            'e' => found = true,
            // The rest is its value.
            'o' | 'O' | 'k' | 'p' | 'q' | 't' | 'U' => return found,
            c if "acfghjlmnrsuvwxACEHLMNSTVWXZ".contains(c) => {}
            _ => return false,
        }
    }
    found
}

/// Whether git prints a file, or a version of one, that holds secrets.
fn git_reveals(args: &[&str], folder: Option<&str>) -> bool {
    let (folder, args) = match args {
        ["-C", there, rest @ ..] => (Some(resolved(there, folder)), rest),
        _ => (folder.map(str::to_owned), args),
    };
    let folder = folder.as_deref();
    let Some(at) = args.iter().position(|arg| !arg.starts_with('-')) else {
        return false;
    };
    let rest = &args[at + 1..];
    let named = |arg: &&str| {
        // `HEAD:.env`, `--file=.env`.
        let after = |sign| arg.split_once(sign).map(|(_, path)| path);
        [Some(*arg), after(':'), after('=')]
            .into_iter()
            .flatten()
            .any(|path| !path.starts_with('-') && reveals(path, folder))
    };
    match args[at] {
        "show" | "diff" | "log" | "cat-file" | "blame" => rest.iter().any(named),
        "grep" => reads_secrets("grep", rest, folder, true) || rest.iter().any(named),
        // Their addresses may have a token in them.
        "remote" => !rest.is_empty(),
        "config" => rest.iter().any(|arg| {
            let arg = arg.to_lowercase();
            matches!(arg.as_str(), "-l" | "--list" | "--get-regexp")
                || ["url", "header", "credential", "token", "password"]
                    .iter()
                    .any(|part| arg.contains(part))
        }),
        _ => false,
    }
}

/// Whether `kubectl` shows the variables a program was given: described, or
/// with the whole of it as output.
fn kubectl_reveals(args: &[&str]) -> bool {
    let after = |verb: &str| (args.iter().position(|arg| *arg == verb)).map(|at| &args[at + 1..]);
    if after("set").is_some_and(|rest| rest.contains(&"env")) {
        return true;
    }
    let Some(rest) = after("describe").or(after("get")) else {
        return false;
    };
    // Kinds that hold none. All of them, as in `svc,pod` or `svc/x pod/y`.
    let harmless = |kinds: &str| {
        kinds.split(',').all(|kind| {
            matches!(
                kind.split('/').next().unwrap_or_default(),
                "node"
                    | "nodes"
                    | "no"
                    | "service"
                    | "services"
                    | "svc"
                    | "ingress"
                    | "ingresses"
                    | "ing"
                    | "pvc"
                    | "pv"
                    | "persistentvolumeclaim"
                    | "persistentvolume"
                    | "namespace"
                    | "namespaces"
                    | "ns"
                    | "endpoints"
                    | "events"
                    | "storageclass"
                    | "sc"
            )
        })
    };
    if rest.first().is_some_and(|kinds| harmless(kinds))
        && rest[1..]
            .iter()
            .all(|arg| arg.starts_with('-') || !arg.contains('/') || harmless(arg))
    {
        return false;
    }
    if after("describe").is_some() {
        return true;
    }
    let mut words = args.iter();
    while let Some(arg) = words.next() {
        let output = if let Some(long) = arg.strip_prefix("--") {
            match long.split_once('=') {
                Some(("output" | "template", value)) => Some(value),
                None if matches!(long, "output" | "template") => words.next().copied(),
                _ => None,
            }
        } else if let Some(short) = arg.strip_prefix('-') {
            // The first letter with a value takes the rest: `-Aoyaml`.
            match short.find(['o', 'n', 'l', 'c', 'f']) {
                Some(at) => {
                    let value = match short[at + 1..].trim_start_matches('=') {
                        "" => words.next().copied(),
                        value => Some(value),
                    };
                    value.filter(|_| short[at..].starts_with('o'))
                }
                None => None,
            }
        } else {
            None
        };
        if output.is_some_and(|output| !matches!(output, "wide" | "name")) {
            return true;
        }
    }
    false
}

/// A device a program must not even open to only look. The disks have their
/// own rule.
fn is_device(path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').skip(1).collect();
    // `/proc/1/root/dev/…` leads there as well.
    let places = if parts.first() == Some(&"proc") {
        parts.len()
    } else {
        1
    };
    !is_disk(path, None)
        && (parts.iter().enumerate().take(places)).any(|(at, part)| {
            fits(part, "dev") && !matches!(parts.get(at + 1), Some(&("null" | "shm")))
        })
}

/// The secrets no program but the system's own has to touch, the folders of
/// them included.
fn is_system_secret(path: &str) -> bool {
    let path = &format!("/{path}");
    let name = path.rsplit('/').next().unwrap_or_default();
    path.contains("/etc/shadow")
        || path.contains("/etc/gshadow")
        || path.ends_with("/.ssh")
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

pub(crate) fn is_security_file(path: &str, folder: Option<&str>) -> bool {
    let path = resolved(path, folder);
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
                            "--privileged"
                                | "--tty"
                                | "--interactive"
                                | "--detach"
                                | "--no-TTY"
                                | "--no-tty"
                                | "--rm"
                                | "--init"
                                | "--read-only"
                                | "--no-deps"
                                | "--build"
                                | "--service-ports"
                                | "--use-aliases"
                                | "--remove-orphans"
                                | "--quiet"
                                | "--quiet-pull"
                        )
                        || !arg.starts_with("--") && words::takes_next(arg, valued)),
            );
        }
        at
    };
    let at = match (name, args) {
        // Also `docker compose -f x.yml exec web …`, and in a new container.
        ("docker" | "podman" | "docker-compose" | "nerdctl", _) => {
            let verb = args.iter().position(|arg| matches!(*arg, "exec" | "run"))?;
            let valued = if args[verb] == "exec" {
                "uwe"
            } else {
                "acehlmpuvw"
            };
            after(valued, verb + 1) + 1
        }
        ("lxc-attach" | "kubectl" | "lxc" | "incus" | "machinectl" | "runuser", _) => {
            args.iter().position(|arg| *arg == "--")? + 1
        }
        ("chroot", _) => after("", 0) + 1,
        ("systemd-run", _) => after("upEM", 0),
        _ => return None,
    };
    (at < args.len()).then_some(at)
}

/// `curl` of `registry.example.org/curlimages/curl:8.11.0@sha256:…`.
fn image_name(image: &str) -> &str {
    let image = image.split('@').next().unwrap_or_default();
    let name = image.rsplit('/').next().unwrap_or_default();
    name.split(':').next().unwrap_or_default()
}

impl Scan<'_> {
    /// What always asks in `command`, for one that doesn't only look.
    fn on_server(command: &str) -> Vec<ServerRisk> {
        let place = Place::default();
        let scan = |folders: Vec<String>| {
            let mut scan = Scan::new(&place, None);
            scan.server = Some(OnServer {
                folders,
                ..OnServer::default()
            });
            scan.run_on_server(command)
        };
        // Anywhere in it, a here-document for a database client included.
        let deletes = deletes_rows(command);
        let mut found = scan(Vec::new());
        if !found.folders.is_empty() {
            // Again with all of them: a loop or a function runs a line after
            // a `cd` further down.
            let folders = std::mem::take(&mut found.folders);
            if folders.len() > MAX_FOLDERS {
                found.risks.insert(ServerRisk::Unreadable);
            }
            let again = scan(folders.into_iter().take(MAX_FOLDERS).collect());
            found.risks.extend(again.risks);
            found.database |= again.database;
        }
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

    /// Where a relative path may start: unknown, and wherever a `cd` leads.
    fn starts(&self) -> Vec<Option<String>> {
        let folders = self.server.iter().flat_map(|server| &server.folders);
        std::iter::once(None)
            .chain(folders.cloned().map(Some))
            .collect()
    }

    /// Notes the folder a program moves to or works in.
    fn moves(&mut self, name: &str, texts: &[&str]) {
        let to = match name {
            "cd" | "pushd" => texts.iter().find(|to| !to.starts_with(['-', '+'])).copied(),
            // Of what it finds, only `{}` is said.
            "find" => texts.iter().find(|to| !to.starts_with('-')).copied(),
            // `tar -C`, `make --directory=`, `env --chdir=`.
            _ => texts.iter().enumerate().find_map(|(at, arg)| match *arg {
                "-C" | "--directory" | "--chdir" => texts.get(at + 1).copied(),
                arg => arg
                    .strip_prefix("--directory=")
                    .or(arg.strip_prefix("--chdir=")),
            }),
        };
        let starts = self.starts();
        if let (Some(to), Some(server)) = (to, &mut self.server) {
            for start in starts {
                let to = resolved(to, Some(start.as_deref().unwrap_or(HOME)));
                if server.folders.len() <= MAX_FOLDERS && !server.folders.contains(&to) {
                    server.folders.push(to);
                }
            }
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
        self.moves(name, &texts);
        let starts = self.starts();
        let anywhere = |is: &dyn Fn(&str, Option<&str>) -> bool| {
            (starts.iter()).any(|start| texts.iter().any(|arg| is(arg, start.as_deref())))
        };
        if texts.iter().any(|arg| arg.contains("/dev/watchdog")) {
            self.risk(Restarts);
        }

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
            // What it runs later comes from its input or a file.
            "at" | "batch" if !has(&["-l", "-c", "-r", "-d", "-V"]) => self.risk(Unreadable),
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
                    && (args.iter()).all(|arg| {
                        arg.literal && (arg.text.starts_with('-') || is_scratch(&arg.text))
                    });
                if !scratch {
                    self.risk(DeletesData);
                }
            }
            "truncate" | "srm" | "dropdb" | "lvremove" | "vgremove" | "pvremove" | "tmpreaper" => {
                self.risk(DeletesData)
            }
            "docker" | "podman" | "docker-compose" => {
                // Containers, images and networks can be made again, volumes
                // can't.
                let short =
                    |arg: &str| arg.starts_with('-') && !arg.starts_with("--") && arg.contains('v');
                let volumes = texts
                    .iter()
                    .any(|arg| short(arg) || arg.starts_with("--vol") || arg.starts_with("volume"));
                if volumes && has(&["rm", "remove", "prune", "down"]) || has(&["reset"]) {
                    self.risk(DeletesData);
                }
            }
            "crontab" if has(&["-r"]) => self.risk(DeletesData),
            "apt" | "apt-get" | "dnf" | "yum" | "pacman" | "apk" | "snap"
                if has(&["purge", "--purge"]) =>
            {
                self.risk(DeletesData)
            }
            "wipefs" | "blkdiscard" | "fdisk" | "sfdisk" | "sgdisk" | "gdisk" | "parted"
            | "mkswap" | "pvcreate" | "badblocks" | "hdparm" | "nvme" => self.risk(WipesDisk),
            "dd" | "tee" | "cp"
                if anywhere(&|arg, from| is_disk(arg.strip_prefix("of=").unwrap_or(arg), from)) =>
            {
                self.risk(WipesDisk)
            }
            "mdadm" if has(&["--zero-superblock", "--create", "-C", "--grow", "-G"]) => {
                self.risk(WipesDisk)
            }
            _ if name.starts_with("mkfs") || name.starts_with("mke2fs") => self.risk(WipesDisk),
            "zpool" if has(&["create", "add", "attach", "replace", "labelclear"]) => {
                self.risk(WipesDisk)
            }

            "shutdown" | "reboot" | "halt" | "poweroff" | "kexec" | "init" | "telinit"
            | "ipmitool" | "pm-suspend" => self.risk(Restarts),
            "systemctl" | "loginctl" => {
                // Also as a unit: `poweroff.target`, `systemd-reboot.service`.
                let ends = |arg: &str| {
                    let unit = arg
                        .strip_suffix(".target")
                        .or(arg.strip_suffix(".service"))
                        .unwrap_or(arg);
                    matches!(
                        unit.strip_prefix("systemd-").unwrap_or(unit),
                        "reboot"
                            | "poweroff"
                            | "halt"
                            | "kexec"
                            | "soft-reboot"
                            | "suspend"
                            | "hibernate"
                            | "hybrid-sleep"
                            | "suspend-then-hibernate"
                            | "sleep"
                            | "rescue"
                            | "emergency"
                            | "isolate"
                            | "default"
                            | "exit"
                            | "shutdown"
                            | "ctrl-alt-del"
                            | "runlevel0"
                            | "runlevel1"
                            | "runlevel6"
                    )
                };
                if texts.iter().any(|arg| ends(arg)) {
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
        if texts.iter().any(|arg| arg.contains("sysrq-trigger")) {
            self.risk(Restarts);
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
            // Told apart above.
            && !(matches!(name, "docker" | "podman" | "docker-compose") && has(&["prune"]))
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
            if writes && anywhere(&is_security_file) {
                self.risk(Security);
            }
        }
        if (starts.iter()).any(|start| reads_secrets(name, &texts, start.as_deref(), false)) {
            self.risk(Secrets);
        }

        let rest = runs_rest(name, &texts);
        if let Some(at) = rest {
            self.command(&args[at..]);
        }
        let docker = matches!(name, "docker" | "podman" | "docker-compose" | "nerdctl");
        if docker && has(&["run"]) {
            self.entrypoint(args, rest);
        }
        // Also wherever it starts exactly: an option nobody listed may be read
        // wrong above, and an image may be the program (`run bash -c …`).
        if rest.is_some()
            || docker && has(&["exec", "run"])
            || matches!(name, "nsenter" | "crictl" | "kubectl")
        {
            let shows = args.iter().position(|arg| {
                let program = words::program(arg);
                matches!(program, "env" | "printenv") || PRINTERS.contains(&program)
            });
            if let Some(at) = shows {
                self.command(&args[at..]);
            }
        }
        // `docker exec app which node` names it, too.
        let inside = rest.map(|at| words::program(&args[at]));
        let names = |name: &str| TAKES_NAMES.contains(&name);
        if names(name) || DATABASES.contains(&name) || docker && inside.is_some_and(names) {
            return;
        }
        let behind = args.iter().position(|arg| {
            let program = words::program(arg);
            // `docker rm web` is Docker's own word, told apart above.
            let own = docker && program == "rm" && !has(&["exec", "run"]);
            HARD.contains(&program) && !own
        });
        if let Some(at) = behind {
            self.command(&args[at..]);
        }
        // An image that is the program: `curlimages/curl:8.11.0 -T …`.
        if docker && has(&["run"]) {
            // Alone, an interpreter reads its script only with `-i`.
            let input = texts.iter().any(|arg| {
                *arg == "--interactive"
                    || arg.starts_with('-') && !arg.starts_with("--") && arg.contains('i')
            });
            for (at, arg) in args.iter().enumerate() {
                let image = image_name(&arg.text);
                // Not a folder that is mounted (`db:/var/lib/mysql`).
                let path = arg.text.replace("://", "").contains(":/")
                    || arg.text.starts_with(['/', '.', '-']);
                if !path && (input || at + 1 < args.len()) && HARD.contains(&image) {
                    let mut words = args[at..].to_vec();
                    words[0].text = image.to_owned();
                    self.command(&words);
                }
            }
        }
    }

    /// `docker run --entrypoint sh image -c …`: the program stands before the
    /// image and its arguments after it.
    fn entrypoint(&mut self, args: &[words::Word], rest: Option<usize>) {
        const OPTION: &str = "--entrypoint";
        let Some(at) = args.iter().position(|arg| arg.text.starts_with(OPTION)) else {
            return;
        };
        let glued = args[at].text.strip_prefix(OPTION).unwrap_or_default();
        let (program, after) = match glued.strip_prefix('=') {
            Some(program) => {
                let text = program.to_owned();
                (
                    words::Word {
                        text,
                        ..args[at].clone()
                    },
                    at + 1,
                )
            }
            None => match args.get(at + 1) {
                Some(program) => (program.clone(), at + 2),
                None => return,
            },
        };
        // Empty, it takes the image's own away.
        if program.text.is_empty() {
            return;
        }
        // From the first `-c` on as well, in case the image was read wrong.
        let script = args[after..].iter().position(|arg| arg.text == "-c");
        let mut starts: Vec<usize> = [rest, script.map(|script| after + script)]
            .into_iter()
            .flatten()
            .collect();
        if starts.is_empty() {
            starts.push(args.len());
        }
        for from in starts {
            let rest = &args[from..];
            if program.text.contains(char::is_whitespace) {
                // Compose takes a whole command and puts the rest behind it.
                let mut whole = program.text.clone();
                for word in rest {
                    let text = &word.text;
                    whole.push_str(&if word.literal {
                        format!(" '{}'", text.replace('\'', r"'\''"))
                    } else {
                        format!(" \"{text}\"")
                    });
                }
                self.script(&whole);
            } else {
                let words: Vec<_> = [&program].into_iter().chain(rest).cloned().collect();
                self.command(&words);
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
        if file.text.contains("sysrq-trigger") || file.text.contains("/dev/watchdog") {
            self.risk(ServerRisk::Restarts);
        }
        for start in self.starts() {
            if is_disk(&file.text, start.as_deref()) {
                self.risk(ServerRisk::WipesDisk);
            }
            if is_security_file(&file.text, start.as_deref()) {
                self.risk(ServerRisk::Security);
            }
        }
    }

    /// A file a program gets as its input.
    pub(crate) fn server_reads(&mut self, file: &words::Word) {
        if file.text.contains("/dev/watchdog") {
            self.risk(ServerRisk::Restarts);
        }
        if (self.starts().iter()).any(|start| reveals(&file.text, start.as_deref())) {
            self.risk(ServerRisk::Secrets);
        }
    }
}

/// A file or folder below a folder for temporary files. A pattern only as its
/// last part: before that it could lead out through a link.
fn is_scratch(path: &str) -> bool {
    let path = resolved(path, None);
    ["/tmp/", "/var/tmp/"].iter().any(|dir| {
        path.strip_prefix(dir).is_some_and(|rest| {
            let (folders, last) = rest.rsplit_once('/').unwrap_or(("", rest));
            !last.is_empty()
                && !folders.contains(['*', '?', '[', '{'])
                && !last.contains(['[', '{'])
        })
    })
}

fn is_disk(path: &str, folder: Option<&str>) -> bool {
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
    .any(|disk| resolved(path, folder).starts_with(disk))
}

/// Modes that give a program its owner's rights, or everyone everything.
fn is_open_mode(mode: &str) -> bool {
    let digits = mode.len() == 4 && mode.bytes().all(|b| b.is_ascii_digit());
    (digits && mode.starts_with(['2', '4', '6', '7']))
        || (mode.contains(['+', '=']) && !mode.contains('/') && mode.contains('s'))
}
