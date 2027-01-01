//! The user's own login shell, and what a command gets from this process.

use std::path::{Path, PathBuf};

use aitvaras_sandbox::terminal::UserCommand;

/// What a command inherits. Everything else, Aitvaras's own settings
/// included, stays here; the shell's files set the rest.
const INHERITED: [&str; 9] = [
    "USER",
    "LOGNAME",
    "PATH",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TMPDIR",
    "SSH_AUTH_SOCK",
    "XDG_RUNTIME_DIR",
];

const LOCALE: [&str; 3] = ["LANG", "LC_ALL", "LC_CTYPE"];

const SYSTEMS: [&str; 3] = if cfg!(target_os = "macos") {
    ["/bin/zsh", "/bin/bash", "/bin/sh"]
} else {
    ["/bin/bash", "/bin/zsh", "/bin/sh"]
};

#[derive(Clone, Debug)]
pub(crate) struct Shell {
    program: PathBuf,
    env: Vec<(String, String)>,
}

impl Shell {
    /// `SHELL` when this knows how to start it, else what accounts have on
    /// this system unless their user chose another. A zsh nobody uses isn't
    /// set up, and may ask how it should be before it runs anything.
    pub(crate) fn of_the_user(home: &Path) -> Self {
        Self::with(std::env::var_os("SHELL").map(PathBuf::from), home)
    }

    pub(crate) fn with(own: Option<PathBuf>, home: &Path) -> Self {
        Self::new(own, home, |name| std::env::var(name).ok())
    }

    fn new(own: Option<PathBuf>, home: &Path, get: impl Fn(&str) -> Option<String>) -> Self {
        let program = own
            .into_iter()
            .chain(SYSTEMS.map(PathBuf::from))
            .find(|shell| shell.is_absolute() && kind(shell).is_some() && shell.is_file())
            .unwrap_or_else(|| "/bin/sh".into());
        let mut env: Vec<(String, String)> = INHERITED
            .iter()
            .filter_map(|name| Some(((*name).to_owned(), get(name)?)))
            .collect();
        // An app started from the Finder has no locale, and a program would
        // take every letter outside ASCII for an unknown one.
        if !env
            .iter()
            .any(|(name, value)| LOCALE.contains(&name.as_str()) && !value.is_empty())
        {
            let utf8 = if cfg!(target_os = "macos") {
                "UTF-8"
            } else {
                "C.UTF-8"
            };
            env.retain(|(name, _)| !LOCALE.contains(&name.as_str()));
            env.push(("LC_CTYPE".to_owned(), utf8.to_owned()));
        }
        env.extend([
            ("HOME".to_owned(), home.to_string_lossy().into_owned()),
            ("SHELL".to_owned(), program.to_string_lossy().into_owned()),
            ("TERM".to_owned(), "xterm-256color".to_owned()),
            ("COLORTERM".to_owned(), "truecolor".to_owned()),
        ]);
        Shell { program, env }
    }

    /// The warnings (D30) read bash and zsh, not fish.
    pub(crate) fn is_fish(&self) -> bool {
        kind(&self.program) == Some("fish")
    }

    /// Runs `command` as if typed there: with the shell's files, aliases and
    /// comments. It is one argument, never put into other text.
    pub(crate) fn launch(&self, command: &str, folder: &Path) -> UserCommand {
        let args: Vec<String> = match kind(&self.program) {
            Some("zsh") => ["-l", "-i", "-o", "interactivecomments", "-c", "--", command]
                .map(str::to_owned)
                .to_vec(),
            // Takes no `--` before the command.
            Some("fish") => vec![
                "-l".to_owned(),
                "-i".to_owned(),
                format!("--command={command}"),
            ],
            _ => ["-l", "-i", "-c", "--", command]
                .map(str::to_owned)
                .to_vec(),
        };
        let mut env = self.env.clone();
        env.push(("PWD".to_owned(), folder.to_string_lossy().into_owned()));
        UserCommand {
            program: self.program.clone(),
            args,
            cwd: folder.to_path_buf(),
            env,
        }
    }
}

fn kind(program: &Path) -> Option<&str> {
    program
        .file_name()?
        .to_str()
        .filter(|name| ["zsh", "bash", "fish", "sh"].contains(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_of_aitvarass_reaches_a_command() {
        let shell = Shell::new(None, Path::new("/home/user"), |name| {
            Some(format!("value of {name}"))
        });
        let command = shell.launch("true", Path::new("/srv/site"));
        let names: Vec<&str> = command.env.iter().map(|(name, _)| name.as_str()).collect();
        assert!(names.contains(&"SSH_AUTH_SOCK"));
        assert!(!names.iter().any(|name| name.starts_with("AITVARAS")));
        assert_eq!(names.len(), INHERITED.len() + 5);
        assert_eq!(command.cwd, Path::new("/srv/site"));
    }

    #[test]
    fn an_unknown_or_missing_shell_is_replaced() {
        for own in ["zsh", "/nonexistent/zsh", "/usr/bin/env"] {
            let shell = Shell::new(Some(own.into()), Path::new("/"), |_| None);
            assert_ne!(shell.program, Path::new(own));
            assert!(shell.program.is_absolute());
        }
    }

    #[test]
    fn letters_outside_ascii_work_without_a_locale() {
        let ctype = |get: fn(&str) -> Option<String>| {
            Shell::new(None, Path::new("/"), get)
                .env
                .into_iter()
                .find(|(name, _)| name == "LC_CTYPE")
                .map(|(_, value)| value)
        };
        assert!(ctype(|_| None).unwrap().ends_with("UTF-8"));
        // The user's own stays.
        assert_eq!(
            ctype(|name| (name == "LANG").then(|| "de_DE.UTF-8".into())),
            None
        );
    }

    /// A command that looks like an option stays the command.
    #[test]
    fn the_command_is_one_argument() {
        for name in ["zsh", "bash", "sh", "fish"] {
            let shell = Shell {
                program: Path::new("/bin").join(name),
                env: Vec::new(),
            };
            let args = shell.launch("-x 'a b'\nnext", Path::new("/")).args;
            let last = args.last().unwrap();
            assert_eq!(last.trim_start_matches("--command="), "-x 'a b'\nnext");
            assert!(name == "fish" || args[args.len() - 2] == "--");
        }
    }
}
