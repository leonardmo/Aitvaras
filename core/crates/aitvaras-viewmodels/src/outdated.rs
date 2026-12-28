//! The card in a chat when the CLI it runs on is outdated (#637;
//! design/components/transcript-and-cards.md, "An outdated agent"): another
//! of the user's devices has a newer one that offers a newer model, or
//! Aitvaras doesn't work with this one any more.

use serde::{Deserialize, Serialize};

use crate::ChatAgent;
use crate::remote::models::{Offered, missing};

/// This device among those whose card was hidden.
pub(crate) const THIS_DEVICE: &str = "here";

/// The words are the core's, the same in every app.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct OutdatedAgent {
    pub title: String,
    pub detail: String,
    /// The CLI's version, which hiding the card names.
    pub version: String,
    /// Too old to work: the card can't be hidden.
    pub stays: bool,
}

/// What to say of `here`, the CLI on the device called `device`, if
/// anything. Numbers and names checked before.
pub(crate) fn card(
    device: &str,
    agent: ChatAgent,
    here: &Offered,
    others: &[Offered],
) -> Option<OutdatedAgent> {
    let cli = aitvaras_chat::agent_title(agent.kind());
    let version = dotted(here.in_use.as_ref().or(here.version.as_ref())?);
    if let Some(needs) = &here.needs {
        return Some(OutdatedAgent {
            title: format!("{cli} on {device} is too old"),
            detail: format!(
                "It is version {version}, and Aitvaras needs at least {}. Chats there may not \
                 work until it is updated.",
                dotted(needs)
            ),
            version,
            stays: true,
        });
    }
    let models: Vec<&str> = missing(here, others)
        .iter()
        .map(|model| model.name.as_str())
        .collect();
    if models.is_empty() {
        return None;
    }
    Some(OutdatedAgent {
        title: format!("{device} needs a {cli} update for {}", models.join(" and ")),
        detail: format!("It is version {version}. Chats there go on working with it."),
        version,
        stays: false,
    })
}

fn dotted(numbers: &[u64]) -> String {
    let parts: Vec<String> = numbers.iter().map(u64::to_string).collect();
    parts.join(".")
}

#[cfg(test)]
mod tests {
    use aitvaras_agents::ModelInfo;

    use super::*;

    fn cli(version: &str, newest: &[&str]) -> Offered {
        Offered {
            version: aitvaras_agents::models::version_numbers(version),
            needs: None,
            in_use: None,
            models: newest
                .iter()
                .map(|name| ModelInfo {
                    id: name.to_lowercase().replace(' ', "-"),
                    name: (*name).into(),
                    aliases: vec![name.split(' ').next().unwrap().to_lowercase()],
                    description: String::new(),
                    efforts: Vec::new(),
                    default_effort: None,
                    default: false,
                    more: false,
                })
                .collect(),
        }
    }

    #[test]
    fn an_outdated_cli_says_what_it_keeps_from_the_user() {
        let old = cli("1.0.0", &["Big 1"]);
        let new = cli("1.1.0", &["Big 2", "Small 2"]);
        let say = |here: &Offered, others: &[Offered]| {
            card("Home server", ChatAgent::ClaudeCode, here, others)
        };
        let said = say(&old, std::slice::from_ref(&new)).unwrap();
        assert_eq!(
            said.title,
            "Home server needs a Claude Code update for Big 2 and Small 2"
        );
        assert_eq!(
            said.detail,
            "It is version 1.0.0. Chats there go on working with it."
        );
        assert_eq!((said.version.as_str(), said.stays), ("1.0.0", false));
        assert_eq!(say(&new, std::slice::from_ref(&old)), None);
        assert_eq!(say(&old, &[]), None);
        let updated = Offered {
            in_use: new.version.clone(),
            ..old
        };
        assert_eq!(
            say(&updated, std::slice::from_ref(&new)),
            None,
            "its list is old"
        );
        assert_eq!(say(&Offered::default(), &[new]), None, "no version known");
    }

    #[test]
    fn one_too_old_to_work_stays_and_says_what_it_needs() {
        let here = Offered {
            needs: Some(vec![2, 1, 0]),
            ..cli("1.0.0", &[])
        };
        let said = card(
            "Home server",
            ChatAgent::Codex,
            &here,
            &[cli("3.0.0", &["Big 2"])],
        )
        .unwrap();
        assert_eq!(said.title, "Codex on Home server is too old");
        assert_eq!(
            said.detail,
            "It is version 1.0.0, and Aitvaras needs at least 2.1.0. Chats there may not work \
             until it is updated."
        );
        assert!(said.stays);
    }
}
