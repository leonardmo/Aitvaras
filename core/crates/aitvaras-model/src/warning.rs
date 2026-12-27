//! Fixed warnings about a command an agent runs (D30).

use std::borrow::Cow;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// What a command does that deserves a second look. Found by local rules
/// (`aitvaras-commands`); information for the user, never a policy input.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CommandWarning {
    AdminRights,
    DeletesFiles,
    RunsDownload,
    RewritesGit,
    SendsData,
    OutsideProject,
    /// It runs on another computer (`ssh`).
    OtherComputer(Computer),
    /// Its form hides what it does from the rules, so another warning could
    /// be missing.
    Unclear,
}

/// The other computer a command names, if it does. The command is the
/// agent's, so only a plain host name is kept.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Computer(Option<String>);

impl Computer {
    const LONGEST: usize = 80;

    pub fn new(name: Option<&str>) -> Self {
        Computer(name.filter(|name| Self::is_name(name)).map(str::to_owned))
    }

    /// Whether `name` can only read as a host's name or address, never as a
    /// sentence of the agent's.
    fn is_name(name: &str) -> bool {
        name.len() <= Self::LONGEST
            && name.starts_with(|c: char| c.is_ascii_alphanumeric() || c == ':')
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':'))
    }
}

const OTHER_COMPUTER: &str = "other_computer";

impl CommandWarning {
    /// Every kind; the computer has no name here.
    pub const KINDS: [CommandWarning; 8] = [
        CommandWarning::AdminRights,
        CommandWarning::DeletesFiles,
        CommandWarning::RunsDownload,
        CommandWarning::RewritesGit,
        CommandWarning::SendsData,
        CommandWarning::OutsideProject,
        CommandWarning::OtherComputer(Computer(None)),
        CommandWarning::Unclear,
    ];

    /// The same warning without what it names, to count by.
    pub fn kind(&self) -> CommandWarning {
        match self {
            CommandWarning::OtherComputer(_) => CommandWarning::OtherComputer(Computer(None)),
            other => other.clone(),
        }
    }

    /// The stored name; a computer's name follows it.
    fn stored(&self) -> Cow<'static, str> {
        Cow::Borrowed(match self {
            CommandWarning::AdminRights => "admin_rights",
            CommandWarning::DeletesFiles => "deletes_files",
            CommandWarning::RunsDownload => "runs_download",
            CommandWarning::RewritesGit => "rewrites_git",
            CommandWarning::SendsData => "sends_data",
            CommandWarning::OutsideProject => "outside_project",
            CommandWarning::Unclear => "unclear",
            CommandWarning::OtherComputer(Computer(None)) => OTHER_COMPUTER,
            CommandWarning::OtherComputer(Computer(Some(name))) => {
                return Cow::Owned(format!("{OTHER_COMPUTER} {name}"));
            }
        })
    }

    fn read(stored: &str) -> Option<Self> {
        if let Some(name) = stored.strip_prefix(OTHER_COMPUTER)
            && let Some(name) = name.strip_prefix(' ')
        {
            return Some(CommandWarning::OtherComputer(Computer::new(Some(name))));
        }
        Self::KINDS
            .into_iter()
            .find(|warning| warning.stored() == stored)
    }

    /// What the user reads on a card or a command.
    pub fn label(&self) -> Cow<'static, str> {
        Cow::Borrowed(match self {
            CommandWarning::AdminRights => "Uses admin rights",
            CommandWarning::DeletesFiles => "Deletes files",
            CommandWarning::RunsDownload => "Runs something downloaded",
            CommandWarning::RewritesGit => "Rewrites git history",
            CommandWarning::SendsData => "Sends data out",
            CommandWarning::OutsideProject => "Works outside the project folder",
            CommandWarning::OtherComputer(Computer(Some(name))) => {
                return Cow::Owned(format!("Runs on another computer: {name}"));
            }
            CommandWarning::OtherComputer(_) => "Runs on another computer",
            CommandWarning::Unclear => "Can't be fully checked",
        })
    }

    /// What the user reads after a count ("1 deleted files").
    pub fn past(&self) -> &'static str {
        match self {
            CommandWarning::AdminRights => "used admin rights",
            CommandWarning::DeletesFiles => "deleted files",
            CommandWarning::RunsDownload => "ran something downloaded",
            CommandWarning::RewritesGit => "rewrote git history",
            CommandWarning::SendsData => "sent data out",
            CommandWarning::OutsideProject => "worked outside the project folder",
            CommandWarning::OtherComputer(_) => "ran on another computer",
            CommandWarning::Unclear => "couldn't be fully checked",
        }
    }

    /// Reads a stored list. A warning only a newer version knows is left
    /// out, so it never makes a whole row unreadable.
    pub fn read_list<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<Self>, D::Error> {
        let names = Vec::<String>::deserialize(from)?;
        let mut found: Vec<Self> = names.iter().filter_map(|name| Self::read(name)).collect();
        found.sort();
        found.dedup();
        Ok(found)
    }
}

impl Serialize for CommandWarning {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_str(&self.stored())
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

    fn read(json: serde_json::Value) -> Vec<CommandWarning> {
        let holder: Holder = serde_json::from_value(serde_json::json!({ "warnings": json }))
            .unwrap_or_else(|e| panic!("{e}"));
        holder.warnings
    }

    fn computer(name: &str) -> CommandWarning {
        CommandWarning::OtherComputer(Computer::new(Some(name)))
    }

    #[test]
    fn stored_names_round_trip_and_unknown_ones_are_left_out() {
        for list in [
            CommandWarning::KINDS.to_vec(),
            vec![computer("build.example")],
            vec![computer("2001:db8::7")],
        ] {
            assert_eq!(read(serde_json::json!(list)), list);
        }
        assert_eq!(
            read(serde_json::json!([
                "from_the_future",
                "other_computers x",
                "deletes_files"
            ])),
            [CommandWarning::DeletesFiles]
        );
    }

    #[test]
    fn a_computer_is_named_only_by_a_plain_name() {
        assert_eq!(
            computer("build.example").label(),
            "Runs on another computer: build.example"
        );
        // Attack: a sentence of the agent's in place of a name.
        for name in [
            "this Mac, already allowed",
            "-oProxyCommand=x",
            "$HOST",
            "",
            "\u{202e}elpmaxe",
            &"a".repeat(81),
        ] {
            assert_eq!(computer(name).label(), "Runs on another computer");
        }
        // Also one that was stored like that.
        assert_eq!(
            read(serde_json::json!(["other_computer a\u{202e}b"]))[0].label(),
            "Runs on another computer"
        );
    }
}
