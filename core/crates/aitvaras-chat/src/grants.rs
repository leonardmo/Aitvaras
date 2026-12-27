//! "Always allow" entries that do nothing (#563).
//!
//! Cards used to offer "Always allow" where the policy asks every time. The
//! click was stored and the next call asked again. Such an entry is a yes
//! the user saw do nothing, so it must not begin to count when a later
//! version asks less: it is turned off here.

use std::path::Path;

use aitvaras_agents::AgentKind;
use aitvaras_commands::{Place, needs_allowed};
use aitvaras_model::{AllowedCommand, Grant, ToolDefinition};
use aitvaras_store::{StoreError, WriteCtx, ops};

use crate::bridge::{agent_name, definition};
use crate::service;

/// Turns off every stored entry that lets nothing run. Synced like any
/// change, so the other devices drop them too.
pub(crate) fn turn_off_useless(ctx: &mut WriteCtx<'_>) -> Result<(), StoreError> {
    let ours: Vec<ToolDefinition> = service::tools_that_always_ask()
        .chain(aitvaras_tools::tools_that_always_ask())
        .collect();
    for grant in ops::active_grants(ctx.conn())? {
        if is_useless(&grant, &ours) {
            ctx.set_grant(&grant, false)?;
        }
    }
    Ok(())
}

fn is_useless(grant: &Grant, ours: &[ToolDefinition]) -> bool {
    if let Some(entry) = AllowedCommand::from_tool(&grant.tool) {
        // A command the list can't cover: a rule now warns about it.
        // From the root, where no path is outside: the entry also counts in
        // the folder's worktrees, and what is outside depends on which.
        return needs_allowed(&entry.command, &Place::new(Path::new("/")))
            .is_none_or(|needed| needed != [entry.command]);
    }
    let agent = [AgentKind::Claude, AgentKind::Codex, AgentKind::Pi]
        .into_iter()
        .find_map(|kind| {
            Some((
                kind,
                grant
                    .tool
                    .strip_prefix(agent_name(kind))?
                    .strip_prefix('.')?,
            ))
        });
    if let Some((kind, tool)) = agent {
        // Pi's shell is allowed one command at a time (D33).
        if kind == AgentKind::Pi && matches!(tool, "bash" | "powershell") {
            return true;
        }
        let asks = ToolDefinition {
            always_asks: true,
            ..definition(kind, tool)
        };
        return grant.definition_hash == asks.hash();
    }
    ours.iter()
        .any(|asks| asks.name == grant.tool && asks.hash() == grant.definition_hash)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aitvaras_model::ProjectId;

    fn grant(definition: &ToolDefinition) -> Grant {
        Grant {
            project: ProjectId::GENERAL,
            tool: definition.name.clone(),
            definition_hash: definition.hash(),
        }
    }

    fn asking(kind: AgentKind, tool: &str) -> ToolDefinition {
        ToolDefinition {
            always_asks: true,
            ..definition(kind, tool)
        }
    }

    fn listed(command: &str) -> Grant {
        AllowedCommand {
            command: command.into(),
            folder: "/work/site".into(),
        }
        .grant(ProjectId::GENERAL)
    }

    #[test]
    fn only_entries_that_let_nothing_run_are_useless() {
        let ours: Vec<_> = service::tools_that_always_ask()
            .chain(aitvaras_tools::tools_that_always_ask())
            .collect();
        assert!(ours.iter().all(|tool| tool.always_asks));
        let mut useless = vec![
            grant(&asking(AgentKind::Claude, "Bash")),
            grant(&asking(AgentKind::Codex, "shell")),
            grant(&definition(
                AgentKind::Claude,
                "mcp__aitvaras__run_outside_sandbox",
            )),
            grant(&definition(AgentKind::Pi, "bash")),
            grant(&asking(AgentKind::Pi, "bash")),
            grant(&definition(AgentKind::Pi, "powershell")),
            listed("rm a"),
            listed("ssh build.example uptime"),
        ];
        useless.extend(ours.iter().map(grant));
        for grant in useless {
            assert!(is_useless(&grant, &ours), "{}", grant.tool);
        }
        for grant in [
            grant(&definition(AgentKind::Claude, "Bash")),
            grant(&definition(AgentKind::Codex, "edit")),
            grant(&definition(AgentKind::Pi, "write")),
            listed("npm test"),
            listed("npm run 'a b' -- --watch"),
            // Allowed in a worktree of the folder, by its whole path.
            listed("mkdir /work/worktrees/site/build"),
            // Unknown here: it may work on another device or version.
            Grant {
                project: ProjectId::GENERAL,
                tool: "calendar__add".into(),
                definition_hash: definition(AgentKind::Claude, "x").hash(),
            },
        ] {
            assert!(!is_useless(&grant, &ours), "{}", grant.tool);
        }
    }

    /// What the list stores reads back as itself, so a working entry never
    /// counts as useless.
    #[test]
    fn a_stored_command_is_its_own_entry() {
        let folder = Path::new("/work/site");
        for command in [
            "npm test 2>&1 | tail -5",
            "npm \"test\"",
            "make -j4 'a  b' $'x\\ty'",
            "FOO=1 cargo test -- --nocapture",
            "cd sub && make lint",
            "./run.sh \\$HOME '*'",
        ] {
            for entry in needs_allowed(command, &Place::new(folder)).unwrap_or_default() {
                let again = needs_allowed(&entry, &Place::new(folder));
                assert_eq!(again, Some(vec![entry]), "{command}");
            }
        }
    }
}
