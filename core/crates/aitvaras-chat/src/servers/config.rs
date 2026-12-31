//! Whether an agent could change what `ssh` does (D42). `ssh` runs programs
//! its settings name, so before Aitvaras starts it for a chat, no settings
//! file, no folder on the way to one and no path in one may lie where agents
//! write: a project's folder or a worktree.

use std::collections::{HashSet, VecDeque};
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

/// Settings whose path does nothing but name a key or a socket.
const HARMLESS: &[&str] = &["identityfile", "certificatefile", "controlpath", "host"];
const MOST_FILES: usize = 200;

/// The folders agents write to.
#[derive(Clone, Debug, Default)]
pub(super) struct Roots(Vec<PathBuf>);

impl Roots {
    pub fn new(folders: impl IntoIterator<Item = PathBuf>) -> Self {
        let mut roots = Vec::new();
        for folder in folders {
            roots.push(lower(&crate::git::canonical(&folder)));
            roots.push(lower(&folder));
        }
        Roots(roots)
    }

    /// Whether an agent could decide what is at `path`: it, or a link on the
    /// way to it, lies in one of the folders.
    pub fn reach(&self, path: &Path) -> bool {
        let Some(hops) = hops(path) else {
            return true;
        };
        hops.iter()
            .map(|hop| lower(hop))
            .any(|hop| self.0.iter().any(|root| hop.starts_with(root)))
    }

    /// Whether one of the folders lies below `folder`.
    fn below(&self, folder: &Path) -> bool {
        let folder = lower(&crate::git::canonical(folder));
        self.0.iter().any(|root| root.starts_with(&folder))
    }
}

/// Most disks ignore the case, so for a refusal it never counts.
fn lower(path: &Path) -> PathBuf {
    PathBuf::from(path.to_string_lossy().to_lowercase())
}

/// Every place the system passes on the way to `path`, links included.
/// `None` when the links go in a circle.
fn hops(path: &Path) -> Option<Vec<PathBuf>> {
    let parts = |path: &Path| -> VecDeque<_> {
        path.components()
            .map(|part| part.as_os_str().to_owned())
            .collect()
    };
    let mut rest = parts(path);
    let mut here = PathBuf::from("/");
    let mut passed = Vec::new();
    let mut links = 0;
    while let Some(part) = rest.pop_front() {
        match Path::new(&part).components().next() {
            Some(Component::RootDir) => here = PathBuf::from("/"),
            Some(Component::ParentDir) => {
                here.pop();
            }
            Some(Component::Normal(name)) => {
                let next = here.join(name);
                passed.push(next.clone());
                match std::fs::read_link(&next) {
                    Ok(target) => {
                        links += 1;
                        if links > 40 {
                            return None;
                        }
                        let mut target = parts(&target);
                        target.append(&mut rest);
                        rest = target;
                    }
                    Err(_) => here = next,
                }
            }
            _ => {}
        }
    }
    passed.push(here);
    Some(passed)
}

/// Why `ssh` isn't started, for the agent and the user.
fn writable(path: &Path) -> String {
    format!(
        "The SSH settings lead to {}, which agents can change. Aitvaras doesn't connect with \
         them.",
        path.display()
    )
}

/// Checks the settings files `ssh` reads: `file` with the folder its relative
/// includes start from. The names of servers they spell out.
pub(super) fn check(
    files: &[(PathBuf, PathBuf)],
    home: &Path,
    roots: &Roots,
) -> Result<HashSet<String>, String> {
    let mut names = HashSet::new();
    let mut seen = HashSet::new();
    let mut open: Vec<_> = files.to_vec();
    while let Some((file, base)) = open.pop() {
        if !seen.insert(file.clone()) {
            continue;
        }
        if seen.len() > MOST_FILES {
            return Err("The SSH settings include too many files to check.".into());
        }
        if roots.reach(&file) {
            return Err(writable(&file));
        }
        let text = match std::fs::read(&file) {
            Ok(text) => String::from_utf8_lossy(&text).into_owned(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) if file.is_dir() => continue,
            Err(_) => {
                return Err(format!(
                    "Aitvaras can't read {} to check it.",
                    file.display()
                ));
            }
        };
        for line in text.lines() {
            let Some((key, value)) = setting(line) else {
                continue;
            };
            if key == "host" {
                let plain = |name: &String| !name.contains(['*', '?', '!']);
                names.extend(words(value).into_iter().filter(plain));
            }
            if key == "include" {
                for pattern in words(value) {
                    let from = expand(&pattern, home).unwrap_or_else(|| base.join(&pattern));
                    for found in included(&from, roots)? {
                        open.push((found, base.clone()));
                    }
                }
            } else if !HARMLESS.contains(&key.as_str())
                && let Some(path) = paths(value, home).find(|path| roots.reach(path))
            {
                return Err(writable(&path));
            }
        }
    }
    Ok(names)
}

/// A line's keyword in lower case, and the rest.
fn setting(line: &str) -> Option<(String, &str)> {
    let line = line.trim();
    if line.starts_with('#') {
        return None;
    }
    let line = line.trim_start_matches('"');
    let end = line.find(|c: char| c.is_whitespace() || matches!(c, '=' | '"'))?;
    let rest =
        line[end..].trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '=' | '"'));
    Some((line[..end].to_lowercase(), rest))
}

fn words(value: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    for c in value.chars() {
        match quote {
            Some(open) if c == open => quote = None,
            Some(_) => word.push(c),
            None if matches!(c, '"' | '\'') => quote = Some(c),
            None if c.is_whitespace() => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            None => word.push(c),
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

/// The absolute path a text stands for.
fn expand(text: &str, home: &Path) -> Option<PathBuf> {
    for start in ["~/", "$HOME/", "${HOME}/", "%d/"] {
        if let Some(rest) = text.strip_prefix(start) {
            return Some(home.join(rest));
        }
    }
    text.starts_with('/').then(|| PathBuf::from(text))
}

/// Every path a value names, also inside a command line.
fn paths<'a>(value: &'a str, home: &'a Path) -> impl Iterator<Item = PathBuf> + 'a {
    let whole = words(value);
    let parts: Vec<String> = whole
        .iter()
        .flat_map(|word| {
            word.split(|c: char| c.is_whitespace() || "=:;|&()<>`,'\"".contains(c))
                .map(str::to_owned)
        })
        .collect();
    whole
        .into_iter()
        .chain(parts)
        .filter_map(move |word| expand(&word, home))
}

/// The files an `Include` names, with `*` and `?`.
fn included(pattern: &Path, roots: &Roots) -> Result<Vec<PathBuf>, String> {
    let text = pattern.to_string_lossy();
    if text.contains(['$', '%', '[', '~', '\\']) {
        return Err(format!(
            "Aitvaras can't tell which files the SSH settings include with {text}."
        ));
    }
    let mut found = vec![PathBuf::from("/")];
    let mut parts = pattern.components().skip(1).peekable();
    while let Some(part) = parts.next() {
        let name = part.as_os_str().to_string_lossy();
        if !name.contains(['*', '?']) {
            for path in &mut found {
                path.push(part);
            }
            continue;
        }
        let mut next = Vec::new();
        for folder in &found {
            // What an agent adds there later would be included, too.
            if roots.reach(folder) || (parts.peek().is_some() && roots.below(folder)) {
                return Err(writable(folder));
            }
            for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                if matches(&name, &entry.file_name()) {
                    next.push(entry.path());
                }
            }
        }
        if next.len() > MOST_FILES {
            return Err("The SSH settings include too many files to check.".into());
        }
        found = next;
    }
    Ok(found)
}

fn matches(pattern: &str, name: &OsStr) -> bool {
    fn at(pattern: &[char], name: &[char]) -> bool {
        match pattern.split_first() {
            None => name.is_empty(),
            Some(('*', rest)) => (0..=name.len()).any(|skip| at(rest, &name[skip..])),
            Some(('?', rest)) => !name.is_empty() && at(rest, &name[1..]),
            Some((c, rest)) => name.first() == Some(c) && at(rest, &name[1..]),
        }
    }
    let name = name.to_string_lossy();
    // As in a shell, a hidden file needs its dot.
    if name.starts_with('.') && !pattern.starts_with('.') {
        return false;
    }
    let chars = |text: &str| text.chars().collect::<Vec<_>>();
    at(&chars(pattern), &chars(&name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    struct World {
        _dir: tempfile::TempDir,
        home: PathBuf,
        project: PathBuf,
    }

    impl World {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let home = dir.path().canonicalize().unwrap();
            let project = home.join("Work/site");
            std::fs::create_dir_all(&project).unwrap();
            std::fs::create_dir_all(home.join(".ssh/config.d")).unwrap();
            World {
                _dir: dir,
                home,
                project,
            }
        }

        fn write(&self, name: &str, text: &str) {
            let path = self.home.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        fn check(&self) -> Result<(), String> {
            self.names().map(|_| ())
        }

        fn names(&self) -> Result<HashSet<String>, String> {
            let ssh = self.home.join(".ssh");
            let roots = Roots::new([self.project.clone()]);
            check(&[(ssh.join("config"), ssh)], &self.home, &roots)
        }
    }

    #[test]
    fn ordinary_settings_pass() {
        let w = World::new();
        assert_eq!(w.check(), Ok(()), "no settings at all");
        w.write(
            ".ssh/config",
            "# ~/Work/site/x\nInclude config.d/*\nInclude ~/.orb/ssh/config missing\nHost home\n  \
             HostName 192.0.2.7\n  IdentityFile ~/Work/site/key\n  ProxyCommand nc -X 5 %h %p\n  \
             IdentityAgent \"~/Library/Group Containers/agent.sock\"\n",
        );
        w.write(".ssh/config.d/work", "Host w\n  User alex\n");
        assert_eq!(w.check(), Ok(()));
        let names = HashSet::from(["home".to_owned(), "w".to_owned()]);
        assert_eq!(w.names(), Ok(names));
        // A pattern isn't a server the user wrote down.
        w.write(".ssh/config", "Host * !x *.example.org nas\n");
        assert_eq!(w.names(), Ok(HashSet::from(["nas".to_owned()])));
    }

    /// Attack: a settings file an agent can change, on every way there.
    #[test]
    fn settings_an_agent_can_change_are_refused() {
        for text in [
            "Include ~/Work/site/ssh",
            "include=\"~/Work/site/ssh\"",
            "Include ../Work/site/ssh",
            "Include ~/work/SITE/ssh",
            "Include ~/Work/site/*",
            "Include ~/Work/*/ssh",
            "Include ~/.ssh/config.d/../../Work/site/x",
            "Include ${SOMEWHERE}/x",
            "Include config.d/more",
            "Include config.d/*",
            "Host home\n ProxyCommand ~/Work/site/run.sh %h",
            "Host home\n ProxyCommand sh -c 'exec ~/Work/site/run.sh'",
            "Match exec \"/bin/sh $HOME/Work/site/run.sh\"",
            "Match host x exec=\"~/Work/site/run.sh\"",
            "UserKnownHostsFile ~/.ssh/known_hosts ~/Work/site/known",
            "PKCS11Provider=~/Work/site/lib.so",
        ] {
            let w = World::new();
            w.write("Work/site/inner", "Host x\n");
            symlink("../../Work/site/inner", w.home.join(".ssh/config.d/more")).unwrap();
            w.write(".ssh/config", text);
            assert!(w.check().is_err(), "{text}");
        }
    }

    #[test]
    fn a_link_through_a_project_is_seen() {
        let w = World::new();
        // Its end is outside, but an agent could point the link elsewhere.
        w.write("safe/config", "Host x\n");
        symlink(w.home.join("safe/config"), w.project.join("link")).unwrap();
        symlink(w.project.join("link"), w.home.join(".ssh/config")).unwrap();
        assert!(w.check().is_err());
        let w = World::new();
        std::fs::remove_dir_all(w.home.join(".ssh")).unwrap();
        std::fs::create_dir(w.project.join("ssh")).unwrap();
        symlink(w.project.join("ssh"), w.home.join(".ssh")).unwrap();
        assert!(w.check().is_err(), "the folder itself is a link");
        let w = World::new();
        symlink("config", w.home.join(".ssh/config")).unwrap();
        assert!(w.check().is_err(), "a circle");
    }

    #[test]
    fn a_folder_with_a_similar_name_is_not_the_project() {
        let w = World::new();
        w.write("Work/site-notes/ssh", "Host x\n");
        w.write(".ssh/config", "Include ~/Work/site-notes/ssh");
        assert_eq!(w.check(), Ok(()));
    }
}
