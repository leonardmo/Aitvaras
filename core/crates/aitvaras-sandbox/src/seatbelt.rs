//! macOS: a Seatbelt profile run through `/usr/bin/sandbox-exec`.
//!
//! The profile is closed by default (`base.sbpl`). Paths go in as `-D`
//! parameters, never spliced into the profile text, so no path can change
//! the profile's meaning. The only generated text is a regex for a file's
//! siblings, built from escaped characters.

use std::path::{Path, PathBuf};

use crate::SandboxError;
use crate::policy::{Network, Policy};

/// The system's Seatbelt launcher. Only this absolute path is used.
pub const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

const BASE: &str = include_str!("base.sbpl");

/// The program and arguments that run `program` inside the sandbox.
pub fn wrap(
    policy: &Policy,
    program: &Path,
    args: &[String],
) -> Result<(PathBuf, Vec<String>), SandboxError> {
    let (profile, params) = profile(policy)?;
    let mut wrapped = vec!["-p".to_owned(), profile];
    for (key, value) in params {
        wrapped.push(format!("-D{key}={value}"));
    }
    wrapped.push(program.to_string_lossy().into_owned());
    wrapped.extend(args.iter().cloned());
    Ok((PathBuf::from(SANDBOX_EXEC), wrapped))
}

/// The profile text and its parameters.
pub fn profile(policy: &Policy) -> Result<(String, Vec<(String, String)>), SandboxError> {
    policy.validate()?;
    let mut params: Vec<(String, String)> = Vec::new();
    let mut param = |prefix: &str, index: usize, path: &Path| -> String {
        let key = format!("{prefix}_{index}");
        params.push((key.clone(), path.to_string_lossy().into_owned()));
        key
    };

    // Writable folders and files, each with the filters that match it.
    let mut writable: Vec<(PathBuf, Vec<String>)> = Vec::new();
    for (i, dir) in policy.write_dirs.iter().enumerate() {
        writable.push((
            dir.clone(),
            vec![format!(
                "(subpath (param \"{}\"))",
                param("WRITE_DIR", i, dir)
            )],
        ));
    }
    for (i, file) in policy.write_files.iter().enumerate() {
        writable.push((
            file.clone(),
            vec![
                format!("(literal (param \"{}\"))", param("WRITE_FILE", i, file)),
                format!("(regex #\"^{}\\.[^/]+$\")", regex_escape(file)?),
            ],
        ));
    }

    // Everything below a denied path, as one filter that excludes them all,
    // except the writable paths carved out of it (`Policy::deny_read`).
    let denied: Vec<String> = policy
        .deny_read
        .iter()
        .enumerate()
        .map(|(i, path)| {
            let outside = format!(
                "(require-not (subpath (param \"{}\")))",
                param("DENY", i, path)
            );
            let carved: Vec<&str> = writable
                .iter()
                .filter(|(own, _)| own.starts_with(path) && own != path)
                .flat_map(|(_, filters)| filters.iter().map(String::as_str))
                .collect();
            if carved.is_empty() {
                outside
            } else {
                format!("(require-any {outside} {})", carved.join(" "))
            }
        })
        .collect();
    let outside_denied = |filter: String| -> String {
        if denied.is_empty() {
            filter
        } else {
            format!("(require-all {filter} {})", denied.join(" "))
        }
    };

    let mut text = String::from(BASE);
    text.push_str("\n; --- Aitvaras: files ---\n");
    text.push_str("(allow user-preference-read)\n");
    // Read-only MAC policy flags; the keychain checks them before it saves
    // (a CLI refreshing its login).
    text.push_str("(allow sysctl-read (sysctl-name-prefix \"security.mac.\"))\n");
    // Preferences through cfprefsd's shared memory (Codex reads managed
    // preferences at start and refuses to load without them).
    text.push_str("(allow ipc-posix-shm-read* (ipc-posix-name-prefix \"apple.cfprefs.\"))\n");
    text.push_str(&format!(
        "(allow file-read* {})\n",
        outside_denied("(subpath \"/\")".to_owned())
    ));

    let mut write_filters: Vec<String> = writable.into_iter().flat_map(|(_, f)| f).collect();
    // Terminals and the null device; never other devices.
    write_filters.push("(literal \"/dev/null\")".to_owned());
    write_filters.push("(literal \"/dev/zero\")".to_owned());
    write_filters.push("(literal \"/dev/tty\")".to_owned());
    write_filters.push("(literal \"/dev/dtracehelper\")".to_owned());
    text.push_str(&format!(
        "(allow file-write* {})\n",
        outside_denied(format!("(require-any {})", write_filters.join(" ")))
    ));

    // Protected paths: no write of any kind (data, create, rename, delete,
    // hard link) at or below them, and the folders on the way to them from
    // the writable folder can't be moved or deleted. Seatbelt lets the
    // later, more specific deny win over the writable folder's allow.
    let mut pinned: Vec<PathBuf> = Vec::new();
    for (i, path) in policy.protect.iter().enumerate() {
        text.push_str(&format!(
            "(deny file-write* (subpath (param \"{}\")))\n",
            param("PROTECT", i, path)
        ));
        for dir in policy.ancestors_to_pin(path) {
            if !pinned.contains(&dir) {
                pinned.push(dir);
            }
        }
    }
    for (i, dir) in pinned.iter().enumerate() {
        text.push_str(&format!(
            "(deny file-write-unlink (literal (param \"{}\")))\n",
            param("PIN", i, dir)
        ));
    }
    for filter in everywhere(policy)? {
        text.push_str(&format!("(deny file-write* {filter})\n"));
    }

    text.push_str("\n; --- Aitvaras: network ---\n");
    if let Network::Proxy { port } = policy.network {
        text.push_str(&format!(
            "(allow network-outbound (remote tcp \"localhost:{port}\"))\n"
        ));
    }
    Ok((text, params))
}

/// The filters for [`Policy::protect_everywhere`]: below every writable
/// folder, at any depth, each folder on the way by its own name (so it
/// can't be created, moved in or out, or replaced, whatever it holds) and
/// the path itself with everything below it. `.claude/skills` becomes
/// `^<root>/(.*/)?\.claude$` and `^<root>/(.*/)?\.claude/skills(/.*)?$`.
/// Seatbelt matches these regexes without regard to case on a volume that
/// ignores case, as it does its other path filters. A writable folder
/// whose path can't go into a regex (a `"` in it) refuses the launch
/// rather than leave it out.
fn everywhere(policy: &Policy) -> Result<Vec<String>, SandboxError> {
    let mut filters = Vec::new();
    if policy.protect_everywhere.is_empty() {
        return Ok(filters);
    }
    for root in &policy.write_dirs {
        let root = regex_escape(root)?;
        for relative in &policy.protect_everywhere {
            let parts: Vec<String> = relative
                .components()
                .map(|part| regex_escape(Path::new(part.as_os_str())))
                .collect::<Result<_, _>>()?;
            for end in 1..=parts.len() {
                let tail = if end == parts.len() { "(/.*)?" } else { "" };
                let filter = format!(
                    "(regex #\"^{root}/(.*/)?{}{tail}$\")",
                    parts[..end].join("/")
                );
                if !filters.contains(&filter) {
                    filters.push(filter);
                }
            }
        }
    }
    Ok(filters)
}

/// `path` as a regex that matches only itself. Refuses characters that
/// could end the profile's raw string.
fn regex_escape(path: &Path) -> Result<String, SandboxError> {
    let text = path
        .to_str()
        .ok_or_else(|| SandboxError::Policy("a path isn't valid UTF-8".into()))?;
    let mut out = String::with_capacity(text.len() * 2);
    for c in text.chars() {
        match c {
            '"' | '\n' | '\r' | '\0' => {
                return Err(SandboxError::Policy(format!(
                    "{text:?} can't be written into a Seatbelt profile"
                )));
            }
            '\\' | '.' | '+' | '*' | '?' | '(' | ')' | '|' | '[' | ']' | '{' | '}' | '^' | '$' => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_parameters_not_profile_text() {
        let mut policy = Policy::new();
        policy
            .write_dirs
            .push(PathBuf::from("/tmp/a\") (allow default) (\""));
        let (text, params) = profile(&policy).unwrap();
        assert!(!text.contains("(allow default)"));
        assert_eq!(params[0].0, "WRITE_DIR_0");
    }

    #[test]
    fn a_file_regex_refuses_quotes() {
        let mut policy = Policy::new();
        policy.write_files.push(PathBuf::from("/tmp/a\"b"));
        assert!(profile(&policy).is_err());
    }

    #[test]
    fn regex_escapes_dots() {
        assert_eq!(
            regex_escape(Path::new("/home/user/.claude.json")).unwrap(),
            "/home/user/\\.claude\\.json"
        );
    }

    #[test]
    fn protected_everywhere_names_each_folder_and_the_path() {
        let mut policy = Policy::new();
        policy.write_dirs.push(PathBuf::from("/p"));
        policy.write_dirs.push(PathBuf::from("/t"));
        policy
            .protect_everywhere(Path::new(".claude/skills"))
            .protect_everywhere(Path::new(".claude/commands"));
        let (text, _) = profile(&policy).unwrap();
        for filter in [
            r#"(deny file-write* (regex #"^/p/(.*/)?\.claude$"))"#,
            r#"(deny file-write* (regex #"^/p/(.*/)?\.claude/skills(/.*)?$"))"#,
            r#"(deny file-write* (regex #"^/p/(.*/)?\.claude/commands(/.*)?$"))"#,
            r#"(deny file-write* (regex #"^/t/(.*/)?\.claude/skills(/.*)?$"))"#,
        ] {
            assert!(text.contains(filter), "{filter}\n{text}");
        }
        assert_eq!(text.matches(r#"/p/(.*/)?\.claude$"#).count(), 1);
    }

    #[test]
    fn protected_everywhere_takes_only_plain_relative_paths() {
        let mut policy = Policy::new();
        for bad in ["/abs", "../up", "a/../b", "", "./x"] {
            policy.protect_everywhere(Path::new(bad));
        }
        assert!(
            policy.protect_everywhere.is_empty(),
            "{:?}",
            policy.protect_everywhere
        );
        policy.protect_everywhere.push(PathBuf::from("../up"));
        assert!(profile(&policy).is_err());
    }

    #[test]
    fn no_network_rule_without_a_proxy() {
        let (text, _) = profile(&Policy::new()).unwrap();
        assert!(!text.contains("remote tcp"));
        assert!(text.contains("(deny default)"));
    }
}
