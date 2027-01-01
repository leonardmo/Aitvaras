//! What the user allowed for good about one of their servers (D42), as
//! ordinary grants, like the list of commands (`allowed.rs`): sync, Settings
//! and Remove treat them like any other. No agent's or server's tool can have
//! such a name, so the policy never runs anything by them; only the server
//! tools read them, on the device they name.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{DefinitionHash, Grant, ProjectId, Risk, ToolDefinition};

const PREFIX: &str = "aitvaras.server:";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ServerGrant {
    /// "Yes, it's my server": the keys it was shown with. Every project on
    /// the device knows it.
    Known {
        device: String,
        server: String,
        /// The machine, as the user reads it.
        shown: String,
        /// As `ssh` would look it up: address and port, or its alias.
        address: String,
        keys: BTreeSet<String>,
    },
    /// "Always in this project": its chats may work there without a card.
    Always {
        device: String,
        server: String,
        shown: String,
        /// What the yes is bound to, as the chat layer writes it.
        place: String,
        changes: bool,
    },
}

impl ServerGrant {
    /// `None` for every other grant, and for one that isn't written exactly as
    /// [`Self::grant`] does: nothing could take that back.
    pub fn from_grant(grant: &Grant) -> Option<Self> {
        let found = Self::from_tool(&grant.tool)?;
        (found.grant(grant.project) == *grant).then_some(found)
    }

    pub fn from_tool(tool: &str) -> Option<Self> {
        serde_json::from_str(tool.strip_prefix(PREFIX)?).ok()
    }

    pub fn device(&self) -> &str {
        match self {
            ServerGrant::Known { device, .. } | ServerGrant::Always { device, .. } => device,
        }
    }

    /// As Settings and the log show it.
    pub fn words(&self) -> String {
        match self {
            ServerGrant::Known { server, shown, .. } => {
                format!("Your server “{server}” ({shown}): its identity is known")
            }
            ServerGrant::Always {
                server,
                shown,
                changes,
                ..
            } => {
                let what = if *changes {
                    "look and change"
                } else {
                    "only look"
                };
                format!("Work on your server “{server}” ({shown}): {what}")
            }
        }
    }

    fn name(&self) -> String {
        // Strings and sets of them always serialize.
        let name = serde_json::to_string(self).unwrap_or_default();
        format!("{PREFIX}{name}")
    }

    fn hash(&self) -> DefinitionHash {
        ToolDefinition {
            name: self.name(),
            title: "One of the user's servers".into(),
            description: "What the user allowed for good about one of their servers".into(),
            risk: Risk::Confirmable,
            input_schema: serde_json::Value::Object(Default::default()),
            annotations: None,
            always_asks: false,
        }
        .hash()
    }

    pub fn grant(&self, project: ProjectId) -> Grant {
        Grant {
            project,
            tool: self.name(),
            definition_hash: self.hash(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_reads_back_and_nothing_else_does() {
        let project = ProjectId(uuid::Uuid::from_u128(1));
        let always = ServerGrant::Always {
            device: "0a".into(),
            server: "home".into(),
            shown: "alex@home.example.net".into(),
            place: "{}".into(),
            changes: true,
        };
        let grant = always.grant(project);
        assert_eq!(ServerGrant::from_grant(&grant), Some(always.clone()));
        assert_eq!(
            always.words(),
            "Work on your server “home” (alex@home.example.net): look and change"
        );
        for tool in [
            "aitvaras_server",
            "aitvaras.command:{}",
            "aitvaras.server:{}",
        ] {
            assert_eq!(ServerGrant::from_tool(tool), None, "{tool}");
        }
        let spaced = Grant {
            tool: grant.tool.replace(',', ", "),
            ..grant.clone()
        };
        assert_eq!(ServerGrant::from_grant(&spaced), None);
        // A wider one under the narrower one's hash.
        let forged = Grant {
            tool: grant.tool.replace("home", "other"),
            ..grant
        };
        assert_eq!(ServerGrant::from_grant(&forged), None);
    }
}
