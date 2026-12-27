//! Which computers a command's `ssh` calls go to, for the warning that names
//! them.
//!
//! The agent writes the command, so a name is shown only when it is certain.
//! It never comes from the grammar the other warnings use, but from the
//! strict reading of the whole command (`split.rs`), and only when nothing in
//! it can change what `ssh` is or reads: every program is `ssh` or one of
//! [`HARMLESS`]. Everything else runs "on another computer", without a name.

use crate::rules::is_this_machine;
use crate::split::{self, Command, Redirect, Word};
use crate::words::takes_next;

/// Programs that change neither the shell nor a file, whatever their
/// arguments: no `alias`, `export`, `eval`, `find`, `sort -o`, `tee`.
const HARMLESS: &[&str] = &[
    "cat", "cd", "cut", "date", "echo", "false", "grep", "head", "jq", "ls", "pwd", "sleep",
    "tail", "tr", "true", "wc",
];

/// `ssh`'s options with a value.
const SSH_WITH_VALUE: &str = "BbcDEeFIiJLlmOoPpQRSWw";
/// Its options that never lead to another computer than the one named.
/// Any other leaves the name out: another settings file, an open connection
/// (`-S`), a forward of the input (`-W`), a computer in between that could
/// answer in its place (`-J`), a file it writes (`-E`), or one a later `ssh`
/// adds.
const SSH_SAME_COMPUTER: &str = "46AaCfgKkMNnqsTtVvXxYyBbcDeIiLlmpRw";
/// The same for `-o`, in lower case.
const SSH_SAME_COMPUTER_SETTINGS: &[&str] = &[
    "addkeystoagent",
    "batchmode",
    "compression",
    "connectionattempts",
    "connecttimeout",
    "exitonforwardfailure",
    "forwardagent",
    "identitiesonly",
    "identityfile",
    "loglevel",
    "passwordauthentication",
    "port",
    "preferredauthentications",
    "requesttty",
    "serveralivecountmax",
    "serveraliveinterval",
    "stricthostkeychecking",
    "user",
    "userknownhostsfile",
];

/// What an `ssh` call says.
pub(crate) struct Call<'w> {
    host: &'w str,
    /// No option can lead to another computer than the host.
    same: bool,
    /// It goes to the usual port: only then is
    /// "localhost" this machine and not the end of a tunnel.
    direct: bool,
    /// Where in the arguments the command begins that runs there.
    pub(crate) command: usize,
}

impl<'w> Call<'w> {
    /// Reads the arguments as `ssh` does: options may also follow the host,
    /// up to `--`. `None` without a host.
    pub(crate) fn read(args: &[&'w str]) -> Option<Self> {
        let mut host = None;
        let mut same = true;
        let mut direct = true;
        let mut ended = false;
        let mut at = 0;
        while let Some(&text) = args.get(at) {
            if !ended && text == "--" {
                ended = true;
            } else if !ended && text.len() > 1 && text.starts_with('-') {
                let value = takes_next(text, SSH_WITH_VALUE)
                    .then(|| args.get(at + 1).copied())
                    .flatten();
                let effect = option_effect(text, value);
                same &= effect != Effect::MayLeadElsewhere;
                direct &= effect == Effect::None;
                at += usize::from(value.is_some());
            } else if host.is_none() {
                host = Some(text);
            } else {
                // Some versions go on reading options after `--`.
                same &= !text.starts_with('-');
                break;
            }
            at += 1;
        }
        let (host, port) = host_name(host?);
        Some(Call {
            host,
            same,
            direct: direct && port.is_none_or(|port| port == "22"),
            command: at.min(args.len()),
        })
    }

    /// Whether it goes to this machine itself.
    pub(crate) fn is_here(&self) -> bool {
        self.same && self.direct && is_this_machine(self.host)
    }
}

/// `ssh -V` and `ssh -Q` only print something.
pub(crate) fn connects_nowhere(args: &[&str]) -> bool {
    matches!(args.first(), Some(&("-V" | "-Q")))
}

/// The `ssh` calls in a command, as the strict reading finds them.
pub(crate) enum Calls {
    /// All of them, each with a certain name.
    Certain(Vec<Certain>),
    /// There are some, but where they go isn't certain.
    Unsure,
    /// Something isn't understood, or could change what `ssh` does.
    Unknown,
}

/// One call that is certain.
pub(crate) struct Certain {
    /// `None` for this machine itself.
    pub(crate) computer: Option<String>,
    /// What runs there.
    pub(crate) command: String,
}

/// Reads the `ssh` calls in `command`.
pub(crate) fn calls(command: &str) -> Calls {
    let mut found = Vec::new();
    let Some(commands) = split::commands(command) else {
        return Calls::Unknown;
    };
    for command in commands {
        let Some((name, args)) = without_wrapper(&command).split_first() else {
            return Calls::Unknown;
        };
        if !name.is_fixed() || !command.redirects.iter().all(is_harmless) {
            return Calls::Unknown;
        }
        if HARMLESS.contains(&name.text.as_str()) {
            continue;
        }
        if !matches!(name.text.as_str(), "ssh" | "/usr/bin/ssh") {
            return Calls::Unknown;
        }
        let text: Vec<&str> = args.iter().map(|arg| arg.text.as_str()).collect();
        if connects_nowhere(&text) {
            continue;
        }
        let Some(call) = Call::read(&text) else {
            return Calls::Unsure;
        };
        // The words up to the first one of what runs there: later ones can't
        // be options any more.
        if !call.same || !args.iter().take(call.command + 1).all(is_certain) {
            return Calls::Unsure;
        }
        found.push(Certain {
            computer: (!call.is_here()).then(|| call.host.to_owned()),
            command: text[call.command..].join(" "),
        });
    }
    Calls::Certain(found)
}

/// Whether `ssh` gets this word as it is written. `~/key` becomes a path,
/// never an option: nothing that is understood here sets `HOME`.
fn is_certain(word: &Word) -> bool {
    word.is_fixed() || (!word.glob && word.text.starts_with("~/"))
}

/// Nothing is written, so not `ssh`'s settings either. A longer descriptor
/// (`2>&-x`) is read differently from shell to shell.
fn is_harmless(redirect: &Redirect) -> bool {
    let to = redirect.to.text.as_str();
    match redirect.operator {
        "<" => true,
        ">&" | "<&" => redirect.to.is_fixed() && matches!(to.as_bytes(), [b'-'] | [b'0'..=b'9']),
        _ => redirect.to.is_fixed() && to == "/dev/null",
    }
}

/// The program behind `nohup` and `timeout 10`.
fn without_wrapper(command: &Command) -> &[Word] {
    let (_, words) = command.program();
    match words {
        [name, rest @ ..] if name.is_fixed() && name.text == "nohup" => rest,
        [name, time, rest @ ..]
            if name.is_fixed()
                && name.text == "timeout"
                && time.is_fixed()
                && time
                    .text
                    .trim_end_matches(['s', 'm', 'h'])
                    .chars()
                    .all(|c| c.is_ascii_digit()) =>
        {
            rest
        }
        _ => words,
    }
}

/// What an `ssh` option does to where it goes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Effect {
    None,
    /// Another port.
    Route,
    MayLeadElsewhere,
}

/// The effect of an option, or of several in one word.
fn option_effect(option: &str, next: Option<&str>) -> Effect {
    let letters = option.strip_prefix('-').unwrap_or(option);
    for (at, letter) in letters.char_indices() {
        if !SSH_SAME_COMPUTER.contains(letter) && letter != 'o' {
            return Effect::MayLeadElsewhere;
        }
        if !SSH_WITH_VALUE.contains(letter) {
            continue;
        }
        let value = next.unwrap_or(&letters[at + 1..]);
        return match letter {
            'p' if value != "22" => Effect::Route,
            'o' => {
                let (key, value) = value.split_once(['=', ' ']).unwrap_or((value, ""));
                let key = key.to_ascii_lowercase();
                if value.contains(char::is_control)
                    || !SSH_SAME_COMPUTER_SETTINGS.contains(&key.as_str())
                    // It writes there.
                    || (key == "userknownhostsfile" && value != "/dev/null")
                {
                    Effect::MayLeadElsewhere
                } else if key == "port" && value != "22" {
                    Effect::Route
                } else {
                    Effect::None
                }
            }
            _ => Effect::None,
        };
    }
    Effect::None
}

/// The host in `ssh`'s destination, without its user, and a URL's port.
fn host_name(host: &str) -> (&str, Option<&str>) {
    let url = host.strip_prefix("ssh://");
    let text = url.unwrap_or(host);
    // The user ends at the last `@` and can hold anything, also a `/`.
    let text = text.rsplit_once('@').map_or(text, |(_, host)| host);
    let (name, port) = if url.is_some() {
        let text = text.strip_suffix('/').unwrap_or(text);
        text.split_once(':')
            .map_or((text, None), |(name, port)| (name, Some(port)))
    } else {
        (text, None)
    };
    (name, port)
}
