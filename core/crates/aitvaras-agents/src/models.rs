//! The models and effort levels a CLI offers (#282), as the CLI itself
//! reports them: Claude Code in its `initialize` answer, Codex through
//! `model/list`. Aitvaras keeps no list of its own.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One model a CLI offers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelInfo {
    /// What a chat stores and passes to `--model` / `model`: always a
    /// concrete model, never an alias such as `default` or `opus`, so a
    /// chat keeps its model when the CLI's aliases move.
    pub id: String,
    /// Other names the CLI takes for it, such as `opus`. Only for reading a
    /// setting the user typed; a chat stores the `id`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    pub name: String,
    pub description: String,
    /// The effort levels this model accepts, lowest first; empty when it
    /// has none.
    pub efforts: Vec<String>,
    /// The CLI's own default effort for this model, if it says.
    pub default_effort: Option<String>,
    /// The CLI's default model.
    pub default: bool,
    /// Listed by the CLI under "more" (older or less common models).
    pub more: bool,
}

/// The kind of a CLI's default model, where the CLI names no kinds itself.
pub const DEFAULT_KIND: &str = "default";

impl ModelInfo {
    /// `name` is this model's id, one of its aliases or its kind.
    pub fn is(&self, name: &str) -> bool {
        self.id == name
            || self.aliases.iter().any(|alias| alias == name)
            || self.kind() == Some(name)
    }

    /// The name under which the CLI offers the newest model of a kind, when
    /// this is that model now (#637): its first alias (`opus`), or
    /// [`DEFAULT_KIND`] for the default model of a CLI without aliases. A
    /// choice that follows the kind moves on when the CLI names a newer
    /// model so; a model without a kind is one version.
    pub fn kind(&self) -> Option<&str> {
        match self.aliases.first() {
            Some(alias) => Some(alias),
            None => self.default.then_some(DEFAULT_KIND),
        }
    }
}

/// The model `kind` names in `models` now.
pub fn newest<'a>(models: &'a [ModelInfo], kind: &str) -> Option<&'a ModelInfo> {
    models.iter().find(|model| model.kind() == Some(kind))
}

/// The numbers of a CLI's version ("2.1.211 (Claude Code)", "codex-cli
/// 0.180.0"), for telling which of two is newer. `None`: no version in it.
pub fn version_numbers(text: &str) -> Option<Vec<u64>> {
    let start = text
        .split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .find(|part| part.contains('.') && part.starts_with(|c: char| c.is_ascii_digit()))?;
    let numbers: Option<Vec<u64>> = start
        .split('.')
        .filter(|part| !part.is_empty())
        .map(|part| part.parse().ok())
        .collect();
    numbers.filter(|numbers| numbers.len() >= 2 && numbers.len() <= 6)
}

/// A value a chat may pass to a CLI: plain text that can't be read as an
/// option.
pub fn safe_value(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('-')
        && value.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '/' | '[' | ']')
        })
}

/// Claude Code's `initialize` answer: `models[]` with `value`,
/// `resolvedModel`, `displayName`, `supportedEffortLevels`. The entry whose
/// `value` is `default` only says which model is the default; aliases are
/// pinned to the model they resolve to.
pub fn from_claude(response: &Value) -> Vec<ModelInfo> {
    let entries = response["models"].as_array().cloned().unwrap_or_default();
    let default_model = entries
        .iter()
        .find(|entry| entry["value"].as_str() == Some("default"))
        .and_then(|entry| entry["resolvedModel"].as_str())
        .map(str::to_owned);
    let mut models: Vec<ModelInfo> = Vec::new();
    for entry in &entries {
        if entry["value"].as_str() == Some("default") {
            continue;
        }
        let Some(id) = entry["resolvedModel"]
            .as_str()
            .or_else(|| entry["value"].as_str())
            .filter(|id| safe_value(id))
        else {
            continue;
        };
        let alias = entry["value"]
            .as_str()
            .filter(|value| *value != id && safe_value(value))
            .map(str::to_owned);
        if let Some(model) = models.iter_mut().find(|model| model.id == id) {
            model.aliases.extend(alias);
            continue;
        }
        let efforts = strings(&entry["supportedEffortLevels"]);
        models.push(ModelInfo {
            id: id.to_owned(),
            aliases: alias.into_iter().collect(),
            name: entry["displayName"].as_str().unwrap_or(id).to_owned(),
            description: entry["description"].as_str().unwrap_or_default().to_owned(),
            efforts,
            default_effort: None,
            default: default_model.as_deref() == Some(id),
            more: entry["overflow"].as_bool().unwrap_or(false),
        });
    }
    // A default that resolves to a model not listed on its own.
    if let Some(id) = default_model
        && !models.iter().any(|model| model.id == id)
        && let Some(entry) = entries
            .iter()
            .find(|entry| entry["value"].as_str() == Some("default"))
        && safe_value(&id)
    {
        models.insert(
            0,
            ModelInfo {
                name: id.clone(),
                id,
                aliases: Vec::new(),
                description: entry["description"].as_str().unwrap_or_default().to_owned(),
                efforts: strings(&entry["supportedEffortLevels"]),
                default_effort: None,
                default: true,
                more: false,
            },
        );
    }
    models
}

/// One page of Codex's `model/list`: `data[]` with `model`, `displayName`,
/// `supportedReasoningEfforts[].reasoningEffort`, `defaultReasoningEffort`,
/// `isDefault` and `hidden`.
pub fn from_codex_page(result: &Value) -> Vec<ModelInfo> {
    result["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| !entry["hidden"].as_bool().unwrap_or(false))
        .filter_map(|entry| {
            let id = entry["model"]
                .as_str()
                .or_else(|| entry["id"].as_str())
                .filter(|id| safe_value(id))?;
            let efforts = entry["supportedReasoningEfforts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|effort| effort["reasoningEffort"].as_str())
                .filter(|effort| safe_value(effort))
                .map(str::to_owned)
                .collect();
            Some(ModelInfo {
                id: id.to_owned(),
                aliases: Vec::new(),
                name: entry["displayName"].as_str().unwrap_or(id).to_owned(),
                description: entry["description"].as_str().unwrap_or_default().to_owned(),
                efforts,
                default_effort: entry["defaultReasoningEffort"]
                    .as_str()
                    .filter(|effort| safe_value(effort))
                    .map(str::to_owned),
                default: entry["isDefault"].as_bool().unwrap_or(false),
                more: false,
            })
        })
        .collect()
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|text| safe_value(text))
        .map(str::to_owned)
        .collect()
}

/// The effort a chat runs with on `model`: the chosen one where the model
/// accepts it, else the model's default (#282: effort follows the model).
/// `None`: the model has no effort levels, or the CLI picks.
pub fn effort_for(model: &ModelInfo, chosen: Option<&str>) -> Option<String> {
    if model.efforts.is_empty() {
        return None;
    }
    match chosen {
        Some(effort) if model.efforts.iter().any(|e| e == effort) => Some(effort.to_owned()),
        _ => model.default_effort.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn claude_pins_aliases_and_marks_the_default() {
        let response = json!({ "models": [
            { "value": "default", "displayName": "Default (recommended)", "resolvedModel": "claude-opus-5-5",
              "supportedEffortLevels": ["low", "high"] },
            { "value": "opus", "displayName": "Opus 5.5", "resolvedModel": "claude-opus-5-5",
              "supportedEffortLevels": ["low", "high"] },
            { "value": "haiku", "displayName": "Haiku 5.5", "resolvedModel": "claude-haiku-5-5",
              "supportedEffortLevels": ["low"] },
            { "value": "claude-haiku-4-5", "displayName": "Haiku 4.5", "overflow": true,
              "resolvedModel": "claude-haiku-4-5" },
            { "value": "--evil", "displayName": "Bad" }
        ]});
        let models = from_claude(&response);
        let ids: Vec<_> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            ids,
            ["claude-opus-5-5", "claude-haiku-5-5", "claude-haiku-4-5"]
        );
        assert!(models[0].default);
        assert!(!models[1].default);
        assert!(models[2].more);
        assert!(models[2].efforts.is_empty());
        assert!(models[0].is("opus") && models[1].is("haiku"));
        assert!(!models[0].is("default") && !models[0].is("haiku"));
        assert_eq!(models[0].kind(), Some("opus"));
        assert_eq!(models[2].kind(), None, "one version");
        assert_eq!(
            newest(&models, "haiku").map(|m| m.id.as_str()),
            Some("claude-haiku-5-5")
        );
        assert!(newest(&models, "default").is_none());
    }

    #[test]
    fn a_cli_without_aliases_has_its_default_as_the_only_kind() {
        let page = json!({ "data": [
            { "model": "gpt-a", "isDefault": true },
            { "model": "gpt-b" }
        ]});
        let models = from_codex_page(&page);
        assert_eq!(models[0].kind(), Some(DEFAULT_KIND));
        assert!(models[0].is(DEFAULT_KIND));
        assert_eq!(models[1].kind(), None);
        assert_eq!(
            newest(&models, DEFAULT_KIND).map(|m| m.id.as_str()),
            Some("gpt-a")
        );
    }

    #[test]
    fn versions_compare_by_their_numbers() {
        assert_eq!(
            version_numbers("2.1.211 (Claude Code)"),
            Some(vec![2, 1, 211])
        );
        assert_eq!(version_numbers("codex-cli 0.180.0"), Some(vec![0, 180, 0]));
        assert!(version_numbers("2.1.89") < version_numbers("2.1.211"));
        for none in [
            "",
            "unknown",
            "v2",
            "1.x.3",
            "1.2.3.4.5.6.7",
            "99999999999999999999999.1",
        ] {
            assert_eq!(version_numbers(none), None, "{none:?}");
        }
    }

    #[test]
    fn claude_without_models_reports_none() {
        assert!(from_claude(&json!({ "commands": [] })).is_empty());
        assert!(from_claude(&json!({ "models": "garbage" })).is_empty());
    }

    #[test]
    fn claude_default_not_listed_on_its_own_is_kept() {
        let models = from_claude(&json!({ "models": [
            { "value": "default", "resolvedModel": "claude-x-1", "supportedEffortLevels": [] }
        ]}));
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "claude-x-1");
        assert!(models[0].default);
    }

    #[test]
    fn codex_skips_hidden_and_unsafe_values() {
        let page = json!({ "data": [
            { "model": "gpt-a", "displayName": "A", "isDefault": true, "defaultReasoningEffort": "low",
              "supportedReasoningEfforts": [{ "reasoningEffort": "low" }, { "reasoningEffort": "-x" }] },
            { "model": "gpt-hidden", "hidden": true },
            { "model": "-gpt" }
        ], "nextCursor": null });
        let models = from_codex_page(&page);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].efforts, ["low"]);
        assert_eq!(models[0].default_effort.as_deref(), Some("low"));
        assert!(models[0].default);
    }

    #[test]
    fn effort_falls_back_to_the_models_default() {
        let model = ModelInfo {
            id: "m".into(),
            aliases: Vec::new(),
            name: "M".into(),
            description: String::new(),
            efforts: vec!["low".into(), "high".into()],
            default_effort: Some("low".into()),
            default: true,
            more: false,
        };
        assert_eq!(effort_for(&model, Some("high")).as_deref(), Some("high"));
        assert_eq!(effort_for(&model, Some("max")).as_deref(), Some("low"));
        assert_eq!(effort_for(&model, None).as_deref(), Some("low"));
        let none = ModelInfo {
            efforts: vec![],
            ..model
        };
        assert_eq!(effort_for(&none, Some("high")), None);
    }

    #[test]
    fn safe_values() {
        assert!(safe_value("claude-opus-5-5"));
        assert!(safe_value("claude-sonnet-5[1m]"));
        assert!(!safe_value("-x"));
        assert!(!safe_value(""));
        assert!(!safe_value("a b"));
        assert!(!safe_value("a;b"));
    }
}
