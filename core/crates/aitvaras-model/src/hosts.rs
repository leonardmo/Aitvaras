//! The hosts every command of a project may reach (D31): grants whose tool
//! names them.

use crate::{Grant, ProjectId, Risk, ToolDefinition};

/// What such a grant's tool starts with; the hosts follow, with commas.
pub const HOST_GRANT: &str = "network.host.";

/// The hosts a grant of this tool names, as written; none for another
/// tool's.
pub fn granted_hosts(tool: &str) -> impl Iterator<Item = &str> {
    tool.strip_prefix(HOST_GRANT)
        .into_iter()
        .flat_map(|hosts| hosts.split(','))
}

/// The entry the user approves on a proposal, for one host. It opens the
/// host for the project's commands and nothing else: its definition is no
/// tool's, so it never answers for a call of `run_with_hosts`.
pub fn host_grant(project: ProjectId, host: &str) -> Grant {
    let definition = ToolDefinition {
        name: format!("{HOST_GRANT}{host}"),
        title: "Open a host for a project's commands".into(),
        description: "From a proposal the user approved".into(),
        risk: Risk::Confirmable,
        input_schema: serde_json::Value::Object(Default::default()),
        annotations: None,
        always_asks: true,
    };
    Grant {
        project,
        definition_hash: definition.hash(),
        tool: definition.name,
    }
}
