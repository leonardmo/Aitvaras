//! Updating this device's app with its Update button (D32, #148).
//!
//! The app finds the update (on the Mac, Sparkle checks the signed feed and
//! offers only a newer version); the core asks the user through the
//! policy, with a card that names both versions, logs the call, and only
//! then tells the app to install exactly that version. The app installs
//! nothing it wasn't told to here.
//!
//! On Android this core does the finding too ([`AppReleases`]): it reads the
//! signed manifest, downloads the package the user approved and checks it,
//! all with the code the server updates itself with. The app gets a file
//! only when everything held, checks its signing certificate and hands it to
//! Android's installer, which asks the user once more.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use aitvaras_model::{
    CardId, InvocationId, Mode, Provenance, Risk, Tool, ToolDefinition, ToolError, ToolOutput,
    Trigger,
};
use aitvaras_policy::{CallResult, Engine, PolicyError, ToolCall};
use aitvaras_updates::{Feed, Product, Release, UpdateError, UpdateKey};
use async_trait::async_trait;
use serde_json::{Value, json};

use crate::CoreError;

/// The tool's name in the activity log; the server's update has the same.
pub const APP_UPDATE_TOOL: &str = "device.update";

/// The app's half: starts installing `version`, which the user approved.
/// Returns why it can't, or `None` once installing has started (it then
/// reports progress and failures in its own update section).
#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait AppInstaller: Send + Sync {
    fn install(&self, version: String) -> Option<String>;
}

/// The Android app's half: checks the package at `path` against the running
/// app (its name, its signing certificate, its version) and hands it to
/// Android's installer. Returns why it can't, or `None` once Android has it.
/// The file is gone afterwards.
#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait PackageInstaller: Send + Sync {
    fn install(&self, path: String, version: String) -> Option<String>;
}

const ANDROID: Product = Product {
    name: "aitvaras-android",
    manifest: "aitvaras-android-update.json",
};
const MAX_PACKAGE_BYTES: u64 = 512 * 1024 * 1024;
/// A phone may be on a slow network; a silent one is given up on sooner.
const DOWNLOAD: Duration = Duration::from_secs(60 * 60);
const PACKAGE: &str = "aitvaras-update.apk";

/// Where the Android app's releases come from, and the key they must be
/// signed with.
#[derive(Clone, Debug)]
pub struct AppReleases {
    key: UpdateKey,
    feed: Feed,
}

impl AppReleases {
    /// `key` is the public update key built into the app (base64).
    /// `test_feed` is for the build type that tries updates with a stand-in
    /// for GitHub; it has to be on this computer. A release has none.
    pub fn new(key: &str, test_feed: Option<String>) -> Result<Self, CoreError> {
        let key = UpdateKey::from_base64(key).ok_or_else(|| CoreError::Invalid {
            message: "This build has no update key, so it can't update itself.".into(),
        })?;
        let feed = match test_feed {
            None => Feed::github(),
            Some(base) => {
                // 10.0.2.2: the computer an emulator runs on.
                let port = ["http://127.0.0.1:", "http://10.0.2.2:"]
                    .iter()
                    .find_map(|start| base.strip_prefix(start));
                if port.is_none_or(|port| port.parse::<u16>().is_err()) {
                    return Err(CoreError::Invalid {
                        message: "A test feed has to be on this computer.".into(),
                    });
                }
                Feed {
                    base,
                    allow_http: true,
                }
            }
        };
        Ok(Self { key, feed })
    }

    async fn newest(&self, running: &str) -> Result<Option<Release>, UpdateError> {
        let builder = aitvaras_models::installed::client_builder()?;
        let client = aitvaras_updates::http_client(builder, &self.feed)?;
        let found = aitvaras_updates::check(&client, &self.feed, &self.key, ANDROID, running);
        Ok(found.await?.filter(|r| is_newer(running, &r.version)))
    }

    /// The newest version, if it is newer than `running` and signed.
    pub async fn check(&self, running: &str) -> Result<Option<String>, CoreError> {
        let found = self.newest(running).await.map_err(unreachable)?;
        Ok(found.map(|release| release.version))
    }

    /// Downloads exactly `approved` into `folder` and checks it. Nothing is
    /// left there on an error.
    async fn fetch(
        &self,
        running: &str,
        approved: &str,
        folder: &Path,
    ) -> Result<PathBuf, UpdateError> {
        // Read again: what the user approved has to be what is signed now.
        let release = self
            .newest(running)
            .await?
            .filter(|release| release.version == approved)
            .ok_or_else(|| {
                UpdateError::Manifest(format!("{approved} is no longer the newest version"))
            })?;
        let builder = aitvaras_models::installed::client_builder()?.timeout(DOWNLOAD);
        let client = aitvaras_updates::http_client(builder, &self.feed)?;
        let url = self.feed.url(&format!(
            "download/v{}/{}",
            release.version, release.asset.file
        ))?;
        std::fs::create_dir_all(folder)?;
        let path = folder.join(PACKAGE);
        let sha256 = &release.asset.sha256;
        let done =
            aitvaras_updates::download_to(&client, &url, &path, sha256, MAX_PACKAGE_BYTES).await;
        if done.is_err() {
            let _ = std::fs::remove_file(&path);
        }
        done.map(|()| path)
    }
}

fn unreachable(error: UpdateError) -> CoreError {
    CoreError::Unreachable {
        message: error.to_string(),
    }
}

/// How an approved version gets installed.
pub(crate) enum Install {
    /// The app's own updater does it all.
    App {
        installer: Arc<dyn AppInstaller>,
        /// The new version needs the user's OK for its Keychain item.
        keychain_asks: bool,
    },
    /// This core downloads and checks it, then Android installs it.
    Android {
        releases: AppReleases,
        folder: PathBuf,
        installer: Arc<dyn PackageInstaller>,
    },
}

/// A version as releases are numbered: `major.minor.patch`, digits only.
fn parse(version: &str) -> Option<[u64; 3]> {
    let mut parts = version.split('.');
    let mut out = [0u64; 3];
    for slot in &mut out {
        let part = parts.next()?;
        if part.is_empty() || part.len() > 9 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *slot = part.parse().ok()?;
    }
    parts.next().is_none().then_some(out)
}

/// Whether `offered` is a release version newer than `running`. A
/// downgrade or the same version never gets a card.
pub fn is_newer(running: &str, offered: &str) -> bool {
    matches!((parse(running), parse(offered)), (Some(r), Some(o)) if o > r)
}

/// Asks for the user's OK and, once given, has the app install `offered`.
/// `Ok(true)`: installing started; `Ok(false)`: the user said no.
pub(crate) async fn update_app(
    engine: &Engine,
    ids: &dyn aitvaras_model::IdSource,
    app: String,
    running: String,
    offered: String,
    install: Install,
    on_approval: impl FnOnce(CardId, String) + Send + 'static,
) -> Result<bool, CoreError> {
    if !is_newer(&running, &offered) {
        return Err(CoreError::Invalid {
            message: format!("{offered} is not a newer version than {running}."),
        });
    }
    let invocation = InvocationId::new(ids);
    let tool = Arc::new(UpdateApp {
        app,
        running,
        offered: offered.clone(),
        install,
        definition: ToolDefinition {
            name: APP_UPDATE_TOOL.into(),
            title: "Update this device?".into(),
            description: "Install the newest signed release of the app on this device.".into(),
            risk: Risk::Confirmable,
            input_schema: json!({"properties": {"version": {"type": "string"}}}),
            annotations: None,
            // Every update is its own OK; no grant covers it.
            always_asks: true,
        },
    });
    let result = engine
        .invoke_tool_with_approval(
            invocation,
            tool.clone(),
            ToolCall {
                tool: APP_UPDATE_TOOL.into(),
                input: json!({"version": offered}),
                project: None,
                provenance: Provenance {
                    trigger: Trigger::User,
                    ..Provenance::default()
                },
                chat_mode: false,
                mode: Mode::Ask,
            },
            Some(Box::new(on_approval)),
        )
        .await
        .map_err(CoreError::from)?;
    match result {
        CallResult::Succeeded(_) => Ok(true),
        CallResult::Denied { .. } | CallResult::Cancelled => Ok(false),
        CallResult::Failed(message) => Err(PolicyError::ToolFailed(message).into()),
    }
}

/// Has the app install `offered` on the user's standing yes ("Update on its
/// own"), which the policy checks. The app waits for its own quit.
pub(crate) async fn update_app_on_its_own(
    engine: &Engine,
    ids: &dyn aitvaras_model::IdSource,
    app: String,
    running: String,
    offered: String,
    installer: Arc<dyn AppInstaller>,
) -> Result<bool, CoreError> {
    if !is_newer(&running, &offered) {
        return Err(CoreError::Invalid {
            message: format!("{offered} is not a newer version than {running}."),
        });
    }
    let tool = Arc::new(UpdateApp {
        app,
        running,
        offered: offered.clone(),
        install: Install::App {
            installer,
            keychain_asks: false,
        },
        definition: ToolDefinition {
            name: APP_UPDATE_TOOL.into(),
            title: "Update this device".into(),
            description: "Install the newest signed release of the app on this device.".into(),
            risk: Risk::Confirmable,
            input_schema: json!({"properties": {"version": {"type": "string"}}}),
            annotations: None,
            always_asks: false,
        },
    });
    let call = standing_call(json!({"version": offered}));
    match engine
        .invoke_standing_update(InvocationId::new(ids), tool, call)
        .await?
    {
        CallResult::Succeeded(_) => Ok(true),
        CallResult::Denied { .. } | CallResult::Cancelled => Ok(false),
        CallResult::Failed(message) => Err(PolicyError::ToolFailed(message).into()),
    }
}

/// An update nobody pressed a button for, as the log shows it.
pub(crate) fn standing_call(input: Value) -> ToolCall {
    ToolCall {
        tool: APP_UPDATE_TOOL.into(),
        input,
        project: None,
        provenance: Provenance {
            input: Some("update on its own".into()),
            trigger: Trigger::Schedule,
            ..Provenance::default()
        },
        chat_mode: false,
        mode: Mode::Auto,
    }
}

/// What a Mac app without an Apple team adds to the card (D32): macOS ties
/// the Keychain item to the build, so the new one needs the user's OK once.
/// "Allow" covers one read, and the app reads its item at every launch, so
/// only "Always Allow" makes it one question per update. The maintainer's
/// approved wording; the Mac shows "Always Allow" in bold.
const KEYCHAIN_ASKS: &str = " After updating, enter your Mac password once and choose \
    Always Allow, so the new version can open your saved keys.";

/// Android never lets an app replace itself without asking, and closes it
/// while it does.
const ANDROID_ASKS: &str = "Android asks once more and closes the app. Open it again afterwards.";

struct UpdateApp {
    app: String,
    running: String,
    offered: String,
    install: Install,
    definition: ToolDefinition,
}

impl std::fmt::Debug for UpdateApp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpdateApp")
            .field("running", &self.running)
            .field("offered", &self.offered)
            .finish_non_exhaustive()
    }
}

#[async_trait]
impl Tool for UpdateApp {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, _: &Value) -> String {
        let (after, keychain) = match &self.install {
            Install::App { keychain_asks, .. } => ("It quits and opens again.", *keychain_asks),
            Install::Android { .. } => (ANDROID_ASKS, false),
        };
        format!(
            "Update {} from {} to {}. {after}{}",
            self.app,
            self.running,
            self.offered,
            if keychain { KEYCHAIN_ASKS } else { "" }
        )
    }

    async fn run(&self, _: Value) -> Result<ToolOutput, ToolError> {
        let version = self.offered.clone();
        let refused = match &self.install {
            Install::App { installer, .. } => {
                let installer = installer.clone();
                tokio::task::spawn_blocking(move || installer.install(version)).await
            }
            Install::Android {
                releases,
                folder,
                installer,
            } => {
                let package = releases
                    .fetch(&self.running, &version, folder)
                    .await
                    .map_err(|error| ToolError::Failed(error.to_string()))?;
                let installer = installer.clone();
                tokio::task::spawn_blocking(move || {
                    let refused =
                        installer.install(package.to_string_lossy().into_owned(), version);
                    let _ = std::fs::remove_file(package);
                    refused
                })
                .await
            }
        };
        match refused.map_err(|_| ToolError::Failed("The update was cancelled.".into()))? {
            Some(reason) => Err(ToolError::Failed(reason)),
            None => Ok(ToolOutput {
                summary: format!("Installing {} {}", self.app, self.offered),
                detail: None,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_newer_release_versions() {
        assert!(is_newer("0.3.0", "0.3.1"));
        assert!(is_newer("0.9.9", "1.0.0"));
        assert!(is_newer("1.2.3", "1.10.0"));
        for (running, offered) in [
            ("0.3.0", "0.3.0"),
            ("0.3.1", "0.3.0"),
            ("1.0.0", "0.99.99"),
            ("0.3.0", "0.4"),
            ("0.3.0", "0.4.0.1"),
            ("0.3.0", "0.4.0-beta"),
            ("0.3.0", " 0.4.0"),
            ("0.3.0", "+1.0.0"),
            ("0.3.0", "9999999999.0.0"),
            ("garbage", "1.0.0"),
            ("0.3.0", ""),
        ] {
            assert!(!is_newer(running, offered), "{running} -> {offered}");
        }
    }
}
