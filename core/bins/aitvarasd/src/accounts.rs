//! `aitvarasd accounts` and `aitvarasd login`: the agents of this device
//! and their accounts, from its own terminal (#344).
//!
//! The service does the work with the same calls as the app's Devices page,
//! so accounts, policy and the activity log are the same. The terminal
//! shows the link or code and passes a pasted code on, over the control
//! socket; when it goes away, the sign-in is cancelled. The code is neither
//! stored nor logged.

use std::io::{BufRead, Write};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::time::Duration;

use aitvaras_viewmodels::{
    AgentAccount, AgentsListener, AgentsView, ChatAgent, Core, LoginRow, LoginStage, SignInCli,
    SignInState,
};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, Take};
use tokio::sync::watch;

use crate::daemon::{Control, ControlReply};

/// How long the CLIs may take to say whether they're signed in.
const CHECKED_WITHIN: Duration = Duration::from_secs(20);
/// The longest line a terminal sends during a sign-in.
const MAX_LINE: u64 = 8192;

/// Which account to sign in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Which {
    /// The agent's only account, added when it has none yet.
    Only,
    /// One that is there, by name or id.
    Named(String),
    /// A new one with this name.
    New(String),
}

/// An account, as `aitvarasd accounts` lists it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AccountHere {
    pub id: String,
    pub title: String,
    pub state: SignInState,
    /// Why the check couldn't tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// What the terminal shows next.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Prompt {
    /// The account's title, "Codex (Work)".
    pub account: String,
    pub link: String,
    /// The code to enter on that page.
    pub device_code: Option<String>,
    /// That page shows a code to paste here.
    pub accepts_code: bool,
}

/// A line from the terminal during a sign-in.
#[derive(Serialize, Deserialize)]
struct Pasted {
    code: String,
}

struct Watch(watch::Sender<Option<AgentsView>>);

impl AgentsListener for Watch {
    fn on_agents(&self, agents: AgentsView) {
        self.0.send_replace(Some(agents));
    }
}

/// The first view that `found` finds something in.
async fn view<T>(
    views: &mut watch::Receiver<Option<AgentsView>>,
    found: impl Fn(&AgentsView) -> Option<T>,
) -> Option<T> {
    loop {
        if let Some(found) = views.borrow_and_update().as_ref().and_then(&found) {
            return Some(found);
        }
        views.changed().await.ok()?;
    }
}

/// The accounts here, each asked for its sign-in now.
pub async fn list(core: &Core) -> ControlReply {
    match core.check_accounts(CHECKED_WITHIN).await {
        Ok(accounts) => ControlReply::Accounts {
            accounts: accounts
                .into_iter()
                .map(|account| AccountHere {
                    id: account.id,
                    title: account.title,
                    state: account.state,
                    problem: account.problem,
                })
                .collect(),
        },
        Err(error) => ControlReply::Error {
            message: error.to_string(),
        },
    }
}

/// The account `which` means among `accounts`, or why there is none.
fn choose(accounts: &[AgentAccount], agent: ChatAgent, which: &Which) -> Result<String, String> {
    let mut own = accounts.iter().filter(|account| account.agent == agent);
    match which {
        Which::Named(wanted) => own
            .find(|account| {
                account.id == *wanted
                    || (!account.name.is_empty()
                        && account.name.to_lowercase() == wanted.trim().to_lowercase())
            })
            .map(|account| account.id.clone())
            .ok_or_else(|| "no such account here (see: aitvarasd accounts)".to_owned()),
        Which::Only | Which::New(_) => match (own.next(), own.next()) {
            (Some(only), None) => Ok(only.id.clone()),
            (None, _) => Err("that agent isn't set up here".to_owned()),
            _ => Err(
                "this agent has several accounts: name one with --account (see: aitvarasd accounts)"
                    .to_owned(),
            ),
        },
    }
}

async fn account(
    core: &Core,
    views: &mut watch::Receiver<Option<AgentsView>>,
    agent: ChatAgent,
    which: &Which,
) -> Result<String, String> {
    let gone = || "the service is stopping".to_owned();
    let before = view(views, |view| Some(view.accounts.clone()))
        .await
        .ok_or_else(gone)?;
    let name = match which {
        Which::New(name) => name.trim(),
        Which::Only if !before.iter().any(|account| account.agent == agent) => "",
        _ => return choose(&before, agent, which),
    };
    core.add_agent(agent, name, None)
        .await
        .map_err(|error| error.to_string())?;
    // Names are unique per agent, and it wasn't there before.
    view(views, |view| {
        view.accounts
            .iter()
            .find(|account| {
                account.agent == agent
                    && account.name == name
                    && !before.iter().any(|old| old.id == account.id)
            })
            .map(|account| account.id.clone())
    })
    .await
    .ok_or_else(gone)
}

fn prompt(row: &LoginRow) -> Option<Prompt> {
    // The other link calls back to a browser on this machine, and the user
    // may sit at another one.
    let pasted = row.fallback_link.as_ref().filter(|_| row.accepts_code);
    let link = match (pasted, &row.link) {
        (Some(link), _) => link,
        (None, Some(link)) if !row.relays_callback => link,
        _ => return None,
    };
    Some(Prompt {
        account: row.title.clone(),
        link: link.clone(),
        device_code: row.device_code.clone(),
        accepts_code: pasted.is_some(),
    })
}

/// The service's side of a sign-in.
pub(crate) async fn serve<R, W>(
    core: &Arc<Core>,
    agent: ChatAgent,
    which: Which,
    mut reader: BufReader<Take<R>>,
    write: &mut W,
) where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let (sender, mut views) = watch::channel(None);
    let _agents = core.subscribe_agents(Arc::new(Watch(sender)));
    let started = async {
        let account = account(core, &mut views, agent, &which).await?;
        let cli = match agent {
            ChatAgent::ClaudeCode => SignInCli::ClaudeCode,
            ChatAgent::Codex => SignInCli::Codex,
            ChatAgent::Pi => return Err("Pi has no accounts.".to_owned()),
        };
        core.start_login(cli, Some(account))
            .await
            .map_err(|error| error.to_string())
    };
    let login = match started.await {
        Ok(login) => login,
        Err(message) => {
            send(write, &ControlReply::Error { message }).await;
            return;
        }
    };
    let mut shown = None;
    let mut line = Vec::new();
    loop {
        let row = views
            .borrow_and_update()
            .as_ref()
            .and_then(|view| view.logins.iter().find(|row| row.id == login).cloned());
        if let Some(row) = &row {
            let last = match row.stage {
                LoginStage::SignedIn => Some(ControlReply::SignedIn {
                    account: row.title.clone(),
                }),
                LoginStage::Failed | LoginStage::Expired | LoginStage::Cancelled => {
                    Some(ControlReply::Error {
                        message: row
                            .message
                            .clone()
                            .unwrap_or_else(|| "the sign-in ended without an answer".into()),
                    })
                }
                _ => None,
            };
            if let Some(last) = last {
                send(write, &last).await;
                return;
            }
            let next = prompt(row);
            if next.is_some() && next != shown {
                shown = next.clone();
                if let Some(prompt) = next {
                    send(write, &ControlReply::Login { prompt }).await;
                }
            }
        }
        reader.get_mut().set_limit(MAX_LINE);
        tokio::select! {
            changed = views.changed() => if changed.is_err() { return },
            // Keeps what it read in `line` when the other branch wins.
            read = reader.read_until(b'\n', &mut line) => {
                if read.is_err() || !line.ends_with(b"\n") {
                    let _ = core.cancel_login(&login).await;
                    return;
                }
                let pasted = serde_json::from_slice::<Pasted>(&line);
                line.clear();
                let result = match pasted {
                    Ok(pasted) => core
                        .paste_login_code(&login, &pasted.code)
                        .await
                        .map_err(|error| error.to_string()),
                    Err(_) => Err("that wasn't understood".to_owned()),
                };
                if let Err(message) = result {
                    send(write, &ControlReply::NotTaken { message }).await;
                }
            }
        }
    }
}

pub(crate) async fn send<W: AsyncWrite + Unpin>(write: &mut W, reply: &ControlReply) {
    let mut bytes = serde_json::to_vec(reply).unwrap_or_default();
    bytes.push(b'\n');
    let _ = write.write_all(&bytes).await;
}

fn state(state: SignInState) -> &'static str {
    match state {
        SignInState::SignedIn => "signed in",
        SignInState::ApiKey => "API key",
        SignInState::SignedOut => "signed out",
        SignInState::Missing => "not installed",
        SignInState::Unknown => "sign-in not known",
    }
}

/// The list, for the terminal.
pub fn render(accounts: &[AccountHere]) -> String {
    if accounts.is_empty() {
        return "No agents set up. Add one with: aitvarasd login claude (or codex)".into();
    }
    accounts
        .iter()
        .map(|account| {
            let line = format!(
                "{}  {}  ({})",
                account.title,
                state(account.state),
                account.id
            );
            match &account.problem {
                Some(problem) => format!("{line}\n  {problem}"),
                None => line,
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The terminal's side of a sign-in: shows what the service sends to `out`
/// and passes on the lines of `input`. Returns the account's title.
pub fn in_terminal(
    stream: UnixStream,
    agent: ChatAgent,
    which: Which,
    input: impl BufRead + Send + 'static,
    out: &mut impl Write,
) -> Result<String, String> {
    let lost = |_| "the service went away".to_owned();
    let mut write = stream.try_clone().map_err(lost)?;
    let mut request =
        serde_json::to_vec(&Control::Login { agent, which }).map_err(|e| e.to_string())?;
    request.push(b'\n');
    write.write_all(&request).map_err(lost)?;
    let mut input = Some(input);
    for line in std::io::BufReader::new(stream).lines() {
        match serde_json::from_str(&line.map_err(lost)?) {
            Ok(ControlReply::Login { prompt }) => {
                let _ = writeln!(
                    out,
                    "Sign in {}. Open this page:\n{}",
                    prompt.account, prompt.link
                );
                if let Some(code) = &prompt.device_code {
                    let _ = writeln!(out, "Enter this code there: {code}");
                }
                if prompt.accepts_code {
                    let _ = writeln!(out, "Then paste the code it shows here and press Return:");
                    // Ends with the process: a read can't be interrupted.
                    if let (Some(input), Ok(mut write)) = (input.take(), write.try_clone()) {
                        std::thread::spawn(move || {
                            for code in input.lines().map_while(Result::ok) {
                                if code.trim().is_empty() {
                                    continue;
                                }
                                let Ok(mut line) = serde_json::to_vec(&Pasted { code }) else {
                                    return;
                                };
                                line.push(b'\n');
                                if write.write_all(&line).is_err() {
                                    return;
                                }
                            }
                        });
                    }
                }
            }
            Ok(ControlReply::NotTaken { message }) => {
                let _ = writeln!(out, "{message}");
            }
            Ok(ControlReply::SignedIn { account }) => return Ok(account),
            Ok(ControlReply::Error { message }) => return Err(message),
            _ => return Err("unexpected answer from aitvarasd".into()),
        }
    }
    Err("the service went away".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(id: &str, agent: ChatAgent, name: &str) -> AgentAccount {
        AgentAccount {
            id: id.into(),
            agent,
            title: String::new(),
            name: name.into(),
            state: SignInState::SignedOut,
            problem: None,
            version: None,
            models: Vec::new(),
            models_problem: None,
        }
    }

    #[test]
    fn an_account_is_chosen_only_when_it_is_clear_which() {
        let all = [
            at("claude", ChatAgent::ClaudeCode, ""),
            at("codex", ChatAgent::Codex, ""),
            at("codex@1f", ChatAgent::Codex, "Work"),
        ];
        let named = |name: &str| Which::Named(name.into());
        let pick = |agent, which: &Which| choose(&all, agent, which);
        assert_eq!(pick(ChatAgent::ClaudeCode, &Which::Only).unwrap(), "claude");
        assert_eq!(pick(ChatAgent::Codex, &named("work ")).unwrap(), "codex@1f");
        assert_eq!(pick(ChatAgent::Codex, &named("codex")).unwrap(), "codex");
        assert!(pick(ChatAgent::Codex, &Which::Only).is_err(), "two of them");
        // Another agent's account, one that isn't there, half a name.
        assert!(pick(ChatAgent::ClaudeCode, &named("codex@1f")).is_err());
        assert!(pick(ChatAgent::Codex, &named("Home")).is_err());
        assert!(pick(ChatAgent::Codex, &named("Wor")).is_err());
        assert!(pick(ChatAgent::Codex, &named("")).is_err());
        assert!(choose(&[], ChatAgent::Codex, &Which::Only).is_err());
    }

    /// Claude Code's link to `localhost` works only in a browser on this
    /// machine: the terminal waits for the page with a code instead.
    #[test]
    fn a_link_back_to_this_machine_is_never_shown() {
        let mut row = LoginRow {
            id: "l".into(),
            cli: SignInCli::ClaudeCode,
            account: None,
            title: "Claude Code".into(),
            stage: LoginStage::Waiting,
            link: Some("https://claude.invalid/callback".into()),
            link_host: None,
            fallback_link: None,
            device_code: None,
            relays_callback: true,
            accepts_code: false,
            callback_port: Some(1),
            message: None,
            expires_ms: 0,
        };
        assert_eq!(prompt(&row), None);
        row.fallback_link = Some("https://claude.invalid/paste".into());
        row.accepts_code = true;
        let shown = prompt(&row).expect("the page with a code");
        assert_eq!(shown.link, "https://claude.invalid/paste");
        assert!(shown.accepts_code);
    }
}
