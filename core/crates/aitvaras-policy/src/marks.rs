//! Per-tool marks for MCP tools (#123): read, change or critical, which are
//! the risk levels `read`, `reversibleWrite` and `confirmable`. The mode
//! decides what each mark means for one call ([`crate::decide`]).

use aitvaras_model::{DefinitionHash, Risk, ToolDefinition};
use serde_json::Value;

/// The mark a user set for one tool, and the definition it was set for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredMark {
    pub risk: Risk,
    pub definition_hash: DefinitionHash,
}

/// The starting mark from a server's annotations. Only an explicit `true`
/// counts: `readOnlyHint` makes it a read, `destructiveHint` makes it
/// critical, anything else is a change. This is looser than the MCP spec,
/// which treats a missing `destructiveHint` as destructive; with the spec's
/// default nearly every tool would be critical and Auto would ask all the
/// time. The user can change every mark.
pub fn starting_mark(annotations: Option<&Value>) -> Risk {
    let hint = |name: &str| annotations.and_then(|a| a.get(name)) == Some(&Value::Bool(true));
    if hint("readOnlyHint") {
        Risk::Read
    } else if hint("destructiveHint") {
        Risk::Confirmable
    } else {
        Risk::ReversibleWrite
    }
}

/// The mark that applies to `definition` now.
///
/// - The user's mark, when it was set for this exact definition.
/// - Otherwise the starting mark. When the server changed a tool the user
///   had marked, a starting mark of "read" becomes "change" until the user
///   confirms it again: annotations are the server's data (D19), and a
///   changed tool mustn't quietly start running unasked.
pub fn effective_mark(definition: &ToolDefinition, stored: Option<&StoredMark>) -> Risk {
    let starting = starting_mark(definition.annotations.as_ref());
    match stored {
        Some(mark) if mark.definition_hash == definition.hash() => mark.risk,
        Some(_) if starting == Risk::Read => Risk::ReversibleWrite,
        _ => starting,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tool(annotations: Value) -> ToolDefinition {
        ToolDefinition {
            name: "tracker__search".into(),
            title: "Search".into(),
            description: "Searches issues.".into(),
            risk: Risk::ReversibleWrite,
            input_schema: json!({ "type": "object" }),
            annotations: Some(annotations),
            always_asks: false,
        }
    }

    #[test]
    fn starting_marks_from_annotations() {
        assert_eq!(starting_mark(None), Risk::ReversibleWrite);
        assert_eq!(
            starting_mark(Some(&json!({ "readOnlyHint": true }))),
            Risk::Read
        );
        assert_eq!(
            starting_mark(Some(&json!({ "destructiveHint": true }))),
            Risk::Confirmable
        );
        // Read wins: a read-only tool can't destroy anything.
        assert_eq!(
            starting_mark(Some(
                &json!({ "readOnlyHint": true, "destructiveHint": true })
            )),
            Risk::Read
        );
        // Only an explicit `true` counts, not a missing hint or a string.
        assert_eq!(
            starting_mark(Some(&json!({ "readOnlyHint": "true" }))),
            Risk::ReversibleWrite
        );
        assert_eq!(starting_mark(Some(&json!({}))), Risk::ReversibleWrite);
    }

    #[test]
    fn the_users_mark_applies_to_its_definition_only() {
        let read_only = tool(json!({ "readOnlyHint": true }));
        assert_eq!(effective_mark(&read_only, None), Risk::Read);
        let mark = StoredMark {
            risk: Risk::Confirmable,
            definition_hash: read_only.hash(),
        };
        assert_eq!(effective_mark(&read_only, Some(&mark)), Risk::Confirmable);

        // The server changed the tool: the user's mark no longer applies,
        // and "read" from the annotations isn't trusted until confirmed.
        let mut changed = read_only.clone();
        changed.description.push_str(" And closes them.");
        assert_eq!(effective_mark(&changed, Some(&mark)), Risk::ReversibleWrite);
        let destructive = tool(json!({ "destructiveHint": true }));
        assert_eq!(effective_mark(&destructive, Some(&mark)), Risk::Confirmable);
    }
}
