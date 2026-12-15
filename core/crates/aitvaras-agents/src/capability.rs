//! Capability tables (D12, #94).
//!
//! Every chat feature has a generic version that works with every agent; a
//! native version is an upgrade. Each adapter declares, per [`Feature`],
//! whether it has the native version. The chat layer and the UI read only
//! this table: no scattered per-agent checks.
//!
//! The rules the tests enforce:
//! - every feature has an entry for every agent (an exhaustive `match`);
//! - an agent may mark a feature [`Support::Unsupported`] only if the
//!   feature has no generic version ([`Generic::None`]); otherwise it must
//!   say [`Support::Generic`], and the generic version is used.

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Feature {
    Attachments,
    NativeResume,
    NativeFork,
    NativeCompaction,
    PlanMode,
    Questions,
    Approvals,
    Usage,
    WakeUps,
    LiveCommandOutput,
    Effort,
    Mcp,
    Interrupt,
    SlashCommands,
    /// `/command`, `@file` and `$skill` anywhere in the text.
    InTextMentions,
    /// Sending a message into a running turn.
    Steering,
    EditOverlap,
    /// Restricting the agent to Aitvaras's MCP tools plus its own web search,
    /// with no shell and no file edits outside its folder (dispatcher, D2).
    ToolLockdown,
}

impl Feature {
    pub const ALL: [Feature; 18] = [
        Feature::Attachments,
        Feature::NativeResume,
        Feature::NativeFork,
        Feature::NativeCompaction,
        Feature::PlanMode,
        Feature::Questions,
        Feature::Approvals,
        Feature::Usage,
        Feature::WakeUps,
        Feature::LiveCommandOutput,
        Feature::Effort,
        Feature::Mcp,
        Feature::Interrupt,
        Feature::SlashCommands,
        Feature::InTextMentions,
        Feature::Steering,
        Feature::EditOverlap,
        Feature::ToolLockdown,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Feature::Attachments => "Attachments",
            Feature::NativeResume => "Resume",
            Feature::NativeFork => "Fork (edit a sent message)",
            Feature::NativeCompaction => "Compaction",
            Feature::PlanMode => "Plan mode",
            Feature::Questions => "Questions",
            Feature::Approvals => "Approvals",
            Feature::Usage => "Usage and context",
            Feature::WakeUps => "Wake-ups",
            Feature::LiveCommandOutput => "Live command output",
            Feature::Effort => "Effort",
            Feature::Mcp => "MCP servers",
            Feature::Interrupt => "Interrupt",
            Feature::SlashCommands => "Slash commands",
            Feature::InTextMentions => "In-text commands and mentions",
            Feature::Steering => "Message into a running turn",
            Feature::EditOverlap => "Concurrent file edits",
            Feature::ToolLockdown => "Tool lockdown",
        }
    }

    /// The generic version of this feature, used whenever an agent has no
    /// native one or its native one fails.
    pub fn generic(self) -> Generic {
        match self {
            Feature::Attachments => Generic::Version(
                "files are saved to the project's attachment folder and referenced by path",
            ),
            Feature::NativeResume => {
                Generic::Version("a fresh session with a catch-up of the messages it hasn't seen")
            }
            Feature::NativeFork => {
                Generic::Version("a fresh session caught up from the kept messages")
            }
            Feature::NativeCompaction => Generic::Version(
                "Aitvaras summarizes the older part and continues in a fresh session",
            ),
            Feature::PlanMode => {
                Generic::Version("a read-only turn that asks for a plan, shown as a plan card")
            }
            Feature::Questions => Generic::Version(
                "questions arrive as assistant text; the user answers with the next message",
            ),
            Feature::Approvals => {
                Generic::Version("the MCP gateway's approval cards in front of Aitvaras tools")
            }
            Feature::Usage => Generic::None("the gauge stays empty"),
            Feature::WakeUps => Generic::Version(
                "Aitvaras's trigger system starts the turn and marks it autonomous",
            ),
            Feature::LiveCommandOutput => {
                Generic::Version("output shown when the command finishes")
            }
            Feature::Effort => Generic::None("the control stays empty"),
            Feature::Mcp => Generic::Version("Aitvaras tools through the MCP gateway"),
            Feature::Interrupt => {
                Generic::Version("stop the CLI process; the next Send resumes the session")
            }
            Feature::SlashCommands => {
                Generic::Version("the command's file is resolved and its instructions sent as text")
            }
            Feature::InTextMentions => {
                Generic::Version("mentions are replaced by the full path of the file or skill")
            }
            Feature::Steering => Generic::Version("queued and sent as the next turn"),
            Feature::EditOverlap => {
                Generic::Version("transcript marker and a reminder on the next turn")
            }
            Feature::ToolLockdown => Generic::Version("the dispatcher runs on the built-in agent"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Generic {
    /// How the generic version works.
    Version(&'static str),
    /// There is no generic version; the reason says what the UI does.
    None(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Support {
    /// Native, with a short note on how.
    Native(&'static str),
    /// The generic version ([`Feature::generic`]) is used.
    Generic,
    /// Not available, and the feature has no generic version.
    Unsupported,
}

/// One agent's capability table.
#[derive(Clone, Copy, Debug)]
pub struct CapabilityTable {
    pub agent: &'static str,
    entries: fn(Feature) -> Support,
}

impl CapabilityTable {
    pub const fn new(agent: &'static str, entries: fn(Feature) -> Support) -> Self {
        Self { agent, entries }
    }

    pub fn support(&self, feature: Feature) -> Support {
        (self.entries)(feature)
    }

    pub fn is_native(&self, feature: Feature) -> bool {
        matches!(self.support(feature), Support::Native(_))
    }

    /// Entries that break the table rules, as readable messages.
    pub fn violations(&self) -> Vec<String> {
        Feature::ALL
            .iter()
            .filter_map(
                |&feature| match (self.support(feature), feature.generic()) {
                    (Support::Unsupported, Generic::Version(_)) => Some(format!(
                        "{}: {:?} has a generic version; mark it Generic, not Unsupported",
                        self.agent, feature
                    )),
                    (Support::Generic, Generic::None(_)) => Some(format!(
                        "{}: {:?} has no generic version; mark it Unsupported",
                        self.agent, feature
                    )),
                    (Support::Native(note), _) if note.trim().is_empty() => Some(format!(
                        "{}: {:?} is native but doesn't say how",
                        self.agent, feature
                    )),
                    _ => None,
                },
            )
            .collect()
    }
}

/// The Markdown table in `docs/features/agent-capabilities.md`, generated
/// from the tables so the docs can't drift.
pub fn render_markdown(tables: &[CapabilityTable]) -> String {
    let mut out = String::from("| Feature |");
    for table in tables {
        out.push_str(&format!(" {} |", table.agent));
    }
    out.push_str(" Generic version |\n|---|");
    for _ in tables {
        out.push_str("---|");
    }
    out.push_str("---|\n");
    for feature in Feature::ALL {
        out.push_str(&format!("| {} |", feature.label()));
        for table in tables {
            let cell = match table.support(feature) {
                Support::Native(note) => format!("native: {note}"),
                Support::Generic => "generic".to_owned(),
                Support::Unsupported => "—".to_owned(),
            };
            out.push_str(&format!(" {cell} |"));
        }
        let generic = match feature.generic() {
            Generic::Version(how) => how,
            Generic::None(what) => what,
        };
        out.push_str(&format!(" {generic} |\n"));
    }
    out
}
