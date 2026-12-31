//! What a finished turn's summary states as fact: files with their changed
//! lines, checks with their results. Read from the calls themselves, never
//! from what the agent says about them; what a call doesn't tell stays
//! unknown.

pub(crate) use aitvaras_agents::claude::runs_on;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One file the turn's edits changed. Files a command changed aren't known.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct FileChange {
    pub path: String,
    /// Lines added and removed, over all its edits. Missing when an edit
    /// didn't say, such as writing over a file that was there before.
    pub added: Option<u32>,
    pub removed: Option<u32>,
}

/// A command that tests or checks, with its latest result in the turn.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct CheckResult {
    pub command: String,
    /// Missing when the command's result isn't the check's own, as in
    /// `cargo test | tail`.
    pub passed: Option<bool>,
}

/// Added and removed lines.
pub(crate) type Lines = Option<(u32, u32)>;

fn count(lines: usize) -> u32 {
    u32::try_from(lines).unwrap_or(u32::MAX)
}

/// The changed lines of one edit in Codex's `changes`.
pub(crate) fn codex_lines(change: &Value) -> Lines {
    let diff = change["diff"].as_str()?;
    let kind = change["kind"]["type"]
        .as_str()
        .or(change["kind"].as_str())
        .unwrap_or("update");
    match kind {
        // The file's text, not a diff.
        "add" => Some((count(diff.lines().count()), 0)),
        "delete" => Some((0, count(diff.lines().count()))),
        _ => {
            let (mut added, mut removed, mut hunk) = (0, 0, false);
            for line in diff.lines() {
                match line.as_bytes().first() {
                    Some(b'@') => hunk = true,
                    // Before the first hunk: the "---" and "+++" header.
                    Some(b'+') if hunk => added += 1,
                    Some(b'-') if hunk => removed += 1,
                    _ => {}
                }
            }
            hunk.then_some((added, removed))
        }
    }
}

/// The changed lines of one of Claude's edits. `output` tells a new file
/// from one that was written over.
pub(crate) fn claude_lines(tool: &str, input: &Value, output: &str) -> Lines {
    match tool.to_ascii_lowercase().as_str() {
        "edit" => replaced(input),
        "multiedit" => {
            let edits = input["edits"].as_array()?;
            edits
                .iter()
                .try_fold((0u32, 0u32), |(added, removed), edit| {
                    let (more, less) = replaced(edit)?;
                    Some((added.saturating_add(more), removed.saturating_add(less)))
                })
        }
        "write" if output.contains("created successfully") => {
            Some((count(input["content"].as_str()?.lines().count()), 0))
        }
        _ => None,
    }
}

/// One replacement, without the lines both sides start and end with.
fn replaced(edit: &Value) -> Lines {
    // How often it was replaced isn't in the call.
    if edit["replace_all"].as_bool() == Some(true) {
        return None;
    }
    let old: Vec<&str> = edit["old_string"].as_str()?.lines().collect();
    let new: Vec<&str> = edit["new_string"].as_str()?.lines().collect();
    let same = |pairs: &mut dyn Iterator<Item = (&&str, &&str)>| {
        pairs.take_while(|(old, new)| old == new).count()
    };
    let start = same(&mut old.iter().zip(&new));
    let end = same(&mut old[start..].iter().rev().zip(new[start..].iter().rev()));
    Some((
        count(new.len() - start - end),
        count(old.len() - start - end),
    ))
}

/// Programs that test or check, as the words a command starts with.
const CHECKS: &[&[&str]] = &[
    &["cargo", "test"],
    &["cargo", "nextest"],
    &["cargo", "clippy"],
    &["cargo", "check"],
    &["swift", "test"],
    &["xcodebuild", "test"],
    &["go", "test"],
    &["go", "vet"],
    &["npm", "test"],
    &["npm", "run", "test"],
    &["npm", "run", "lint"],
    &["pnpm", "test"],
    &["pnpm", "run", "test"],
    &["pnpm", "lint"],
    &["yarn", "test"],
    &["yarn", "lint"],
    &["bun", "test"],
    &["deno", "test"],
    &["npx", "jest"],
    &["npx", "vitest"],
    &["npx", "tsc"],
    &["npx", "playwright", "test"],
    &["pytest"],
    &["python", "-m", "pytest"],
    &["python3", "-m", "pytest"],
    &["python", "-m", "unittest"],
    &["python3", "-m", "unittest"],
    &["uv", "run", "pytest"],
    &["tox"],
    &["jest"],
    &["vitest"],
    &["tsc"],
    &["ctest"],
    &["rspec"],
    &["bundle", "exec", "rspec"],
    &["phpunit"],
    &["dotnet", "test"],
    &["mvn", "test"],
    &["mix", "test"],
    &["make", "test"],
    &["make", "check"],
    &["make", "lint"],
    &["gradle", "test"],
    &["./gradlew", "test"],
];

/// A check and the folder its command went to first, if it did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Check {
    pub(crate) folder: Option<String>,
    pub(crate) result: CheckResult,
}

/// Adds a check, in place of its earlier result. The same command in
/// another folder is another check.
pub(crate) fn add(checks: &mut Vec<Check>, check: Check) {
    checks.retain(|known| {
        (&known.folder, &known.result.command) != (&check.folder, &check.result.command)
    });
    checks.push(check);
}

/// The checks as the user sees them: with their folder where the command
/// alone doesn't tell them apart.
pub(crate) fn shown(checks: &[Check]) -> Vec<CheckResult> {
    let twice = |command: &str| {
        let same = checks
            .iter()
            .filter(|check| check.result.command == command);
        same.count() > 1
    };
    checks
        .iter()
        .map(|check| {
            let mut result = check.result.clone();
            if let Some(folder) = &check.folder
                && twice(&result.command)
            {
                result.command = format!("{} in {folder}", result.command);
            }
            result
        })
        .collect()
}

/// The checks one command ran. `succeeded`: how the whole command ended;
/// `None` while that isn't known (it runs in the background).
pub(crate) fn checks(input: &Value, succeeded: Option<bool>) -> Vec<Check> {
    let Some(command) = command(input) else {
        return Vec::new();
    };
    let background = input["run_in_background"].as_bool() == Some(true);
    // After these a command's end isn't that of every part. In a quoted
    // argument they only make the result unknown.
    let Some((parts, plain)) = parts(&command) else {
        return Vec::new();
    };
    let known = succeeded.filter(|_| plain && !background);
    parts
        .iter()
        .enumerate()
        .filter(|(_, part)| is_check(part))
        .map(|(index, part)| Check {
            folder: within(input["cwd"].as_str(), folder(&parts[..index])),
            result: CheckResult {
                command: part
                    .split_whitespace()
                    .take_while(|word| !redirects(word))
                    .collect::<Vec<_>>()
                    .join(" "),
                passed: match known {
                    Some(true) => Some(true),
                    // Only the last part's failure is surely its own: another
                    // one may have failed or never run.
                    Some(false)
                        if parts.len() == 1
                            || index + 1 == parts.len() && only_moves(&parts[..index]) =>
                    {
                        Some(false)
                    }
                    _ => None,
                },
            },
        })
        .collect()
}

/// Where `to` leads from `base`. `None` is the folder it all started in.
pub(crate) fn within(base: Option<&str>, to: Option<String>) -> Option<String> {
    let Some(to) = to else {
        return base.map(str::to_owned);
    };
    let base = base.filter(|_| !to.starts_with(['/', '~', '$']));
    let mut path: Vec<&str> = Vec::new();
    for part in base.unwrap_or_default().split('/').chain(to.split('/')) {
        match part {
            "" | "." => {}
            ".." if path.last().is_some_and(|last| *last != "..") => {
                path.pop();
            }
            _ => path.push(part),
        }
    }
    let root = if base.unwrap_or(&to).starts_with('/') {
        "/"
    } else {
        ""
    };
    Some(format!("{root}{}", path.join("/"))).filter(|path| !path.is_empty())
}

/// Where the parts before a check went.
fn folder(before: &[&str]) -> Option<String> {
    before
        .iter()
        .filter_map(|part| part.strip_prefix("cd "))
        .map(|to| to.trim().trim_matches(['"', '\'']).to_owned())
        .fold(None, |at, to| within(at.as_deref(), Some(to)))
}

/// Claude Code says so when a command left the folders it may work in: the
/// shell is back where it started.
pub(crate) fn went_back(output: &str) -> bool {
    output.contains("Shell cwd was reset to ")
}

/// Whether all a command said is that a folder it goes to first isn't
/// there, so nothing after it ran.
pub(crate) fn went_nowhere(output: &str) -> bool {
    let mut lines = output
        .lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with("Exit code "));
    lines
        .next()
        .is_some_and(|line| line.contains("cd:") && line.to_lowercase().contains("no such file"))
        && lines.next().is_none()
}

/// The commands in a line, and whether only `&&` joins them. The `&` of a
/// redirection (`2>&1`, `&>file`) joins none, and neither does anything in
/// quotes. `None` when that can't be told: quotes that stay open, or a
/// here-document, whose lines are text.
fn parts(line: &str) -> Option<(Vec<&str>, bool)> {
    let bytes = line.as_bytes();
    let next = |at: usize| bytes.get(at + 1).copied();
    let (mut parts, mut start, mut plain, mut at) = (Vec::new(), 0, true, 0);
    let mut quote = None;
    while at < bytes.len() {
        let byte = bytes[at];
        let mut step = 1;
        match quote {
            _ if byte == b'\\' && quote != Some(b'\'') => step = 2,
            Some(open) => {
                if byte == open {
                    quote = None;
                }
            }
            None => match byte {
                b'\'' | b'"' | b'`' => quote = Some(byte),
                b'<' if next(at) == Some(b'<') => return None,
                b'&' if at > 0 && bytes[at - 1] == b'>'
                    || byte == b'&' && next(at) == Some(b'>') => {}
                b'|' | b';' | b'&' | b'\n' => {
                    let both = byte == b'&' && next(at) == Some(b'&');
                    plain &= both;
                    parts.push(line[start..at].trim());
                    step = if both { 2 } else { 1 };
                    start = at + step;
                }
                _ => {}
            },
        }
        at += step;
    }
    if quote.is_some() {
        return None;
    }
    parts.push(line[start..].trim());
    parts.retain(|part| !part.is_empty());
    Some((parts, plain))
}

/// `2>&1`, `>out.txt`, `&>`: where the output goes, not what runs.
fn redirects(word: &str) -> bool {
    word.trim_start_matches(|c: char| c.is_ascii_digit() || c == '&')
        .starts_with('>')
}

/// Parts that only choose the folder.
fn only_moves(parts: &[&str]) -> bool {
    parts.iter().all(|part| part.starts_with("cd "))
}

/// The command a call runs, out of the `bash -lc '…'` Codex wraps around
/// each, with what follows it (`| tail`). `None` for a call without one, or one that can't be read.
fn command(input: &Value) -> Option<String> {
    let is_shell = |shell: &str, flag: &str| {
        let shell = shell.rsplit('/').next().unwrap_or(shell);
        matches!(shell, "bash" | "zsh" | "sh") && matches!(flag, "-lc" | "-c")
    };
    match &input["command"] {
        Value::String(command) => {
            let command = command.trim();
            let mut words = command.splitn(3, ' ');
            match (words.next(), words.next(), words.next()) {
                (Some(shell), Some(flag), Some(rest)) if is_shell(shell, flag) => {
                    let (script, after) = first_word(rest.trim())?;
                    Some(format!("{script}{after}"))
                }
                _ => Some(command.to_owned()),
            }
        }
        Value::Array(words) => {
            let words: Vec<&str> = words.iter().filter_map(Value::as_str).collect();
            match words[..] {
                [shell, flag, command, ..] if is_shell(shell, flag) => Some(command.to_owned()),
                _ => Some(words.join(" ")),
            }
        }
        _ => None,
    }
}

/// The first word of a shell line, without its quotes and escapes, and what
/// follows it.
fn first_word(line: &str) -> Option<(String, String)> {
    let (mut word, mut after, mut quote) = (String::new(), String::new(), None);
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(open), c) if c == open => quote = None,
            (Some('"'), '\\') => {
                // Before anything else the backslash stays.
                match chars.next_if(|c| matches!(c, '"' | '\\' | '$' | '`')) {
                    Some(escaped) => word.push(escaped),
                    None => word.push(c),
                }
            }
            (None, '\\') => word.extend(chars.next()),
            (None, '\'' | '"') => quote = Some(c),
            (None, c) if c.is_whitespace() || matches!(c, '|' | ';' | '&' | '<' | '>') => {
                after = std::iter::once(c).chain(chars.by_ref()).collect();
            }
            (_, c) => word.push(c),
        }
    }
    quote.is_none().then_some((word, after))
}

/// Where a command leaves the shell it ran in. Codex starts each command in
/// a new one, in the folder the call names, and so does the background.
pub(crate) fn moves_to(input: &Value) -> Option<String> {
    if input["cwd"].is_string() || input["run_in_background"] == true {
        return None;
    }
    let command = command(input)?;
    folder(&parts(&command)?.0)
}

/// The folders a call's command ran in, in order, from where its shell was
/// before. The one it started in is only named when the call names it.
pub(crate) fn worked_in(input: &Value) -> Vec<String> {
    let cwd = input["cwd"].as_str();
    let mut folders: Vec<String> = cwd.map(str::to_owned).into_iter().collect();
    let Some(command) = command(input) else {
        return folders;
    };
    let mut shell: Option<String> = None;
    // Where the shell was around each `(…)`, which leaves it there.
    let mut around: Vec<Option<String>> = Vec::new();
    for mut part in parts(&command).map(|(parts, _)| parts).unwrap_or_default() {
        while let Some(inner) = part.strip_prefix('(') {
            around.push(shell.clone());
            part = inner.trim_start();
        }
        let mut closed = 0;
        while closed < around.len()
            && let Some(inner) = part.strip_suffix(')')
        {
            closed += 1;
            part = inner.trim_end();
        }
        if part.starts_with("cd ") {
            shell = within(shell.as_deref(), folder(&[part]));
            folders.extend(within(cwd, shell.clone()));
        }
        for _ in 0..closed {
            shell = around.pop().flatten();
        }
    }
    folders
}

fn is_check(part: &str) -> bool {
    let words: Vec<&str> = part
        .split_whitespace()
        // Variables set for the command.
        .skip_while(|word| {
            word.split_once('=').is_some_and(|(name, _)| {
                !name.is_empty() && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            })
        })
        .collect();
    CHECKS.iter().any(|check| words.starts_with(check))
        // Which only lists or explains.
        && !words
            .iter()
            .any(|word| matches!(*word, "--help" | "--version" | "--list" | "--no-run"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ran(command: &str, succeeded: bool) -> Vec<(String, Option<bool>)> {
        checks(&json!({ "command": command }), Some(succeeded))
            .into_iter()
            .map(|check| (check.result.command, check.result.passed))
            .collect()
    }

    #[test]
    fn a_check_has_the_result_of_its_own_command() {
        let one = |command: &str, passed| vec![(command.to_owned(), passed)];
        assert_eq!(
            ran("cargo  test sync", true),
            one("cargo test sync", Some(true))
        );
        assert_eq!(ran("cargo test", false), one("cargo test", Some(false)));
        assert_eq!(
            ran("cd core && cargo test", false),
            one("cargo test", Some(false))
        );
        assert_eq!(ran("CI=1 npm test", true), one("CI=1 npm test", Some(true)));
        assert_eq!(
            ran("/bin/zsh -lc 'swift test'", true),
            one("swift test", Some(true))
        );
        assert_eq!(
            ran(r"zsh -lc 'cargo test -- '\''a b'\'''", false),
            one("cargo test -- 'a b'", Some(false))
        );
        for unknown in [
            "bash -lc 'npm test' 2>&1 | tail -20",
            "bash -c 'npm test'|tail",
            "bash -c 'npm test' || true",
            "bash -c 'npm test'; true",
        ] {
            assert_eq!(ran(unknown, true), one("npm test", None), "{unknown}");
        }
        assert_eq!(
            ran("bash -c 'npm test' 2>&1", true),
            one("npm test", Some(true))
        );
        let words = json!({"command": ["bash", "-lc", "cargo test 2>&1"]});
        assert_eq!(checks(&words, Some(false))[0].result.passed, Some(false));
        assert_eq!(
            ran("cargo clippy && cargo test", true),
            [
                ("cargo clippy".into(), Some(true)),
                ("cargo test".into(), Some(true))
            ]
        );
    }

    /// Where the output goes changes neither the check nor its result.
    #[test]
    fn a_redirection_is_no_second_command() {
        for command in [
            "cargo test 2>&1",
            "cargo test > out.txt 2>&1",
            "cargo test &>out.txt",
            "cd core && cargo test 2>&1",
        ] {
            assert_eq!(
                ran(command, false),
                [("cargo test".into(), Some(false))],
                "{command}"
            );
        }
        assert_eq!(
            ran("cargo test 2>&1 | tail -5", false),
            [("cargo test".into(), None)]
        );
    }

    #[test]
    fn the_same_check_in_two_folders_is_two() {
        let mut known = Vec::new();
        for (command, succeeded) in [
            ("cd a/ && npm test", true),
            ("cd a && npm test", false),
            ("cd b && npm test", true),
            ("cargo test", true),
        ] {
            for check in checks(&json!({ "command": command }), Some(succeeded)) {
                add(&mut known, check);
            }
        }
        let shown: Vec<_> = shown(&known)
            .into_iter()
            .map(|check| (check.command, check.passed))
            .collect();
        assert_eq!(
            shown,
            [
                ("npm test in a".into(), Some(false)),
                ("npm test in b".into(), Some(true)),
                ("cargo test".into(), Some(true)),
            ]
        );
    }

    #[test]
    fn a_command_that_goes_on_in_the_background_is_noticed() {
        for output in [
            "Command running in background with ID: b1. Output is being written to: /tmp/x",
            "Command was manually backgrounded by user with ID: b1",
            "Command did not complete within its 120s timeout and was moved to the background (ID: b1)",
        ] {
            assert!(runs_on(output), "{output}");
        }
        assert!(!runs_on("test runs_in_the_background ... ok"));
    }

    /// The end of a pipe or a list says nothing about the check.
    #[test]
    fn a_result_that_may_be_another_commands_is_unknown() {
        for command in [
            "cargo test | tail -5",
            "cargo test; echo done",
            "cargo test || true",
            "cargo test &",
            "cargo test\necho done",
        ] {
            assert_eq!(
                ran(command, true),
                [("cargo test".into(), None)],
                "{command}"
            );
        }
        assert_eq!(
            ran("cargo build && cargo test", false),
            [("cargo test".into(), None)]
        );
        assert_eq!(
            ran("cargo test && git push", false),
            [("cargo test".into(), None)]
        );
        let background = json!({"command": "cargo test", "run_in_background": true});
        assert_eq!(checks(&background, Some(true))[0].result.passed, None);
        assert_eq!(
            checks(&json!({"command": "cargo test"}), None)[0]
                .result
                .passed,
            None
        );
    }

    #[test]
    fn what_only_mentions_a_check_is_none() {
        for command in [
            "echo cargo test",
            r#"git commit -m "Format && cargo test fixes""#,
            r#"grep -rn "make fmt && make test all" docs"#,
            "echo 'a; cargo test'",
            "cat > run.sh <<'EOF'\ncargo test\nEOF",
            "echo \"open && cargo test",
            r"echo a\&\&cargo test",
            r#"bash -lc "git commit -m \"x && cargo test y\"""#,
            "bash -lc 'cargo test",
            "cargo test --help",
            "grep pytest a.py",
            "makes test",
            "",
            "cargo",
        ] {
            assert!(ran(command, true).is_empty(), "{command}");
        }
        for input in [
            json!(null),
            json!({}),
            json!({"command": 3}),
            json!({"command": []}),
        ] {
            assert!(checks(&input, Some(true)).is_empty());
        }
    }

    #[test]
    fn changed_lines_are_counted_or_unknown() {
        let edit = |old: &str, new: &str| json!({"old_string": old, "new_string": new});
        assert_eq!(
            claude_lines("Edit", &edit("a\nb\nc", "a\nx\ny\nc"), ""),
            Some((2, 1))
        );
        assert_eq!(claude_lines("Edit", &edit("a\na", "a"), ""), Some((0, 1)));
        assert_eq!(claude_lines("Edit", &edit("", "a\nb"), ""), Some((2, 0)));
        let mut every = edit("a", "b");
        every["replace_all"] = json!(true);
        assert_eq!(claude_lines("Edit", &every, ""), None);
        assert_eq!(
            claude_lines(
                "MultiEdit",
                &json!({"edits": [edit("a", "b"), edit("", "c")]}),
                ""
            ),
            Some((2, 1))
        );
        assert_eq!(
            claude_lines("MultiEdit", &json!({"edits": [every]}), ""),
            None
        );
        let written = json!({"content": "a\nb\n"});
        assert_eq!(
            claude_lines("Write", &written, "File created successfully at: a.rs"),
            Some((2, 0))
        );
        assert_eq!(
            claude_lines("Write", &written, "The file a.rs has been updated."),
            None
        );
        for garbage in [json!(null), json!({"old_string": 1}), json!({"edits": 2})] {
            assert_eq!(claude_lines("Edit", &garbage, ""), None);
            assert_eq!(claude_lines("MultiEdit", &garbage, ""), None);
        }
    }

    #[test]
    fn codex_diffs_are_counted_by_their_kind() {
        let change = |kind: Value, diff: &str| json!({"path": "a", "kind": kind, "diff": diff});
        assert_eq!(
            codex_lines(&change(json!({"type": "add"}), "- a\n+ b\n")),
            Some((2, 0))
        );
        assert_eq!(
            codex_lines(&change(json!({"type": "delete"}), "a\n")),
            Some((0, 1))
        );
        let diff = "--- a\n+++ b\n@@ -1,2 +1,2 @@\n one\n-two\n+2\n+3\n--- four\n";
        assert_eq!(
            codex_lines(&change(json!({"type": "update"}), diff)),
            Some((2, 2))
        );
        assert_eq!(codex_lines(&json!({"path": "a"})), None);
        assert_eq!(
            codex_lines(&change(json!({"type": "update"}), "")),
            None,
            "a rename alone"
        );
    }

    #[test]
    fn folders_are_followed() {
        let to = |base, to: &str| within(base, Some(to.into()));
        assert_eq!(to(None, "web/").as_deref(), Some("web"));
        assert_eq!(to(Some("web"), ".."), None);
        assert_eq!(to(Some("web"), "../core").as_deref(), Some("core"));
        assert_eq!(to(None, "../core").as_deref(), Some("../core"));
        assert_eq!(to(Some("/a/b"), "../c").as_deref(), Some("/a/c"));
        assert_eq!(to(Some("/a"), "..").as_deref(), Some("/"));
        assert_eq!(to(Some("web"), "/b").as_deref(), Some("/b"));
        assert_eq!(to(Some("web"), "~/b").as_deref(), Some("~/b"));
        assert_eq!(within(Some("web"), None).as_deref(), Some("web"));

        let moved = |command: &str| moves_to(&json!({ "command": command }));
        assert_eq!(moved("cd a && cd b && make").as_deref(), Some("a/b"));
        assert_eq!(moved("cd web && npm run build && cd .."), None);
        let worked = |command: &str| worked_in(&json!({ "command": command }));
        assert_eq!(worked("cd web && make shots && cd .. && ls"), ["web"]);
        assert_eq!(worked("cd a && make && cd b && make"), ["a", "a/b"]);
        assert_eq!(worked("(cd web && make shots)"), ["web"]);
        assert_eq!(
            worked("cd a && (cd b && (cd c; make)) && cd d"),
            ["a", "a/b", "a/b/c", "a/d"]
        );
        assert!(worked("make").is_empty());
        assert!(worked("cat <<EOF\ncd web\nEOF").is_empty());
        assert_eq!(
            worked_in(&json!({"command": "cd web && make", "cwd": "/a"})),
            ["/a", "/a/web"]
        );
        let background = json!({"command": "cd web && make", "run_in_background": true});
        assert_eq!(moves_to(&background), None);
        let codex = json!({"command": "cd web && cargo test", "cwd": "/a"});
        assert_eq!(
            checks(&codex, Some(true))[0].folder.as_deref(),
            Some("/a/web")
        );

        assert!(went_nowhere(
            "Exit code 1\n(eval):cd:1: no such file or directory: web"
        ));
        assert!(went_nowhere(
            "bash: line 1: cd: web: No such file or directory\n"
        ));
        assert!(!went_nowhere("FAILED\ncd: web: No such file or directory"));
        assert!(!went_nowhere("Exit code 1"));
    }
}
