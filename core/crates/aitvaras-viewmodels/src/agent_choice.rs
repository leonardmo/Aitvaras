//! What the Model chip and its picker say about the accounts of the agents
//! (composer.md, "Pickers"), the same in every app.

use aitvaras_chat::{Backend, agent_name};
use serde::{Deserialize, Serialize};

use crate::{AgentAccount, BackendSessionView, ChatAgent, HandoverView};

/// What switching a running chat to an account does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct SwitchNote {
    /// The account's id, or the agent's name for its first one.
    pub account: String,
    /// "12 new", "Up to date" or "New here".
    pub short: String,
    /// "Has a session, 12 new" or "Starts fresh, 212 messages".
    pub full: String,
}

/// The note of every account in `rows` (ids) but the one the chat runs on.
/// `current` is the one the chat's next message goes to; while a switch
/// waits, the chat still runs on the one it leaves.
///
/// A device with an older version knows its sessions per agent only. There
/// an agent's first account speaks for the agent, and the others have no
/// note.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn switch_notes(
    rows: Vec<String>,
    current: String,
    sessions: Vec<BackendSessionView>,
    handover: Option<HandoverView>,
) -> Vec<SwitchNote> {
    let by_agent = sessions.iter().any(|session| session.account.is_empty())
        || handover.as_ref().is_some_and(|h| h.from_account.is_empty());
    let name = |agent: ChatAgent| agent_name(agent.kind()).to_owned();
    let id = |agent: ChatAgent, account: &str| {
        if by_agent {
            name(agent)
        } else {
            account.to_owned()
        }
    };
    let agent_of =
        |account: &str| Backend::parse(account).map(|backend| ChatAgent::of(backend.kind));
    let running = match &handover {
        Some(handover) => id(handover.from, &handover.from_account),
        None if by_agent => agent_of(&current).map_or(current, name),
        None => current,
    };
    rows.into_iter()
        .filter(|row| *row != running)
        .filter(|row| !by_agent || agent_of(row).is_some_and(|agent| name(agent) == *row))
        .map(|account| {
            let session = sessions
                .iter()
                .find(|session| id(session.agent, &session.account) == account);
            let (short, full) = match session.map(|session| session.new_messages) {
                Some(0) => ("Up to date".into(), "Has a session, 0 new".into()),
                Some(new) => (format!("{new} new"), format!("Has a session, {new} new")),
                None => {
                    // Reading the whole chat for one that never ran here
                    // waits until it's picked.
                    let missed = handover
                        .as_ref()
                        .filter(|h| id(h.to, &h.to_account) == account)
                        .map(|h| match h.messages {
                            1 => ", 1 message".to_owned(),
                            messages => format!(", {messages} messages"),
                        })
                        .unwrap_or_default();
                    ("New here".into(), format!("Starts fresh{missed}"))
                }
            };
            SwitchNote {
                account,
                short,
                full,
            }
        })
        .collect()
}

/// The name that tells an additional account apart, for the Model chip:
/// `None` for the agent's first one, for the only one left, and for one the
/// user gave no name.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn account_label(accounts: Vec<AgentAccount>, account: Option<String>) -> Option<String> {
    let chosen = accounts
        .iter()
        .find(|known| Some(&known.id) == account.as_ref())?;
    let additional = Backend::parse(&chosen.id)?.account().is_some();
    let several = accounts
        .iter()
        .filter(|known| known.agent == chosen.agent)
        .count()
        > 1;
    (additional && several && !chosen.name.is_empty()).then(|| chosen.name.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SignInState;

    fn session(agent: ChatAgent, account: &str, new_messages: u64) -> BackendSessionView {
        BackendSessionView {
            agent,
            new_messages,
            account: account.into(),
        }
    }

    fn handover(from: &str, to: &str) -> HandoverView {
        HandoverView {
            from: ChatAgent::ClaudeCode,
            to: ChatAgent::ClaudeCode,
            messages: 212,
            tokens: 1,
            budget: 2,
            over_budget: false,
            everything: true,
            card: None,
            from_account: from.into(),
            to_account: to.into(),
        }
    }

    fn notes(
        rows: &[&str],
        current: &str,
        sessions: Vec<BackendSessionView>,
        handover: Option<HandoverView>,
    ) -> Vec<(String, String, String)> {
        let rows = rows.iter().map(|row| (*row).to_owned()).collect();
        switch_notes(rows, current.into(), sessions, handover)
            .into_iter()
            .map(|note| (note.account, note.short, note.full))
            .collect()
    }

    fn note(account: &str, short: &str, full: &str) -> (String, String, String) {
        (account.into(), short.into(), full.into())
    }

    #[test]
    fn every_account_but_the_running_one_has_its_own_note() {
        let rows = ["claude", "claude@a", "claude@b", "codex", "pi"];
        let sessions = vec![
            session(ChatAgent::ClaudeCode, "claude@a", 12),
            session(ChatAgent::Codex, "codex", 0),
        ];
        assert_eq!(
            notes(&rows, "claude", sessions, None),
            [
                note("claude@a", "12 new", "Has a session, 12 new"),
                note("claude@b", "New here", "Starts fresh"),
                note("codex", "Up to date", "Has a session, 0 new"),
                note("pi", "New here", "Starts fresh"),
            ]
        );
    }

    #[test]
    fn the_first_account_was_removed() {
        let sessions = vec![session(ChatAgent::ClaudeCode, "claude", 3)];
        assert_eq!(
            notes(&["claude@a", "claude@b"], "claude@a", sessions, None),
            [note("claude@b", "New here", "Starts fresh")],
            "the removed one's session is no one else's"
        );
    }

    #[test]
    fn while_a_switch_waits_the_chat_runs_on_the_old_account() {
        let waiting = handover("claude", "claude@a");
        assert_eq!(
            notes(&["claude", "claude@a"], "claude@a", vec![], Some(waiting)),
            [note("claude@a", "New here", "Starts fresh, 212 messages")]
        );
    }

    #[test]
    fn a_device_with_an_older_version_knows_agents_only() {
        let rows = ["claude", "claude@a", "codex", "codex@b"];
        let sessions = vec![session(ChatAgent::Codex, "", 4)];
        assert_eq!(
            notes(&rows, "claude@a", sessions, None),
            [note("codex", "4 new", "Has a session, 4 new")]
        );
    }

    #[test]
    fn only_an_additional_account_beside_another_has_a_label() {
        let account = |id: &str, agent, name: &str| AgentAccount {
            id: id.into(),
            agent,
            title: String::new(),
            name: name.into(),
            state: SignInState::SignedIn,
            problem: None,
            version: None,
            models: vec![],
            models_problem: None,
        };
        let first = account("claude", ChatAgent::ClaudeCode, "Private");
        let work = account("claude@a", ChatAgent::ClaudeCode, "Work");
        let codex = account("codex@b", ChatAgent::Codex, "Other");
        let nameless = account("claude@c", ChatAgent::ClaudeCode, "");
        let label = |accounts: &[&AgentAccount], id: Option<&str>| {
            account_label(
                accounts.iter().map(|a| (*a).clone()).collect(),
                id.map(str::to_owned),
            )
        };
        let all = [&first, &work, &codex, &nameless];
        assert_eq!(label(&all, Some("claude@a")).as_deref(), Some("Work"));
        assert_eq!(label(&all, None), None, "the first one");
        assert_eq!(label(&all, Some("claude")), None);
        assert_eq!(label(&all, Some("claude@c")), None, "no name");
        assert_eq!(label(&all, Some("claude@gone")), None);
        assert_eq!(label(&[&work, &codex], Some("claude@a")), None, "alone");
    }
}
