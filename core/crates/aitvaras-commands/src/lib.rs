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
mod words;

use std::path::PathBuf;

use aitvaras_model::CommandWarning;
pub use place::Place;
pub use reads::{is_read, is_read_args};

/// The longest command looked at. Longer ones are judged by their start.
pub const MAX_COMMAND: usize = 64 * 1024;

/// What to warn about in `command`, without duplicates.
pub fn warnings(command: &str, place: &Place) -> Vec<CommandWarning> {
    run(command, place).0
}

/// Whether a shell that ran `command` is certainly in the project folder
/// afterwards. For shells that keep their folder between commands.
pub fn ends_in_project(command: &str, place: &Place) -> bool {
    run(command, place).1 == place.folder.as_deref().map(place::normal)
}

fn run(command: &str, place: &Place) -> (Vec<CommandWarning>, Option<PathBuf>) {
    let mut end = command.len().min(MAX_COMMAND);
    while !command.is_char_boundary(end) {
        end -= 1;
    }
    scan::Scan::new(place).run(&command[..end])
}

/// Like [`warnings`], for a command given as separate arguments.
pub fn warnings_for_args<S: AsRef<str>>(args: &[S], place: &Place) -> Vec<CommandWarning> {
    let quoted: Vec<String> = args
        .iter()
        .map(|arg| format!("'{}'", arg.as_ref().replace('\'', r"'\''")))
        .collect();
    warnings(&quoted.join(" "), place)
}
