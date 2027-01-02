//! The settings registry (D16, #232): one list of every setting, for every
//! app. Features add an entry here and never store settings their own way
//! (`docs/features/settings-and-proposals.md`, "Settings registry"). Read
//! `design/components/settings-and-empty-states.md`, "Rules for every
//! setting", before adding one; tests check rules 1, 3 and 8.
//!
//! An entry fixes a setting's id, type, default, name, search words, its one
//! place in the UI, its kind (where it applies and whether it syncs) and its
//! class (what an agent may do with it). Values are JSON; a stored value this
//! version doesn't accept (one from a newer version, say) is kept and
//! ignored, and the default applies ([`SettingDef::accepts`]).

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Where a setting applies. Fixed per setting: the user never chooses it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SettingKind {
    /// Replicated (D8); the latest change wins.
    AllDevices,
    /// Stored only on the device, never synced.
    ThisDevice,
    /// Replicated, per project, on the project's own page. It may replace
    /// an all-devices setting ([`SettingDef::replaces`]).
    Project,
}

/// What an agent may do with a setting (D16).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SettingClass {
    /// Agents may propose changes.
    Normal,
    /// Agents may propose changes, and the card says what gets less secure
    /// ([`SettingDef::warning`]).
    Sensitive,
    /// Agents can't propose it.
    UserOnly,
}

/// The type of a setting's value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueType {
    Bool,
    /// One of these strings.
    Choice(&'static [&'static str]),
    /// A string of at most `max` characters, without control characters,
    /// not starting with `-`.
    /// Empty means "let the agent decide" where an entry says so.
    Text {
        max: usize,
    },
    /// One line for the shell, at most `max` characters, as the user reads
    /// it: no control characters and none that hide or reorder text. Empty
    /// for none.
    Command {
        max: usize,
    },
    /// Two colors as `RRGGBB`.
    ColorPair,
    /// This device's own addresses, as IP strings; empty for all of them.
    Addresses,
    /// A UDP port from 1024 up, or 0 for the one picked at the first start.
    Port,
    /// Words the user lists, such as names: at most `most`, each of at most
    /// `max` characters, without any that hide or reorder text.
    Words {
        most: usize,
        max: usize,
    },
    /// Not a value but something to do there (clear old activity). It has
    /// a place so search finds it; nothing is stored.
    Action,
}

/// A setting's default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefaultValue {
    Bool(bool),
    Text(&'static str),
    ColorPair(&'static str, &'static str),
    /// An empty list.
    Empty,
    Number(u16),
    /// A project setting with nothing of its own uses the all-devices
    /// setting it replaces; an action has no value.
    None,
}

/// A sidebar group of the Settings page, or somewhere else a setting lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PageGroup {
    AllDevices,
    Devices,
    /// Not in Settings: the project page, the Memory page.
    Elsewhere,
}

/// A page a setting lives on. Device pages are one per device; their
/// settings are the [`SettingKind::ThisDevice`] ones, shown for whichever
/// device the page is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Page {
    Chats,
    Dictation,
    McpServers,
    Permissions,
    /// A device's own page ("This Mac", or another device by name).
    Device,
    /// Below the device's line in the sidebar.
    Appearance,
    AddDevice,
    /// A project's own page.
    Project,
    Memory,
}

impl Page {
    pub const ALL: [Page; 9] = [
        Page::Chats,
        Page::Dictation,
        Page::McpServers,
        Page::Permissions,
        Page::Device,
        Page::Appearance,
        Page::AddDevice,
        Page::Project,
        Page::Memory,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Page::Chats => "chats",
            Page::Dictation => "dictation",
            Page::McpServers => "mcpServers",
            Page::Permissions => "permissions",
            Page::Device => "device",
            Page::Appearance => "appearance",
            Page::AddDevice => "addDevice",
            Page::Project => "project",
            Page::Memory => "memory",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Page::Chats => "Chats",
            Page::Dictation => "Dictation",
            Page::McpServers => "MCP servers",
            Page::Permissions => "Permissions",
            Page::Device => "This device",
            Page::Appearance => "Appearance",
            Page::AddDevice => "Add device",
            Page::Project => "Project",
            Page::Memory => "Memory",
        }
    }

    pub fn group(self) -> PageGroup {
        match self {
            Page::Chats | Page::Dictation | Page::McpServers | Page::Permissions => {
                PageGroup::AllDevices
            }
            Page::Device | Page::Appearance | Page::AddDevice => PageGroup::Devices,
            Page::Project | Page::Memory => PageGroup::Elsewhere,
        }
    }

    /// Words search finds the page by, besides its title. Pages that list
    /// things (servers, grants, devices) are found by these.
    pub fn search_words(self) -> &'static [&'static str] {
        match self {
            Page::Chats => &["new chat", "defaults"],
            Page::Dictation => &["speech", "microphone", "voice"],
            Page::McpServers => &["tools", "integrations", "connectors", "servers"],
            Page::Permissions => &["always allow", "grants", "allowed", "remove", "approvals"],
            Page::Device => &["mac", "this mac", "device", "activity", "log", "updates"],
            Page::Appearance => &["theme", "dark", "light", "colors", "backdrop", "motion"],
            Page::AddDevice => &["pair", "pairing", "phone", "server", "devices"],
            Page::Project => &["project", "folders"],
            Page::Memory => &["memories", "remember"],
        }
    }
}

/// A setting's one place: a page and a group on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub page: Page,
    /// The group's heading on the page.
    pub group: &'static str,
}

/// One entry of the registry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SettingDef {
    /// Stable forever: it is stored and synced. Never reuse one.
    pub id: &'static str,
    pub name: &'static str,
    /// The secondary line under the name; empty for none.
    pub hint: &'static str,
    /// More words search finds it by, besides its name and hint.
    pub search: &'static [&'static str],
    pub value: ValueType,
    pub default: DefaultValue,
    pub place: Place,
    pub kind: SettingKind,
    pub class: SettingClass,
    /// For a project setting: the all-devices setting it replaces. Until
    /// it's changed it shows "Default" and that one's value applies.
    pub replaces: Option<&'static str>,
    /// For a sensitive setting: what gets less secure, said on its card.
    pub warning: Option<&'static str>,
}

/// Ids, kept in one place so a typo can't make a second setting.
pub mod id {
    pub const GENERAL_HISTORY: &str = "chats.generalHistory";
    pub const WEB_ACCESS: &str = "chats.webAccess";
    pub const CHATS_AGENT: &str = "chats.agent";
    pub const CHATS_MODEL: &str = "chats.model";
    pub const CHATS_EFFORT: &str = "chats.effort";
    pub const CHATS_MODE: &str = "chats.mode";
    pub const CHATS_FULL_ACCESS_MINUTES: &str = "chats.fullAccessMinutes";
    /// Which model explains commands (D30): [`super::HELPER_OFF`],
    /// [`super::HELPER_DEFAULT`], or a model of that agent.
    pub const EXPLAIN_CLAUDE: &str = "chats.explain.claude";
    pub const EXPLAIN_CODEX: &str = "chats.explain.codex";
    pub const EXPLAIN_PI: &str = "chats.explain.pi";
    pub const PROJECT_AGENT: &str = "project.chats.agent";
    pub const PROJECT_MODEL: &str = "project.chats.model";
    pub const PROJECT_EFFORT: &str = "project.chats.effort";
    pub const PROJECT_MODE: &str = "project.chats.mode";
    pub const PROJECT_SETUP: &str = "project.setup.command";
    pub const DICTATION_WORDS: &str = "dictation.words";
    /// On top of [`DICTATION_WORDS`], not in place of them.
    pub const PROJECT_WORDS: &str = "project.dictation.words";
    pub const ACTIVITY_CLEAR: &str = "device.activity.clear";
    pub const NAME: &str = "device.name";
    pub const UPDATES_CHECK: &str = "device.updates.check";
    pub const UPDATES_AUTOMATIC: &str = "device.updates.automatic";
    pub const NOTIFICATIONS: &str = "device.notifications";
    pub const NOTIFICATIONS_SOUND: &str = "device.notifications.sound";
    pub const STAY_CONNECTED: &str = "device.stayConnected";
    pub const RECEIVE_FILES: &str = "device.files.receive";
    pub const NETWORK_ADDRESSES: &str = "device.network.addresses";
    pub const NETWORK_PORT: &str = "device.network.port";
    pub const UPDATES_KEEP_VERSION: &str = "device.updates.keepVersion";
    pub const APPEARANCE_MODE: &str = "appearance.mode";
    pub const APPEARANCE_BACKDROP: &str = "appearance.backdrop";
    pub const APPEARANCE_COLORS: &str = "appearance.backdropColors";
    pub const APPEARANCE_ALWAYS_ANIMATE: &str = "appearance.alwaysAnimate";
    pub const APPEARANCE_CHAT_TEXT_SIZE: &str = "appearance.chatTextSize";
}

/// No model explains commands for this agent's chats.
pub const HELPER_OFF: &str = "off";
/// The agent's small model; on Pi the chat's own, so none loads besides it.
pub const HELPER_DEFAULT: &str = "default";

/// The agents a chat can start with, as chats store them.
pub const AGENTS: &[&str] = &["claude", "codex", "pi"];
/// The modes (D14) a synced setting may choose, as [`crate::Mode::as_str`]
/// writes them. Not Full access: it is chosen on each device
/// (devices-and-sync.md), so it never arrives by sync.
pub const MODES: &[&str] = &["ask", "auto"];
/// How long Full access lasts, in minutes.
pub const FULL_ACCESS_MINUTES: &[&str] = &["15", "30", "60", "120", "240"];
pub const APPEARANCE_MODES: &[&str] = &["system", "light", "dark"];
pub const BACKDROPS: &[&str] = &["dusk", "ember", "sea", "moss", "graphite", "custom"];
/// Chat text sizes in points, `chat.sizeMin` to `chat.sizeMax` in
/// `chat.sizeStep` (design/tokens/type.tokens.json); the default is
/// `chat.size`. ⌘+ and ⌘− step through them.
pub const CHAT_TEXT_SIZES: &[&str] = &[
    "11", "12", "13", "14", "15", "16", "17", "18", "19", "20", "21", "22",
];

/// What every entry starts from; each sets what differs.
const BASE: SettingDef = SettingDef {
    id: "",
    name: "",
    hint: "",
    search: &[],
    value: ValueType::Bool,
    default: DefaultValue::None,
    place: NEW_CHATS,
    kind: SettingKind::AllDevices,
    class: SettingClass::Normal,
    replaces: None,
    warning: None,
};

const NEW_CHATS: Place = Place {
    page: Page::Chats,
    group: "New chats",
};
const PROJECT_NEW_CHATS: Place = Place {
    page: Page::Project,
    group: "New chats",
};
const PROJECT_BUILDS: Place = Place {
    page: Page::Project,
    group: "Builds",
};
const NAMED: Place = Place {
    page: Page::Device,
    group: "Name",
};
const UPDATES: Place = Place {
    page: Page::Device,
    group: "Updates",
};
const NOTIFY: Place = Place {
    page: Page::Device,
    group: "Notifications",
};
const NETWORK: Place = Place {
    page: Page::Device,
    group: "Network",
};
const FILES: Place = Place {
    page: Page::Device,
    group: "Files",
};
const ACTIVITY: Place = Place {
    page: Page::Device,
    group: "Activity",
};
const LOOK: Place = Place {
    page: Page::Appearance,
    group: "Appearance",
};
const MOTION: Place = Place {
    page: Page::Appearance,
    group: "Motion",
};

const fn project(base: SettingDef, id: &'static str, replaces: &'static str) -> SettingDef {
    SettingDef {
        id,
        default: DefaultValue::None,
        place: PROJECT_NEW_CHATS,
        kind: SettingKind::Project,
        replaces: Some(replaces),
        ..base
    }
}

const AGENT: SettingDef = SettingDef {
    id: id::CHATS_AGENT,
    name: "Agent",
    search: &["claude", "codex", "cli", "local"],
    value: ValueType::Choice(AGENTS),
    default: DefaultValue::Text("claude"),
    ..BASE
};
const MODEL: SettingDef = SettingDef {
    id: id::CHATS_MODEL,
    name: "Model",
    hint: "Empty: the agent's default.",
    search: &["llm"],
    // A local model is its server's ID and its own name, which can be long.
    value: ValueType::Text { max: 240 },
    default: DefaultValue::Text(""),
    ..BASE
};
const EFFORT: SettingDef = SettingDef {
    id: id::CHATS_EFFORT,
    name: "Effort",
    hint: "Empty: the agent's default.",
    search: &["reasoning", "thinking"],
    value: ValueType::Text { max: 40 },
    default: DefaultValue::Text(""),
    ..BASE
};
const MODE: SettingDef = SettingDef {
    id: id::CHATS_MODE,
    name: "Mode",
    hint: "Full access is chosen per chat.",
    search: &["permissions", "ask", "auto", "full access"],
    value: ValueType::Choice(MODES),
    default: DefaultValue::Text("auto"),
    ..BASE
};

/// Which model explains one agent's commands (D30). One menu holds on, off
/// and the model.
const EXPLAIN: SettingDef = SettingDef {
    search: &[
        "explain",
        "explanation",
        "plain language",
        "command",
        "helper",
        "small model",
    ],
    value: ValueType::Text { max: 240 },
    default: DefaultValue::Text(HELPER_DEFAULT),
    place: Place {
        page: Page::Chats,
        group: "Explain commands",
    },
    // It helps the user judge the agent, so an agent has no say in it.
    class: SettingClass::UserOnly,
    ..BASE
};

/// Only phones have it: a computer's app keeps running by itself. Shown and
/// stored nowhere else.
pub const STAY_CONNECTED: SettingDef = SettingDef {
    id: id::STAY_CONNECTED,
    name: "Stay connected in the background",
    hint: "Without it, notifications stop soon after you leave the app.",
    search: &["battery", "background", "notifications", "connection"],
    value: ValueType::Bool,
    default: DefaultValue::Bool(true),
    place: NOTIFY,
    kind: SettingKind::ThisDevice,
    // An agent must not be able to keep its approval cards from arriving.
    class: SettingClass::UserOnly,
    ..BASE
};

/// Names and words that dictation writes as they are here (D40).
const WORDS: SettingDef = SettingDef {
    id: id::DICTATION_WORDS,
    name: "Your words",
    hint: "Names and terms. What sounds like one is always written like this.",
    search: &[
        "vocabulary",
        "dictionary",
        "names",
        "terms",
        "spelling",
        "dictation",
    ],
    value: ValueType::Words { most: 200, max: 60 },
    default: DefaultValue::Empty,
    place: Place {
        page: Page::Dictation,
        group: "Words",
    },
    // They change what the user says, so no agent has a say in them.
    class: SettingClass::UserOnly,
    ..BASE
};

/// Every setting. Order is the order on each page.
pub const REGISTRY: &[SettingDef] = &[
    AGENT,
    MODEL,
    EFFORT,
    MODE,
    SettingDef {
        id: id::GENERAL_HISTORY,
        name: "Share chat history in General",
        hint: "Agents in General, cloud ones too, can read other General chats.",
        search: &["privacy", "history", "collaboration"],
        place: Place {
            page: Page::Chats,
            group: "Privacy",
        },
        class: SettingClass::UserOnly,
        default: DefaultValue::Bool(false),
        ..BASE
    },
    SettingDef {
        id: id::WEB_ACCESS,
        name: "Web access",
        hint: "Agents can search the web and open pages. Commands have network rules of their own.",
        search: &["internet", "search", "browse", "pages", "online"],
        place: Place {
            page: Page::Chats,
            group: "Privacy",
        },
        // An agent must not be able to turn it back on.
        class: SettingClass::UserOnly,
        default: DefaultValue::Bool(true),
        ..BASE
    },
    SettingDef {
        id: id::CHATS_FULL_ACCESS_MINUTES,
        name: "Full access ends after",
        hint: "In minutes. Then the chat goes back to its earlier mode.",
        search: &["full access", "timer", "expire", "minutes", "hour"],
        value: ValueType::Choice(FULL_ACCESS_MINUTES),
        default: DefaultValue::Text("60"),
        place: Place {
            page: Page::Chats,
            group: "While a chat runs",
        },
        // An agent must not be able to keep itself in Full access longer.
        class: SettingClass::UserOnly,
        ..BASE
    },
    SettingDef {
        id: id::EXPLAIN_CLAUDE,
        name: "Claude Code",
        hint: "Says in one line what a command does. It sees only the command and its folder.",
        ..EXPLAIN
    },
    SettingDef {
        id: id::EXPLAIN_CODEX,
        name: "Codex",
        ..EXPLAIN
    },
    SettingDef {
        id: id::EXPLAIN_PI,
        name: "Local models",
        default: DefaultValue::Text(HELPER_OFF),
        ..EXPLAIN
    },
    WORDS,
    project(AGENT, id::PROJECT_AGENT, id::CHATS_AGENT),
    project(MODEL, id::PROJECT_MODEL, id::CHATS_MODEL),
    project(EFFORT, id::PROJECT_EFFORT, id::CHATS_EFFORT),
    project(MODE, id::PROJECT_MODE, id::CHATS_MODE),
    SettingDef {
        id: id::PROJECT_SETUP,
        name: "Setup command",
        hint: "Runs once in each new worktree, inside the sandbox, before the agent starts.",
        search: &["install", "dependencies", "build", "worktree", "prepare"],
        value: ValueType::Command { max: 1000 },
        default: DefaultValue::Text(""),
        place: PROJECT_BUILDS,
        kind: SettingKind::Project,
        class: SettingClass::Sensitive,
        warning: Some(
            "It runs by itself in every new worktree of this project, inside the sandbox.",
        ),
        ..BASE
    },
    SettingDef {
        id: id::PROJECT_WORDS,
        name: "Words for dictation",
        hint: "For this project, on top of your words for all projects.",
        place: Place {
            page: Page::Project,
            group: "Dictation",
        },
        kind: SettingKind::Project,
        ..WORDS
    },
    SettingDef {
        id: id::NAME,
        name: "Name",
        hint: "What your other devices call it. Empty: its name in the system settings.",
        search: &["rename", "device name"],
        value: ValueType::Text { max: 40 },
        default: DefaultValue::Text(""),
        place: NAMED,
        kind: SettingKind::ThisDevice,
        // The user tells devices apart by it before saying yes to one.
        class: SettingClass::UserOnly,
        ..BASE
    },
    // Updates (D32): checks only read the signed feed; installing always
    // takes the user's OK.
    SettingDef {
        id: id::UPDATES_CHECK,
        name: "Check for updates automatically",
        hint: "Once a day. Installs nothing by itself.",
        search: &["update", "version", "new version", "release"],
        value: ValueType::Bool,
        default: DefaultValue::Bool(true),
        place: UPDATES,
        kind: SettingKind::ThisDevice,
        ..BASE
    },
    SettingDef {
        id: id::UPDATES_AUTOMATIC,
        name: "Update on its own",
        hint: "Installs verified updates: a Mac when you quit the app, a server when no chat is working.",
        search: &["automatic", "auto update", "install", "background"],
        value: ValueType::Bool,
        default: DefaultValue::Bool(false),
        place: UPDATES,
        kind: SettingKind::ThisDevice,
        // A standing yes to installs, which only the user gives (D32).
        class: SettingClass::UserOnly,
        ..BASE
    },
    SettingDef {
        id: id::UPDATES_KEEP_VERSION,
        name: "Keep this version",
        hint: "No checks or updates on this device.",
        search: &["pin", "update", "version", "freeze"],
        value: ValueType::Bool,
        default: DefaultValue::Bool(false),
        place: UPDATES,
        kind: SettingKind::ThisDevice,
        // An agent must not be able to hold a device back from fixes.
        class: SettingClass::UserOnly,
        ..BASE
    },
    SettingDef {
        id: id::NOTIFICATIONS,
        name: "Notifications",
        hint: "When a chat needs you, and other news. Never for the chat you're looking at.",
        search: &["alerts", "banner", "approvals"],
        value: ValueType::Bool,
        default: DefaultValue::Bool(true),
        place: NOTIFY,
        kind: SettingKind::ThisDevice,
        // An agent must not be able to hide its approval cards.
        class: SettingClass::UserOnly,
        ..BASE
    },
    #[cfg(target_os = "android")]
    STAY_CONNECTED,
    SettingDef {
        id: id::NOTIFICATIONS_SOUND,
        name: "Play a sound",
        hint: "When something waits for your answer.",
        search: &["notifications", "mute", "silent"],
        value: ValueType::Bool,
        default: DefaultValue::Bool(true),
        place: NOTIFY,
        kind: SettingKind::ThisDevice,
        ..BASE
    },
    // Where this device answers (D9). Only the user decides how far it can
    // be reached.
    SettingDef {
        id: id::NETWORK_ADDRESSES,
        name: "Reachable on",
        hint: "Only your own devices get in, on any network.",
        search: &["network", "address", "ip", "vpn", "listen"],
        value: ValueType::Addresses,
        default: DefaultValue::Empty,
        place: NETWORK,
        kind: SettingKind::ThisDevice,
        class: SettingClass::UserOnly,
        ..BASE
    },
    SettingDef {
        id: id::NETWORK_PORT,
        name: "Port",
        hint: "The old one answers too until Aitvaras restarts, so your other devices can learn the new one.",
        search: &["network", "firewall", "udp", "listen"],
        value: ValueType::Port,
        default: DefaultValue::Number(0),
        place: NETWORK,
        kind: SettingKind::ThisDevice,
        class: SettingClass::UserOnly,
        ..BASE
    },
    SettingDef {
        id: id::RECEIVE_FILES,
        name: "Receive files",
        hint: "From your other devices. Nothing opens or runs by itself.",
        search: &["send", "share", "download", "transfer", "inbox"],
        value: ValueType::Bool,
        default: DefaultValue::Bool(true),
        place: FILES,
        kind: SettingKind::ThisDevice,
        // What this device lets in is the user's word only (D51).
        class: SettingClass::UserOnly,
        ..BASE
    },
    SettingDef {
        id: id::ACTIVITY_CLEAR,
        name: "Clear entries older than",
        hint: "On this device, for good.",
        search: &["delete", "history", "retention", "log", "clean up"],
        value: ValueType::Action,
        place: ACTIVITY,
        kind: SettingKind::ThisDevice,
        // Removes entries for good, so only the user may (D16).
        class: SettingClass::UserOnly,
        ..BASE
    },
    SettingDef {
        id: id::APPEARANCE_MODE,
        name: "Light or dark",
        search: &["theme", "dark mode", "light mode", "match system"],
        value: ValueType::Choice(APPEARANCE_MODES),
        default: DefaultValue::Text("system"),
        place: LOOK,
        kind: SettingKind::ThisDevice,
        ..BASE
    },
    SettingDef {
        id: id::APPEARANCE_BACKDROP,
        name: "Sidebar color",
        hint: "",
        search: &["backdrop", "background", "colors", "gradient"],
        value: ValueType::Choice(BACKDROPS),
        default: DefaultValue::Text("dusk"),
        place: LOOK,
        kind: SettingKind::ThisDevice,
        ..BASE
    },
    SettingDef {
        id: id::APPEARANCE_COLORS,
        name: "Custom colors",
        hint: "The custom backdrop's two colors.",
        search: &["background", "gradient", "color"],
        value: ValueType::ColorPair,
        default: DefaultValue::ColorPair("8296FF", "C49EFF"),
        place: LOOK,
        kind: SettingKind::ThisDevice,
        ..BASE
    },
    SettingDef {
        id: id::APPEARANCE_CHAT_TEXT_SIZE,
        name: "Chat text size",
        hint: "⌘+ and ⌘− in a chat, ⌘0 for the default.",
        search: &["font", "zoom", "bigger", "smaller", "larger", "points"],
        value: ValueType::Choice(CHAT_TEXT_SIZES),
        default: DefaultValue::Text("13"),
        place: LOOK,
        kind: SettingKind::ThisDevice,
        ..BASE
    },
    SettingDef {
        id: id::APPEARANCE_ALWAYS_ANIMATE,
        name: "Play animations even with Reduce Motion",
        hint: "",
        search: &["motion", "reduce motion", "animation"],
        value: ValueType::Bool,
        default: DefaultValue::Bool(false),
        place: MOTION,
        kind: SettingKind::ThisDevice,
        ..BASE
    },
];

/// The entry with this id.
pub fn find(id: &str) -> Option<&'static SettingDef> {
    REGISTRY.iter().find(|def| def.id == id)
}

impl SettingDef {
    /// Whether this version accepts `value` for the setting. A value it
    /// doesn't accept is kept where it's stored and the default applies.
    pub fn accepts(&self, value: &Value) -> bool {
        match (self.value, value) {
            (ValueType::Bool, Value::Bool(_)) => true,
            (ValueType::Choice(choices), Value::String(text)) => choices.contains(&text.as_str()),
            // Never a leading `-`: model and effort go to an agent CLI as
            // arguments, and a synced value must not read as a flag.
            (ValueType::Text { max }, Value::String(text)) => {
                text.chars().count() <= max
                    && !text.chars().any(char::is_control)
                    && !text.starts_with('-')
            }
            (ValueType::Command { max }, Value::String(text)) => {
                text.chars().count() <= max
                    && !text.chars().any(|c| {
                        // No emoji needs its U+FE0F in a command.
                        c.is_control() || crate::hides(c) || c == '\u{fe0f}'
                    })
            }
            (ValueType::ColorPair, Value::Array(colors)) => {
                colors.len() == 2
                    && colors.iter().all(|color| {
                        color.as_str().is_some_and(|hex| {
                            hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit())
                        })
                    })
            }
            (ValueType::Addresses, Value::Array(all)) => {
                all.len() <= 32
                    && all.iter().all(|a| {
                        a.as_str()
                            .and_then(|a| a.parse::<std::net::IpAddr>().ok())
                            .is_some_and(|ip| !ip.is_unspecified() && !ip.is_multicast())
                    })
            }
            (ValueType::Words { most, max }, Value::Array(all)) => {
                all.len() <= most
                    && all.iter().all(|word| {
                        word.as_str().is_some_and(|word| {
                            (2..=max).contains(&word.chars().count())
                                && word.trim() == word
                                && word.chars().any(char::is_alphanumeric)
                                && !word.chars().any(|c| c.is_control() || crate::hides(c))
                        })
                    })
            }
            (ValueType::Port, Value::Number(port)) => port
                .as_u64()
                .is_some_and(|port| port == 0 || (1024..=65535).contains(&port)),
            _ => false,
        }
    }

    /// Whether another device's page of this one leaves it out: it's about
    /// the screen in front of the user (DS29).
    pub fn only_here(&self) -> bool {
        self.place.group == NOTIFY.group
    }

    /// The built-in default, or `None` for an action and for a project
    /// setting that uses the one it replaces.
    pub fn default_value(&self) -> Option<Value> {
        match self.default {
            DefaultValue::Bool(on) => Some(Value::Bool(on)),
            DefaultValue::Text(text) => Some(Value::from(text)),
            DefaultValue::ColorPair(a, b) => Some(Value::from(vec![a, b])),
            DefaultValue::Empty => Some(Value::Array(Vec::new())),
            DefaultValue::Number(n) => Some(Value::from(n)),
            DefaultValue::None => None,
        }
    }

    /// Whether it holds a value (everything but actions).
    pub fn has_value(&self) -> bool {
        self.value != ValueType::Action
    }

    /// Whether an agent may propose a change to it (D16).
    pub fn proposable(&self) -> bool {
        self.class != SettingClass::UserOnly && self.has_value()
    }

    /// Lowercased words search matches against.
    fn haystack(&self) -> String {
        let mut text = format!("{} {}", self.name, self.hint);
        for word in self.search {
            text.push(' ');
            text.push_str(word);
        }
        text.push(' ');
        text.push_str(self.place.page.title());
        text.push(' ');
        text.push_str(self.place.group);
        text.to_lowercase()
    }
}

/// What a search found: a setting, or a page that lists things.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchHit {
    Setting(&'static SettingDef),
    Group(&'static ListedGroup),
    Page(Page),
}

/// A group on a page that the apps fill themselves, with more than one value
/// (agents, dictation), so none of it is in the registry. Search finds it by
/// its heading and by what is in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListedGroup {
    pub page: Page,
    pub title: &'static str,
    pub search: &'static [&'static str],
    /// Only a device that runs agents has it, so a phone shows another's.
    pub runs_agents: bool,
}

/// Every one of them, in the order of the page.
pub const LISTED_GROUPS: &[ListedGroup] = &[
    ListedGroup {
        page: Page::Device,
        runs_agents: true,
        title: "Agents",
        search: &[
            "accounts",
            "sign in",
            "sign out",
            "login",
            "log in",
            "add agent",
            "usage",
        ],
    },
    ListedGroup {
        page: Page::Device,
        runs_agents: true,
        title: "Agent versions",
        search: &["update", "cli", "newest", "previous"],
    },
    ListedGroup {
        page: Page::Device,
        runs_agents: true,
        title: "Model servers",
        search: &["local models", "add server", "address"],
    },
    ListedGroup {
        page: Page::Device,
        runs_agents: true,
        title: "Web search",
        search: &["internet", "search engine", "provider", "key"],
    },
    ListedGroup {
        page: Page::Device,
        runs_agents: false,
        title: "Dictation",
        search: &[
            "speech",
            "voice",
            "microphone",
            "language",
            "transcribe",
            "speak",
            "talk",
        ],
    },
];

/// Settings, groups and pages matching every word of `query`, each word as the
/// start of a word in the name, hint, search words or place. Settings first,
/// in registry order, then groups, then pages. An empty query finds nothing.
pub fn search(query: &str) -> Vec<SearchHit> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return Vec::new();
    }
    let matches = |haystack: &str| {
        words.iter().all(|word| {
            haystack
                .split(|c: char| !c.is_alphanumeric())
                .any(|part| part.starts_with(word.as_str()))
        })
    };
    let mut hits: Vec<SearchHit> = REGISTRY
        .iter()
        .filter(|def| matches(&def.haystack()))
        .map(SearchHit::Setting)
        .collect();
    hits.extend(
        (LISTED_GROUPS.iter())
            .filter(|group| {
                let words = group.search.join(" ");
                matches(&format!("{} {words}", group.title.to_lowercase()))
            })
            .map(SearchHit::Group),
    );
    for page in Page::ALL {
        let mut haystack = page.title().to_lowercase();
        for word in page.search_words() {
            haystack.push(' ');
            haystack.push_str(word);
        }
        if matches(&haystack) {
            hits.push(SearchHit::Page(page));
        }
    }
    hits
}
