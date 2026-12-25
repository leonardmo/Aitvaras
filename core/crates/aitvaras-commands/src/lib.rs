//! Fixed warnings for the shell commands agents run (D30).
//!
//! Local, instant rules over a command's text: does it delete files, run
//! something downloaded, leave the project folder, use admin rights,
//! rewrite git history or send data out? They help the user judge a
//! command and see later that something risky ran. They are **information
//! only**: nothing here blocks a command or changes the policy's decision,
//! and an opaque script passes them. The sandbox is the boundary (D31).
//!
//! The command is parsed with tree-sitter's bash grammar, so a rule sees
//! the programs that run and their arguments, never bare text: `grep rm`
//! and `echo sudo` raise nothing, while `sh -c "…"`, `sudo -u x env A=b …`,
//! pipes, loops and substitutions are looked into. Broken input gives
//! whatever could be made out, possibly nothing; it never fails.

mod place;
mod reads;
mod rules;
mod scan;
mod split;
mod words;

use aitvaras_model::CommandWarning;
pub use place::Place;
pub use reads::{is_read, is_read_args};

/// The longest command looked at. Longer ones are judged by their start.
pub const MAX_COMMAND: usize = 64 * 1024;

/// What to warn about in `command`, without duplicates.
pub fn warnings(command: &str, place: &Place) -> Vec<CommandWarning> {
    run(command, place).warnings
}

/// Whether `command` does something on D30's short fixed list, which asks
/// in Auto whatever the reviewer says, because it can't be undone and
/// reaches past the device: force-pushing, deleting a branch or tag on a
/// remote, pushing rewritten history (`--mirror`, `+` and `:` refspecs).
/// A command longer than [`MAX_COMMAND`] counts as on the list: its end
/// isn't looked at.
pub fn always_asks(command: &str, place: &Place) -> bool {
    is_too_long(command) || run(command, place).always_asks
}

/// Whether `command` is longer than the rules read ([`MAX_COMMAND`]).
pub fn is_too_long(command: &str) -> bool {
    command.len() > MAX_COMMAND
}

/// [`is_too_long`] for a command given as separate arguments.
pub fn is_too_long_args<S: AsRef<str>>(args: &[S]) -> bool {
    is_too_long(&quote(args))
}

/// [`always_asks`] for a command given as separate arguments.
pub fn always_asks_args<S: AsRef<str>>(args: &[S], place: &Place) -> bool {
    always_asks(&quote(args), place)
}

/// Whether a shell that ran `command` is certainly in the project folder
/// afterwards, whichever of its parts fail. For shells that keep their
/// folder between commands.
pub fn ends_in_project(command: &str, place: &Place) -> bool {
    // Changes where `cd src` leads.
    if command.contains("CDPATH") || command.contains("cdpath") {
        return false;
    }
    if let Some(certain) = reads::ends_in_project(command, place) {
        return certain;
    }
    // The grammar doesn't say which parts run, so a `cd` to anywhere else is
    // enough. It stumbles over joined lines; those are tried without.
    let folder = place.folder.as_deref().map(place::normal);
    folder.is_some()
        && place.start() == folder
        && [command, &command.replace("\\\n", "")]
            .iter()
            .all(|command| !run(command, place).strayed)
}

fn run(command: &str, place: &Place) -> scan::Found {
    let mut end = command.len().min(MAX_COMMAND);
    while !command.is_char_boundary(end) {
        end -= 1;
    }
    scan::Scan::new(place).run(&command[..end])
}

/// Like [`warnings`], for a command given as separate arguments.
pub fn warnings_for_args<S: AsRef<str>>(args: &[S], place: &Place) -> Vec<CommandWarning> {
    warnings(&quote(args), place)
}

/// Separate arguments as one shell command.
fn quote<S: AsRef<str>>(args: &[S]) -> String {
    let quoted: Vec<String> = args
        .iter()
        .map(|arg| format!("'{}'", arg.as_ref().replace('\'', r"'\''")))
        .collect();
    quoted.join(" ")
}
