//! Which Claude Code and Codex a device's chats run, for its page
//! (devices-and-sign-in.md, "Agent versions"; D37). The words are made
//! here, so every app says the same.

use aitvaras_models::copies::Version;
use aitvaras_store::StoreError;
use serde::{Deserialize, Serialize};

use crate::accounts::AgentAccount;
use crate::logins::{CliRow, SignInState};
use crate::updates::{AgentCopy, UpdateStep, UpdateTo};
use crate::{ChatAgent, SignInCli};

/// One CLI on a device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct AgentProgram {
    pub agent: ChatAgent,
    pub title: String,
    /// The version in use and whose it is.
    pub line: String,
    /// The version chats there run, once read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The oldest version Aitvaras there works with, when this one is older.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs: Option<String>,
    /// How its update stands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    /// An update runs.
    #[serde(default)]
    pub working: bool,
    /// The status says what went wrong.
    #[serde(default)]
    pub failed: bool,
    /// The button that gets the newest version: "Update", "Try Again" or
    /// "Install".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<String>,
    /// The version before: "Go Back to 2.0.0".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub go_back: Option<String>,
    /// The card that waits for the user's yes to an update.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<String>,
    /// It has an account there, so it is a row of the page. Without one it
    /// is only in Add Agent….
    #[serde(default)]
    pub set_up: bool,
    /// It isn't there at all.
    #[serde(default)]
    pub missing: bool,
}

/// The cards that wait for a yes to an update here.
pub(crate) fn waiting(
    conn: &rusqlite::Connection,
) -> Result<Vec<(ChatAgent, UpdateTo, String)>, StoreError> {
    Ok(aitvaras_store::approvals::pending(conn)?
        .into_iter()
        .filter(|card| card.tool == crate::updates::UPDATE_TOOL)
        .filter_map(|card| {
            let (agent, to) = crate::updates::asked(&card.detail)?;
            Some((agent, to, card.id.to_string()))
        })
        .collect())
}

/// Every CLI's row on this device. `copies` is empty where Aitvaras keeps
/// none: then the rows only say what is there.
pub(crate) fn rows(
    accounts: &[AgentAccount],
    clis: &[CliRow],
    copies: &[AgentCopy],
    cards: &[(ChatAgent, UpdateTo, String)],
) -> Vec<AgentProgram> {
    both(accounts, clis)
        .map(|mut row| {
            let copy = copies.iter().find(|copy| copy.agent == row.agent);
            let card = cards.iter().find(|(agent, ..)| *agent == row.agent);
            if let Some(copy) = copy {
                let installed = installed(accounts, row.agent);
                with_copy(&mut row, copy, installed);
                if let Some((.., card)) = card {
                    row.status = Some("Waiting for your approval.".into());
                    row.card = Some(card.clone());
                    (row.working, row.failed) = (false, false);
                    (row.update, row.go_back) = (None, None);
                }
            }
            let kind = row.agent.kind();
            row.needs = row
                .version
                .as_deref()
                .and_then(|version| aitvaras_agents::probe::too_old(kind, version));
            row
        })
        .collect()
}

/// The rows of a device whose Aitvaras is from before it said them.
pub(crate) fn of_an_older_one(
    device: &str,
    accounts: &[AgentAccount],
    clis: &[CliRow],
) -> Vec<AgentProgram> {
    both(accounts, clis)
        .map(|mut row| {
            row.status = Some(format!(
                "Update Aitvaras on {device} first. Then it can update {} from here.",
                row.title
            ));
            row
        })
        .collect()
}

/// What is known of each CLI without its copies.
fn both<'a>(
    accounts: &'a [AgentAccount],
    clis: &'a [CliRow],
) -> impl Iterator<Item = AgentProgram> + 'a {
    [
        (ChatAgent::ClaudeCode, SignInCli::ClaudeCode),
        (ChatAgent::Codex, SignInCli::Codex),
    ]
    .into_iter()
    .map(|(agent, cli)| {
        let missing = clis
            .iter()
            .any(|row| row.cli == cli && row.state == SignInState::Missing);
        AgentProgram {
            agent,
            title: aitvaras_chat::agent_title(agent.kind()).to_owned(),
            line: match installed(accounts, agent) {
                _ if missing => "Not installed.".into(),
                Some(version) => format!("Version {version}. The one you installed."),
                None => "The one you installed.".into(),
            },
            version: installed(accounts, agent)
                .filter(|_| !missing)
                .map(str::to_owned),
            needs: None,
            status: None,
            working: false,
            failed: false,
            update: None,
            go_back: None,
            card: None,
            set_up: accounts.iter().any(|account| account.agent == agent),
            missing,
        }
    })
}

/// The version the accounts of `agent` run.
fn installed(accounts: &[AgentAccount], agent: ChatAgent) -> Option<&str> {
    let of_agent = accounts.iter().filter(|account| account.agent == agent);
    crate::accounts::newest(of_agent.filter_map(|account| account.version.as_deref()))
}

fn with_copy(row: &mut AgentProgram, copy: &AgentCopy, installed: Option<&str>) {
    if let Some(version) = &copy.current {
        row.line = format!("Version {version}. Aitvaras's own copy.");
        row.version = Some(version.clone());
        row.missing = false;
    }
    if let Some(why) = &copy.not_offered {
        row.status = Some(why.clone());
        return;
    }
    if let Some(step) = copy.step {
        row.status = Some(doing(step).into());
        row.working = true;
        return;
    }
    let version = |text: &str| Version::parse(text);
    let running = match copy.current.as_deref().or(installed) {
        Some(text) if !row.missing => version(text),
        _ => None,
    };
    let newest = copy.newest.as_deref().and_then(version);
    // An unknown version in use may be older; the update itself refuses
    // to replace a newer one.
    let newer = newest
        .clone()
        .filter(|new| running.as_ref().is_none_or(|now| now < new));
    row.go_back = copy
        .previous
        .as_deref()
        .and_then(version)
        .filter(|before| running.as_ref().is_some_and(|now| before < now))
        .map(|before| format!("Go Back to {before}"));
    // Update always leads to the newest: never "Try Again" after a failed
    // way back.
    row.update =
        if copy.failed.is_some() && !copy.back_failed && (newest.is_none() || newer.is_some()) {
            Some("Try Again".into())
        } else if row.missing {
            Some("Install".into())
        } else {
            newer.is_some().then(|| "Update".into())
        };
    row.failed = copy.failed.is_some();
    row.status = if let Some(why) = &copy.failed {
        let what = if copy.back_failed {
            "Going back"
        } else {
            "The update"
        };
        Some(format!("{what} didn't work. {why}"))
    } else if copy.others > 0 {
        Some(if copy.others == 1 {
            "1 chat still runs another version. It switches with its next message.".into()
        } else {
            format!(
                "{} chats still run another version. They switch with their next message.",
                copy.others
            )
        })
    } else if row.missing {
        None
    } else if let Some(newer) = newer {
        Some(format!("Version {newer} is available."))
    } else if newest.is_some() {
        Some("Up to date.".into())
    } else {
        copy.unanswered.then(|| {
            "Couldn't look for a newer version, because the official source didn't answer.".into()
        })
    };
}

fn doing(step: UpdateStep) -> &'static str {
    match step {
        UpdateStep::Download => "Downloading the new version…",
        UpdateStep::Check => "Checking that the download is genuine…",
        UpdateStep::Starts => "Starting the new version…",
        UpdateStep::SignedIn => "Checking that it is signed in…",
        UpdateStep::Models => "Reading its models…",
        UpdateStep::Approval => "Checking that it still asks first…",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn copy() -> AgentCopy {
        AgentCopy {
            agent: ChatAgent::ClaudeCode,
            current: None,
            previous: None,
            newest: None,
            step: None,
            failed: None,
            back_failed: false,
            not_offered: None,
            others: 0,
            unanswered: false,
        }
    }

    /// A signed-out account may not have read the version since an update.
    #[test]
    fn the_newest_version_an_account_read_is_the_one_in_use() {
        let rows = rows(&[account("1.0.0"), account("999.0.0")], &[], &[], &[]);
        assert_eq!(rows[0].version.as_deref(), Some("999.0.0"));
        assert_eq!(rows[0].needs, None);
        let rows = super::rows(&[account("1.0.0")], &[], &[], &[]);
        assert!(rows[0].needs.is_some());
    }

    fn account(version: &str) -> AgentAccount {
        AgentAccount {
            id: "claude".into(),
            agent: ChatAgent::ClaudeCode,
            title: "Claude Code".into(),
            name: String::new(),
            state: SignInState::SignedIn,
            problem: None,
            version: Some(version.into()),
            models: Vec::new(),
            models_problem: None,
        }
    }

    fn cli(state: SignInState) -> CliRow {
        CliRow {
            cli: SignInCli::ClaudeCode,
            title: "Claude Code".into(),
            state,
            problem: None,
        }
    }

    /// Claude Code's row: 2.0.0 is what the user installed.
    fn row(copy: AgentCopy) -> AgentProgram {
        rows(
            &[account("2.0.0")],
            &[cli(SignInState::SignedIn)],
            &[copy],
            &[],
        )
        .remove(0)
    }

    fn says(row: &AgentProgram) -> (&str, &str, &str, &str) {
        let or = |text: &'_ Option<String>| text.clone().unwrap_or_default().leak() as &'static str;
        (
            row.line.as_str(),
            or(&row.status),
            or(&row.update),
            or(&row.go_back),
        )
    }

    #[test]
    fn the_row_says_which_version_runs_and_what_can_be_done() {
        let some = |text: &str| Some(text.to_owned());
        let own = "Version 2.1.0. Aitvaras's own copy.";
        let yours = "Version 2.0.0. The one you installed.";
        for (given, line, status, update, back) in [
            (copy(), yours, "", "", ""),
            (
                AgentCopy {
                    newest: some("2.1.0"),
                    ..copy()
                },
                yours,
                "Version 2.1.0 is available.",
                "Update",
                "",
            ),
            // The user's own is newer than what the source offers.
            (
                AgentCopy {
                    newest: some("1.9.0"),
                    ..copy()
                },
                yours,
                "Up to date.",
                "",
                "",
            ),
            (
                AgentCopy {
                    current: some("2.1.0"),
                    newest: some("2.1.0"),
                    ..copy()
                },
                own,
                "Up to date.",
                "",
                "",
            ),
            (
                AgentCopy {
                    current: some("2.1.0"),
                    previous: some("2.0.5"),
                    newest: some("2.2.0"),
                    ..copy()
                },
                own,
                "Version 2.2.0 is available.",
                "Update",
                "Go Back to 2.0.5",
            ),
            // After Go Back the version before is a newer one: Update leads there.
            (
                AgentCopy {
                    current: some("2.1.0"),
                    previous: some("2.2.0"),
                    newest: some("2.2.0"),
                    ..copy()
                },
                own,
                "Version 2.2.0 is available.",
                "Update",
                "",
            ),
            (
                AgentCopy {
                    current: some("2.1.0"),
                    newest: some("2.1.0"),
                    others: 1,
                    ..copy()
                },
                own,
                "1 chat still runs another version. It switches with its next message.",
                "",
                "",
            ),
            (
                AgentCopy {
                    current: some("2.1.0"),
                    newest: some("2.1.0"),
                    others: 2,
                    ..copy()
                },
                own,
                "2 chats still run another version. They switch with their next message.",
                "",
                "",
            ),
            (
                AgentCopy {
                    unanswered: true,
                    ..copy()
                },
                yours,
                "Couldn't look for a newer version, because the official source didn't answer.",
                "",
                "",
            ),
            (
                AgentCopy {
                    not_offered: some("No download for this device."),
                    ..copy()
                },
                yours,
                "No download for this device.",
                "",
                "",
            ),
            (
                AgentCopy {
                    newest: some("2.1.0"),
                    failed: some("Not enough space on the disk."),
                    ..copy()
                },
                yours,
                "The update didn't work. Not enough space on the disk.",
                "Try Again",
                "",
            ),
            // Without a network the newest version isn't known either.
            (
                AgentCopy {
                    failed: some("No answer."),
                    unanswered: true,
                    ..copy()
                },
                yours,
                "The update didn't work. No answer.",
                "Try Again",
                "",
            ),
            // Going back failed: what leads to a newer one is an update.
            (
                AgentCopy {
                    current: some("2.1.0"),
                    previous: some("2.0.5"),
                    newest: some("2.2.0"),
                    failed: some("It didn't start."),
                    back_failed: true,
                    ..copy()
                },
                own,
                "Going back didn't work. It didn't start.",
                "Update",
                "Go Back to 2.0.5",
            ),
            (
                AgentCopy {
                    current: some("2.1.0"),
                    previous: some("2.0.5"),
                    failed: some("It didn't start."),
                    back_failed: true,
                    ..copy()
                },
                own,
                "Going back didn't work. It didn't start.",
                "",
                "Go Back to 2.0.5",
            ),
            // The newest failed its test and isn't newer any more.
            (
                AgentCopy {
                    current: some("2.1.0"),
                    previous: some("2.0.5"),
                    newest: some("2.1.0"),
                    failed: some("It didn't start."),
                    ..copy()
                },
                own,
                "The update didn't work. It didn't start.",
                "",
                "Go Back to 2.0.5",
            ),
        ] {
            let row = row(given.clone());
            assert_eq!(says(&row), (line, status, update, back), "{given:?}");
            assert_eq!(row.failed, given.failed.is_some());
            assert!(!row.working && row.set_up && !row.missing);
        }
    }

    /// A card makes the page look again, and never the model lists: those
    /// would ask every CLI at each card.
    #[tokio::test(start_paused = true)]
    async fn a_card_wakes_the_page_and_not_the_model_lists() {
        use crate::remote::host::{agents_changed, agents_or_cards_changed};
        let soon = std::time::Duration::from_secs(1);
        let (tx, mut page) = tokio::sync::broadcast::channel(4);
        let mut lists = tx.subscribe();
        tx.send(aitvaras_store::Change::Approvals).unwrap();
        let woken = tokio::time::timeout(soon, agents_or_cards_changed(&mut page)).await;
        assert!(woken.is_ok());
        let woken = tokio::time::timeout(soon, agents_changed(&mut lists)).await;
        assert!(woken.is_err());
        tx.send(aitvaras_store::Change::Agents).unwrap();
        let woken = tokio::time::timeout(soon, agents_changed(&mut lists)).await;
        assert!(woken.is_ok());
    }

    #[test]
    fn nothing_can_be_pressed_while_an_update_runs_or_waits() {
        let busy = AgentCopy {
            current: Some("2.1.0".into()),
            previous: Some("2.0.0".into()),
            newest: Some("2.2.0".into()),
            ..copy()
        };
        for step in [
            UpdateStep::Download,
            UpdateStep::Check,
            UpdateStep::Starts,
            UpdateStep::SignedIn,
            UpdateStep::Models,
            UpdateStep::Approval,
        ] {
            let row = row(AgentCopy {
                step: Some(step),
                ..busy.clone()
            });
            assert!(row.working && row.status.is_some_and(|says| says.ends_with('…')));
            assert_eq!((row.update, row.go_back), (None, None));
        }
        let card = (ChatAgent::ClaudeCode, UpdateTo::Newest, "card".to_owned());
        let rows = rows(&[account("2.0.0")], &[], &[busy], &[card]);
        assert_eq!(rows[0].card.as_deref(), Some("card"));
        assert_eq!(
            rows[0].status.as_deref(),
            Some("Waiting for your approval.")
        );
        assert_eq!((&rows[0].update, &rows[0].go_back), (&None, &None));
        assert_eq!(rows[1].card, None, "Codex has none");
    }

    #[test]
    fn a_missing_cli_can_be_installed_and_isnt_a_row_of_the_page() {
        let missing = [cli(SignInState::Missing)];
        let there = AgentCopy {
            newest: Some("2.1.0".into()),
            ..copy()
        };
        let row = rows(&[], &missing, &[there], &[]).remove(0);
        assert_eq!(says(&row), ("Not installed.", "", "Install", ""));
        assert!(row.missing && !row.set_up);
        // Where Aitvaras keeps no copies, it can't.
        let row = rows(&[], &missing, &[], &[]).remove(0);
        assert_eq!(says(&row), ("Not installed.", "", "", ""));
    }

    #[test]
    fn an_older_aitvaras_there_comes_first() {
        let row = of_an_older_one("Home server", &[account("2.0.0")], &[]).remove(0);
        assert_eq!(
            says(&row),
            (
                "Version 2.0.0. The one you installed.",
                "Update Aitvaras on Home server first. Then it can update Claude Code from here.",
                "",
                ""
            )
        );
    }
}
