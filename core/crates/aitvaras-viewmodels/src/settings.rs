//! Settings (#232): the registry's settings with their values, for every
//! app, search over them, and the `settings.set` tool every change goes
//! through, so it passes this device's policy and is in the activity log
//! (D14, D16). The pages that list things (MCP servers, permissions,
//! devices) have their own screens.

use std::sync::Arc;

use aitvaras_model::settings::{
    self, Page, PageGroup, SearchHit, SettingClass, SettingDef, SettingKind, ValueType,
};
use aitvaras_model::{ProjectId, Risk, Tool, ToolDefinition, ToolError, ToolOutput};
use aitvaras_store::settings::{SettingState, states};
use aitvaras_store::{Change, Store, StoreError, ops};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::diff::{Edit, keyed_diff};
use crate::subscription::Screen;

/// The tool every setting change passes (D14).
pub const SET_SETTING_TOOL: &str = "settings.set";

/// Where a setting lives, as the Settings sidebar names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum SettingsPage {
    Chats,
    Dictation,
    McpServers,
    Permissions,
    Device,
    Appearance,
    AddDevice,
    Project,
    Memory,
}

impl From<Page> for SettingsPage {
    fn from(page: Page) -> Self {
        match page {
            Page::Chats => SettingsPage::Chats,
            Page::Dictation => SettingsPage::Dictation,
            Page::McpServers => SettingsPage::McpServers,
            Page::Permissions => SettingsPage::Permissions,
            Page::Device => SettingsPage::Device,
            Page::Appearance => SettingsPage::Appearance,
            Page::AddDevice => SettingsPage::AddDevice,
            Page::Project => SettingsPage::Project,
            Page::Memory => SettingsPage::Memory,
        }
    }
}

/// The sidebar group a page is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum SettingsGroup {
    AllDevices,
    Devices,
    /// Outside Settings: the project page, the Memory page.
    Elsewhere,
}

impl From<PageGroup> for SettingsGroup {
    fn from(group: PageGroup) -> Self {
        match group {
            PageGroup::AllDevices => SettingsGroup::AllDevices,
            PageGroup::Devices => SettingsGroup::Devices,
            PageGroup::Elsewhere => SettingsGroup::Elsewhere,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum SettingScope {
    AllDevices,
    ThisDevice,
    Project,
}

impl From<SettingKind> for SettingScope {
    fn from(kind: SettingKind) -> Self {
        match kind {
            SettingKind::AllDevices => SettingScope::AllDevices,
            SettingKind::ThisDevice => SettingScope::ThisDevice,
            SettingKind::Project => SettingScope::Project,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum SettingSensitivity {
    Normal,
    Sensitive,
    UserOnly,
}

impl From<SettingClass> for SettingSensitivity {
    fn from(class: SettingClass) -> Self {
        match class {
            SettingClass::Normal => SettingSensitivity::Normal,
            SettingClass::Sensitive => SettingSensitivity::Sensitive,
            SettingClass::UserOnly => SettingSensitivity::UserOnly,
        }
    }
}

/// The control a row shows, with what it offers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum SettingControl {
    Toggle,
    Choice {
        choices: Vec<String>,
    },
    Text {
        max_length: u32,
    },
    ColorPair,
    /// This device's addresses to answer on; [`crate::NetworkView`] lists them.
    Addresses,
    /// A list the user adds words to and removes them from.
    Words {
        most: u32,
        max_length: u32,
    },
    Port,
    Action,
}

impl From<ValueType> for SettingControl {
    fn from(value: ValueType) -> Self {
        match value {
            ValueType::Bool => SettingControl::Toggle,
            ValueType::Choice(choices) => SettingControl::Choice {
                choices: choices.iter().map(|c| (*c).to_owned()).collect(),
            },
            ValueType::Text { max } | ValueType::Command { max } => SettingControl::Text {
                max_length: u32::try_from(max).unwrap_or(u32::MAX),
            },
            ValueType::Addresses => SettingControl::Addresses,
            ValueType::Words { most, max } => SettingControl::Words {
                most: u32::try_from(most).unwrap_or(u32::MAX),
                max_length: u32::try_from(max).unwrap_or(u32::MAX),
            },
            ValueType::Port => SettingControl::Port,
            ValueType::ColorPair => SettingControl::ColorPair,
            ValueType::Action => SettingControl::Action,
        }
    }
}

/// One setting on a page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct SettingRow {
    pub id: String,
    pub name: String,
    pub hint: String,
    pub page: SettingsPage,
    /// The heading of its group on the page.
    pub group: String,
    pub scope: SettingScope,
    pub sensitivity: SettingSensitivity,
    pub control: SettingControl,
    /// The value that applies, as JSON; empty for an action.
    pub value_json: String,
    /// Nothing of the user's applies (a project setting shows "Default").
    pub is_default: bool,
}

impl SettingRow {
    fn new(def: &SettingDef, value: Option<&Value>, is_default: bool) -> Self {
        SettingRow {
            id: def.id.to_owned(),
            name: def.name.to_owned(),
            hint: def.hint.to_owned(),
            page: def.place.page.into(),
            group: def.place.group.to_owned(),
            scope: def.kind.into(),
            sensitivity: def.class.into(),
            control: def.value.into(),
            value_json: value.map(Value::to_string).unwrap_or_default(),
            is_default,
        }
    }

    fn from_state(state: &SettingState) -> Self {
        SettingRow::new(state.def, Some(&state.value), state.is_default)
    }
}

/// What the settings screen shows: this device's and all devices'
/// settings, and with a project, that project's.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SettingsRequest {
    pub project: Option<ProjectId>,
    /// Only the device's own settings: what another device's page shows.
    pub device_only: bool,
}

/// The rows, in registry order, read fresh. A project that doesn't exist
/// (any more) shows no project rows.
pub(crate) fn load(
    store: &Store,
    request: &SettingsRequest,
) -> Result<Vec<SettingRow>, StoreError> {
    let (project, device_only) = (request.project, request.device_only);
    store.read(move |conn| {
        let mut found = states(conn, SettingKind::ThisDevice, None)?;
        if !device_only {
            found.extend(states(conn, SettingKind::AllDevices, None)?);
        }
        if let Some(project) = project
            && ops::get_project(conn, project)?.is_some()
        {
            found.extend(states(conn, SettingKind::Project, Some(project))?);
        }
        // Actions have a place too, so a page shows them where they are.
        let mut rows = Vec::new();
        for def in settings::REGISTRY {
            if device_only && (def.kind != SettingKind::ThisDevice || def.only_here()) {
                continue;
            }
            if !def.has_value() {
                rows.push(SettingRow::new(def, None, true));
            } else if let Some(state) = found.iter().find(|state| state.def.id == def.id) {
                rows.push(SettingRow::from_state(state));
            }
        }
        Ok(rows)
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum SettingsPatch {
    Reset { rows: Vec<SettingRow> },
    Insert { index: u32, row: SettingRow },
    Remove { index: u32 },
    Update { index: u32, row: SettingRow },
}

#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait SettingsListener: Send + Sync {
    fn on_patches(&self, patches: Vec<SettingsPatch>);
}

pub(crate) struct SettingsScreen {
    pub(crate) listener: Arc<dyn SettingsListener>,
}

impl Screen for SettingsScreen {
    type Request = SettingsRequest;
    type State = Vec<SettingRow>;
    type Patch = SettingsPatch;

    fn cares(&self, change: Change) -> bool {
        // Projects: a project setting falls back when its project goes.
        matches!(change, Change::Settings | Change::Projects)
    }

    fn update(
        &mut self,
        store: &Store,
        request: &SettingsRequest,
        previous: Option<&Vec<SettingRow>>,
        _changes: &[Change],
    ) -> Result<(Vec<SettingRow>, Vec<SettingsPatch>), StoreError> {
        let rows = load(store, request)?;
        let patches = match previous {
            None => vec![SettingsPatch::Reset { rows: rows.clone() }],
            Some(previous) => keyed_diff(previous, &rows, |row| row.id.clone())
                .into_iter()
                .map(|edit| match edit {
                    Edit::Insert { index, item } => SettingsPatch::Insert {
                        index: index as u32,
                        row: item,
                    },
                    Edit::Remove { index } => SettingsPatch::Remove {
                        index: index as u32,
                    },
                    Edit::Update { index, item } => SettingsPatch::Update {
                        index: index as u32,
                        row: item,
                    },
                })
                .collect(),
        };
        Ok((rows, patches))
    }

    fn deliver(&self, patches: Vec<SettingsPatch>) {
        self.listener.on_patches(patches);
    }
}

/// One search result: a setting, or a page that lists things.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct SettingsSearchHit {
    /// The setting to jump to; `None` for a page and for a group the apps
    /// fill themselves, which `place` names after the page.
    pub setting_id: Option<String>,
    pub title: String,
    pub page: SettingsPage,
    pub group: SettingsGroup,
    /// "Chats › New chats", for the result's second line.
    pub place: String,
    /// Only a device that runs agents has it: a phone opens it on one of those.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub runs_agents: bool,
}

/// Settings and pages matching `query` (rule 8: search finds every
/// setting, also those on the project and Memory pages).
pub fn search(query: &str) -> Vec<SettingsSearchHit> {
    settings::search(query)
        .into_iter()
        .map(|hit| match hit {
            SearchHit::Setting(def) => SettingsSearchHit {
                setting_id: Some(def.id.to_owned()),
                title: def.name.to_owned(),
                page: def.place.page.into(),
                group: def.place.page.group().into(),
                place: format!("{} › {}", def.place.page.title(), def.place.group),
                runs_agents: false,
            },
            SearchHit::Group(group) => SettingsSearchHit {
                setting_id: None,
                title: group.title.to_owned(),
                page: group.page.into(),
                group: group.page.group().into(),
                place: format!("{} › {}", group.page.title(), group.title),
                runs_agents: group.runs_agents,
            },
            SearchHit::Page(page) => SettingsSearchHit {
                setting_id: None,
                title: page.title().to_owned(),
                page: page.into(),
                group: page.group().into(),
                place: page.title().to_owned(),
                runs_agents: false,
            },
        })
        .collect()
}

/// What a new chat in a project starts with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct NewChatDefaultsView {
    pub agent: String,
    /// The account, when it isn't the agent's first one (#344).
    pub account: Option<String>,
    /// Empty: the agent's own default.
    pub model: String,
    /// Empty: the agent's own default.
    pub effort: String,
    pub mode: crate::chats::ChatMode,
    /// What the project's last chat used, when this device doesn't have that
    /// account and starts on another: a chat on the device that has it still
    /// starts with it.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default = None))]
    pub elsewhere: Option<UsedElsewhere>,
}

/// An agent and its account on another device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct UsedElsewhere {
    pub agent: String,
    /// As [`NewChatDefaultsView::account`].
    pub account: Option<String>,
}

/// `settings.set`: sets one setting on this device, or with `null` resets
/// it. Every change, the user's own or another device's, passes this
/// device's policy and is in its activity log.
#[derive(Debug)]
pub struct SetSettingTool {
    store: Store,
    definition: ToolDefinition,
}

impl SetSettingTool {
    pub fn new(store: Store) -> Arc<Self> {
        Arc::new(SetSettingTool {
            store,
            definition: ToolDefinition {
                name: SET_SETTING_TOOL.to_owned(),
                title: "Change a setting".to_owned(),
                description: "Sets one of Aitvaras's settings, or resets it to its default."
                    .to_owned(),
                risk: Risk::ReversibleWrite,
                input_schema: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "setting": {"type": "string"},
                        "project": {"type": ["string", "null"]},
                        "value": {}
                    },
                    "required": ["setting"]
                }),
                annotations: None,
                always_asks: false,
            },
        })
    }
}

#[derive(Deserialize)]
struct SetInput {
    setting: String,
    #[serde(default)]
    project: Option<ProjectId>,
    #[serde(default)]
    value: Value,
}

/// A value as the activity log says it.
fn spoken(value: &Value) -> String {
    match value {
        Value::String(text) if text.is_empty() => "the agent's default".to_owned(),
        Value::String(text) => text.clone(),
        Value::Bool(true) => "on".to_owned(),
        Value::Bool(false) => "off".to_owned(),
        other => other.to_string(),
    }
}

#[async_trait]
impl Tool for SetSettingTool {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, input: &Value) -> String {
        let id = input.get("setting").and_then(Value::as_str).unwrap_or("");
        let name = settings::find(id).map_or(id, |def| def.name);
        let place = input
            .get("project")
            .and_then(Value::as_str)
            .map_or("", |_| " in this project");
        match input.get("value") {
            None | Some(Value::Null) => format!("Reset {name}{place} to its default"),
            Some(value) => format!("Set {name}{place} to {}", spoken(value)),
        }
    }

    async fn run(&self, input: Value) -> Result<ToolOutput, ToolError> {
        let input: SetInput =
            serde_json::from_value(input).map_err(|e| ToolError::InvalidInput(e.to_string()))?;
        let summary = self.describe(&serde_json::json!({
            "setting": input.setting,
            "project": input.project.map(|p| p.to_string()),
            "value": input.value,
        }));
        let SetInput {
            setting,
            project,
            value,
        } = input;
        self.store
            .write(move |ctx| {
                if value.is_null() {
                    ctx.reset_setting(&setting, project)
                } else {
                    ctx.set_setting(&setting, project, value)
                }
            })
            .await
            .map_err(|e| match e {
                StoreError::Invalid(message) => ToolError::InvalidInput(message),
                StoreError::NotFound(what) => ToolError::Failed(format!("There's no such {what}.")),
                other => ToolError::Failed(other.to_string()),
            })?;
        Ok(ToolOutput {
            summary,
            detail: None,
        })
    }
}
