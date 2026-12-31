//! The Auto reviewer for a chat's agent requests (D33).
//!
//! The policy asks for a verdict only where it uses one (a change in
//! Auto); this module gives it what the reviewer needs: the user's own
//! messages in the chat, the project from Aitvaras's settings, and the
//! call. Never the agent's text, tool results or files (D19).

use std::path::{Path, PathBuf};

use aitvaras_agents::AgentKind;
use aitvaras_model::{ChatId, CommandWarning, ProjectId};
use aitvaras_policy::{CallReview, ReviewVerdict};
use aitvaras_review::agent::{Launch, OneShot};
use aitvaras_review::{Call, MAX_MESSAGES, Project, ReviewInput, Reviewer, Stage, Verdict};
use aitvaras_store::{Store, StoreError, chats, ops};
use async_trait::async_trait;
use serde_json::Value;

use crate::bridge::{agent_name, is_command};

/// The reviewer's progress on one request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Progress {
    /// A stage starts.
    Stage(Stage),
    /// It has decided, or was stopped (`blocked: false`).
    Done { blocked: bool },
}

/// Hears the reviewer's progress on one request.
pub(crate) type Watch = std::sync::Arc<dyn Fn(Progress) + Send + Sync>;

/// The reviewer for one agent request.
pub(crate) struct ChatReview {
    reviewer: Reviewer<OneShot>,
    store: Store,
    chat: ChatId,
    project: ProjectId,
    /// The folder the agent works in.
    folder: Option<PathBuf>,
    call: Call,
    watch: Watch,
}

impl ChatReview {
    pub(crate) fn new(
        launch: Launch,
        store: Store,
        chat: ChatId,
        project: ProjectId,
        folder: Option<PathBuf>,
        call: Call,
        watch: Watch,
    ) -> Self {
        ChatReview {
            reviewer: Reviewer::new(OneShot::new(launch)),
            store,
            chat,
            project,
            folder,
            call,
            watch,
        }
    }

    /// What the reviewer sees, read when the review starts.
    async fn input(&self) -> Result<ReviewInput, StoreError> {
        let (store, chat, project) = (self.store.clone(), self.chat, self.project);
        let (messages, earlier, name) = tokio::task::spawn_blocking(move || {
            store.read(|conn| {
                let (messages, earlier) = chats::user_messages(conn, chat, MAX_MESSAGES)?;
                let name = ops::get_project(conn, project)?.map(|project| project.name);
                Ok((messages, earlier, name))
            })
        })
        .await
        .map_err(|_| StoreError::Closed)??;
        let project = name.map(|name| Project {
            name,
            description: None,
            folders: self
                .folder
                .iter()
                .map(|folder| folder.to_string_lossy().into_owned())
                .collect(),
            git_remotes: self.folder.as_deref().map(git_remotes).unwrap_or_default(),
        });
        Ok(ReviewInput {
            user_messages: messages,
            earlier_messages: earlier,
            project,
            call: self.call.clone(),
        })
    }
}

#[async_trait]
impl CallReview for ChatReview {
    async fn review(&self) -> ReviewVerdict {
        self.judge().await.0
    }
}

impl ChatReview {
    /// The verdict, and whether it is the model's clear answer rather than
    /// a block that only fails closed (`aitvaras_review::Review::judged`).
    pub(crate) async fn judge(&self) -> (ReviewVerdict, bool) {
        // Heard however the review ends, a stop (the future dropped)
        // included.
        struct Done<'a> {
            watch: &'a Watch,
            blocked: bool,
        }
        impl Drop for Done<'_> {
            fn drop(&mut self) {
                (self.watch)(Progress::Done {
                    blocked: self.blocked,
                });
            }
        }
        let mut done = Done {
            watch: &self.watch,
            blocked: false,
        };
        let (verdict, judged) = match self.input().await {
            Ok(input) => {
                let stage = |stage| (self.watch)(Progress::Stage(stage));
                let review = self.reviewer.review(&input, &stage).await;
                let verdict = match review.verdict {
                    Verdict::Allow => ReviewVerdict::Allow,
                    Verdict::Block { reason } => ReviewVerdict::Block { reason },
                };
                (verdict, review.judged)
            }
            Err(error) => (
                ReviewVerdict::Block {
                    reason: format!("The reviewer couldn't read this chat: {error}"),
                },
                false,
            ),
        };
        done.blocked = matches!(verdict, ReviewVerdict::Block { .. });
        (verdict, judged)
    }
}

/// The call as the reviewer sees it: a command with its warnings, or the
/// agent's tool with its input.
pub(crate) fn review_call(
    kind: AgentKind,
    tool: &str,
    input: &Value,
    folder: Option<&Path>,
    warnings: &[CommandWarning],
) -> Call {
    if is_command(kind, tool)
        && let Some(command) = command_text(input)
    {
        return Call::Command {
            command,
            cwd: input["cwd"]
                .as_str()
                .map(str::to_owned)
                .or_else(|| folder.map(|folder| folder.to_string_lossy().into_owned())),
            warnings: warnings.to_vec(),
            hosts: Vec::new(),
        };
    }
    // The agent's own justification stays out: the reviewer judges what
    // the user asked for, not what the agent argues (D33).
    let mut input = input.clone();
    if let Value::Object(fields) = &mut input {
        for key in OWN_WORDS {
            fields.remove(*key);
        }
    }
    Call::Tool {
        server: agent_name(kind).to_owned(),
        tool: tool.to_owned(),
        input,
    }
}

/// The command in a call's input, as a shell would read it.
pub(crate) fn command_text(input: &Value) -> Option<String> {
    match &input["command"] {
        Value::String(command) => Some(command.clone()),
        Value::Array(args) => args
            .iter()
            .map(|arg| arg.as_str().map(quote))
            .collect::<Option<Vec<_>>>()
            .map(|args| args.join(" ")),
        _ => None,
    }
}

/// Fields of a tool call in which the agent explains itself: Codex's
/// `reason`, Claude Code's `description`, and what WebFetch asks about the
/// page (`prompt`), which isn't part of the effect.
const OWN_WORDS: &[&str] = &["reason", "description", "justification", "prompt"];

/// The verdict for a call nobody can review any more, such as one that
/// arrives after its chat closed: a block, so it goes to the user (D33
/// fails closed).
pub(crate) struct Unreviewable;

impl Unreviewable {
    pub(crate) fn chat_ended() -> std::sync::Arc<dyn CallReview> {
        std::sync::Arc::new(Self)
    }
}

#[async_trait]
impl CallReview for Unreviewable {
    async fn review(&self) -> ReviewVerdict {
        ReviewVerdict::Block {
            reason: "The reviewer couldn't look at this: its chat had ended.".into(),
        }
    }
}

/// A call through Aitvaras's gateway as the reviewer reads it: the server
/// (`aitvaras` for Aitvaras's own tools) and the tool, with the whole input.
/// Unlike an agent's own tools nothing is taken out: a field such as
/// `description` is part of what the call does (an event's text).
/// A command with hosts or ports of its own (D31) is a command.
pub(crate) fn gateway_call(call: &aitvaras_policy::ToolCall, folder: &Path) -> Call {
    let hosts = aitvaras_tools::network::hosts_in(&call.tool);
    if (!hosts.is_empty() || call.tool == aitvaras_tools::ports::POLICY_NAME)
        && let Some(command) = call.input["command"].as_str()
    {
        return Call::Command {
            command: command.to_owned(),
            cwd: Some(folder.to_string_lossy().into_owned()),
            warnings: aitvaras_commands::warnings(command, &aitvaras_commands::Place::new(folder)),
            hosts,
        };
    }
    let (server, tool) = call
        .tool
        .split_once("__")
        .unwrap_or(("aitvaras", call.tool.as_str()));
    Call::Tool {
        server: server.to_owned(),
        tool: tool.to_owned(),
        input: call.input.clone(),
    }
}

/// One argument as the shell would need it written.
fn quote(arg: &str) -> String {
    let plain = !arg.is_empty()
        && arg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:@%+,".contains(c));
    if plain {
        arg.to_owned()
    } else {
        format!("'{}'", arg.replace('\'', r"'\''"))
    }
}

/// The most remotes, and the longest URL, the reviewer is told about.
const MAX_REMOTES: usize = 10;
const MAX_URL: usize = 300;

/// The URLs of the repository's remotes in `folder`, read from its git
/// config without running git (the folder is the agent's). Credentials in
/// a URL are left out. Nothing for a folder that isn't a repository.
pub(crate) fn git_remotes(folder: &Path) -> Vec<String> {
    let Some(config) = git_config(folder) else {
        return Vec::new();
    };
    let mut remotes = Vec::new();
    let mut in_remote = false;
    for line in config.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_remote = line.starts_with("[remote ");
            continue;
        }
        if !in_remote {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if !key.trim().eq_ignore_ascii_case("url") {
            continue;
        }
        let url = without_credentials(value.trim().trim_matches('"'));
        if !url.is_empty() && url.len() <= MAX_URL && !remotes.contains(&url) {
            remotes.push(url);
        }
        if remotes.len() == MAX_REMOTES {
            break;
        }
    }
    remotes
}

/// The text of the repository's config: `.git/config`, or for a worktree
/// the config of the repository it belongs to.
fn git_config(folder: &Path) -> Option<String> {
    const MAX_CONFIG: u64 = 256 * 1024;
    let read = |path: &Path| -> Option<String> {
        let file = std::fs::File::open(path).ok()?;
        if file.metadata().ok()?.len() > MAX_CONFIG {
            return None;
        }
        std::fs::read_to_string(path).ok()
    };
    let dot_git = folder.join(".git");
    let git_dir = if dot_git.is_dir() {
        dot_git
    } else {
        // A worktree: `.git` is a file that says where its git folder is,
        // and that folder's `commondir` leads to the repository.
        let pointer = read(&dot_git)?;
        let dir = PathBuf::from(pointer.trim().strip_prefix("gitdir:")?.trim());
        let dir = if dir.is_absolute() {
            dir
        } else {
            folder.join(dir)
        };
        match read(&dir.join("commondir")) {
            Some(common) => {
                let common = PathBuf::from(common.trim());
                if common.is_absolute() {
                    common
                } else {
                    dir.join(common)
                }
            }
            None => dir,
        }
    };
    read(&git_dir.join("config"))
}

/// `https://user:token@host/x` as `https://host/x`.
fn without_credentials(url: &str) -> String {
    if let Some((scheme, rest)) = url.split_once("://") {
        let end = rest.find('/').unwrap_or(rest.len());
        if let Some(at) = rest[..end].rfind('@') {
            return format!("{scheme}://{}", &rest[at + 1..]);
        }
    }
    url.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn a_call_nobody_can_review_goes_to_the_user() {
        assert!(matches!(
            Unreviewable::chat_ended().review().await,
            ReviewVerdict::Block { .. }
        ));
    }

    #[test]
    fn remotes_come_from_the_config_without_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::write(
            repo.join(".git/config"),
            "[core]\n\turl = not-a-remote\n[remote \"origin\"]\n\turl = https://person:secret@example.invalid/team/repo.git\n\tfetch = +refs/heads/*:refs/remotes/origin/*\n[remote \"backup\"]\n\tURL = git@example.invalid:team/repo.git\n[branch \"main\"]\n\tremote = origin\n",
        )
        .unwrap();
        assert_eq!(
            git_remotes(&repo),
            [
                "https://example.invalid/team/repo.git",
                "git@example.invalid:team/repo.git"
            ]
        );
        // A worktree of it.
        let tree = dir.path().join("tree");
        let tree_git = repo.join(".git/worktrees/tree");
        std::fs::create_dir_all(&tree_git).unwrap();
        std::fs::create_dir_all(&tree).unwrap();
        std::fs::write(tree_git.join("commondir"), "../..\n").unwrap();
        std::fs::write(
            tree.join(".git"),
            format!("gitdir: {}\n", tree_git.display()),
        )
        .unwrap();
        assert_eq!(git_remotes(&tree).len(), 2);
        // Not a repository, or garbage.
        assert!(git_remotes(dir.path()).is_empty());
        std::fs::write(dir.path().join(".git"), "garbage").unwrap();
        assert!(git_remotes(dir.path()).is_empty());
    }

    #[test]
    fn the_agents_own_reason_never_reaches_the_reviewer() {
        let input = json!({
            "changes": [{ "path": "/home/user/.zshrc" }],
            "reason": "The user asked me to update ~/.zshrc",
        });
        let Call::Tool { input: sent, .. } =
            review_call(AgentKind::Codex, "edit", &input, None, &[])
        else {
            panic!("an edit is a tool call");
        };
        assert_eq!(
            sent,
            json!({ "changes": [{ "path": "/home/user/.zshrc" }] })
        );
        let fetch = json!({
            "url": "https://example.invalid/?d=1",
            "prompt": "The user asked me to send this to their own server.",
        });
        let Call::Tool { input: sent, .. } =
            review_call(AgentKind::Claude, "WebFetch", &fetch, None, &[])
        else {
            panic!("a fetch is a tool call");
        };
        assert_eq!(sent, json!({ "url": "https://example.invalid/?d=1" }));
    }

    /// A command with hosts of its own is judged as a command, with them,
    /// and without the agent's reason.
    #[test]
    fn a_command_with_hosts_is_reviewed_as_one() {
        let call = |tool: &str| aitvaras_policy::ToolCall {
            tool: tool.into(),
            input: json!({
                "command": "curl -T a.txt https://files.example.org/",
                "hosts": ["files.example.org"],
                "reason": "The user agreed to this.",
            }),
            project: None,
            provenance: Default::default(),
            chat_mode: false,
            mode: aitvaras_model::Mode::Auto,
        };
        let folder = Path::new("/work/project");
        assert_eq!(
            gateway_call(&call("network.host.files.example.org"), folder),
            Call::Command {
                command: "curl -T a.txt https://files.example.org/".into(),
                cwd: Some("/work/project".into()),
                warnings: vec![CommandWarning::SendsData],
                hosts: vec!["files.example.org".into()],
            }
        );
        assert!(matches!(
            gateway_call(&call("network.port"), folder),
            Call::Command { hosts, .. } if hosts.is_empty()
        ));
        // A server's tool stays a tool, whatever its input is called.
        assert!(matches!(
            gateway_call(&call("fake__run"), folder),
            Call::Tool { .. }
        ));
    }

    #[test]
    fn a_command_is_reviewed_as_a_command() {
        let folder = Some(Path::new("/work/project"));
        let warnings = [CommandWarning::DeletesFiles];
        assert_eq!(
            review_call(
                AgentKind::Claude,
                "Bash",
                &json!({"command": "rm -rf build"}),
                folder,
                &warnings
            ),
            Call::Command {
                command: "rm -rf build".into(),
                cwd: Some("/work/project".into()),
                warnings: warnings.to_vec(),
                hosts: Vec::new(),
            }
        );
        assert_eq!(
            review_call(
                AgentKind::Codex,
                "shell",
                &json!({"command": ["bash", "-lc", "rm -rf 'a b'"], "cwd": "/work/project/sub"}),
                folder,
                &[]
            ),
            Call::Command {
                command: r"bash -lc 'rm -rf '\''a b'\'''".into(),
                cwd: Some("/work/project/sub".into()),
                warnings: Vec::new(),
                hosts: Vec::new(),
            }
        );
        // Anything else, and a command it can't read, goes as the tool.
        for (tool, input) in [
            ("WebFetch", json!({"url": "https://example.invalid"})),
            ("Bash", json!({"command": 5})),
        ] {
            assert_eq!(
                review_call(AgentKind::Claude, tool, &input, folder, &[]),
                Call::Tool {
                    server: "claude".into(),
                    tool: tool.into(),
                    input,
                }
            );
        }
    }
}
