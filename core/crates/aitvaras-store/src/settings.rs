//! Values of the settings registry ([`aitvaras_model::settings`], #232).
//!
//! - **All devices:** a replicated register, one entity per setting.
//! - **Project:** a replicated register, one entity per setting and project.
//! - **This device:** a row in `device_settings`; it never becomes an op, so
//!   it never leaves the device.
//!
//! Replicated values travel as [`EntityKind::ToolMark`] ops, told apart by
//! their fields like device records ([`crate::devices`]): devices on
//! protocol 1.4 refuse a batch with a kind they don't know, and keep and
//! pass on fields they don't know. Each entity keeps only its newest op per
//! field, so changing a setting often doesn't grow the log.
//!
//! Reset writes `null`, which no setting accepts, so the default applies on
//! every device. A stored value this version doesn't accept (from a newer
//! version, say) is kept, synced on and ignored: the default applies.

use aitvaras_model::settings::{self, SettingDef, SettingKind, id};
use aitvaras_model::{Mode, ProjectId};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::chats;
use crate::error::StoreError;
use crate::ops::{EntityKind, field, get_project};
use crate::store::{Change, WriteCtx};

/// Where a value is read or written: the setting and, for a project
/// setting, its project.
fn def_for(setting: &str, project: Option<ProjectId>) -> Result<&'static SettingDef, StoreError> {
    let def = settings::find(setting)
        .ok_or_else(|| StoreError::Invalid(format!("no setting {setting:?}")))?;
    if !def.has_value() {
        return Err(StoreError::Invalid(format!(
            "{setting:?} is an action, not a value"
        )));
    }
    match (def.kind, project) {
        (SettingKind::Project, None) => {
            Err(StoreError::Invalid(format!("{setting:?} needs a project")))
        }
        (SettingKind::AllDevices | SettingKind::ThisDevice, Some(_)) => Err(StoreError::Invalid(
            format!("{setting:?} isn't a project setting"),
        )),
        _ => Ok(def),
    }
}

/// The register entity of a replicated setting.
fn entity(def: &SettingDef, project: Option<ProjectId>) -> Uuid {
    let mut hasher = Sha256::new();
    hasher.update(b"setting");
    hasher.update([0]);
    hasher.update(def.id.as_bytes());
    if let Some(project) = project {
        hasher.update([0]);
        hasher.update(project.0.as_bytes());
    }
    let digest = hasher.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    uuid::Builder::from_custom_bytes(bytes).into_uuid()
}

/// The value stored for the setting, whether this version accepts it or
/// not. `None` when nothing (or a reset) is stored.
fn raw(
    conn: &Connection,
    def: &SettingDef,
    project: Option<ProjectId>,
) -> Result<Option<Value>, StoreError> {
    let text: Option<String> = match def.kind {
        SettingKind::ThisDevice => conn
            .query_row(
                "SELECT value FROM device_settings WHERE id = ?1",
                [def.id],
                |row| row.get(0),
            )
            .optional()?,
        SettingKind::AllDevices | SettingKind::Project => conn
            .query_row(
                "SELECT value FROM registers WHERE kind = ?1 AND entity = ?2 AND field = ?3",
                params![
                    EntityKind::ToolMark.as_str(),
                    entity(def, project).as_bytes().as_slice(),
                    field::SETTING_VALUE
                ],
                |row| row.get(0),
            )
            .optional()?,
    };
    // A value that isn't even JSON is kept and ignored like any other.
    Ok(text
        .and_then(|text| serde_json::from_str(&text).ok())
        .filter(|value: &Value| !value.is_null()))
}

/// The value the user set and this version accepts, if any.
pub fn own_value(
    conn: &Connection,
    setting: &str,
    project: Option<ProjectId>,
) -> Result<Option<Value>, StoreError> {
    let def = def_for(setting, project)?;
    Ok(raw(conn, def, project)?.filter(|value| def.accepts(value)))
}

/// The value that applies: the user's own, else (for a project setting)
/// the value of the all-devices setting it replaces, else the default.
pub fn value(
    conn: &Connection,
    setting: &str,
    project: Option<ProjectId>,
) -> Result<Value, StoreError> {
    let def = def_for(setting, project)?;
    if let Some(own) = own_value(conn, setting, project)? {
        return Ok(own);
    }
    if let Some(replaced) = def.replaces {
        return value(conn, replaced, None);
    }
    def.default_value()
        .ok_or_else(|| StoreError::Corrupt(format!("{setting:?} has no default")))
}

/// One setting as a settings page shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct SettingState {
    pub def: &'static SettingDef,
    pub value: Value,
    /// Nothing of the user's applies: a project setting shows "Default".
    pub is_default: bool,
}

/// Every setting that holds a value, of the given kind. Project settings
/// need `project`; the others ignore it.
pub fn states(
    conn: &Connection,
    kind: SettingKind,
    project: Option<ProjectId>,
) -> Result<Vec<SettingState>, StoreError> {
    let project = if kind == SettingKind::Project {
        Some(project.ok_or_else(|| StoreError::Invalid("project settings need a project".into()))?)
    } else {
        None
    };
    settings::REGISTRY
        .iter()
        .filter(|def| def.kind == kind && def.has_value())
        .map(|def| {
            Ok(SettingState {
                def,
                value: value(conn, def.id, project)?,
                is_default: own_value(conn, def.id, project)?.is_none(),
            })
        })
        .collect()
}

impl WriteCtx<'_> {
    /// Sets a setting. Refuses an unknown setting, an action, a value of the
    /// wrong type, and a project setting without a live project. Policy and
    /// the activity log are the caller's (the view model's settings tool).
    pub fn set_setting(
        &mut self,
        setting: &str,
        project: Option<ProjectId>,
        value: Value,
    ) -> Result<(), StoreError> {
        let def = def_for(setting, project)?;
        if !def.accepts(&value) {
            return Err(StoreError::Invalid(format!(
                "{value} isn't a value for {setting:?}"
            )));
        }
        self.store_setting(def, project, value)
    }

    /// Back to the default; for a project setting, back to the all-devices
    /// value. Every device follows.
    pub fn reset_setting(
        &mut self,
        setting: &str,
        project: Option<ProjectId>,
    ) -> Result<(), StoreError> {
        let def = def_for(setting, project)?;
        self.store_setting(def, project, Value::Null)
    }

    fn store_setting(
        &mut self,
        def: &'static SettingDef,
        project: Option<ProjectId>,
        value: Value,
    ) -> Result<(), StoreError> {
        match def.kind {
            SettingKind::ThisDevice => {
                if value.is_null() {
                    self.conn()
                        .execute("DELETE FROM device_settings WHERE id = ?1", [def.id])?;
                } else {
                    self.conn().execute(
                        "INSERT INTO device_settings (id, value) VALUES (?1, ?2) \
                         ON CONFLICT (id) DO UPDATE SET value = excluded.value",
                        params![def.id, value.to_string()],
                    )?;
                }
                self.changed(Change::Settings);
            }
            SettingKind::AllDevices | SettingKind::Project => {
                if let Some(project) = project
                    && get_project(self.conn(), project)?.is_none()
                {
                    return Err(StoreError::NotFound("project"));
                }
                let entity = entity(def, project);
                let kind = EntityKind::ToolMark;
                self.local_op(kind, entity, field::SETTING, Value::from(def.id))?;
                if let Some(project) = project {
                    let project = Value::from(project.0.to_string());
                    self.local_op(kind, entity, field::SETTING_PROJECT, project)?;
                }
                self.local_op(kind, entity, field::SETTING_VALUE, value)?;
            }
        }
        Ok(())
    }

    /// The user chose `value` for a new-chat setting in this project
    /// (agent, model, effort or mode). New chats there start with it unless
    /// the project fixes one. Per device. The app calls it for a chat it
    /// started on another device; one that runs here remembers its own.
    /// An empty mode forgets a Full access remembered there.
    pub fn remember_choice(
        &mut self,
        project: ProjectId,
        setting: &str,
        value: &str,
    ) -> Result<(), StoreError> {
        let def = def_for(setting, None)?;
        if def.id == id::CHATS_MODE {
            // Full access without a limit there: for that chat alone.
            if value.is_empty() {
                return chats::forget_full_access(self, project, "");
            }
            // Any mode, also Full access: only synced settings can't name it.
            let mode = Mode::parse(value).ok_or_else(|| {
                StoreError::Invalid(format!("{value:?} isn't a value for {setting:?}"))
            })?;
            return chats::remember_mode(self, project, "", mode);
        }
        if ![id::CHATS_AGENT, id::CHATS_MODEL, id::CHATS_EFFORT].contains(&def.id) {
            return Err(StoreError::Invalid(format!(
                "{setting:?} isn't remembered per project"
            )));
        }
        if !choice_fits(def, value) {
            return Err(StoreError::Invalid(format!(
                "{value:?} isn't a value for {setting:?}"
            )));
        }
        self.conn().execute(
            "INSERT INTO project_choices (project, setting, value) VALUES (?1, ?2, ?3) \
             ON CONFLICT (project, setting) DO UPDATE SET value = excluded.value",
            params![project.0.as_bytes().as_slice(), def.id, value],
        )?;
        self.changed(Change::Settings);
        Ok(())
    }
}

/// Each new-chat setting with the project setting that may fix it.
const CHOICES: [(&str, &str); 4] = [
    (id::CHATS_AGENT, id::PROJECT_AGENT),
    (id::CHATS_MODEL, id::PROJECT_MODEL),
    (id::CHATS_EFFORT, id::PROJECT_EFFORT),
    (id::CHATS_MODE, id::PROJECT_MODE),
];

/// What a new chat in a project starts with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewChatDefaults {
    pub agent: String,
    /// Empty: the agent's own default.
    pub model: String,
    /// Empty: the agent's own default.
    pub effort: String,
    pub mode: Mode,
}

/// What a new chat in the project starts with for one of the [`CHOICES`]: what
/// the project fixes, else what the user chose there last, else the setting.
fn pick(
    conn: &Connection,
    project: ProjectId,
    (all, fixed): (&str, &str),
) -> Result<String, StoreError> {
    if get_project(conn, project)?.is_some()
        && let Some(Value::String(own)) = own_value(conn, fixed, Some(project))?
    {
        return Ok(own);
    }
    let last = if all == id::CHATS_MODE {
        chats::last_mode(conn, project)?.map(|mode| mode.as_str().to_owned())
    } else {
        last_choice(conn, project, all)?
    };
    if let Some(last) = last {
        return Ok(last);
    }
    Ok(value(conn, all, None)?
        .as_str()
        .unwrap_or_default()
        .to_owned())
}

/// The mode of the project's new chats, whichever agent they start with; Pi
/// has its own ([`chats::start_mode`]).
pub(crate) fn usual_mode(conn: &Connection, project: ProjectId) -> Result<Mode, StoreError> {
    let [_, _, _, mode] = CHOICES;
    Ok(Mode::parse(&pick(conn, project, mode)?).unwrap_or(Mode::Auto))
}

/// For each of agent, model, effort and mode: what the project fixes, else
/// what was last chosen in the project on this device, else the
/// all-devices setting.
pub fn new_chat_defaults(
    conn: &Connection,
    project: ProjectId,
) -> Result<NewChatDefaults, StoreError> {
    let [agent, model, effort, _] = CHOICES;
    let agent = pick(conn, project, agent)?;
    Ok(NewChatDefaults {
        model: pick(conn, project, model)?,
        effort: pick(conn, project, effort)?,
        mode: chats::start_mode(conn, project, &agent)?,
        agent,
    })
}

/// The mode the project fixes for its chats, if it does.
pub(crate) fn fixed_mode(
    conn: &Connection,
    project: ProjectId,
) -> Result<Option<Mode>, StoreError> {
    if get_project(conn, project)?.is_none() {
        return Ok(None);
    }
    let own = own_value(conn, id::PROJECT_MODE, Some(project))?;
    Ok(own.as_ref().and_then(Value::as_str).and_then(Mode::parse))
}

/// The last accepted choice in this project, if any.
fn stored_choice(
    conn: &Connection,
    project: ProjectId,
    setting: &str,
) -> Result<Option<String>, StoreError> {
    let text: Option<String> = conn
        .query_row(
            "SELECT value FROM project_choices WHERE project = ?1 AND setting = ?2",
            params![project.0.as_bytes().as_slice(), setting],
            |row| row.get(0),
        )
        .optional()?;
    let def = def_for(setting, None)?;
    let Some(text) = text.filter(|text| choice_fits(def, text)) else {
        return Ok(None);
    };
    Ok(Some(text))
}

/// The removed account the project's last choice names, if it does.
fn removed_choice(
    conn: &Connection,
    project: ProjectId,
) -> Result<Option<crate::accounts::Account>, StoreError> {
    let Some(agent) = stored_choice(conn, project, id::CHATS_AGENT)? else {
        return Ok(None);
    };
    Ok(crate::accounts::get(conn, &agent)?.filter(|account| account.removed))
}

/// The last accepted choice in this project that still holds. An account
/// removed since is no choice any more: its agent goes on with another
/// account and its default model, since that one may not have the model
/// chosen with the removed one.
fn last_choice(
    conn: &Connection,
    project: ProjectId,
    setting: &str,
) -> Result<Option<String>, StoreError> {
    if [id::CHATS_AGENT, id::CHATS_MODEL].contains(&setting)
        && let Some(gone) = removed_choice(conn, project)?
    {
        let other = crate::accounts::main(conn, &gone.kind)?;
        return Ok(match setting {
            id::CHATS_AGENT => other,
            // Not the setting's either: that one goes with its own agent.
            _ => other.map(|_| String::new()),
        });
    }
    stored_choice(conn, project, setting)
}

/// Whether a project may remember `value`. Unlike the synced setting, a
/// remembered agent may name one of this device's accounts.
fn choice_fits(def: &aitvaras_model::settings::SettingDef, value: &str) -> bool {
    let value = match crate::accounts::split(value) {
        Some((kind, Some(_))) if def.id == id::CHATS_AGENT => kind,
        _ => value,
    };
    def.accepts(&Value::from(value))
}
