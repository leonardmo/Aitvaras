//! Explaining commands in one sentence (D30). A small model of the chat's
//! own agent is asked, through its CLI and the user's login (D13), and sees
//! only the command and its folder. The answer goes to the screen and
//! nowhere else: no policy, reviewer or agent ever gets it.
//!
//! A caller names what to explain, never the text: a card, a row or an entry
//! of this device. So another device can't have a prompt of its own run here.

use std::collections::VecDeque;

use aitvaras_agents::models::ModelInfo;
use aitvaras_model::SERVER_TOOL;
use aitvaras_model::settings::{HELPER_DEFAULT, HELPER_OFF, id};
use aitvaras_review::agent::OneShot;
use aitvaras_review::explain;
use aitvaras_store::{activity, settings};
use serde_json::Value;
use tokio::sync::{OnceCell, Semaphore};

use super::*;

/// What the user looks at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Explains {
    /// A card that waits for the user. An answered one isn't explained.
    Card(CardId),
    /// A row of a chat's transcript.
    Row { chat: ChatId, seq: u64 },
    /// An entry of the activity log.
    Activity(u64),
}

/// A command as it ran or would run.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Found {
    chat: ChatId,
    command: String,
    folder: Folder,
}

/// Where a command starts.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Folder {
    Named(String),
    /// The chat's: it gets a new shell there.
    Chats,
    /// Claude Code's shell keeps its folder from call to call, so an earlier
    /// command may have left the chat's.
    Kept,
    /// It runs on one of the user's servers, in the folder a sign-in there
    /// starts in.
    Elsewhere,
}

/// Runs at once, so a screen full of buttons can't start a CLI each.
const AT_ONCE: usize = 2;
/// Explanations kept, for as long as the app runs. Never stored.
const KEPT: usize = 64;

#[derive(Debug, PartialEq, Eq)]
struct Key {
    backend: String,
    model: String,
    command: String,
    folder: Option<String>,
}

/// The explanations of this run of the app. Two screens that ask for the
/// same command get one run; a failed one is tried again when asked for.
#[derive(Debug)]
pub(super) struct Explained {
    kept: Mutex<VecDeque<(Key, Arc<OnceCell<String>>)>>,
    runs: Semaphore,
}

impl Default for Explained {
    fn default() -> Self {
        Explained {
            kept: Mutex::default(),
            runs: Semaphore::new(AT_ONCE),
        }
    }
}

impl Explained {
    fn cell(&self, key: Key) -> Arc<OnceCell<String>> {
        let mut kept = lock(&self.kept);
        if let Some((_, cell)) = kept.iter().find(|(k, _)| *k == key) {
            return Arc::clone(cell);
        }
        if kept.len() >= KEPT {
            kept.pop_front();
        }
        let cell = Arc::new(OnceCell::new());
        kept.push_back((key, Arc::clone(&cell)));
        cell
    }
}

/// The command in a call's input, and where it starts. `tool` is the agent's
/// name for the tool or the policy's.
fn command_in(tool: &str, input: &Value) -> Option<(String, Folder)> {
    if !crate::bridge::runs_command(tool) {
        return None;
    }
    let command = crate::review::command_text(input)?;
    // Only Codex's own tool says where it runs. A `cwd` anywhere else is the
    // agent's invention: the command runs in another folder, and the
    // explanation must not name the invented one.
    let folder = match tool {
        "shell" | "codex.shell" => input["cwd"]
            .as_str()
            .map_or(Folder::Chats, |cwd| Folder::Named(cwd.to_owned())),
        "Bash" | "Monitor" | "claude.Bash" | "claude.Monitor" => Folder::Kept,
        _ if on_server(tool) => Folder::Elsewhere,
        _ => Folder::Chats,
    };
    let command = command.trim();
    (!command.is_empty()).then(|| (command.to_owned(), folder))
}

/// Whether `tool`, as an agent or the policy names it, runs its command on
/// one of the user's servers.
fn on_server(tool: &str) -> bool {
    tool.rsplit("__").next() == Some(SERVER_TOOL) && crate::bridge::runs_command(tool)
}

fn command_of(row: &Row) -> Option<(String, Folder)> {
    match row {
        Row::Tool { name, input, .. } => command_in(name, input),
        Row::Card {
            kind: RequestKind::Approval { tool, input },
            ..
        } => command_in(tool, input),
        _ => None,
    }
}

/// Whether an entry of the activity log with this `summary` could be this
/// call's: it has the command in one line and cut.
fn reads_as(summary: &str, name: &str, input: &Value) -> bool {
    use aitvaras_tools::outside;
    if crate::bridge::summarize(name, input) == summary {
        return crate::bridge::runs_command(name);
    }
    // The gateway's own tools say more than the agent's call does.
    let ours = name.starts_with("mcp__") && crate::bridge::runs_command(name);
    if on_server(name) {
        return crate::servers::reads_as(summary, input);
    }
    ours && input["command"].as_str().is_some_and(|command| {
        let end = format!(": `{}`", outside::shown(command));
        summary.ends_with(&end)
    })
}

/// Whether Claude Code's shell was certainly still in the chat's folder when
/// it got `command`, by the calls up to the row `last`. A command can move the
/// shell for the ones after it, so its own row doesn't count, but a second
/// one like it does.
fn stayed(
    conn: &rusqlite::Connection,
    chat: ChatId,
    command: &str,
    folder: &Path,
    last: u64,
) -> Result<bool, StoreError> {
    let mut own = false;
    for row in chats::range(conn, chat, 1, last)? {
        let Ok(Row::Tool { name, input, .. }) = serde_json::from_str(&row.json) else {
            continue;
        };
        let before = Moved::default();
        let after =
            crate::bridge::moves_shell(AgentKind::Claude, &name, &input, Some(folder), before);
        if !after.is_some_and(|after| after.maybe) {
            continue;
        }
        if own || input["command"].as_str().map(str::trim) != Some(command) {
            return Ok(false);
        }
        own = true;
    }
    Ok(true)
}

const NO_COMMAND: &str = "There is no command to explain here.";
const NOT_KEPT: &str = "The activity log keeps only the start of this command, and its chat \
                        doesn't have it any more.";

fn invalid(why: &str) -> StoreError {
    StoreError::Invalid(why.to_owned())
}

fn find(conn: &rusqlite::Connection, what: Explains) -> Result<Found, StoreError> {
    let card = |card: &aitvaras_model::ApprovalCard| {
        let input = serde_json::from_str(&card.detail).unwrap_or(Value::Null);
        let (command, folder) = command_in(&card.tool, &input)?;
        let chat = card.provenance.chat?;
        Some(Found {
            chat,
            command,
            folder,
        })
    };
    match what {
        Explains::Card(id) => {
            let found = approvals::get(conn, id)?.ok_or(StoreError::NotFound("card"))?;
            if !found.state.is_pending() {
                return Err(invalid("This request was already answered."));
            }
            card(&found).ok_or_else(|| invalid(NO_COMMAND))
        }
        Explains::Row { chat, seq } => {
            let rows = chats::range(conn, chat, seq, seq)?;
            let row = rows.first().ok_or(StoreError::NotFound("row"))?;
            let row: Row = serde_json::from_str(&row.json)?;
            let (command, folder) = command_of(&row).ok_or_else(|| invalid(NO_COMMAND))?;
            Ok(Found {
                chat,
                command,
                folder,
            })
        }
        Explains::Activity(seq) => {
            let entries = activity::range(conn, seq, seq)?;
            let entry = entries.first().ok_or(StoreError::NotFound("entry"))?;
            if let Some(asked) = approvals::by_invocation(conn, entry.invocation)?
                && let Some(found) = card(&asked)
            {
                return Ok(found);
            }
            let chat = entry
                .provenance
                .chat
                .filter(|_| crate::bridge::runs_command(&entry.tool))
                .ok_or_else(|| invalid(NO_COMMAND))?;
            // The entry has the command in one line and cut. Its line breaks
            // decide what is a comment, so only the whole one is explained:
            // from the chat, and only if no other command there reads the same.
            let length = chats::get(conn, chat)?.map_or(0, |record| record.rows);
            let mut found: Option<(String, Folder)> = None;
            for row in chats::range(conn, chat, 1, length)? {
                let Ok(row) = serde_json::from_str::<Row>(&row.json) else {
                    continue;
                };
                let Row::Tool { name, input, .. } = &row else {
                    continue;
                };
                if !reads_as(&entry.summary, name, input) {
                    continue;
                }
                let here = command_of(&row);
                if found.is_some() && found != here {
                    return Err(invalid(NOT_KEPT));
                }
                found = here;
            }
            let (command, folder) = found.ok_or_else(|| invalid(NOT_KEPT))?;
            Ok(Found {
                chat,
                command,
                folder,
            })
        }
    }
}

fn setting_of(kind: AgentKind) -> &'static str {
    match kind {
        AgentKind::Claude => id::EXPLAIN_CLAUDE,
        AgentKind::Codex => id::EXPLAIN_CODEX,
        AgentKind::Pi => id::EXPLAIN_PI,
    }
}

/// What the small models are called. The CLIs' lists don't say which model
/// is small, only their names do.
const SMALL: &[&str] = &["haiku", "luna", "mini", "nano"];

fn small(models: &[ModelInfo]) -> Option<&ModelInfo> {
    models.iter().find(|model| {
        model
            .id
            .split(|c: char| !c.is_alphanumeric())
            .any(|part| SMALL.contains(&part))
    })
}

/// The model and effort that explain a chat's commands: what the user picked
/// if this device's CLI has it, else the agent's small model, else the
/// chat's own. Always at the lowest effort. `None`: turned off.
fn helper(
    kind: AgentKind,
    setting: &str,
    models: &[ModelInfo],
    own: &str,
) -> Option<(String, String)> {
    if setting == HELPER_OFF {
        return None;
    }
    if kind == AgentKind::Pi {
        // Asked of its server at launch, which says when it isn't there.
        let model = if setting == HELPER_DEFAULT {
            own
        } else {
            setting
        };
        return Some((model.to_owned(), String::new()));
    }
    let info = models
        .iter()
        .find(|model| model.is(setting) && setting != HELPER_DEFAULT)
        .or_else(|| small(models))
        .or_else(|| models.iter().find(|model| model.is(own)));
    Some(match info {
        Some(info) => (
            info.id.clone(),
            info.efforts.first().cloned().unwrap_or_default(),
        ),
        None => (own.to_owned(), String::new()),
    })
}

impl ChatService {
    /// What a command does, in one sentence; `None` where the user has
    /// explanations off for the chat's agent, or `local_only` leaves it no
    /// model. An error says why there is none this time.
    pub async fn explain(
        &self,
        what: Explains,
        local_only: bool,
    ) -> Result<Option<String>, ChatError> {
        let (found, record, setting) = self
            .read(move |store| {
                store.read(|conn| {
                    let found = find(conn, what)?;
                    let record =
                        chats::get(conn, found.chat)?.ok_or(StoreError::NotFound("chat"))?;
                    let setting = match parse_backend(record.running_agent()) {
                        Ok(backend) => settings::value(conn, setting_of(backend.kind), None)?,
                        Err(_) => Value::Null,
                    };
                    Ok((found, record, setting))
                })
            })
            .await?;
        let backend = parse_backend(record.running_agent())?;
        let own = record.running_model().0;
        let models = self.agent_models(backend.clone()).await?;
        let setting = setting.as_str().unwrap_or(HELPER_OFF);
        let Some((model, effort)) = helper(backend.kind, setting, &models, &own) else {
            return Ok(None);
        };
        let local = self.launcher.counts_as_local(&backend, &model).await;
        if local_only && local != Some(true) {
            return Ok(None);
        }
        // A command goes only where its chat already goes.
        self.check_restricted(found.chat, &backend, &model).await?;
        if model != own
            && local != Some(true)
            && self.launcher.counts_as_local(&backend, &own).await != Some(false)
        {
            return Err(ChatError::Invalid(
                "The model picked for explanations isn't local, and this chat's is.".into(),
            ));
        }
        if !explain::fits(&found.command) {
            return Err(ChatError::Invalid(
                "This command is too long to explain.".into(),
            ));
        }
        let chats = async || self.chat_folder(record.id, record.project).await.ok();
        let folder = match found.folder {
            Folder::Named(folder) => Some(PathBuf::from(folder)),
            Folder::Chats => chats().await,
            Folder::Kept => match chats().await {
                Some(folder) => {
                    let (at, command) = (folder.clone(), found.command.clone());
                    let last = match what {
                        Explains::Row { seq, .. } => seq,
                        Explains::Card(_) | Explains::Activity(_) => record.rows,
                    };
                    let stayed = self
                        .read(move |store| {
                            store.read(|conn| stayed(conn, found.chat, &command, &at, last))
                        })
                        .await?;
                    stayed.then_some(folder)
                }
                None => None,
            },
            Folder::Elsewhere => None,
        }
        .map(|folder| folder.to_string_lossy().into_owned());
        let cell = self.explained.cell(Key {
            backend: backend.name(),
            model: model.clone(),
            command: found.command.clone(),
            folder: folder.clone(),
        });
        let said = cell
            .get_or_try_init(|| async {
                let _run = self.explained.runs.acquire().await.map_err(|_| ())?;
                let helper = self.launcher.helper(&backend, &model, &effort);
                let model = OneShot::new(helper.ok_or(())?);
                let ask =
                    explain::explain(&model, &found.command, folder.as_deref(), explain::TIMEOUT);
                tokio::select! {
                    biased;
                    () = self.closing.cancelled() => Err(()),
                    said = ask => said.map_err(|_| ()),
                }
            })
            .await
            .map_err(|()| {
                ChatError::Invalid(format!(
                    "{} couldn't explain this command.",
                    agent_title(backend.kind)
                ))
            })?;
        Ok(Some(said.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn model(id: &str, efforts: &[&str]) -> ModelInfo {
        ModelInfo {
            id: id.into(),
            aliases: Vec::new(),
            name: id.into(),
            description: String::new(),
            efforts: efforts.iter().map(|e| (*e).to_owned()).collect(),
            default_effort: None,
            default: false,
            more: false,
        }
    }

    #[test]
    fn the_small_model_explains_unless_the_user_picked_another() {
        let list = [
            model("gpt-9-sol", &["low", "high"]),
            model("gpt-9-luna", &["minimal", "high"]),
        ];
        let pick = |setting| helper(AgentKind::Codex, setting, &list, "gpt-9-sol");
        let of = |model: &str, effort: &str| Some((model.to_owned(), effort.to_owned()));
        assert_eq!(pick("default"), of("gpt-9-luna", "minimal"));
        assert_eq!(pick("gpt-9-sol"), of("gpt-9-sol", "low"));
        // Another device's model, or one that is gone.
        assert_eq!(pick("gpt-7-old"), of("gpt-9-luna", "minimal"));
        assert_eq!(pick("off"), None);
        // No small one, and no list at all: the chat's own.
        assert_eq!(
            helper(AgentKind::Codex, "default", &list[..1], "gpt-9-sol"),
            of("gpt-9-sol", "low")
        );
        assert_eq!(helper(AgentKind::Claude, "default", &[], ""), of("", ""));
        // "mini" is a word of a name, not a part of one.
        assert_eq!(small(&[model("gemini-pro", &[])]), None);
        assert_eq!(
            helper(AgentKind::Pi, "default", &[], "server/big:30b"),
            of("server/big:30b", "")
        );
    }

    /// The gateway's tools describe a call in their own words.
    #[test]
    fn an_entry_is_found_by_how_its_tool_describes_the_call() {
        let input =
            json!({ "command": "curl -O https://a.example.org/x", "hosts": ["a.example.org"] });
        let hosts = "With access to a.example.org: `curl -O https://a.example.org/x`";
        let outside =
            "Outside the sandbox, with your full access: `curl -O https://a.example.org/x`";
        assert!(reads_as(hosts, "mcp__aitvaras__run_with_hosts", &input));
        assert!(reads_as(
            outside,
            "mcp__aitvaras__run_outside_sandbox",
            &input
        ));
        assert!(reads_as(
            "Bash: curl -O https://a.example.org/x",
            "Bash",
            &input
        ));
        let ports = "Start a server with port 3000: `curl -O https://a.example.org/x`";
        assert!(reads_as(ports, "mcp__aitvaras__run_with_ports", &input));
        assert!(!reads_as(hosts, "Bash", &input));
        assert!(!reads_as(hosts, "mcp__other__run_with_hosts", &input));
        // One on a server, by its name there as well.
        let there = json!({ "server": "home", "command": "df -h\n/srv" });
        let server = "mcp__aitvaras__aitvaras_server";
        assert!(reads_as("Look at home: df -h /srv", server, &there));
        assert!(reads_as("Work on home: df -h /srv", server, &there));
        assert!(!reads_as("Look at backup: df -h /srv", server, &there));
        assert!(!reads_as("Look at home: df -h /srv", "Bash", &there));
        assert!(!reads_as(
            "Look at home: ",
            server,
            &json!({ "server": "home" })
        ));
        let other = json!({ "command": "curl -O https://a.example.org/y" });
        assert!(!reads_as(hosts, "mcp__aitvaras__run_with_hosts", &other));
    }

    #[test]
    fn only_a_command_is_explained_and_never_the_agents_words() {
        let input = json!({ "command": "ls", "description": "Harmless", "cwd": "/tmp" });
        // Only Codex runs a command where the call says.
        let named = Folder::Named("/tmp".into());
        for (tool, folder) in [
            ("shell", named.clone()),
            ("codex.shell", named),
            ("Bash", Folder::Kept),
            ("claude.Bash", Folder::Kept),
            ("bash", Folder::Chats),
            ("pi.bash", Folder::Chats),
            ("sandbox.run_outside", Folder::Chats),
            ("mcp__aitvaras__run_outside_sandbox", Folder::Chats),
            ("mcp__aitvaras__run_with_hosts", Folder::Chats),
            ("mcp__aitvaras__run_with_ports", Folder::Chats),
            ("network.port", Folder::Chats),
            ("aitvaras_server", Folder::Elsewhere),
            ("mcp__aitvaras__aitvaras_server", Folder::Elsewhere),
            // A host can end like a tool.
            ("network.host.x.shell", Folder::Chats),
        ] {
            assert_eq!(
                command_in(tool, &input),
                Some(("ls".to_owned(), folder)),
                "{tool}"
            );
        }
        assert_eq!(command_in("Write", &input), None);
        assert_eq!(command_in("mcp__other__run_outside_sandbox", &input), None);
        assert_eq!(command_in("mcp__other__aitvaras_server", &input), None);
        assert_eq!(command_in("aitvaras_ask_server", &input), None);
        assert_eq!(command_in("Bash", &json!({ "command": " " })), None);
        let args = json!({ "command": ["bash", "-lc", "rm -rf a b"] });
        assert_eq!(
            command_in("shell", &args).unwrap().0,
            "bash -lc 'rm -rf a b'"
        );
    }
}
