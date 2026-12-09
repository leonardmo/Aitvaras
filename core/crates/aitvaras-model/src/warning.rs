//! Fixed warnings about a command an agent runs (D30).

use serde::{Deserialize, Deserializer, Serialize};

/// What a command does that deserves a second look. Found by local rules
/// (`aitvaras-commands`); information for the user, never a policy input.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandWarning {
    AdminRights,
    DeletesFiles,
    RunsDownload,
    RewritesGit,
    SendsData,
    OutsideProject,
}

impl CommandWarning {
    pub const ALL: [CommandWarning; 6] = [
        CommandWarning::AdminRights,
        CommandWarning::DeletesFiles,
        CommandWarning::RunsDownload,
        CommandWarning::RewritesGit,
        CommandWarning::SendsData,
        CommandWarning::OutsideProject,
    ];

    /// The stored name.
    pub fn as_str(self) -> &'static str {
        match self {
            CommandWarning::AdminRights => "admin_rights",
            CommandWarning::DeletesFiles => "deletes_files",
            CommandWarning::RunsDownload => "runs_download",
            CommandWarning::RewritesGit => "rewrites_git",
            CommandWarning::SendsData => "sends_data",
            CommandWarning::OutsideProject => "outside_project",
        }
    }

    /// What the user reads on a card or a command.
    pub fn label(self) -> &'static str {
        match self {
            CommandWarning::AdminRights => "Uses admin rights",
            CommandWarning::DeletesFiles => "Deletes files",
            CommandWarning::RunsDownload => "Runs something downloaded",
            CommandWarning::RewritesGit => "Rewrites git history",
            CommandWarning::SendsData => "Sends data out",
            CommandWarning::OutsideProject => "Works outside the project folder",
        }
    }

    /// What the user reads after a count ("1 deleted files").
    pub fn past(self) -> &'static str {
        match self {
            CommandWarning::AdminRights => "used admin rights",
            CommandWarning::DeletesFiles => "deleted files",
            CommandWarning::RunsDownload => "ran something downloaded",
            CommandWarning::RewritesGit => "rewrote git history",
            CommandWarning::SendsData => "sent data out",
            CommandWarning::OutsideProject => "worked outside the project folder",
        }
    }

    /// Reads a stored list. A warning only a newer version knows is left
    /// out, so it never makes a whole row unreadable.
    pub fn read_list<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<Self>, D::Error> {
        let names = Vec::<String>::deserialize(from)?;
        Ok(Self::ALL
            .into_iter()
            .filter(|warning| names.iter().any(|name| name == warning.as_str()))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Holder {
        #[serde(deserialize_with = "CommandWarning::read_list")]
        warnings: Vec<CommandWarning>,
    }

    #[test]
    fn stored_names_round_trip_and_unknown_ones_are_left_out() {
        let mut json = serde_json::json!({ "warnings": CommandWarning::ALL });
        let read: Holder = serde_json::from_value(json.clone()).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(read.warnings, CommandWarning::ALL);
        json["warnings"] = serde_json::json!(["from_the_future", "deletes_files"]);
        let read: Holder = serde_json::from_value(json).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(read.warnings, [CommandWarning::DeletesFiles]);
    }
}
