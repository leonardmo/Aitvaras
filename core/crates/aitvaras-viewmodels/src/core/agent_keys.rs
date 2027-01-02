//! The agents' own SSH keys across the user's devices (D48): what this device
//! says about them, and answers to cards that need the user's check.

use aitvaras_chat::servers::{KeyAsk, Pick, Prepared, key_asks, prepare};
use aitvaras_model::{ApprovalCard, ApprovalScope};
use aitvaras_ssh_keys::{Approver, ServerId};
use std::sync::Arc;

use aitvaras_store::StoreError;
use aitvaras_store::agent_keys::{
    AgentServer, Checks, Choice, Says, Statement, confirmation, next_at,
};
use tokio::sync::watch;

use super::{Core, RemoteDevice, card_id, unexpected};
use crate::CoreError;
use crate::agent_keys::{
    self, AGENT_KEYS_TOOL, AgentKeysListener, AgentKeysScreen, FoundServer, HardwareKey,
    LoginKeyThere,
};
use crate::remote::join;
use crate::remote::wire::{Action, Reply};
use crate::subscription::{Subscription, spawn};

/// The checks of what devices say, with their keys.
pub(crate) struct KeyChecks;

impl Checks for KeyChecks {
    fn device(&self, signer: &str, cert: &[u8], message: &[u8], sig: &[u8]) -> bool {
        join::check(signer, cert, message, sig)
    }

    fn approval(&self, key: &str, message: &[u8], sig: &[u8]) -> bool {
        Approver::from_text(key).is_ok_and(|key| key.signed(message, sig))
    }

    fn is_key(&self, key: &str) -> bool {
        // As Aitvaras writes it: one key has one text.
        Approver::from_text(key).is_ok_and(|approver| approver.text() == key)
    }

    fn server(&self, server: &AgentServer) -> bool {
        let plain = |text: &str| {
            !text.is_empty()
                && text.len() <= 255
                && !text.starts_with('-')
                && text.bytes().all(|b| b.is_ascii_graphic())
        };
        plain(&server.account)
            && plain(&server.address)
            && server.port != 0
            && !server.keys.is_empty()
            && ServerId::new(&server.account, &server.keys).as_str() == server.id
    }
}

fn needs_check() -> CoreError {
    CoreError::Invalid {
        message: "This needs your fingerprint. Open Aitvaras on a Mac or phone that approves for \
                  the agents' key."
            .into(),
    }
}

/// What the approval key has to sign before `card` gets this answer.
fn needed(card: &ApprovalCard, scope: ApprovalScope) -> Vec<KeyAsk> {
    let asks = key_asks(&card.detail);
    let ApprovalScope::Servers { look, change, .. } = scope else {
        return asks.into_iter().map(|(_, ask)| ask).collect();
    };
    asks.into_iter()
        .filter(|(at, _)| (look | change) & 1u16.checked_shl(*at).unwrap_or(0) != 0)
        .map(|(_, ask)| ask)
        .collect()
}

/// An approval before the user's check, made by the device the user is at from
/// its own list of servers. Nothing in it comes from the card but the request.
#[derive(Debug)]
pub struct PreparedApproval {
    prepared: Prepared,
}

impl PreparedApproval {
    /// What the system's check says: "Let agents use “home” for 8 hours".
    pub fn words(&self) -> String {
        self.prepared.words()
    }

    /// The server as this device has it in its list, for the card's place.
    pub fn place(&self) -> String {
        agent_keys::place(&self.prepared.server)
    }

    /// What the approval key signs, after the check.
    pub fn to_sign(&self) -> Result<Vec<u8>, CoreError> {
        self.prepared.to_sign().map_err(cannot)
    }

    /// The approval, for `approve_with_key` or `approve_servers_with_keys`.
    /// `signature` is the approval key's, as both systems give it (DER).
    pub fn finish(self, signature: &[u8]) -> Result<String, CoreError> {
        self.prepared.finish(signature).map_err(cannot)
    }
}

fn cannot(error: impl std::fmt::Display) -> CoreError {
    CoreError::Invalid {
        message: format!("This can't be approved here: {error}."),
    }
}

impl Core {
    /// Prepares the approval a card asks for (`KeyNeedView::ask`) on this
    /// device, wherever the chat runs.
    pub fn prepare_approval(
        &self,
        ask: &str,
        only_command: bool,
    ) -> Result<PreparedApproval, CoreError> {
        let ask: KeyAsk = serde_json::from_str(ask).map_err(cannot)?;
        let me = self.mesh_link()?.network.local_id().to_hex();
        let pick = match only_command {
            true => Pick::OnlyThisCommand,
            false => Pick::Time,
        };
        let prepared = prepare(&self.store, &me, &ask, pick).map_err(cannot)?;
        Ok(PreparedApproval { prepared })
    }

    /// Answers a card. One that asks for the agents' key needs the user's
    /// approval with it, whoever answers and however: a notification, an older
    /// app and another device's click have none. `on` is the device it was
    /// answered on.
    pub(super) async fn answer_card(
        &self,
        card: &str,
        scope: ApprovalScope,
        approvals: &[String],
        on: Option<String>,
    ) -> Result<(), CoreError> {
        let id = card_id(card)?;
        let asked = self
            .read_blocking(move |conn| aitvaras_store::approvals::get(conn, id))
            .await?
            .ok_or_else(|| CoreError::not_found("card"))?;
        let needed = needed(&asked, scope);
        if needed.is_empty() {
            return Ok(self.engine.approve_on(id, scope, on).await?);
        }
        let servers = self.servers.get().ok_or_else(needs_check)?;
        let mut pairs = Vec::new();
        for ask in &needed {
            let answer = approvals.iter().find(|text| ask.is_answered_by(text));
            pairs.push((ask, answer.ok_or_else(needs_check)?));
        }
        let mut taken: Vec<&KeyAsk> = Vec::new();
        let mut result = Ok(());
        for (ask, approval) in pairs {
            if let Err(error) = servers.take_approval(ask, approval).await {
                result = Err(CoreError::Invalid {
                    message: format!("This approval doesn't count: {error}."),
                });
                break;
            }
            taken.push(ask);
        }
        if result.is_ok() {
            result = (self.engine.approve_on(id, scope, on).await).map_err(Into::into);
        }
        if result.is_err() {
            // Somebody else answered first, or one of several didn't count.
            for ask in taken {
                servers.drop_approval(ask).await;
            }
        }
        result
    }

    /// The answer to a card for one command, with the user's approval of the
    /// agents' key.
    pub async fn approve_with_key(&self, card: &str, approval: String) -> Result<(), CoreError> {
        self.approve_with_key_on(card, approval, None).await
    }

    pub(crate) async fn approve_with_key_on(
        &self,
        card: &str,
        approval: String,
        on: Option<String>,
    ) -> Result<(), CoreError> {
        self.answer_card(card, ApprovalScope::Once, &[approval], on)
            .await
    }

    /// This device's login key is in its secure hardware, by its public point
    /// (65 bytes). Without one it is a new one in memory after each start.
    pub fn set_login_key(&self, point: &[u8], key: Arc<dyn HardwareKey>) -> Result<(), CoreError> {
        let public = Approver::from_point(point).map_err(cannot)?;
        let key = Arc::new(LoginKeyThere { public, key });
        self.server_tools()?.set_login_key(key);
        Ok(())
    }

    /// Settings → Agent keys.
    pub fn subscribe_agent_keys(&self, listener: Arc<dyn AgentKeysListener>) -> Subscription {
        let (_keep, request) = watch::channel(());
        let me = (self.link.get()).map(|link| link.network.local_id().to_hex());
        spawn(
            &self.runtime,
            AgentKeysScreen {
                listener,
                me: me.unwrap_or_default(),
            },
            self.store.clone(),
            request,
            self.frame,
            self.metrics.clone(),
        )
    }

    /// Says something about the agents' keys on all of the user's devices, in
    /// this device's name.
    async fn say_about_agent_keys(&self, says: Says) -> Result<(), CoreError> {
        let mesh = self.mesh_link()?;
        let me = mesh.network.local_id().to_hex();
        let (about, by) = (says.clone(), me.clone());
        let now = self.store.now_ms();
        let at = self
            .read_blocking(move |conn| next_at(conn, &about, &by, now))
            .await?;
        let statement = Statement::new(says, &me, at);
        let signed = (mesh.network.sign(&statement.message()?))
            .ok_or(StoreError::Refused("this device can't sign"))?;
        let statement = statement.sign_with(&signed.certificate, &signed.signature);
        if !statement.holds(&KeyChecks) {
            return Err(cannot("something in it isn't valid"));
        }
        let id = self.store.ids().new_uuid();
        let input = self.agent_keys.say(id, statement);
        let done = self.user_call(AGENT_KEYS_TOOL, input, None, None).await;
        // Gone, also when the call never took it.
        self.agent_keys.take(id);
        done
    }

    /// This device has an approval key in its secure hardware, by its public
    /// point; `None` turns it off. Another one confirms it, if there is any.
    pub async fn set_approval_key(&self, point: Option<Vec<u8>>) -> Result<(), CoreError> {
        let key = point
            .map(|point| Approver::from_point(&point).map(|key| key.text()))
            .transpose()
            .map_err(|error| CoreError::Invalid {
                message: error.to_string(),
            })?;
        self.say_about_agent_keys(Says::Key { key }).await
    }

    /// The user confirmed here that `key` of `device` may approve, too. The
    /// signature (DER) is by this device's approval key, after the check, over
    /// [`aitvaras_store::agent_keys::confirmation`].
    pub async fn confirm_approval_key(
        &self,
        device: &str,
        key: &str,
        signature: &[u8],
    ) -> Result<(), CoreError> {
        let says = Says::Confirm {
            device: device.to_ascii_lowercase(),
            key: key.to_owned(),
            proof: signature.iter().map(|b| format!("{b:02x}")).collect(),
        };
        self.say_about_agent_keys(says).await
    }

    /// The bytes this device's approval key signs to confirm another one.
    pub fn approval_key_confirmation(&self, device: &str, key: &str) -> Vec<u8> {
        confirmation(&device.to_ascii_lowercase(), key)
    }

    /// Adds a server for the agents' key, as [`Self::look_up_agent_server`]
    /// found it here or on another device.
    pub async fn add_agent_server(&self, entry: &str) -> Result<(), CoreError> {
        let server: AgentServer = serde_json::from_str(entry).map_err(cannot)?;
        let (id, name) = (server.id.clone(), server.name.clone());
        self.set_agent_server(server, false).await?;
        let there = self
            .read_blocking(move |conn| aitvaras_store::agent_keys::server(conn, &id))
            .await?;
        // Its name was taken, or another device's entry for it stands.
        if there.is_none_or(|server| server.name != name) {
            return Err(CoreError::Invalid {
                message: format!("There is a server called {name} already, or this one is there."),
            });
        }
        Ok(())
    }

    pub async fn remove_agent_server(&self, server: &str) -> Result<(), CoreError> {
        let id = server.to_owned();
        let entry = self
            .read_blocking(move |conn| aitvaras_store::agent_keys::server(conn, &id))
            .await?
            .ok_or_else(|| CoreError::not_found("server"))?;
        let id = entry.id.clone();
        self.set_agent_server(entry, true).await?;
        let left = self
            .read_blocking(move |conn| aitvaras_store::agent_keys::server(conn, &id))
            .await?;
        if left.is_some() {
            return Err(CoreError::Invalid {
                message: "Remove it on the device that added it, or turn the agents' key off for \
                          it here."
                    .into(),
            });
        }
        Ok(())
    }

    fn server_tools(&self) -> Result<&aitvaras_chat::servers::ServerTools, CoreError> {
        self.servers.get().ok_or_else(|| CoreError::Invalid {
            message: "No chats run on this device.".into(),
        })
    }

    /// A server this device knows by `name`, to be added.
    pub async fn look_up_agent_server(&self, name: &str) -> Result<FoundServer, CoreError> {
        let found = self.find_agent_server(name).await?;
        self.show_agent_server(&found)
    }

    pub(crate) async fn find_agent_server(&self, name: &str) -> Result<AgentServer, CoreError> {
        let found = self.server_tools()?.look_up(name.trim()).await;
        found.map_err(|message| CoreError::Invalid { message })
    }

    /// With the lines this device's list of approval devices gives.
    pub(crate) fn show_agent_server(&self, found: &AgentServer) -> Result<FoundServer, CoreError> {
        let me = (self.link.get()).map(|link| link.network.local_id().to_hex());
        agent_keys::found(&self.store, &me.unwrap_or_default(), found)
    }

    /// Asks for the approval of one sign-in from this device, which
    /// [`Self::test_agent_key`] takes: for `prepare_approval`, "only this
    /// command".
    pub fn ask_agent_key_test(&self, server: &str) -> Result<String, CoreError> {
        let ask = self.server_tools()?.ask_test(server);
        let ask = ask.map_err(|message| CoreError::Invalid { message })?;
        serde_json::to_string(&ask).map_err(cannot)
    }

    /// Signs in there once with the agents' key. An error says what is wrong.
    pub async fn test_agent_key(&self, ask: &str, approval: &str) -> Result<(), CoreError> {
        let ask: KeyAsk = serde_json::from_str(ask).map_err(cannot)?;
        let tested = self.server_tools()?.test(&ask, approval).await;
        tested.map_err(|message| CoreError::Invalid { message })
    }

    /// Whose key agents use on a server, for how long one approval is (seconds;
    /// `None` until turned off), and whether each sign-in notifies.
    pub async fn set_agent_key_use(
        &self,
        server: &str,
        agents_key: bool,
        seconds: Option<u64>,
        notify: bool,
    ) -> Result<(), CoreError> {
        let choice = Choice {
            agents_key,
            seconds,
            notify,
        };
        self.choose_agent_key(server, choice).await
    }

    /// Adds a server for the agents' key, or removes it.
    pub async fn set_agent_server(&self, server: AgentServer, gone: bool) -> Result<(), CoreError> {
        self.say_about_agent_keys(Says::Server { server, gone })
            .await
    }

    /// Whose key agents use on a server, and for how long one approval is.
    pub async fn choose_agent_key(&self, server: &str, choice: Choice) -> Result<(), CoreError> {
        let server = server.to_owned();
        self.say_about_agent_keys(Says::Choice { server, choice })
            .await
    }
}

/// On the device that runs the chats, which knows the server and signs in.
impl RemoteDevice {
    /// A server that device knows by `name`. `here` is the device the user is
    /// at: the lines are from its own list of approval devices.
    pub async fn look_up_agent_server(
        &self,
        here: &Core,
        name: &str,
    ) -> Result<FoundServer, CoreError> {
        let name = name.to_owned();
        match self.act(Action::LookUpAgentServer { name }).await? {
            Reply::AgentServer { server } if KeyChecks.server(&server) => {
                here.show_agent_server(&server)
            }
            _ => Err(unexpected()),
        }
    }

    pub async fn ask_agent_key_test(&self, server: &str) -> Result<String, CoreError> {
        let server = server.to_owned();
        match self.act(Action::AskAgentKeyTest { server }).await? {
            Reply::AgentKeyTest { ask } => Ok(ask),
            _ => Err(unexpected()),
        }
    }

    pub async fn test_agent_key(&self, ask: &str, approval: &str) -> Result<(), CoreError> {
        self.done(Action::TestAgentKey {
            ask: ask.to_owned(),
            approval: approval.to_owned(),
        })
        .await
    }
}
