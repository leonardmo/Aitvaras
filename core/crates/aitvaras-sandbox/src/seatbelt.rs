//! macOS: a Seatbelt profile run through `/usr/bin/sandbox-exec`.
//!
//! The profile is closed by default (`base.sbpl`). Paths go in as `-D`
//! parameters, never spliced into the profile text, so no path can change
//! the profile's meaning. The only generated text is a regex for a file's
//! siblings, built from escaped characters.

use std::path::{Path, PathBuf};

use crate::SandboxError;
use crate::policy::{LocalPort, Network, Policy};

/// The system's Seatbelt launcher. Only this absolute path is used.
pub const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// Services that don't exist. Only the sandbox with this mark allows the
/// first and denies the second.
pub(crate) fn mark_names(mark: &str) -> [String; 2] {
    ["yes", "no"].map(|which| format!("aitvaras.mark.{mark}.{which}"))
}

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

    // Read-only folders carved out of a denied one (`Policy::read_dirs`).
    let readable: Vec<(PathBuf, String)> = policy
        .read_dirs
        .iter()
        .enumerate()
        .map(|(i, dir)| {
            (
                dir.clone(),
                format!("(subpath (param \"{}\"))", param("READ_DIR", i, dir)),
            )
        })
        .collect();

    // Everything below a denied path, as one filter that excludes them all,
    // except the paths carved out of it: writable ones for every rule, and
    // read-only ones only in the filter the read rule uses, so they never
    // become writable.
    let denied_filters = |with_readable: bool| -> Vec<String> {
        policy
            .deny_read
            .iter()
            .enumerate()
            .map(|(i, path)| {
                let outside = format!("(require-not (subpath (param \"DENY_{i}\")))");
                let mut carved: Vec<&str> = writable
                    .iter()
                    .filter(|(own, _)| own.starts_with(path) && own != path)
                    .flat_map(|(_, filters)| filters.iter().map(String::as_str))
                    .collect();
                if with_readable {
                    carved.extend(
                        readable
                            .iter()
                            .filter(|(own, _)| own.starts_with(path) && own != path)
                            .map(|(_, filter)| filter.as_str()),
                    );
                }
                if carved.is_empty() {
                    outside
                } else {
                    format!("(require-any {outside} {})", carved.join(" "))
                }
            })
            .collect()
    };
    for (i, path) in policy.deny_read.iter().enumerate() {
        param("DENY", i, path);
    }
    let denied_for_reading = denied_filters(true);
    let denied = denied_filters(false);
    let within = |filter: String, denied: &[String]| -> String {
        if denied.is_empty() {
            filter
        } else {
            format!("(require-all {filter} {})", denied.join(" "))
        }
    };
    let outside_denied = |filter: String| within(filter, &denied);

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
        within("(subpath \"/\")".to_owned(), &denied_for_reading)
    ));

    // A program looks up its own folder from the top (Codex does with its
    // home), and stops at a denied folder on the way. Those can be looked up
    // themselves: never listed, and nothing else in them.
    for (i, dir) in policy.ways_to_carved().into_iter().enumerate() {
        text.push_str(&format!(
            "(allow file-read-metadata (literal (param \"{}\")))\n",
            param("ON_THE_WAY", i, &dir)
        ));
    }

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
    // The writable folders themselves can't be moved or deleted either, nor
    // the folders above a denied path: moved, it would no longer be denied.
    let mut pinned: Vec<PathBuf> = policy.folders_to_keep();
    for path in &policy.deny_read {
        for dir in policy.ancestors_to_pin(path) {
            if !pinned.contains(&dir) {
                pinned.push(dir);
            }
        }
    }
    // A link on the way to a denied path keeps leading there, and none can
    // be put where the way ends.
    for (i, path) in policy.ways_to_keep().enumerate() {
        text.push_str(&format!(
            "(deny file-write* (literal (param \"{}\")))\n",
            param("WAY", i, path)
        ));
        for dir in policy.ancestors_to_pin(path) {
            if !pinned.contains(&dir) {
                pinned.push(dir);
            }
        }
    }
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

    // Cloning a folder copies what is denied below it without reading it,
    // so no folder above a denied path can be cloned. Single files can.
    let mut above: Vec<&Path> = Vec::new();
    for path in &policy.deny_read {
        for dir in path.ancestors().skip(1) {
            if !above.contains(&dir) {
                above.push(dir);
            }
        }
    }
    for (i, dir) in above.into_iter().enumerate() {
        text.push_str(&format!(
            "(deny file-clone (literal (param \"{}\")))\n",
            param("ABOVE", i, dir)
        ));
    }

    text.push_str("\n; --- Aitvaras: network ---\n");
    match policy.network {
        Network::Off => {}
        Network::Proxy { port } => text.push_str(&format!(
            "(allow network-outbound (remote tcp \"localhost:{port}\"))\n"
        )),
        Network::Serve { port } => text.push_str(&format!(
            "(allow network-bind network-inbound (local tcp \"localhost:{port}\"))\n"
        )),
    }
    // "localhost" here also means this Mac's own network address, and a
    // server on `0.0.0.0` passes: `ports` has what follows from that.
    for LocalPort { port, serve } in &policy.ports {
        text.push_str(&format!(
            "(allow network-outbound (remote tcp \"localhost:{port}\"))\n"
        ));
        if *serve {
            text.push_str(&format!(
                "(allow network-bind network-inbound (local tcp \"localhost:{port}\"))\n"
            ));
        }
    }
    if let Some(mark) = &policy.mark {
        if mark.is_empty() || !mark.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(SandboxError::Policy("a mark is letters and digits".into()));
        }
        let [yes, no] = mark_names(mark);
        text.push_str(&format!(
            "(allow mach-lookup (global-name \"{yes}\"))\n\
             (deny mach-lookup (global-name \"{no}\"))\n"
        ));
    }
    if policy.gpu {
        // What Metal needs to compute: the GPU itself and the compiler for
        // its programs.
        text.push_str(
            "\n; --- Aitvaras: GPU ---\n\
             (allow iokit-open (iokit-user-client-class \"AGXDeviceUserClient\"))\n\
             (allow mach-lookup (xpc-service-name \"com.apple.MTLCompilerService\"))\n",
        );
    }
    Ok((text, params))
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
    fn a_read_only_folder_is_only_in_the_read_rule() {
        let mut policy = Policy::new();
        policy.deny_read.push(PathBuf::from("/state"));
        policy.read_dirs.push(PathBuf::from("/state/attachments/a"));
        let (text, _) = profile(&policy).unwrap();
        let read = text
            .lines()
            .find(|line| line.starts_with("(allow file-read* (require-all (subpath \"/\")"))
            .unwrap();
        let write = text
            .lines()
            .find(|line| line.starts_with("(allow file-write*"))
            .unwrap();
        assert!(read.contains("READ_DIR_0"));
        assert!(!write.contains("READ_DIR_0"));
    }

    #[test]
    fn only_the_folders_on_the_way_can_be_looked_up() {
        let mut policy = Policy::new();
        policy.deny_read.push(PathBuf::from("/state"));
        policy.deny_read.push(PathBuf::from("/secret"));
        policy.read_dirs.push(PathBuf::from("/state/attachments/a"));
        policy.write_dirs.push(PathBuf::from("/state/work"));
        let (text, params) = profile(&policy).unwrap();
        let lines = text.lines().filter(|line| {
            line.contains("(allow file-read-metadata (literal (param \"ON_THE_WAY_")
        });
        assert_eq!(lines.count(), 2);
        let mut ways: Vec<&str> = params
            .iter()
            .filter(|(key, _)| key.starts_with("ON_THE_WAY_"))
            .map(|(_, path)| path.as_str())
            .collect();
        ways.sort_unstable();
        assert_eq!(ways, ["/state", "/state/attachments"]);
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
    fn no_network_rule_without_a_proxy() {
        let (text, _) = profile(&Policy::new()).unwrap();
        assert!(!text.contains("remote tcp"));
        assert!(text.contains("(deny default)"));
        assert!(!text.contains("network-bind") && !text.contains("AGXDevice"));
    }

    #[test]
    fn a_mark_adds_no_rule_of_its_own() {
        let mut policy = Policy::new();
        for bad in ["", "a\"))(allow network*)(deny x (y \"", "a b"] {
            policy.mark = Some(bad.into());
            assert!(profile(&policy).is_err(), "{bad}");
        }
        policy.mark = Some("abc1".into());
        assert!(
            profile(&policy)
                .unwrap()
                .0
                .contains("aitvaras.mark.abc1.no")
        );
    }

    #[test]
    fn only_a_serving_command_may_listen() {
        let mut policy = Policy::new();
        policy.ports = [(3000, true), (3001, false)]
            .map(|(port, serve)| LocalPort { port, serve })
            .to_vec();
        let (text, _) = profile(&policy).unwrap();
        for port in [3000, 3001] {
            assert!(text.contains(&format!("(remote tcp \"localhost:{port}\")")));
        }
        assert!(text.contains("(local tcp \"localhost:3000\")"));
        assert!(!text.contains("(local tcp \"localhost:3001\")"));
    }

    #[test]
    fn a_server_gets_its_port_and_no_way_out() {
        let mut policy = Policy::new();
        policy.network = Network::Serve { port: 4321 };
        let (text, _) = profile(&policy).unwrap();
        assert!(text.contains("(local tcp \"localhost:4321\")"));
        assert!(!text.contains("remote tcp"));
    }
}
