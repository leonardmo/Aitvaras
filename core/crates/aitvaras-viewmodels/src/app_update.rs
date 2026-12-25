//! Updating this device's app with its Update button (D32, #148).
//!
//! The app finds the update (on the Mac, Sparkle checks the signed feed and
//! offers only a newer version); the core asks the user through the
//! policy, with a card that names both versions, logs the call, and only
//! then tells the app to install exactly that version. The app installs
//! nothing it wasn't told to here.

use std::sync::Arc;

use aitvaras_model::{
    CardId, InvocationId, Mode, Provenance, Risk, Tool, ToolDefinition, ToolError, ToolOutput,
    Trigger,
};
use aitvaras_policy::{CallResult, Engine, PolicyError, ToolCall};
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
/// `keychain_asks`: the new version needs the user's OK for its Keychain
/// item (a Mac app without an Apple team, D32), which the card says.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn update_app(
    engine: &Engine,
    ids: &dyn aitvaras_model::IdSource,
    app: String,
    running: String,
    offered: String,
    keychain_asks: bool,
    installer: Arc<dyn AppInstaller>,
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
        keychain_asks,
        installer,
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
        keychain_asks: false,
        installer,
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

struct UpdateApp {
    app: String,
    running: String,
    offered: String,
    keychain_asks: bool,
    installer: Arc<dyn AppInstaller>,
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
        let mut text = format!(
            "Update {} from {} to {}. It quits and opens again.",
            self.app, self.running, self.offered
        );
        if self.keychain_asks {
            text.push_str(KEYCHAIN_ASKS);
        }
        text
    }

    async fn run(&self, _: Value) -> Result<ToolOutput, ToolError> {
        let installer = self.installer.clone();
        let version = self.offered.clone();
        let refused = tokio::task::spawn_blocking(move || installer.install(version))
            .await
            .map_err(|_| ToolError::Failed("The update was cancelled.".into()))?;
        match refused {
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
