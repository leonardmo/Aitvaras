//! The agents' own SSH keys across the user's devices (D48): what this device
//! says about them, and answers to cards that need the user's check.

use aitvaras_chat::servers::{KeyAsk, Pick, Prepared, key_asks, prepare};
use aitvaras_model::{ApprovalCard, ApprovalScope};
use aitvaras_ssh_keys::{Approver, ServerId};
use aitvaras_store::agent_keys::{AgentServer, Checks, Choice, Says, Statement, next_at};
use aitvaras_store::{StoreError, WriteCtx};

use super::{Core, card_id};
use crate::CoreError;
use crate::remote::join;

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
        let server = &self.prepared.server;
        let port = match server.port {
            22 => String::new(),
            port => format!(", port {port}"),
        };
        format!("{}@{}{port}", server.account, server.address)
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

    /// Says something about the agents' keys on all of the user's devices, in
    /// this device's name.
    async fn say_about_agent_keys(&self, says: Says) -> Result<(), CoreError> {
        let mesh = self.mesh_link()?;
        let (network, me) = (mesh.network.clone(), mesh.network.local_id().to_hex());
        self.store
            .write(move |ctx: &mut WriteCtx<'_>| {
                let at = next_at(ctx.conn(), &says, &me, ctx.now_ms())?;
                let statement = Statement::new(says, &me, at);
                let signed = network
                    .sign(&statement.message()?)
                    .ok_or(StoreError::Refused("this device can't sign"))?;
                let statement = statement.sign_with(&signed.certificate, &signed.signature);
                ctx.say_about_agent_keys(&statement)?;
                ctx.settle_agent_keys(&KeyChecks)
            })
            .await?;
        Ok(())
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
