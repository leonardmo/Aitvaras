//! Explaining commands in one sentence (D30). A small model of the chat's
//! own agent is asked, through its CLI and the user's login (D13), and sees
//! only the command and its folder. The answer goes to the screen and
//! nowhere else: no policy, reviewer or agent ever gets it.
//!
//! A caller names what to explain, never the text: a card, a row or an entry
//! of this device. So another device can't have a prompt of its own run here.

use std::collections::VecDeque;

use aitvaras_agents::models::ModelInfo;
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
    /// The folder it names for itself; else it's the chat's.
    folder: Option<String>,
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

/// The command in a call's input, and the folder the input names. `tool` is
/// the agent's name for the tool or the policy's.
fn command_in(tool: &str, input: &Value) -> Option<(String, Option<String>)> {
    if !crate::bridge::runs_command(tool) {
        return None;
    }
    let command = crate::review::command_text(input)?;
    // Pi has no such input ([`crate::bridge`]): one there is the model's.
    let folder = input["cwd"].as_str().filter(|_| !tool.ends_with("bash"));
    let command = command.trim();
    (!command.is_empty()).then(|| (command.to_owned(), folder.map(str::to_owned)))
}

fn command_of(row: &Row) -> Option<(String, Option<String>)> {
    match row {
        Row::Tool { name, input, .. } => command_in(name, input),
        Row::Card {
            kind: RequestKind::Approval { tool, input },
            ..
        } => command_in(tool, input),
        _ => None,
    }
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
            let mut found: Option<(String, Option<String>)> = None;
            for row in chats::range(conn, chat, 1, length)? {
                let Ok(row) = serde_json::from_str::<Row>(&row.json) else {
                    continue;
                };
                let Row::Tool { name, input, .. } = &row else {
                    continue;
                };
                if !crate::bridge::runs_command(name)
                    || crate::bridge::summarize(name, input) != entry.summary
                {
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
        let folder = match found.folder {
            Some(folder) => Some(folder),
            None => (self.chat_folder(record.id, record.project).await.ok())
                .map(|folder| folder.to_string_lossy().into_owned()),
        };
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

    #[test]
    fn only_a_command_is_explained_and_never_the_agents_words() {
        let input = json!({ "command": "ls", "description": "Harmless", "cwd": "/tmp" });
        for tool in ["Bash", "shell", "claude.Bash", "sandbox.run_outside"] {
            let (command, folder) = command_in(tool, &input).unwrap();
            assert_eq!((command.as_str(), folder.as_deref()), ("ls", Some("/tmp")));
        }
        assert_eq!(command_in("bash", &input).unwrap().1, None);
        assert_eq!(command_in("pi.bash", &input).unwrap().1, None);
        assert_eq!(command_in("Write", &input), None);
        assert_eq!(command_in("mcp__other__run_outside_sandbox", &input), None);
        assert_eq!(command_in("Bash", &json!({ "command": " " })), None);
        let args = json!({ "command": ["bash", "-lc", "rm -rf a b"] });
        assert_eq!(
            command_in("shell", &args).unwrap().0,
            "bash -lc 'rm -rf a b'"
        );
    }
}
