//! D34. Send only an offer to paired devices. The owning chat fetches
//! the body back over an authenticated connection. No mesh-wide body log.
use super::Core;
use crate::{
    CoreError,
    remote::wire::{AppMessage, Reply},
};
use aitvaras_contain::supervised;
use aitvaras_mesh::DeviceId;
use aitvaras_model::{
    ChatId, Grant, InvocationId, Mode, ProjectId, Provenance, Risk, StorageMode, Tool,
    ToolDefinition, ToolError, ToolOutput, Trigger,
    conversation::{self, Draft, Message, Status},
};
use aitvaras_policy::{CallResult, ToolCall};
use aitvaras_store::restricted::{self, Access};
use aitvaras_store::{StoreError, chats, conversation as mail, devices, mirrors, ops};
use aitvaras_tools::{AitvarasTool, LaunchContext};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::{Arc, Weak};
use std::time::Duration;
use uuid::Uuid;

#[derive(Debug)]
pub struct MessageTool(Weak<Core>);
impl MessageTool {
    pub fn new(core: &Arc<Core>) -> Self {
        Self(Arc::downgrade(core))
    }
}
impl AitvarasTool for MessageTool {
    fn for_launch(&self, launch: &LaunchContext) -> Option<Arc<dyn Tool>> {
        Some(Arc::new(SendMessage {
            core: self.0.clone(),
            source: launch.chat?,
            project: launch.project?,
            definition: conversation::definition(),
            state: launch.state.clone(),
        }))
    }
}
#[derive(Debug)]
struct SendMessage {
    core: Weak<Core>,
    source: ChatId,
    project: ProjectId,
    definition: ToolDefinition,
    state: tokio::sync::watch::Receiver<aitvaras_tools::CallState>,
}
fn unavailable() -> ToolError {
    ToolError::Failed("Conversation unavailable".into())
}
impl SendMessage {
    fn parse(&self, input: &Value) -> Option<Draft> {
        let draft: Draft = serde_json::from_value(input.clone()).ok()?;
        // Only the app writes about a subchat; an agent can't claim to.
        (draft.topic.is_none()
            && draft.valid(self.source)
            && self.state.has_changed().is_ok()
            && self.state.borrow().turn.is_some())
        .then_some(draft)
    }
}
#[async_trait]
impl Tool for SendMessage {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }
    fn describe(&self, _: &Value) -> String {
        self.definition.title.clone()
    }

    /// A connection between two chats, or across the project (D34).
    fn remembers(&self) -> bool {
        true
    }

    async fn conversation_pair(&self, input: &Value) -> Result<Option<(Grant, String)>, ToolError> {
        let d = self.parse(input).ok_or_else(unavailable)?;
        let core = self.core.upgrade().ok_or_else(unavailable)?;
        let (project, a, b) = (self.project, self.source, d.chat);
        let here = core.device_id();
        let reply = d.reply_to;
        let (source, known, prior) = core.read_blocking(move |c| {
            let source = chats::get(c, a)?
                .filter(|r| r.project == project && r.status.is_active() && !r.archived)
                .ok_or(StoreError::Refused("Inactive sender"))?;
            let local = chats::get(c,b)?;
            let storage = ops::presence_storage(c,project)?
                .ok_or(StoreError::Refused("Unknown project"))?;
            if matches!(storage, StorageMode::OneDevice{device} if Some(&device)!=here.as_ref() || local.is_none())
                || mirrors::is_deleted(c,b)? {
                return Err(StoreError::Refused("Invalid project"));
            }
            if let Some(id) = reply {
                let (_, original) = mail::find(c,a,id)?.ok_or(StoreError::NotFound("message"))?;
                if original.source != b || original.draft.chat != a || original.status != Status::Received {
                    return Err(StoreError::Refused("Unknown reply reference"));
                }
            }
            let target = local.or(mirrors::get(c,b)?.map(|m|m.record()));
            if target.as_ref().is_some_and(|r| r.project!=project || r.archived) {
                return Err(StoreError::Refused("Invalid recipient"));
            }
            let connected = ops::has_grant(c,&conversation::grants(project,a,b)[0])?;
            let known = connected || reply.is_some() || mail::known_contact(c,a,b)?;
            Ok((source.title, target.map(|r|r.title), known))
        }).await.map_err(|_|unavailable())?;
        let target = match known {
            Some(title) => title,
            None if prior => b.to_string(),
            None => core
                .resolve_chat(project, b)
                .await
                .ok_or_else(unavailable)?,
        };
        let summary = format!(
            "Allow messages both ways between {:?} ({a}) and {:?} ({b})? Project access includes future chats.",
            source, target
        );
        Ok(Some((
            conversation::grants(project, a, b)[0].clone(),
            summary,
        )))
    }
    async fn stands_under(&self, input: &Value) -> bool {
        let (Some(draft), Some(core)) = (self.parse(input), self.core.upgrade()) else {
            return false;
        };
        let (a, b) = (self.source, draft.chat);
        core.read_blocking(move |c| {
            Ok(aitvaras_store::subchats::is_under(c, a, b)?
                || aitvaras_store::subchats::is_under(c, b, a)?)
        })
        .await
        .unwrap_or(false)
    }
    async fn run(&self, input: Value) -> Result<ToolOutput, ToolError> {
        let draft = self.parse(&input).ok_or_else(unavailable)?;
        let core = self.core.upgrade().ok_or_else(unavailable)?;
        let (source, project, target) = (self.source, self.project, draft.chat);
        let permission = core
            .read_blocking(move |conn| {
                mail::permission(conn, project, source, target, None)?
                    .ok_or(StoreError::Refused("No connection"))
            })
            .await
            .map_err(|_| unavailable())?;
        if self.parse(&input).is_none() {
            return Err(unavailable());
        }
        let id = core.store.ids().new_uuid();
        let message = Message {
            id,
            source,
            project,
            draft,
            permission,
            status: Status::Queued,
            reported: false,
            dispatched: false,
        };
        core.chats
            .store_message(source, message, false)
            .await
            .map_err(|_| unavailable())?;
        core.mail_ready.notify_one();
        Ok(ToolOutput {
            summary: json!({"queued":id}).to_string(),
            detail: None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offer {
    id: Uuid,
    pub(super) source: ChatId,
    pub(super) target: ChatId,
    project: ProjectId,
    permission: String,
}
impl From<&Message> for Offer {
    fn from(m: &Message) -> Self {
        Self {
            id: m.id,
            source: m.source,
            target: m.draft.chat,
            project: m.project,
            permission: m.permission.clone(),
        }
    }
}
#[derive(Debug)]
struct Receive {
    core: Weak<Core>,
    message: Message,
    /// Its sender is a restricted chat.
    restricted: bool,
    definition: ToolDefinition,
}
#[async_trait]
impl Tool for Receive {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }
    fn describe(&self, _: &Value) -> String {
        format!(
            "Receive message from {} in {}",
            self.message.source, self.message.draft.chat
        )
    }
    async fn run(&self, _: Value) -> Result<ToolOutput, ToolError> {
        let core = self.core.upgrade().ok_or_else(unavailable)?;
        let status = core
            .chats
            .store_message(
                self.message.draft.chat,
                self.message.clone(),
                self.restricted,
            )
            .await
            .map_err(|_| unavailable())?;
        Ok(ToolOutput {
            summary: json!(status).to_string(),
            detail: None,
        })
    }
}

impl Core {
    pub(super) fn start_mail(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let ready = self.mail_ready.clone();
        self.runtime.spawn(supervised(move || {
            let (weak, ready) = (weak.clone(), ready.clone());
            async move {
                loop {
                    let Some(core) = weak.upgrade() else { return };
                    core.deliver_pending().await;
                    drop(core);
                    tokio::select! {
                        _=tokio::time::sleep(Duration::from_secs(3))=>{},
                        _=ready.notified()=>{},
                    }
                }
            }
        }));
    }

    pub(super) async fn exchange(&self, peer: DeviceId, request: AppMessage) -> Option<Reply> {
        let link = self.link.get()?;
        let timeout = Duration::from_secs(4);
        let client = aitvaras_peer::PeerClient::new(link.network.clone(), peer, timeout);
        let response = tokio::time::timeout(timeout, client.app(json!(request)))
            .await
            .ok()?
            .ok()?;
        serde_json::from_value(response).ok()
    }

    async fn resolve_chat(&self, project: ProjectId, chat: ChatId) -> Option<String> {
        for peer in self.link.get()?.network.pinned() {
            if self.possible_owner(peer, project, chat).await
                && let Some(Reply::ChatAddress {
                    chat: id, title, ..
                }) = self
                    .exchange(peer, AppMessage::ChatAddress { project, chat })
                    .await
                && id == chat
                && title.len() <= 640
            {
                return Some(title);
            }
        }
        None
    }

    pub(crate) async fn chat_address(
        &self,
        from: DeviceId,
        project: ProjectId,
        chat: ChatId,
    ) -> Result<Reply, String> {
        if !self.peer_allowed(from, project).await {
            return Err("Unavailable".into());
        }
        self.read_blocking(move |c| {
            if let Some(tomb) = mirrors::tombstones_of(c, chat)?
                .into_iter()
                .filter(|t| t.owner.is_none())
                .max_by_key(|t| t.hops)
            {
                return Ok(Reply::ChatClosed {
                    chat,
                    hops: tomb.hops,
                    handovers: tomb.proof.handovers,
                });
            }
            let row = chats::get(c, chat)?
                .filter(|r| r.project == project)
                .ok_or(StoreError::NotFound("chat"))?;
            let hops = mirrors::own_links(c, chat)?
                .ok_or(StoreError::NotFound("chat"))?
                .0;
            let handovers = mirrors::own_handovers(c, chat)?;
            if row.archived {
                return Ok(Reply::ChatClosed {
                    chat,
                    hops,
                    handovers,
                });
            }
            Ok(Reply::ChatAddress {
                chat,
                title: row.title,
                hops,
                handovers,
            })
        })
        .await
        .map_err(|_| "Unavailable".into())
    }

    pub(super) async fn peer_allowed(&self, from: DeviceId, project: ProjectId) -> bool {
        if !self
            .link
            .get()
            .is_some_and(|l| l.network.pinned().contains(&from))
        {
            return false;
        }
        self.read_blocking(move |conn| {
            Ok(
                devices::standing(conn, &from.to_hex())? == devices::Standing::Paired
                    && matches!(
                        ops::presence_storage(conn, project)?,
                        Some(StorageMode::LinkedFolder | StorageMode::Git)
                    ),
            )
        })
        .await
        .unwrap_or(false)
    }

    /// A peer cannot contradict an authenticated owner already known to
    /// this device. A Move updates the signed mirror and delivery retries.
    pub(super) async fn possible_owner(
        &self,
        peer: DeviceId,
        project: ProjectId,
        chat: ChatId,
    ) -> bool {
        if !self.peer_allowed(peer, project).await {
            return false;
        }
        let known = self
            .read_blocking(move |c| {
                if mirrors::owns(c, chat)? || mirrors::is_deleted(c, chat)? {
                    return Err(StoreError::Refused("Unavailable"));
                }
                let mut last = aitvaras_store::moves::last_handover(c, chat)?;
                if let Some(copy) = mirrors::get(c, chat)? {
                    if copy.head.project != project {
                        return Err(StoreError::Refused("Wrong project"));
                    }
                    if last.as_ref().is_none_or(|(_, hops)| copy.head.hops > *hops) {
                        last = Some((copy.head.owner, copy.head.hops));
                    }
                }
                if let Some((owner, hop)) = last {
                    return Ok(Some((devices::successor(c, &owner)?, owner, hop)));
                }
                Ok(None)
            })
            .await;
        let (current, owner, hop) = match known {
            Ok(Some(known)) => known,
            Ok(None) => return true,
            Err(_) => return false,
        };
        if peer.to_hex() == current {
            return true;
        }
        // With mirroring disabled an intervening Move may only be known
        // on the next owner. Require the signed chain through our last hop.
        let (returned, hops, handovers) = match self
            .exchange(peer, AppMessage::ChatAddress { project, chat })
            .await
        {
            Some(
                Reply::ChatAddress {
                    chat,
                    hops,
                    handovers,
                    ..
                }
                | Reply::ChatClosed {
                    chat,
                    hops,
                    handovers,
                },
            ) => (chat, hops, handovers),
            _ => return false,
        };
        // A replacement key is a later hop only if the device still
        // owned this chat when it re-paired. Check the original key at
        // the recorded hop in either order.
        returned == chat
            && hops > hop
            && crate::mirrors::proof::line(chat, &peer.to_hex(), hops, &handovers)
                .is_some_and(|line| line.get(hop as usize) == Some(&owner))
    }

    /// The nonce is issued to a single peer for this attempt only.
    pub(crate) async fn fetch_mail(
        &self,
        from: DeviceId,
        offer: Offer,
        nonce: Uuid,
    ) -> Result<Reply, String> {
        if !self.possible_owner(from, offer.project, offer.target).await {
            return Err("Unknown offer".into());
        }
        let restricted = match self.offers.lock().await.remove(&nonce) {
            Some((peer, offered, restricted)) if peer == from && offered == offer => restricted,
            _ => return Err("Unknown offer".into()),
        };
        let message = self
            .dispatch(offer, restricted)
            .await
            .ok_or("Offer expired")?;
        Ok(Reply::MailBody { message })
    }

    /// `restricted`: what the receiver was told about the sender. It gets
    /// nothing if that has become too little.
    async fn dispatch(&self, offer: Offer, restricted: bool) -> Option<Message> {
        self.store
            .write(move |ctx| {
                let Some((_, mut m)) = mail::find(ctx.conn(), offer.source, offer.id)? else {
                    return Ok(None);
                };
                if offer != Offer::from(&m)
                    || m.status != Status::Queued
                    || !mail::allowed(ctx.conn(), &m)?
                    || (restricted::mark(ctx.conn(), offer.source)?.restricted && !restricted)
                {
                    return Ok(None);
                }
                if !mail::dispatch(ctx, &m)? {
                    return Ok(None);
                }
                m.status = Status::Delivered;
                m.reported = false;
                m.dispatched = true;
                Ok(Some(m))
            })
            .await
            .ok()
            .flatten()
    }

    pub(crate) async fn accept_mail(
        self: &Arc<Self>,
        from: Option<DeviceId>,
        offer: Offer,
        nonce: Uuid,
        restricted: bool,
    ) -> Result<Reply, String> {
        if let Some(peer) = from
            && !self.possible_owner(peer, offer.project, offer.source).await
        {
            return Err("Unavailable".into());
        }
        let check = offer.clone();
        let existing = self
            .read_blocking(move |conn| {
                if from.is_some() && mirrors::owns(conn, check.source)? {
                    return Err(StoreError::Refused("Local sender"));
                }
                let Some(record) = chats::get(conn, check.target)? else {
                    return if mirrors::is_deleted(conn, check.target)? {
                        Ok(Some(Status::Failed))
                    } else {
                        Err(StoreError::NotFound("chat"))
                    };
                };
                if record.archived || record.project != check.project {
                    return Ok(Some(Status::Failed));
                }
                if record.status == chats::ChatStatus::Moving {
                    return Err(StoreError::Refused("Moving"));
                }
                if let Some((_, old)) = mail::find(conn, check.target, check.id)? {
                    if Offer::from(&old) != check {
                        return Err(StoreError::Refused("Conflicting offer"));
                    }
                    return Ok(Some(old.status));
                }
                if mail::permission(
                    conn,
                    check.project,
                    check.source,
                    check.target,
                    Some(&check.permission),
                )?
                .is_none()
                {
                    return Err(StoreError::Refused("Permission unavailable"));
                }
                Ok(None)
            })
            .await
            .map_err(|_| "Unavailable")?;
        if let Some(status) = existing {
            return Ok(Reply::MailReceipt {
                id: offer.id,
                status,
            });
        }
        if restricted {
            match self.chats.takes_restricted(offer.target).await {
                Ok(Access::Open) => {}
                // It waits in the sender's chat for the user's word.
                Ok(Access::Ask) => {
                    self.chats.ask_about_sensitive(offer.target);
                    return Err("Unavailable".into());
                }
                Ok(Access::NotAllowed) => return Err("Unavailable".into()),
                Ok(Access::Never | Access::Refused) => {
                    return Ok(Reply::MailReceipt {
                        id: offer.id,
                        status: Status::Failed,
                    });
                }
                Err(_) => return Err("Unavailable".into()),
            }
        }
        let message = if let Some(peer) = from {
            let Some(Reply::MailBody { message }) = self
                .exchange(
                    peer,
                    AppMessage::FetchMail {
                        offer: offer.clone(),
                        nonce,
                    },
                )
                .await
            else {
                return Err("No message".into());
            };
            if !self.possible_owner(peer, offer.project, offer.source).await {
                return Err("Unavailable".into());
            }
            message
        } else {
            self.dispatch(offer.clone(), restricted)
                .await
                .ok_or("Cancelled")?
        };
        if Offer::from(&message) != offer
            || message.status != Status::Delivered
            // Reports and questions have a way of their own (`subchats.rs`).
            || message.draft.topic.is_some()
            || !message.draft.valid(offer.source)
        {
            return Err("Invalid message".into());
        }
        let definition = ToolDefinition {
            name: "chat.receive".into(),
            title: "Receive a project message".into(),
            description: String::new(),
            risk: Risk::ReversibleWrite,
            input_schema: json!({}),
            annotations: None,
            always_asks: false,
        };
        let call = ToolCall {
            tool: definition.name.clone(),
            input: json!({"message":offer.id}),
            project: Some(offer.project),
            chat_mode: false,
            mode: Mode::Ask,
            provenance: Provenance {
                chat: Some(offer.target),
                input: Some(format!(
                    "{} from {} on {}",
                    offer.id,
                    offer.source,
                    from.map_or_else(|| "this device".into(), |d| d.to_hex())
                )),
                trigger: Trigger::Agent,
                ..Default::default()
            },
        };
        let tool = Receive {
            core: Arc::downgrade(self),
            message,
            restricted,
            definition,
        };
        let id = InvocationId::new(self.store.ids().as_ref());
        let Ok(CallResult::Succeeded(output)) = self
            .engine
            .invoke_scoped_write(id, Arc::new(tool), call)
            .await
        else {
            return Err("Delivery failed".into());
        };
        Ok(Reply::MailReceipt {
            id: offer.id,
            status: serde_json::from_str(&output.summary).map_err(|_| "Bad receipt")?,
        })
    }

    async fn route_mail(self: &Arc<Self>, m: &Message) -> Option<Status> {
        let offer = Offer::from(m);
        let target = offer.target;
        let source = offer.source;
        let (local, restricted) = self
            .read_blocking(move |c| {
                let restricted = restricted::mark(c, source)?.restricted;
                Ok((chats::get(c, target)?.is_some(), restricted))
            })
            .await
            .ok()?;
        if local {
            if let Ok(Reply::MailReceipt { status, .. }) =
                self.accept_mail(None, offer, Uuid::nil(), restricted).await
            {
                return Some(status);
            }
            return None;
        }
        let peers = self.link.get()?.network.pinned();
        for peer in peers {
            if !self.possible_owner(peer, m.project, m.draft.chat).await {
                continue;
            }
            // An offer authorizes fetching the body. Only issue one to a
            // peer that reports ownership, never to every pinned peer.
            match self
                .exchange(
                    peer,
                    AppMessage::ChatAddress {
                        project: m.project,
                        chat: target,
                    },
                )
                .await
            {
                Some(Reply::ChatAddress { chat, .. }) if chat == target => {}
                Some(Reply::ChatClosed { chat, .. }) if chat == target => {
                    return Some(Status::Failed);
                }
                _ => continue,
            }
            let nonce = Uuid::new_v4();
            self.offers
                .lock()
                .await
                .insert(nonce, (peer, offer.clone(), restricted));
            let offer = offer.clone();
            let request = match restricted {
                true => AppMessage::OfferRestrictedMail { offer, nonce },
                false => AppMessage::OfferMail { offer, nonce },
            };
            let result = self.exchange(peer, request).await;
            self.offers.lock().await.remove(&nonce);
            if let Some(Reply::MailReceipt { id, status }) = result
                && self.possible_owner(peer, m.project, m.draft.chat).await
                && id == m.id
                && matches!(
                    status,
                    Status::Received | Status::Delivered | Status::Failed
                )
            {
                return Some(status);
            }
        }
        None
    }

    async fn deliver_pending(self: &Arc<Self>) {
        let Ok(rows) = self.read_blocking(|conn| mail::pending(conn, None)).await else {
            return;
        };
        for (chat, m) in rows {
            if !matches!(m.status, Status::Queued | Status::Delivered) {
                continue;
            }
            let check = m.clone();
            let Ok(Some(valid)) = self
                .read_blocking(move |c| mail::delivery_allowed(c, &check))
                .await
            else {
                continue;
            };
            let status = if !valid {
                Status::Failed
            } else if chat != m.source {
                continue;
            } else if let Some(next) = self.route_mail(&m).await {
                next
            } else {
                continue;
            };
            if status != m.status {
                let _ = self
                    .store
                    .write(move |ctx| mail::advance(ctx, chat, &m, status, false))
                    .await;
            }
        }
    }
}

#[derive(Debug)]
pub(super) struct Cancel {
    store: aitvaras_store::Store,
    definition: ToolDefinition,
}
impl Cancel {
    pub(super) fn new(store: aitvaras_store::Store) -> Self {
        Self {
            store,
            definition: ToolDefinition {
                name: "chat.cancel_message".into(),
                title: "Cancel a queued message".into(),
                description: String::new(),
                risk: Risk::ReversibleWrite,
                input_schema: json!({}),
                annotations: None,
                always_asks: false,
            },
        }
    }
}
#[async_trait]
impl Tool for Cancel {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }
    fn describe(&self, _: &Value) -> String {
        self.definition.title.clone()
    }
    async fn run(&self, input: Value) -> Result<ToolOutput, ToolError> {
        let chat: ChatId =
            serde_json::from_value(input["chat"].clone()).map_err(|_| unavailable())?;
        let id: Uuid =
            serde_json::from_value(input["message"].clone()).map_err(|_| unavailable())?;
        self.store
            .write(move |ctx| {
                if let Some((_, m)) = mail::find(ctx.conn(), chat, id)?
                    && m.source == chat
                    && !m.dispatched
                    && m.status == Status::Queued
                    && mail::advance(ctx, chat, &m, Status::Cancelled, false)?
                {
                    return Ok(());
                }
                Err(StoreError::Refused("Message no longer queued"))
            })
            .await
            .map_err(|_| ToolError::Failed("Message no longer queued".into()))?;
        Ok(ToolOutput {
            summary: "Message cancelled".into(),
            detail: None,
        })
    }
}
impl Core {
    pub async fn cancel_message(&self, chat: &str, message: &str) -> Result<(), CoreError> {
        self.cancel_message_for(chat, message, None).await
    }
    pub(crate) async fn cancel_message_for(
        &self,
        chat: &str,
        message: &str,
        peer: Option<&DeviceId>,
    ) -> Result<(), CoreError> {
        let chat = super::chat_id(chat)?;
        let message = message
            .parse::<Uuid>()
            .map_err(|_| CoreError::not_found("message"))?;
        self.user_call_with_context(
            "chat.cancel_message",
            json!({"chat":chat,"message":message}),
            None,
            peer,
            Some((chat, Some(message))),
        )
        .await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::{AgentSource, CoreConfig};
    use aitvaras_model::NoNotifier;

    /// The chat was restricted between the offer and the fetch, so the other
    /// device doesn't know: it gets nothing.
    #[tokio::test]
    async fn a_message_offered_before_its_chat_was_restricted_stays_here() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = CoreConfig::new(dir.path().join("test.sqlite"));
        config.agents = AgentSource::Disabled;
        let core = Core::open(config, Arc::new(NoNotifier)).await.unwrap();
        let project = ProjectId::GENERAL;
        let (offer, source) = core
            .store
            .write(move |ctx| {
                let [a, b] = [0; 2].map(|_| ChatId::new(ctx.ids()));
                for id in [a, b] {
                    chats::create(ctx, &chats::NewChat::by_user(id, project, "pi", "Example"))?;
                }
                chats::set_status(ctx, a, chats::ChatStatus::Running, None)?;
                ctx.set_grant(&conversation::grants(project, a, b)[0], true)?;
                let message = Message {
                    id: ctx.ids().new_uuid(),
                    project,
                    source: a,
                    draft: serde_json::from_value(
                        json!({"chat":b,"kind":"info","text":"Hello","replyTo":null}),
                    )?,
                    permission: mail::permission(ctx.conn(), project, a, b, None)?.unwrap(),
                    status: Status::Queued,
                    reported: false,
                    dispatched: false,
                };
                mail::insert(ctx, a, 0, &message)?;
                restricted::restrict(ctx, a)?;
                // The app delivers a waiting message by itself, maybe before
                // this test asks for it. Not to a chat that is moving.
                chats::set_status(ctx, b, chats::ChatStatus::Moving, None)?;
                Ok((Offer::from(&message), a))
            })
            .await
            .unwrap();
        assert!(core.dispatch(offer.clone(), false).await.is_none());
        let sent = core.dispatch(offer, true).await.unwrap();
        assert_eq!(sent.source, source);
    }
}
