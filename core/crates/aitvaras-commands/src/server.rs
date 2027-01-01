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
pub(crate) const MAX_FOLDERS: usize = 32;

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
        if !name.is_fixed() || part.end == split::End::Background {
            return None;
        }
        // Opening a device can do more than read it: the watchdog's restarts
        // the machine.
        let opens = !matches!(
            name.text.as_str(),
            "smartctl" | "lsblk" | "findmnt" | "lsof" | "mount"
        ) && (!NAMES_ONLY.contains(&name.text.as_str())
            || args.iter().any(|arg| arg.text.contains("0-from")));
        let files = part.redirects.iter().map(|redirect| &redirect.to);
        let mut files = files.chain(args.iter().filter(|_| opens));
        if files.any(|file| {
            values(&file.text)
                .any(|path| (folders.iter()).any(|folder| is_device(path, folder.as_str())))
        }) {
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

const SS: Options = Options {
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
};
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
        // A name of another computer is looked up, which sends it away.
        "lsof" => {
            !texts.iter().any(|arg| arg.contains('@'))
                && plain(&Options {
                    short: "nPltUi",
                    valued: "pcu",
                    ..NONE
                })
        }
        "ss" => SS.operands(args).is_some_and(|words| {
            words
                .iter()
                .flat_map(|word| word.split_whitespace())
                .all(|word| {
                    let port = word.strip_prefix(':').unwrap_or(word);
                    matches!(
                        word,
                        "state"
                            | "exclude"
                            | "sport"
                            | "dport"
                            | "src"
                            | "dst"
                            | "and"
                            | "or"
                            | "not"
                            | "("
                            | ")"
                            | "="
                            | "=="
                            | "!="
                            | "eq"
                            | "ne"
                            | "listening"
                            | "established"
                            | "connected"
                            | "synchronized"
                            | "time-wait"
                            | "close-wait"
                            | "syn-sent"
                            | "syn-recv"
                            | "all"
                    ) || !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit())
                        || word.parse::<std::net::IpAddr>().is_ok()
                })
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
            // `-f oci://…` is fetched.
            && !args[..at].iter().any(|word| word.text.contains(':'))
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
pub(crate) const HOME: &str = "/~";

/// `path` from `folder`, without `.` and `..`. A path that isn't known stays
/// relative.
pub(crate) fn resolved(path: &str, folder: Option<&str>) -> String {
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
pub(crate) fn is_secret_part(part: &str) -> bool {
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
fn reveals(given: &str, folder: Option<&str>) -> bool {
    // `{}` alone is what another program lists, which has its own rules. In a
    // folder it is any file there.
    let given = match given.strip_prefix("{}") {
        Some("") => return false,
        Some(rest) => rest.split_once('/').map_or(given, |(_, below)| below),
        None => given,
    };
    let path = resolved(given, folder).replace("{}", "*").to_lowercase();
    // What `${F%.pub}` or a list in braces gives can be anything.
    let path = without_names(&path);
    if path.contains('{') {
        return true;
    }
    // A whole disk or the memory has every file in it.
    if is_disk(&path, None)
        || behind_link(given).is_some_and(|path| is_disk(&path, None))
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
        // Everything in `.ssh` and among the private keys but what holds none.
        if in_ssh
            && !(part.starts_with("known_hosts") || part == "config" || part == "authorized_keys")
            && !part.ends_with(".pub")
            && !part.ends_with(".crt")
        {
            return true;
        }
        if part.contains(['*', '?', '[']) {
            // Any file of a folder that has some, or a name that fits one.
            let all = part.chars().all(|c| c == '*');
            let may = SECRET_NAMES.iter().any(|name| fits(part, name));
            if part.contains('[') || (may && (!all || holds_secrets(&above))) {
                return true;
            }
        } else if is_secret_part(part) {
            return true;
        }
        above.push('/');
        above.push_str(part);
        in_ssh = part == ".ssh"
            // `.s*`
            || is_hidden_ssh(part)
            || above == "/etc/ssl/private";
    }
    false
}

/// `text` without the braces of `${name}` and `${name[0]}`, which are only
/// another way to write `$name`. Those of every other expansion stay.
pub(crate) fn without_names(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("${") {
        out.push_str(&rest[..at]);
        rest = &rest[at + 2..];
        let plain = |c: char| c.is_alphanumeric() || c == '_';
        let end = rest.find('}');
        let name = end.map(|end| &rest[..end]).filter(|name| {
            let (name, index) = name.split_once('[').unwrap_or((name, "0]"));
            let index = index.strip_suffix(']');
            !name.is_empty()
                && (matches!(name, "@" | "*") || name.chars().all(plain))
                && index.is_some_and(|i| matches!(i, "@" | "*") || i.chars().all(plain))
        });
        if let (Some(name), Some(end)) = (name, end) {
            out.push('$');
            out.push_str(name.split('[').next().unwrap_or_default());
            rest = &rest[end + 1..];
        } else {
            out.push_str("${");
        }
    }
    out + rest
}

/// How a path begins that goes on with an expansion nothing here writes out,
/// and so can be any file from there: `/etc/${F:-x}`, `/etc/{$X`.
fn open_end(path: &str, folder: Option<&str>) -> Option<String> {
    if !path.contains('{') || path.contains(char::is_whitespace) {
        return None;
    }
    let path = without_names(path);
    let name = |c: char| c.is_alphanumeric() || c == '_';
    let at = path.match_indices('{').map(|(at, _)| at).find_map(|at| {
        let after = &path[at + 1..];
        if path[..at].ends_with('$') {
            // One that is all of the path has its values tried, or none known.
            return (at > 1 && after.starts_with(name)).then(|| at - 1);
        }
        // `{{.Name}}` and the like is only text.
        // The grammar cuts `{$X,b}` in two after the variable.
        let open = !after.contains('}') && after.contains([',', '$']);
        open.then_some(at)
    })?;
    let start = &path[..at];
    if start.contains(['*', '$']) {
        return None;
    }
    let slash = start.is_empty() || start.ends_with('/');
    let start = resolved(start, folder);
    let start = if slash {
        format!("{}/", start.trim_end_matches('/'))
    } else {
        start
    };
    // From `/` on it says nothing.
    (start.len() > 1 && start.starts_with('/')).then_some(start)
}

fn could_be(path: &str, folder: Option<&str>, files: &[&str]) -> bool {
    open_end(path, folder).is_some_and(|start| files.iter().any(|file| file.starts_with(&start)))
}

/// Whether everything in a folder may be a key.
pub(crate) fn is_key_folder(path: &str) -> bool {
    path.contains("/.ssh")
        || path.contains("/.gnupg")
        || path.starts_with("/etc/ssl/private")
        || is_certificates(path)
}

/// Where the keys of a web server's certificates are, one folder per name.
fn is_certificates(path: &str) -> bool {
    path.strip_prefix("/etc/letsencrypt/").is_some_and(|rest| {
        ["live", "archive", "accounts", "keys"]
            .iter()
            .any(|folder| rest.starts_with(folder))
    })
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
        || is_certificates(folder)
        || folder
            .strip_prefix("/home/")
            .is_some_and(|rest| !rest.contains('/'))
}

/// Whether a file could be called `name` for a pattern of `*` and `?`.
pub(crate) fn fits(pattern: &str, name: &str) -> bool {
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
        "kubectl" | "oc" | "microk8s.kubectl" => {
            return any(&["secret"]) || has(&["--raw"]) || kubectl_reveals(args);
        }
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
    let rest = after("describe").or(after("get")).unwrap_or_default();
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

/// The paths an argument can hold: itself, `--file=x`, `-f/x`.
fn values(arg: &str) -> impl Iterator<Item = &str> {
    let option = arg.starts_with('-');
    let value = arg.split_once('=').map(|(_, value)| value);
    let glued = arg.find(['/', '~', '.']).map(|at| &arg[at..]);
    std::iter::once(arg).chain([value, glued].into_iter().flatten().filter(move |_| option))
}

/// A device a program must not even open to only look. The disks have their
/// own rule.
fn is_device(path: &str, folder: &str) -> bool {
    let here = resolved(path, Some(folder));
    let device = |path: &str, anywhere: bool| {
        let parts: Vec<&str> = path.split('/').skip(1).collect();
        let places = if anywhere { parts.len() } else { 1 };
        (parts.iter().enumerate().take(places)).any(|(at, part)| {
            fits(part, "dev") && !matches!(parts.get(at + 1), Some(&("null" | "shm")))
        })
    };
    // `/proc/1/root/dev/…` leads there as well.
    !is_disk(path, Some(folder))
        && (device(&here, here.starts_with("/proc/"))
            || behind_link(path).is_some_and(|path| device(&path, false)))
}

/// `.s*`
fn is_hidden_ssh(part: &str) -> bool {
    part.starts_with(".s") && part.contains('*') && fits(part, ".ssh")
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
        || path.split('/').any(is_hidden_ssh)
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
pub(crate) const SECURITY_FILES: &[&str] = &[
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
    if could_be(path, folder, SECURITY_FILES)
        || open_end(path, folder).is_some_and(|start| start.ends_with("/.ssh/"))
    {
        return true;
    }
    let path = resolved(path, folder);
    let keys = path.rsplit_once("/.ssh/");
    SECURITY_FILES.iter().any(|file| path.contains(file))
        || may_be(&path, SECURITY_FILES)
        || keys.is_some_and(|(_, name)| fits(name, "authorized_keys"))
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
        ("parallel", _) => after("jInNLadS", 0),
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
        if let Some(server) = &mut self.server {
            server.apart.program(name, &texts);
        }
        self.files(name, &texts, None);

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

    /// The rules about files a program gets, with relative ones in `folder`.
    pub(crate) fn files(&mut self, name: &str, texts: &[&str], folder: Option<&str>) {
        use ServerRisk::*;
        let any = |is: &dyn Fn(&str) -> bool| texts.iter().any(|arg| is(arg));
        let names_only = NAMES_ONLY.contains(&name);
        if !names_only && any(&|arg| is_watchdog(arg, folder)) {
            self.risk(Restarts);
        }
        if matches!(name, "dd" | "tee" | "cp" | "mv")
            && any(&|arg| is_disk(arg.strip_prefix("of=").unwrap_or(arg), folder))
        {
            self.risk(WipesDisk);
        }
        if !matches!(name, "cd" | "pushd" | "echo" | "printf") {
            let reads = PRINTERS.contains(&name) || names_only;
            let changes_modes = matches!(name, "chmod" | "chown" | "chgrp" | "setfacl");
            let writes = !reads
                || changes_modes
                || matches!(name, "rm" | "sed" | "vi" | "vim" | "nano" | "touch");
            let below = changes_modes && is_recursive(texts);
            if writes
                && any(&|arg| {
                    is_security_file(arg, folder)
                        || below && holds(&resolved(arg, folder), SECURITY_FILES)
                })
            {
                self.risk(Security);
            }
        }
        if reads_secrets(name, texts, folder, false) || copies_secrets(name, texts, folder) {
            self.risk(Secrets);
        }
    }

    /// A file the command writes to.
    pub(crate) fn server_writes(&mut self, file: &words::Word) {
        if let Some(server) = &mut self.server {
            server.apart.redirect(&file.text, true);
        }
        self.writes(&file.text, None);
    }

    pub(crate) fn writes(&mut self, file: &str, folder: Option<&str>) {
        if resolved(file, folder).contains("sysrq-trigger") || is_watchdog(file, folder) {
            self.risk(ServerRisk::Restarts);
        }
        if is_disk(file, folder) {
            self.risk(ServerRisk::WipesDisk);
        }
        if is_security_file(file, folder) {
            self.risk(ServerRisk::Security);
        }
    }

    /// A file a program gets as its input.
    pub(crate) fn server_reads(&mut self, file: &words::Word) {
        if let Some(server) = &mut self.server {
            server.apart.redirect(&file.text, false);
        }
        self.reads(&file.text, None);
    }

    pub(crate) fn reads(&mut self, file: &str, folder: Option<&str>) {
        if is_watchdog(file, folder) {
            self.risk(ServerRisk::Restarts);
        }
        if reveals(file, folder) {
            self.risk(ServerRisk::Secrets);
        }
    }
}

fn is_recursive(texts: &[&str]) -> bool {
    texts.iter().any(|arg| {
        *arg == "--recursive"
            || *arg == "--archive"
            || arg.starts_with('-') && !arg.starts_with("--") && arg.contains(['r', 'R', 'a'])
    })
}

/// The folders with the login's keys and the system's passwords.
pub(crate) const SYSTEM_SECRETS: &[&str] = &[
    "/etc/shadow",
    "/etc/gshadow",
    "/~/.ssh",
    "/~/.gnupg",
    "/root/.ssh",
    "/root/.gnupg",
];

/// Whether one of `files` is somewhere below the folder.
pub(crate) fn holds(folder: &str, files: &[&str]) -> bool {
    let folder = folder.trim_end_matches('/');
    let below = |file: &&str| {
        file.strip_prefix(folder)
            .is_some_and(|rest| rest.starts_with('/'))
    };
    files.iter().any(below)
}

/// `[ab]` stands for one letter, as `?` does. `[]` is only text.
fn without_brackets(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len());
    let mut rest = pattern;
    while let Some(at) = rest.find('[') {
        out.push_str(&rest[..at]);
        // A `]` that comes first is one of the letters.
        let first = rest[at + 1..].chars().next().map_or(1, char::len_utf8);
        let end = rest
            .get(at + 1 + first..)
            .and_then(|after| after.find(']').map(|end| at + 1 + first + end));
        match end.filter(|end| !rest[at..*end].contains('/')) {
            Some(end) => {
                out.push('?');
                rest = &rest[end + 1..];
            }
            None => {
                out.push('[');
                rest = &rest[at + 1..];
            }
        }
    }
    out + rest
}

/// Whether a pattern can stand for one of `files`, or a folder above it.
pub(crate) fn may_be(pattern: &str, files: &[&str]) -> bool {
    // A program for `jq`, JSON or a message is only text.
    if pattern.contains(|c: char| c.is_whitespace() || c == '"') {
        return false;
    }
    let pattern = &without_brackets(&pattern.replace("{}", "*"));
    pattern.starts_with('/')
        && pattern.contains(['*', '?'])
        && files.iter().any(|file| {
            pattern.split('/').zip(file.split('/')).all(|(part, name)| {
                let hidden = name.starts_with('.') && !part.starts_with('.');
                !hidden && fits(part, name)
            })
        })
}

/// Whether a copy or an archive takes the system's secrets along: a pattern
/// that fits them, or the whole of a folder above them.
fn copies_secrets(name: &str, texts: &[&str], folder: Option<&str>) -> bool {
    if NAMES_ONLY.contains(&name) {
        return false;
    }
    let packs = match name {
        // Not when it unpacks.
        "tar" | "bsdtar" => !texts.iter().enumerate().any(|(at, arg)| {
            matches!(*arg, "--extract" | "--get" | "--list")
                || (at == 0 || arg.starts_with('-'))
                    && !arg.starts_with("--")
                    && !arg.contains('/')
                    && arg.contains(['x', 't'])
        }),
        "zip" | "7z" | "rsync" | "restic" | "borg" => true,
        "cp" | "scp" => is_recursive(texts),
        _ => false,
    };
    // Where a copy goes to isn't read.
    let last = matches!(name, "cp" | "scp" | "rsync").then(|| texts.len().saturating_sub(1));
    texts.iter().enumerate().any(|(at, arg)| {
        let path = resolved(arg, folder);
        Some(at) != last
            // Further down, `reveals` knows which files matter (`.ssh/*.pub`).
            && (could_be(arg, folder, SYSTEM_SECRETS)
                || SYSTEM_SECRETS.iter().any(|secret| {
                path.split('/').count() <= secret.split('/').count() && may_be(&path, &[secret])
            })
                || packs && path.starts_with('/') && holds(&path, SYSTEM_SECRETS))
    })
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
    let disk = |path: &str| DISKS.iter().any(|disk| path.starts_with(disk));
    could_be(path, folder, DISKS)
        || disk(&resolved(path, folder))
        || behind_link(path).is_some_and(|path| disk(&path))
}

/// What a path is when `..` leads out through a link: `/var/run/../dev/sda`
/// is `/dev/sda`.
fn behind_link(path: &str) -> Option<String> {
    let (_, rest) = path.rsplit_once("../")?;
    Some(resolved(&format!("/{rest}"), None))
}

fn is_watchdog(path: &str, folder: Option<&str>) -> bool {
    resolved(path, folder).contains("/dev/watchdog")
}

const DISKS: &[&str] = &[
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
];

/// Modes that give a program its owner's rights, or everyone everything.
fn is_open_mode(mode: &str) -> bool {
    let digits = mode.len() == 4 && mode.bytes().all(|b| b.is_ascii_digit());
    (digits && mode.starts_with(['2', '4', '6', '7']))
        || (mode.contains(['+', '=']) && !mode.contains('/') && mode.contains('s'))
}
