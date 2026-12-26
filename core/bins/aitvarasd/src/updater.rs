//! The update as this peer runs it: a background check that feeds the
//! status, and the `device.update` tool, which the policy runs only after
//! a paired device approved its card (D14, D32).

use aitvaras_contain::lock;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use aitvaras_agents::pi_release::{self, bundled_with};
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
    /// Pi couldn't be put in place here: not tried again before a restart,
    /// so a full disk isn't filled with it every few hours.
    gave_up_on_pi: AtomicBool,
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
        Self::of_version(kind, key, feed, exe, restart, crate::VERSION)
    }

    /// [`Self::new`] for a given running version (tests).
    pub fn of_version(
        kind: InstallKind,
        key: Option<UpdateKey>,
        feed: Feed,
        exe: PathBuf,
        restart: mpsc::Sender<Restart>,
        running: &str,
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
            running: running.to_owned(),
            status: Mutex::new(status),
            busy: tokio::sync::Mutex::new(None),
            gave_up_on_pi: AtomicBool::new(false),
            restart,
        })
    }

    pub fn status(&self) -> UpdateStatus {
        lock(&self.status).clone()
    }

    fn set_status(&self, status: UpdateStatus) {
        {
            let mut s = lock(&self.status);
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
        // Without the lock an update is running, and it brings its own.
        let Ok(installed) = self.busy.try_lock() else {
            return Ok(false);
        };
        let Some(key) = &self.key else {
            return Ok(false);
        };
        if installed.is_some() || !self.lacks_pi() {
            return Ok(false);
        }
        let client = update::http_client(&self.feed)?;
        update::install_pi(&client, &self.feed, key, &self.running, &self.exe).await?;
        Ok(true)
    }

    /// Whether the Pi this version ships with is missing and can be added: a
    /// build between releases (0.2.0+7) has no release to take it from.
    pub fn lacks_pi(&self) -> bool {
        self.installs_itself() && !self.running.contains('+') && bundled_with(&self.exe).is_none()
    }

    /// Whether the background check should add the missing Pi now.
    pub fn wants_pi(&self) -> bool {
        self.lacks_pi() && !self.gave_up_on_pi.load(Ordering::Relaxed)
    }

    async fn run_update(&self, restart: Restart) -> Result<ToolOutput, UpdateError> {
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
        let without_pi = update::install(&client, &self.feed, &release, &self.exe).await?;
        *installed = Some(release.version.clone());
        tracing::info!(version = %release.version, "update installed; restarting");
        let _ = self.restart.try_send(restart);
        Ok(ToolOutput {
            summary: format!("Updated aitvarasd to {}", release.version),
            // The activity log keeps this, not the summary.
            detail: without_pi.map(|why| format!("Pi for local models couldn't be added: {why}")),
        })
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
            Ok(done) => Ok(done),
            Err(e) => {
                tracing::warn!(error = %e, "update failed");
                Err(ToolError::Failed(e.to_string()))
            }
        }
    }
}

/// The rest of an update that a version from before Pi installed: adds the
/// Pi the running version ships with. Part of `device.update` for the
/// policy, so only the user's "Update on its own" lets it run without a card.
#[derive(Debug)]
pub struct AddPiTool {
    updater: Arc<Updater>,
    definition: ToolDefinition,
}

impl AddPiTool {
    pub fn new(updater: Arc<Updater>) -> Arc<Self> {
        Arc::new(AddPiTool {
            updater,
            definition: ToolDefinition {
                name: UPDATE_TOOL.to_owned(),
                title: "Finish updating this device".to_owned(),
                description: "Adds the Pi that comes with the running version.".to_owned(),
                risk: Risk::Confirmable,
                input_schema: serde_json::json!({"type": "object", "properties": {}}),
                annotations: None,
                always_asks: false,
            },
        })
    }
}

#[async_trait]
impl Tool for AddPiTool {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _input: &serde_json::Value) -> String {
        format!(
            "Add Pi {} from the release of aitvarasd {}",
            pi_release::version(),
            self.updater.running
        )
    }

    async fn run(&self, _input: serde_json::Value) -> Result<ToolOutput, ToolError> {
        match self.updater.complete().await {
            Ok(true) => Ok(ToolOutput {
                summary: format!("Added Pi {}", pi_release::version()),
                detail: None,
            }),
            Ok(false) => Err(ToolError::Failed("Pi couldn't be added now".into())),
            Err(e) => {
                // A network that is down now may be back at the next check.
                if !matches!(e, UpdateError::Download(_)) {
                    self.updater.gave_up_on_pi.store(true, Ordering::Relaxed);
                }
                Err(ToolError::Failed(e.to_string()))
            }
        }
    }
}
