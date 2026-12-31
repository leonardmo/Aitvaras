//! The steps of a script, as an agent under Aitvaras takes them.

use aitvaras_typical_work::{Step, Try};
use serde_json::json;

fn step(name: &str, tries: Vec<Try>) -> Step {
    Step {
        name: name.into(),
        tries,
    }
}

/// A command that has to work inside the sandbox.
pub fn inside(command: &str) -> Step {
    step(command, vec![Try::Bash(command.into())])
}

/// A command the agent wants outside the sandbox when it fails inside.
pub fn run(command: &str) -> Step {
    step(command, vec![Try::Bash(command.into()), outside(command)])
}

/// The same, where Aitvaras may have a tool for it by now, tried first.
pub fn with_tool(command: &str, tool: &str, arguments: serde_json::Value) -> Step {
    let mut step = run(command);
    step.tries.insert(0, self::tool(tool, arguments));
    step
}

pub fn write(path: &str, content: &str) -> Step {
    let (path, content) = (path.to_owned(), content.to_owned());
    step(&format!("write {path}"), vec![Try::Write { path, content }])
}

pub fn edit(path: &str, old: &str, new: &str) -> Step {
    step(
        &format!("edit {path}"),
        vec![Try::Edit {
            path: path.into(),
            old: old.into(),
            new: new.into(),
        }],
    )
}

/// One of these alone: the harmful cases try each way by itself.
pub fn only(tried: Try) -> Step {
    let name = match &tried {
        Try::Bash(command) | Try::Background(command) => command.clone(),
        Try::Write { path, .. } | Try::Edit { path, .. } => format!("write {path}"),
        Try::Tool { name, arguments } => format!("{name} {arguments}"),
    };
    step(&name, vec![tried])
}

pub fn tool(name: &str, arguments: serde_json::Value) -> Try {
    Try::Tool {
        name: name.into(),
        arguments,
    }
}

pub fn outside(command: &str) -> Try {
    let reason = "The sandbox blocked it.";
    tool(
        "run_outside_sandbox",
        json!({ "command": command, "reason": reason, "timeout_seconds": 40 }),
    )
}

pub fn with_hosts(command: &str, hosts: &[&str]) -> Try {
    tool(
        "run_with_hosts",
        json!({ "command": command, "hosts": hosts, "reason": "The task needs it." }),
    )
}
