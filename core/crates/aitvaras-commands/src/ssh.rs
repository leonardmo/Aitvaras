//! Which computer an `ssh` command goes to, for the warning that names it.
//!
//! The agent writes the command, so the rule is small: the whole command is
//! one plain `ssh [user@]host …`, without options and with nothing before or
//! beside it. Everything else runs "on another computer", without a name.

use crate::split;

/// The computer the command names, if it is such a plain call.
pub(crate) fn host(command: &str) -> Option<String> {
    let commands = split::commands(command)?;
    let [call] = commands.as_slice() else {
        return None;
    };
    let [ssh, to, rest @ ..] = call.words.as_slice() else {
        return None;
    };
    // As it is written: no quotes and no redirect before the host.
    let written = format!("ssh {}", to.text);
    if ssh.text != "ssh"
        || call.end != split::End::Next
        || !command.trim_start().starts_with(&written)
        || !call.words.iter().all(split::Word::is_fixed)
        // Options count after the host, too.
        || rest.first().is_some_and(|word| word.text.starts_with('-'))
    {
        return None;
    }
    let (user, host) = to.text.rsplit_once('@').unwrap_or(("user", &to.text));
    (is_plain(user) && is_plain(host)).then(|| host.to_owned())
}

fn is_plain(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | ':'))
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':'))
}

/// Whether it is this machine itself.
pub(crate) fn is_here(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "::1")
}
