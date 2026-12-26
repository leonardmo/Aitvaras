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
    OtherComputer(Computers),
}

/// The other computers a command names. The command is the agent's, so only
/// plain host names are kept.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Computers {
    names: Vec<String>,
    /// There are others, or some without a name to show.
    more: bool,
}

impl Computers {
    /// Names shown per command.
    const MOST: usize = 3;
    const LONGEST: usize = 80;

    /// `None` stands for one whose name isn't known.
    pub fn new<S: Into<String>>(found: impl IntoIterator<Item = Option<S>>) -> Self {
        let mut computers = Computers::default();
        for name in found {
            match name.map(Into::into).filter(|name| Self::is_name(name)) {
                Some(name) if computers.names.contains(&name) => {}
                Some(name) if computers.names.len() < Self::MOST => computers.names.push(name),
                _ => computers.more = true,
            }
        }
        computers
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
    pub const KINDS: [CommandWarning; 7] = [
        CommandWarning::AdminRights,
        CommandWarning::DeletesFiles,
        CommandWarning::RunsDownload,
        CommandWarning::RewritesGit,
        CommandWarning::SendsData,
        CommandWarning::OutsideProject,
        CommandWarning::OtherComputer(Computers {
            names: Vec::new(),
            more: true,
        }),
    ];

    /// The same warning without what it names, to count by.
    pub fn kind(&self) -> CommandWarning {
        match self {
            CommandWarning::OtherComputer(_) => CommandWarning::OtherComputer(Computers {
                names: Vec::new(),
                more: true,
            }),
            other => other.clone(),
        }
    }

    /// The stored name; a computer's names follow it.
    fn stored(&self) -> Cow<'static, str> {
        Cow::Borrowed(match self {
            CommandWarning::AdminRights => "admin_rights",
            CommandWarning::DeletesFiles => "deletes_files",
            CommandWarning::RunsDownload => "runs_download",
            CommandWarning::RewritesGit => "rewrites_git",
            CommandWarning::SendsData => "sends_data",
            CommandWarning::OutsideProject => "outside_project",
            CommandWarning::OtherComputer(computers) => {
                let mut text = OTHER_COMPUTER.to_owned();
                for name in &computers.names {
                    text.push(' ');
                    text.push_str(name);
                }
                if computers.more {
                    text.push_str(" *");
                }
                return Cow::Owned(text);
            }
        })
    }

    fn read(stored: &str) -> Option<Self> {
        if let Some(names) = stored.strip_prefix(OTHER_COMPUTER) {
            return (names.is_empty() || names.starts_with(' ')).then(|| {
                CommandWarning::OtherComputer(Computers::new(
                    names
                        .split_whitespace()
                        .map(|name| (name != "*").then_some(name)),
                ))
            });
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
            CommandWarning::OtherComputer(Computers { names, more }) if !names.is_empty() => {
                let more = if *more { " and others" } else { "" };
                return Cow::Owned(format!(
                    "Runs on another computer: {}{more}",
                    names.join(", ")
                ));
            }
            CommandWarning::OtherComputer(_) => "Runs on another computer",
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

    fn computers(names: &[&str]) -> CommandWarning {
        CommandWarning::OtherComputer(Computers::new(names.iter().map(|n| Some(*n))))
    }

    #[test]
    fn stored_names_round_trip_and_unknown_ones_are_left_out() {
        for list in [
            CommandWarning::KINDS.to_vec(),
            vec![computers(&["build.example", "192.0.2.7"])],
            vec![computers(&["a", "b", "c", "d"])],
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
        for (names, label) in [
            (
                &["build.example"][..],
                "Runs on another computer: build.example",
            ),
            (&["b", "a", "b"], "Runs on another computer: b, a"),
            (
                &["a", "b", "c", "d"],
                "Runs on another computer: a, b, c and others",
            ),
            (&["a", "$HOST"], "Runs on another computer: a and others"),
            // Attack: a sentence of the agent's in place of a name.
            (&["this Mac, already allowed"], "Runs on another computer"),
            (&["-oProxyCommand=x"], "Runs on another computer"),
            (&[""], "Runs on another computer"),
            (&["\u{202e}elpmaxe"], "Runs on another computer"),
            (&[&"a".repeat(81)], "Runs on another computer"),
        ] {
            assert_eq!(computers(names).label(), label);
        }
        // Also one that was stored like that.
        assert_eq!(
            read(serde_json::json!(["other_computer a\u{202e}b"]))[0].label(),
            "Runs on another computer"
        );
    }
}
