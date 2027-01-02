//! Servers where agents sign in with their own key (D48,
//! `docs/features/areas.md`, "The agents' own keys").
//!
//! The device that runs the chat asks for an approval ([`KeyAsk`], on the
//! card), takes only the one it asked for ([`super::ServerTools::take_approval`])
//! and signs in with it. The device the user is at looks the server up itself
//! and writes what its approval key signs ([`prepare`]).

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use aitvaras_model::{ChatId, ToolError};
use aitvaras_ssh_keys::agent::{LoginKey, MemoryKey};
use aitvaras_ssh_keys::certificate::{self, Allows, Draft, LONGEST, Request, USUAL, check};
use aitvaras_ssh_keys::{Approver, KeyError, ServerId};
use aitvaras_store::agent_keys::{self, AgentServer, Held};
use aitvaras_store::{Store, StoreError};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::ssh::{Found, Place, SignIn};
use super::{failed, store_failed};

/// The most requests that wait at once; the oldest go first.
const MOST_WAITING: usize = 200;

/// What the test of a server runs there.
pub(super) const TEST: &str = "true";

/// Where a card's input has what the approval key is asked for.
pub(super) const ASKED: &str = "agents_key";

/// What a card asks the approval key for. Nothing in it is shown as it is:
/// the device that signs looks the server up.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyAsk {
    number: u64,
    server: ServerId,
    login: String,
    seconds: u64,
    /// On a card for a single command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    command: Option<String>,
}

/// What the user allows with one check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    Time,
    OnlyThisCommand,
}

impl KeyAsk {
    pub(super) fn number(&self) -> u64 {
        self.number
    }

    /// The name its approval is kept under.
    pub(super) fn id(&self) -> String {
        format!("{:016x}", self.number)
    }

    pub(super) fn server(&self) -> &str {
        self.server.as_str()
    }

    pub(super) fn seconds(&self) -> u64 {
        self.seconds
    }

    pub(super) fn is_for_a_command(&self) -> bool {
        self.command.is_some()
    }

    /// Whether `approval` is for this request, by its number. What it allows
    /// is checked when it is taken.
    pub fn is_answered_by(&self, approval: &str) -> bool {
        certificate::read(approval).is_ok_and(|answer| answer.serial() == self.number)
    }

    fn request(&self, pick: Pick) -> Option<Request> {
        let allows = match pick {
            Pick::Time => Allows::Time {
                seconds: self.seconds,
            },
            Pick::OnlyThisCommand => Allows::Command {
                command: self.command.clone()?,
            },
        };
        Some(Request {
            number: self.number,
            server: self.server.clone(),
            login: self.login.clone(),
            allows,
        })
    }
}

/// What a card with this input asks the approval key for, each with its
/// server's place on the card.
pub fn key_asks(input: &str) -> Vec<(u32, KeyAsk)> {
    let Ok(input) = serde_json::from_str::<Value>(input) else {
        return Vec::new();
    };
    let several = input["servers"].as_array().into_iter().flatten();
    // A card for a command has one, and no list.
    (0..)
        .zip(several)
        .chain([(0, &input)])
        .filter_map(|(at, ask)| Some((at, serde_json::from_value(ask[ASKED].clone()).ok()?)))
        .collect()
}

/// Ready for the check: what to show, and what the approval key then signs.
#[derive(Debug)]
pub struct Prepared {
    /// As this device has it in its own list.
    pub server: AgentServer,
    pub allows: Allows,
    draft: Draft,
}

impl Prepared {
    /// What the approval key signs, after the user's check.
    pub fn to_sign(&self) -> Result<Vec<u8>, KeyError> {
        self.draft.to_sign()
    }

    /// What the system's check says, from this device's own list.
    pub fn words(&self) -> String {
        let server = &self.server.name;
        match &self.allows {
            Allows::Time { seconds } => {
                let time = super::time_words(*seconds);
                format!("Let agents use “{server}” for {time}")
            }
            Allows::Command { .. } => format!("Let agents run one command on “{server}”"),
        }
    }

    /// The approval, with that signature (DER).
    pub fn finish(self, signature: &[u8]) -> Result<String, KeyError> {
        self.draft.finish(signature)
    }
}

/// Why this device doesn't sign.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CannotSign {
    #[error("this device can't approve for the agents' key")]
    NoKey,
    #[error("this device doesn't have that server in its list")]
    UnknownServer,
    #[error("this can't be approved")]
    Ask,
    #[error("Aitvaras can't read its own settings right now")]
    Store,
}

/// Prepares the approval of `ask` by the device `me`, for the user's check.
pub fn prepare(store: &Store, me: &str, ask: &KeyAsk, pick: Pick) -> Result<Prepared, CannotSign> {
    let (keys, server) = store
        .read(|conn| {
            let server = agent_keys::server(conn, ask.server.as_str())?;
            Ok((agent_keys::approval_keys(conn)?, server))
        })
        .map_err(|_| CannotSign::Store)?;
    let key = keys
        .iter()
        .find(|key| key.counts && key.device.eq_ignore_ascii_case(me))
        .ok_or(CannotSign::NoKey)?;
    let approver = Approver::from_text(&key.key).map_err(|_| CannotSign::NoKey)?;
    // Its ID again from what this device shows, so that the two can't differ.
    let server = server
        .filter(|server| ServerId::new(&server.account, &server.keys) == ask.server)
        .ok_or(CannotSign::UnknownServer)?;
    let request = ask.request(pick).ok_or(CannotSign::Ask)?;
    if let Allows::Command { command } = &request.allows
        && crate::github::hides(command)
    {
        return Err(CannotSign::Ask);
    }
    let allows = request.allows.clone();
    let now = store.now_ms() / 1000;
    let draft = Draft::new(request, approver, now).map_err(|_| CannotSign::Ask)?;
    Ok(Prepared {
        server,
        allows,
        draft,
    })
}

/// An approval this device waits for.
#[derive(Debug)]
struct Waiting {
    at: u64,
    chat: ChatId,
    server: String,
    place: String,
    ask: KeyAsk,
}

/// The login key and the approvals this device waits for.
#[derive(Debug, Default)]
pub(super) struct AgentKeys {
    login: Mutex<Option<Arc<dyn LoginKey>>>,
    waiting: Mutex<(u64, HashMap<u64, Waiting>)>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl AgentKeys {
    pub fn set_login(&self, key: Arc<dyn LoginKey>) {
        *lock(&self.login) = Some(key);
    }

    /// This device's login key. Without secure hardware it is a new one after
    /// each start, which nobody can read from a file.
    pub fn login(&self) -> Result<Arc<dyn LoginKey>, KeyError> {
        let mut login = lock(&self.login);
        if let Some(key) = &*login {
            return Ok(Arc::clone(key));
        }
        let key: Arc<dyn LoginKey> = Arc::new(MemoryKey::new()?);
        *login = Some(Arc::clone(&key));
        Ok(key)
    }

    fn login_text(&self) -> Result<String, KeyError> {
        let key = self.login()?.public();
        aitvaras_ssh_keys::PublicKey::from(key.key_data().clone())
            .to_openssh()
            .map_err(|_| KeyError::Key)
    }

    /// The approvals of `chat` that sign in at `place` now.
    pub fn held(
        &self,
        store: &Store,
        chat: ChatId,
        server: &str,
        place: &Place,
    ) -> Result<Vec<Held>, ToolError> {
        let login = self.login_text().map_err(|_| no_key())?;
        let now = store.now_ms() / 1000;
        let held = store
            .read(|conn| agent_keys::held(conn, chat, server, &login, now))
            .map_err(store_failed)?;
        let fits = |held: &Held| {
            serde_json::from_str(&held.place).is_ok_and(|at: Place| at.still(place).is_some())
        };
        Ok(held.into_iter().filter(fits).collect())
    }

    /// Asks for an approval, if `place` needs one that `chat` doesn't have.
    /// `command` is the one it may be for alone.
    pub fn ask(
        &self,
        store: &Store,
        chat: ChatId,
        server: &str,
        place: &Place,
        command: Option<&str>,
    ) -> Result<Option<KeyAsk>, ToolError> {
        let SignIn::Agents { server: id } = &place.sign_in else {
            return Ok(None);
        };
        let held = self.held(store, chat, server, place)?;
        if held.iter().any(|held| held.command.is_none()) {
            return Ok(None);
        }
        let choice = store
            .read(|conn| agent_keys::choice(conn, id.as_str()))
            .map_err(store_failed)?;
        // "Until I turn it off" asks again when the longest one ended.
        let seconds = choice
            .map_or(USUAL, |choice| choice.seconds.unwrap_or(LONGEST))
            .clamp(60, LONGEST);
        let login = self.login().map_err(|_| no_key())?.public();
        let request = Request::new(id.clone(), &login, Allows::Time { seconds });
        let request = request.map_err(|_| no_key())?;
        let ask = KeyAsk {
            number: request.number,
            server: request.server,
            login: request.login,
            seconds,
            command: command.map(str::to_owned),
        };
        let place = serde_json::to_string(place).map_err(|error| failed(error.to_string()))?;
        self.wait_for(chat, server, place, &ask);
        Ok(Some(ask))
    }

    fn wait_for(&self, chat: ChatId, server: &str, place: String, ask: &KeyAsk) {
        let mut waiting = lock(&self.waiting);
        waiting.0 += 1;
        let at = waiting.0;
        if waiting.1.len() >= MOST_WAITING {
            let oldest = waiting.1.values().min_by_key(|one| one.at);
            let oldest = oldest.map(|one| one.ask.number);
            oldest.and_then(|number| waiting.1.remove(&number));
        }
        waiting.1.insert(
            ask.number,
            Waiting {
                at,
                chat,
                server: server.to_owned(),
                place,
                ask: ask.clone(),
            },
        );
    }

    /// The card is gone: no answer to it counts any more.
    pub fn forget(&self, ask: &KeyAsk) {
        lock(&self.waiting).1.remove(&ask.number);
    }

    /// Checks the approval `text` for the request `number` and keeps it. Each
    /// request gets one.
    pub async fn take(&self, store: &Store, number: u64, text: &str) -> Result<(), KeyError> {
        let held = self.checked(store, number, text)?;
        // It counts only if its approver still does, in the same step.
        store
            .write(move |ctx| agent_keys::hold(ctx, &held))
            .await
            .map_err(|_| KeyError::Signer)
    }

    /// Asks for the approval of one sign-in at the server `id`, which runs
    /// [`TEST`]. It belongs to no chat and is never kept.
    pub fn ask_test(&self, store: &Store, id: &str) -> Result<KeyAsk, String> {
        let server = (store.read(|conn| agent_keys::server(conn, id)))
            .map_err(|error| store_failed(error).to_string())?
            .ok_or("This server isn't in the list any more.")?;
        let id = ServerId::try_from(server.id).map_err(|error| error.to_string())?;
        let login = self.login().map_err(|error| error.to_string())?.public();
        let command = TEST.to_owned();
        let request = Request::new(id, &login, Allows::Command { command });
        let request = request.map_err(|error| error.to_string())?;
        let ask = KeyAsk {
            number: request.number,
            server: request.server,
            login: request.login,
            seconds: 0,
            command: Some(TEST.to_owned()),
        };
        self.wait_for(ChatId(uuid::Uuid::nil()), &server.name, String::new(), &ask);
        Ok(ask)
    }

    /// The approval `text`, if it is the one asked for. Each request gets one.
    pub fn checked(&self, store: &Store, number: u64, text: &str) -> Result<Held, KeyError> {
        let keys = store
            .read(agent_keys::approval_keys)
            .map_err(|_| KeyError::Signer)?;
        let counting: Vec<_> = (keys.into_iter())
            .filter(|key| key.counts)
            .filter_map(|key| Some((Approver::from_text(&key.key).ok()?, key)))
            .collect();
        let approvers: Vec<_> = counting.iter().map(|(key, _)| key.clone()).collect();
        let now = store.now_ms() / 1000;
        {
            let mut all = lock(&self.waiting);
            let waiting = all.1.get(&number).ok_or(KeyError::Mismatch)?;
            let (checked, command) = [Pick::Time, Pick::OnlyThisCommand]
                .into_iter()
                .filter_map(|pick| waiting.ask.request(pick))
                .map(|request| {
                    let checked = check(text, &request, &approvers, now)?;
                    let command = match request.allows {
                        Allows::Command { command } => Some(command),
                        Allows::Time { .. } => None,
                    };
                    Ok((checked, command))
                })
                // The reason of the last one says the least; any will do.
                .reduce(|first, second| first.or(second))
                .unwrap_or(Err(KeyError::Mismatch))?;
            let (_, by) = counting
                .iter()
                .find(|(key, _)| *key == checked.approver)
                .ok_or(KeyError::Signer)?;
            let held = Held {
                number: waiting.ask.id(),
                chat: waiting.chat,
                server: waiting.server.clone(),
                place: waiting.place.clone(),
                certificate: text.to_owned(),
                login: waiting.ask.login.clone(),
                approver: by.device.clone(),
                approver_key: by.key.clone(),
                ends: checked.ends,
                command,
            };
            all.1.remove(&number);
            Ok(held)
        }
    }
}

pub(super) fn no_key() -> ToolError {
    failed("This device can't make a key for the agents.")
}

/// Whose key signs in at `found`, by what the user set up. Where it is the
/// agents', nothing makes it the user's again but the user's own switch.
pub(super) fn whose_key(store: &Store, name: &str, found: Found) -> Result<Found, String> {
    let read = store.read(|conn| {
        let mut on = Vec::new();
        for server in agent_keys::servers(conn)? {
            if agent_keys::choice(conn, &server.id)?.is_some_and(|choice| choice.agents_key) {
                on.push(server);
            }
        }
        Ok::<_, StoreError>(on)
    });
    let on = read.map_err(|error| store_failed(error).to_string())?;
    let place = &found.place;
    let (same_user, same_keys): (Vec<_>, Vec<_>) = (
        on.iter().filter(|one| one.account == place.user).collect(),
        on.iter()
            .filter(|one| !one.keys.is_disjoint(&place.keys))
            .collect(),
    );
    let Some(server) = same_keys.iter().find(|one| one.account == place.user) else {
        // The same server with another key: what the user set up for it there
        // doesn't fit any more, and that is no reason to take their own key.
        let was = same_user
            .iter()
            .any(|one| one.port == place.port && one.address.eq_ignore_ascii_case(&place.address));
        if was && !place.keys.is_empty() {
            return Err(format!(
                "{name} is set up for the agents' own key, but its host key isn't the one from \
                 then. Aitvaras doesn't use the user's own key instead. Tell the user: in Settings, \
                 under Agent keys, they can set the server up again or turn the agents' key off \
                 for it."
            ));
        }
        return Ok(found);
    };
    by_agents_key(name, found, server)
}

/// `found` with the agents' key for `server`, which it has to be.
pub(super) fn by_agents_key(
    name: &str,
    mut found: Found,
    server: &AgentServer,
) -> Result<Found, String> {
    let place = &found.place;
    if place.user != server.account || place.keys.is_disjoint(&server.keys) {
        return Err(format!(
            "This device doesn't know {name} as that server: its user or host key differs."
        ));
    }
    if !found.direct {
        return Err(format!(
            "{name} is reached through another machine, where the agents' own key doesn't work \
             yet. Aitvaras doesn't use the user's own key instead. Tell the user."
        ));
    }
    let id = ServerId::try_from(server.id.clone())
        .map_err(|_| "Aitvaras can't read its own settings right now.".to_owned())?;
    let keys: BTreeSet<_> = (place.keys.intersection(&server.keys))
        .filter(|key| is_bound(key))
        .cloned()
        .collect();
    if keys.is_empty() {
        return Err(format!(
            "{name} has no Ed25519 or ECDSA P-256 host key that this device knows. The agents' \
             own key needs one. Tell the user."
        ));
    }
    found.place.keys = keys;
    found.place.sign_in = SignIn::Agents { server: id };
    Ok(found)
}

/// `found` as an entry of the list, for the user to look at.
pub(super) fn as_entry(name: &str, found: &Found) -> Result<AgentServer, String> {
    let place = &found.place;
    if place.keys.is_empty() {
        return Err(format!(
            "This device has never connected to {name}. Connect to it once with ssh in a \
             terminal there, and check its key."
        ));
    }
    let server = AgentServer {
        id: ServerId::new(&place.user, &place.keys).as_str().into(),
        name: name.to_owned(),
        account: place.user.clone(),
        address: place.address.clone(),
        port: place.port,
        keys: place.keys.clone(),
    };
    by_agents_key(name, found.clone(), &server)?;
    Ok(server)
}

/// Whether the login key can tell that it talks to the server with `key`.
fn is_bound(key: &str) -> bool {
    ["ssh-ed25519 ", "ecdsa-sha2-nistp256 "]
        .iter()
        .any(|kind| key.starts_with(kind))
}
