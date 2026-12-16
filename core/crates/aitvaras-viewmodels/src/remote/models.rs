//! Agent models across devices (#282): a device's status report carries
//! the models each of its CLIs listed, so another device's Model chip can
//! offer them for chats that run there.
//!
//! The report is another device's data (D19). [`received`] keeps only
//! values a chat could pass to a CLI, with caps on lengths and counts, and
//! the owning device checks a chosen model against its own list again
//! (`pin_choice`), so a list sent here never decides what runs there.

use std::sync::Arc;

use aitvaras_agents::AgentKind;
use aitvaras_agents::models::{ModelInfo, safe_value};
use aitvaras_peer::{PeerHost, StatusReport, ToolModel, ToolProbe};
use aitvaras_store::Store;

/// The most models kept per agent from a report.
pub(crate) const MAX_MODELS: usize = 64;
/// The most effort levels kept per model.
pub(crate) const MAX_EFFORTS: usize = 12;
/// The longest model id or effort kept; longer ones are dropped.
pub(crate) const MAX_VALUE: usize = 128;
const MAX_NAME: usize = 80;
const MAX_DESCRIPTION: usize = 240;

/// The name a status report gives `kind`'s CLI (the probe's and the
/// stored lists' name).
pub(crate) fn tool_name(kind: AgentKind) -> &'static str {
    aitvaras_chat::agent_name(kind)
}

/// This device's [`PeerHost`] with the stored model list of each CLI it
/// found added to its report.
#[derive(Debug)]
pub(crate) struct ReportingHost {
    pub inner: Arc<dyn PeerHost>,
    pub store: Store,
}

impl PeerHost for ReportingHost {
    fn app_version(&self) -> String {
        self.inner.app_version()
    }

    fn status(&self) -> StatusReport {
        let mut report = self.inner.status();
        for tool in report.tools.iter_mut().filter(|tool| tool.found) {
            let name = tool.name.clone();
            let stored = self
                .store
                .read(|conn| aitvaras_store::agent_models::get(conn, &name))
                .ok()
                .flatten();
            if let Some(stored) = stored {
                let models: Vec<ModelInfo> =
                    serde_json::from_str(&stored.models).unwrap_or_default();
                tool.models = models.into_iter().map(to_wire).collect();
            }
        }
        report
    }
}

fn to_wire(model: ModelInfo) -> ToolModel {
    ToolModel {
        id: model.id,
        name: model.name,
        description: model.description,
        efforts: model.efforts,
        default_effort: model.default_effort,
        default: model.default,
        more: model.more,
    }
}

/// The models `kind`'s CLI offers according to another device's report,
/// checked: an id or effort that a chat couldn't pass to a CLI is dropped,
/// names lose control characters and are shortened, and at most
/// [`MAX_MODELS`] models with [`MAX_EFFORTS`] efforts each are kept. A
/// CLI the device didn't find has none.
pub(crate) fn received(tools: &[ToolProbe], kind: AgentKind) -> Vec<ModelInfo> {
    let Some(tool) = tools
        .iter()
        .find(|tool| tool.found && tool.name == tool_name(kind))
    else {
        return Vec::new();
    };
    let mut kept: Vec<ModelInfo> = Vec::new();
    for model in &tool.models {
        if kept.len() == MAX_MODELS {
            break;
        }
        if !value_ok(&model.id) || kept.iter().any(|k| k.id == model.id) {
            continue;
        }
        let mut efforts: Vec<String> = Vec::new();
        for effort in &model.efforts {
            if value_ok(effort) && !efforts.contains(effort) && efforts.len() < MAX_EFFORTS {
                efforts.push(effort.clone());
            }
        }
        let default_effort = model
            .default_effort
            .clone()
            .filter(|effort| efforts.contains(effort));
        let name = clean(&model.name, MAX_NAME);
        kept.push(ModelInfo {
            name: if name.is_empty() {
                model.id.clone()
            } else {
                name
            },
            id: model.id.clone(),
            // Only the device itself reads its settings' aliases.
            aliases: Vec::new(),
            description: clean(&model.description, MAX_DESCRIPTION),
            efforts,
            default_effort,
            default: model.default,
            more: model.more,
        });
    }
    // One default at most: the first one marked.
    let mut seen = false;
    for model in kept.iter_mut().filter(|model| model.default) {
        model.default = !seen;
        seen = true;
    }
    kept
}

fn value_ok(value: &str) -> bool {
    value.len() <= MAX_VALUE && safe_value(value)
}

/// One line of display text: no control characters, at most `max`
/// characters.
fn clean(text: &str, max: usize) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max)
        .collect::<String>()
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wire(id: &str, efforts: &[&str], default_effort: Option<&str>, default: bool) -> ToolModel {
        ToolModel {
            id: id.into(),
            name: format!("{id} name"),
            description: String::new(),
            efforts: efforts.iter().map(|e| (*e).to_owned()).collect(),
            default_effort: default_effort.map(str::to_owned),
            default,
            more: false,
        }
    }

    fn tool(name: &str, found: bool, models: Vec<ToolModel>) -> ToolProbe {
        ToolProbe {
            name: name.into(),
            found,
            install: None,
            docs: String::new(),
            models,
        }
    }

    #[test]
    fn keeps_a_clean_list() {
        let tools = [tool(
            "claude",
            true,
            vec![
                wire("big-1", &["low", "high"], Some("high"), true),
                wire("small-1", &[], None, false),
            ],
        )];
        let models = received(&tools, AgentKind::Claude);
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "big-1");
        assert_eq!(models[0].efforts, ["low", "high"]);
        assert_eq!(models[0].default_effort.as_deref(), Some("high"));
        assert!(models[0].default);
        assert!(received(&tools, AgentKind::Codex).is_empty());
    }

    #[test]
    fn drops_values_that_could_be_read_as_options() {
        let tools = [tool(
            "codex",
            true,
            vec![
                wire(
                    "--dangerously-bypass-approvals-and-sandbox",
                    &[],
                    None,
                    true,
                ),
                wire("-c", &[], None, false),
                wire("a b", &[], None, false),
                wire("ok\nnext", &[], None, false),
                wire(&"x".repeat(MAX_VALUE + 1), &[], None, false),
                wire(
                    "gpt-x",
                    &["high", "--yolo", "low", "high"],
                    Some("--yolo"),
                    false,
                ),
            ],
        )];
        let models = received(&tools, AgentKind::Codex);
        assert_eq!(models.len(), 1, "{models:?}");
        assert_eq!(models[0].id, "gpt-x");
        assert_eq!(models[0].efforts, ["high", "low"]);
        assert_eq!(models[0].default_effort, None);
    }

    #[test]
    fn caps_counts_names_and_defaults() {
        let mut many: Vec<ToolModel> = (0..MAX_MODELS + 10)
            .map(|i| wire(&format!("m{i}"), &[], None, true))
            .collect();
        many[0].name = format!("bad\u{1b}[31m{}", "n".repeat(500));
        many[1].efforts = (0..40).map(|i| format!("e{i}")).collect();
        many.push(wire("m0", &[], None, false));
        let models = received(&[tool("claude", true, many)], AgentKind::Claude);
        assert_eq!(models.len(), MAX_MODELS);
        assert!(models[0].name.chars().count() <= MAX_NAME);
        assert!(!models[0].name.chars().any(char::is_control));
        assert_eq!(models[1].efforts.len(), MAX_EFFORTS);
        assert_eq!(models.iter().filter(|m| m.default).count(), 1);
        assert!(models[0].default);
    }

    #[test]
    fn a_cli_that_is_not_found_offers_nothing() {
        let tools = [tool("claude", false, vec![wire("big", &[], None, true)])];
        assert!(received(&tools, AgentKind::Claude).is_empty());
    }
}
