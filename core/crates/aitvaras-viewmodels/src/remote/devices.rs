//! The Devices screens: the paired devices as this one sees them, and one
//! device's own page (status, agent CLIs, sign-ins), served by that device.
//!
//! Both are small, so every change is a `Reset` with the whole state.

use aitvaras_peer::{StatusReport, UpdateStatus};
use serde::{Deserialize, Serialize};

use crate::access::AccessRow;
use crate::accounts::{AgentAccount, BundledPi};
use crate::logins::{CliRow, LoginRow, SignInCli};
use crate::model_servers::ModelServerRow;
use crate::usage::AgentUsage;

/// How this device reaches a paired one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum DeviceLink {
    /// Not tried yet.
    Connecting,
    Online,
    Offline,
    /// Its protocol's major version differs: it needs an update (D9).
    UpdateNeeded,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct DeviceRow {
    /// The device id (its key's fingerprint, hex).
    pub id: String,
    /// Its name, once it said; [`UNNAMED`] before.
    pub name: String,
    /// It has a screen (a Mac, a phone), unlike a server. `None` until a
    /// device from before approvals said it.
    pub has_screen: Option<bool>,
    pub link: DeviceLink,
    pub app_version: Option<String>,
    /// It runs a newer version: a compatible one ("update available"
    /// here) or, with [`DeviceLink::UpdateNeeded`], a newer major one, so
    /// this device is the one to update (D9).
    pub newer: bool,
    /// This device can't reach it, but both sync with the server of this
    /// name.
    pub syncs_through: Option<String>,
    /// It lets this device use it (D35); `None` until it said.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub may_use: Option<bool>,
    /// Goes up when it reported other versions or models of its CLIs, which
    /// [`crate::Core::outdated_agent`] depends on. Means nothing by itself.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub agents_reported: u32,
    /// It sends something this version of the app can't read, again and
    /// again (#744): this device needs an update to show all of it.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub unread: bool,
    /// Its chats with something this version can't read.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub unread_chats: Vec<String>,
}

/// What a device is called that never said its name.
pub const UNNAMED: &str = "Unnamed device";

/// Says for every device that can't be reached directly which server it
/// syncs through: one that's online. With none online, nothing syncs.
pub(crate) fn with_routes(mut rows: Vec<DeviceRow>) -> Vec<DeviceRow> {
    let server = rows
        .iter()
        .find(|r| r.has_screen == Some(false) && r.link == DeviceLink::Online)
        .map(|r| r.name.clone());
    for row in &mut rows {
        row.syncs_through = server
            .clone()
            .filter(|_| row.link == DeviceLink::Offline && row.has_screen == Some(true));
    }
    rows
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum DevicesPatch {
    Reset { devices: Vec<DeviceRow> },
}

#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait DevicesListener: Send + Sync {
    fn on_patches(&self, patches: Vec<DevicesPatch>);
}

/// An agent CLI the device checked for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ToolRow {
    pub name: String,
    pub found: bool,
    /// The official install command, when missing.
    pub install: Option<String>,
    pub docs: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum DeviceUpdate {
    UpToDate,
    /// The update button installs it.
    Available {
        version: String,
    },
    /// The package manager or the image is in charge: run this.
    AvailableManual {
        version: String,
        command: String,
    },
    Unsupported {
        reason: String,
    },
}

impl From<&UpdateStatus> for DeviceUpdate {
    fn from(status: &UpdateStatus) -> Self {
        match status {
            UpdateStatus::UpToDate => DeviceUpdate::UpToDate,
            UpdateStatus::Available { version } => DeviceUpdate::Available {
                version: version.clone(),
            },
            UpdateStatus::AvailableManual { version, command } => DeviceUpdate::AvailableManual {
                version: version.clone(),
                command: command.clone(),
            },
            UpdateStatus::Unsupported { reason } => DeviceUpdate::Unsupported {
                reason: reason.clone(),
            },
        }
    }
}

fn yes() -> bool {
    true
}

/// One device's own page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct DeviceDetails {
    pub name: String,
    pub app_version: String,
    pub update: DeviceUpdate,
    pub tools: Vec<ToolRow>,
    /// Sign-in state per CLI.
    pub clis: Vec<CliRow>,
    /// Sign-ins in progress, and how each account's last one ended.
    pub logins: Vec<LoginRow>,
    /// Its agents' usage limits. An older peer sends none.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub usage: Vec<AgentUsage>,
    /// The agents set up there and their accounts.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub accounts: Vec<AgentAccount>,
    /// Whether the device looking may use this one. Without it the page
    /// says only what this device is and who may use it (D35). A peer from
    /// before that rule doesn't say it, and lets every paired device.
    #[serde(default = "yes")]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub may_use: bool,
    /// The other devices and whether they may use this one.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub access: Vec<AccessRow>,
    /// How it can be reached. An older peer says nothing.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub network: Option<crate::NetworkView>,
    /// The Pi that came with its Aitvaras. An older peer has none.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub pi: Option<BundledPi>,
    /// Its model servers with their models. An older peer sends none.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default = []))]
    pub model_servers: Vec<ModelServerRow>,
    /// Its search service. An older peer has none to set up.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub web_search: Option<crate::WebSearchView>,
    /// Which version of each CLI its chats run, and their updates. An older
    /// peer sends none; the device looking fills in that Aitvaras there
    /// has to be updated first.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub programs: Option<Vec<crate::AgentProgram>>,
    /// It shows its activity log and its build caches to devices that may
    /// use it, and takes commands for Pi from them. An older peer doesn't.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default = false))]
    pub shows_activity: bool,
}

impl DeviceDetails {
    /// Leaves out what the viewer can't read: one that doesn't know GitLab's
    /// sign-in could read nothing of the page with it.
    pub(crate) fn for_viewer(&mut self, knows_gitlab: bool) {
        let readable = |cli: SignInCli| knows_gitlab || cli != SignInCli::GitLab;
        self.clis.retain(|row| readable(row.cli));
        self.logins.retain(|row| readable(row.cli));
    }

    /// An older Aitvaras there says nothing about its CLIs' versions.
    pub(crate) fn name_programs(&mut self) {
        if self.may_use && self.programs.is_none() {
            self.programs = Some(crate::programs::of_an_older_one(
                &self.name,
                &self.accounts,
                &self.clis,
            ));
        }
    }

    pub(crate) fn new(
        report: &StatusReport,
        clis: Vec<CliRow>,
        logins: Vec<LoginRow>,
        usage: Vec<AgentUsage>,
        accounts: Vec<AgentAccount>,
    ) -> Self {
        DeviceDetails {
            name: report.name.clone(),
            app_version: report.app_version.clone(),
            update: (&report.update).into(),
            tools: report
                .tools
                .iter()
                .map(|t| ToolRow {
                    name: t.name.clone(),
                    found: t.found,
                    install: t.install.clone(),
                    docs: t.docs.clone(),
                })
                .collect(),
            clis,
            logins,
            usage,
            accounts,
            may_use: false,
            access: Vec::new(),
            network: None,
            pi: None,
            model_servers: Vec::new(),
            programs: None,
            web_search: None,
            shows_activity: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum DevicePatch {
    Reset { details: DeviceDetails },
}

#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait DeviceListener: Send + Sync {
    fn on_patches(&self, patches: Vec<DevicePatch>);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_viewer_gets_a_page_it_can_read() {
        use crate::logins::{LoginStage, SignInState};
        use crate::remote::wire::ScreenSpec;

        let device =
            |screen| serde_json::from_value::<ScreenSpec>(screen).expect("a screen it knows");
        // What one before GitLab's sign-in asks for, and one that knows it.
        assert_eq!(
            device(serde_json::json!({ "type": "device" })),
            ScreenSpec::Device { gitlab: false }
        );
        assert_eq!(
            device(serde_json::json!({ "type": "device", "gitlab": true })),
            ScreenSpec::Device { gitlab: true }
        );

        let report = StatusReport::default();
        let clis = SignInCli::ALL.map(|cli| CliRow {
            cli,
            title: String::new(),
            state: SignInState::Missing,
            problem: None,
        });
        let logins = SignInCli::ALL.map(|cli| LoginRow {
            id: "1".into(),
            cli,
            account: None,
            title: String::new(),
            stage: LoginStage::Waiting,
            link: None,
            link_host: None,
            fallback_link: None,
            device_code: None,
            relays_callback: false,
            accepts_code: false,
            callback_port: None,
            message: None,
            expires_ms: 0,
        });
        let page = DeviceDetails::new(&report, clis.into(), logins.into(), Vec::new(), Vec::new());
        let old = ["claudeCode", "codex", "gitHub"];
        let new = ["claudeCode", "codex", "gitHub", "gitLab"];
        for (knows, names) in [(false, &old[..]), (true, &new[..])] {
            let mut page = page.clone();
            page.for_viewer(knows);
            let sent = serde_json::to_value(&page).unwrap();
            for list in ["clis", "logins"] {
                let rows = sent[list].as_array().unwrap();
                let sent: Vec<_> = rows
                    .iter()
                    .map(|row| row["cli"].as_str().unwrap())
                    .collect();
                assert_eq!(sent, names, "{list}");
            }
        }
    }

    fn row(name: &str, has_screen: bool, link: DeviceLink) -> DeviceRow {
        DeviceRow {
            id: name.into(),
            name: name.into(),
            has_screen: Some(has_screen),
            link,
            app_version: None,
            newer: false,
            syncs_through: None,
            may_use: None,
            agents_reported: 0,
            unread: false,
            unread_chats: Vec::new(),
        }
    }

    /// A 0.1.0 device doesn't say whether this one may use it; it may.
    #[test]
    fn a_device_from_before_access_lets_this_one_use_it() {
        let details: DeviceDetails = serde_json::from_value(serde_json::json!({
            "name": "Server", "appVersion": "0.1.0", "update": {"state": "upToDate"},
            "tools": [], "clis": [], "logins": [],
        }))
        .unwrap();
        assert!(details.may_use);
        assert_eq!(details.pi, None, "0.1.0 came without Pi");
        assert!(!details.shows_activity);
        let mut shown = details;
        shown.name_programs();
        let said = shown.programs.unwrap().remove(0).status.unwrap();
        assert!(
            said.starts_with("Update Aitvaras on Server first."),
            "{said}"
        );
    }

    #[test]
    fn devices_sync_through_a_server_only_while_it_is_online() {
        let rows = |server| {
            with_routes(vec![
                row("Server", false, server),
                row("Laptop", true, DeviceLink::Offline),
            ])
        };
        assert_eq!(
            rows(DeviceLink::Online)[1].syncs_through.as_deref(),
            Some("Server")
        );
        assert_eq!(rows(DeviceLink::Offline)[1].syncs_through, None);
    }
}
