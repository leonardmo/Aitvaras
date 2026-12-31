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

mod apart;
mod place;
mod reads;
mod rules;
mod scan;
mod server;
mod split;
mod ssh;
mod unclear;
mod words;

use aitvaras_model::CommandWarning;
pub use place::Place;
pub use reads::{is_read, is_read_args};
pub use server::{ServerCommand, ServerRisk, on_server};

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

/// Whether a shell that ran `command` is in the project folder afterwards,
/// as far as the warnings can tell: assuming every `cd` runs and works. For
/// shells that keep their folder between commands.
pub fn ends_in_project(command: &str, place: &Place) -> bool {
    run(command, place).cwd == place.folder.as_deref().map(place::normal)
}

/// Whether it is certainly there, whichever parts of `command` run and
/// succeed. Only a plain list of programs can be certain. Decides whether a
/// later git command may count as a read ([`Place::moved`]).
pub fn certainly_in_project(command: &str, place: &Place) -> bool {
    reads::certainly_in_project(command, place)
}

/// The exact commands that have to be on a project's list for `command` to
/// run without a card, run from the project's folder. `None` where the list
/// can't cover it: always with a warning (D30), and for anything that isn't
/// read with certainty. One entry is one program with its arguments, written
/// in one way however it was quoted.
pub fn needs_allowed(command: &str, place: &Place) -> Option<Vec<String>> {
    let needed = reads::needs(command, place)?;
    let found = run(command, place);
    (found.warnings.is_empty() && !found.always_asks).then_some(needed)
}

/// `command` as an entry of the list, for one the user types or an agent
/// proposes: a single command that isn't a read, with nothing around it.
pub fn list_entry(command: &str, folder: &std::path::Path) -> Option<String> {
    let command = command.trim();
    let [entry] = needs_allowed(command, &Place::new(folder))?
        .try_into()
        .ok()?;
    // No reads, redirects or comments besides it.
    reads::is_only(command, &entry).then_some(entry)
}

fn run(command: &str, place: &Place) -> scan::Found {
    let mut end = command.len().min(MAX_COMMAND);
    while !command.is_char_boundary(end) {
        end -= 1;
    }
    // Not of a command whose end isn't read.
    let host = (end == command.len()).then(|| ssh::host(command)).flatten();
    scan::Scan::new(place, host).run(&command[..end], end == command.len())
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
