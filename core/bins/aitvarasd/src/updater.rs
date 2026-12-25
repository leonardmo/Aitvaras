//! The update as this peer runs it: a background check that feeds the
//! status, and the `device.update` tool, which the policy runs only after
//! a paired device approved its card (D14, D32).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use aitvaras_agents::pi_release::bundled_with;
use aitvaras_model::{Risk, Tool, ToolDefinition, ToolError, ToolOutput};
use aitvaras_peer::{UPDATE_TOOL, UpdateStatus};
use async_trait::async_trait;
use tokio::sync::mpsc;

use crate::install::{InstallKind, manual_command};
use crate::update::{self, Feed, Release, UpdateError, UpdateKey};

/// Exit code that asks systemd to start the new binary
/// (`Restart=on-failure` in the unit).
pub const RESTART_EXIT_CODE: u8 = 75;

/// When the new version starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restart {
    /// The user pressed Update.
    Now,
    /// It updated on its own: no turn is interrupted.
    WhenIdle,
}

#[derive(Debug)]
pub struct Updater {
    pub kind: InstallKind,
    pub key: Option<UpdateKey>,
    pub feed: Feed,
    pub exe: PathBuf,
    pub running: String,
    status: Mutex<UpdateStatus>,
    /// Held while an update runs, so two approved cards can't interleave
    /// on the same temporary files. Holds the version once installed: until
    /// the restart, a further approval installs nothing.
    busy: tokio::sync::Mutex<Option<String>>,
    /// The tool sends here once the new binary is in place.
    restart: mpsc::Sender<Restart>,
}

impl Updater {
    pub fn new(
        kind: InstallKind,
        key: Option<UpdateKey>,
        feed: Feed,
        exe: PathBuf,
        restart: mpsc::Sender<Restart>,
    ) -> Arc<Self> {
        let status = if key.is_none() && kind == InstallKind::Archive {
            UpdateStatus::Unsupported {
                reason: UpdateError::NoKey.to_string(),
            }
        } else {
            UpdateStatus::UpToDate
        };
        Arc::new(Updater {
            kind,
            key,
            feed,
            exe,
            running: crate::VERSION.to_owned(),
            status: Mutex::new(status),
            busy: tokio::sync::Mutex::new(None),
            restart,
        })
    }

    pub fn status(&self) -> UpdateStatus {
        self.status.lock().map(|s| s.clone()).unwrap_or_default()
    }

    fn set_status(&self, status: UpdateStatus) {
        if let Ok(mut s) = self.status.lock() {
            *s = status;
        }
    }

    /// Whether it replaces its own binary, rather than a package manager.
    pub fn installs_itself(&self) -> bool {
        self.kind == InstallKind::Archive
    }

    /// Looks for a newer release (a read: no card, no install).
    pub async fn check(&self) -> Result<Option<Release>, UpdateError> {
        let key = self.key.as_ref().ok_or(UpdateError::NoKey)?;
        let client = update::http_client(&self.feed)?;
        let release = update::check(&client, &self.feed, key, &self.running).await?;
        self.set_status(match &release {
            None => UpdateStatus::UpToDate,
            Some(r) => match manual_command(self.kind, &r.version) {
                None => UpdateStatus::Available {
                    version: r.version.clone(),
                },
                Some(command) => UpdateStatus::AvailableManual {
                    version: r.version.clone(),
                    command,
                },
            },
        });
        Ok(release)
    }

    /// Adds the Pi this version ships with if it isn't here
    /// ([`update::install_pi`]). Says whether it did.
    pub async fn complete(&self) -> Result<bool, UpdateError> {
        self.complete_as(&self.running).await
    }

    /// [`Self::complete`] for a given running version (tests).
    pub async fn complete_as(&self, running: &str) -> Result<bool, UpdateError> {
        // Without the lock an update is running, and it brings its own.
        let Ok(installed) = self.busy.try_lock() else {
            return Ok(false);
        };
        let Some(key) = &self.key else {
            return Ok(false);
        };
        // Between releases (0.2.0+7) there is no release of its own.
        let released = !running.contains('+');
        if installed.is_some()
            || !released
            || !self.installs_itself()
            || bundled_with(&self.exe).is_some()
        {
            return Ok(false);
        }
        let client = update::http_client(&self.feed)?;
        update::install_pi(&client, &self.feed, key, running, &self.exe).await?;
        Ok(true)
    }

    async fn run_update(&self, restart: Restart) -> Result<String, UpdateError> {
        let Ok(mut installed) = self.busy.try_lock() else {
            return Err(UpdateError::Io("an update is already running".into()));
        };
        if let Some(version) = installed.as_ref() {
            return Err(UpdateError::Io(format!(
                "already updated to {version}; it starts with the restart"
            )));
        }
        let release = self.check().await?.ok_or_else(|| UpdateError::NotNewer {
            offered: "none".into(),
            running: self.running.clone(),
        })?;
        if let Some(command) = manual_command(self.kind, &release.version) {
            return Err(UpdateError::Io(format!(
                "this install is updated outside Aitvaras: {command}"
            )));
        }
        let client = update::http_client(&self.feed)?;
        update::install(&client, &self.feed, &release, &self.exe).await?;
        *installed = Some(release.version.clone());
        tracing::info!(version = %release.version, "update installed; restarting");
        let _ = self.restart.try_send(restart);
        Ok(release.version)
    }
}

/// `device.update`: confirmable, so it always shows a card in Ask.
#[derive(Debug)]
pub struct UpdateTool {
    updater: Arc<Updater>,
    definition: ToolDefinition,
}

impl UpdateTool {
    pub fn new(updater: Arc<Updater>) -> Arc<Self> {
        Arc::new(UpdateTool {
            updater,
            definition: ToolDefinition {
                name: UPDATE_TOOL.to_owned(),
                title: "Update this device".to_owned(),
                description:
                    "Downloads the newest signed release of aitvarasd, installs it and restarts."
                        .to_owned(),
                risk: Risk::Confirmable,
                input_schema: serde_json::json!({"type": "object", "properties": {}}),
                annotations: None,
                always_asks: false,
            },
        })
    }
}

#[async_trait]
impl Tool for UpdateTool {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _input: &serde_json::Value) -> String {
        format!(
            "Update aitvarasd from {} to the newest release",
            self.updater.running
        )
    }

    async fn run(&self, input: serde_json::Value) -> Result<ToolOutput, ToolError> {
        let restart = match input.get("whenIdle") {
            Some(serde_json::Value::Bool(true)) => Restart::WhenIdle,
            _ => Restart::Now,
        };
        match self.updater.run_update(restart).await {
            Ok(version) => Ok(ToolOutput {
                summary: format!("Updated aitvarasd to {version}"),
                detail: None,
            }),
            Err(e) => {
                tracing::warn!(error = %e, "update failed");
                Err(ToolError::Failed(e.to_string()))
            }
        }
    }
}
