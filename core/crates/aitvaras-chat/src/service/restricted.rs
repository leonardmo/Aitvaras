//! Restricted chats (local-models.md): the chat's own model, and what may
//! come in from another restricted chat. The rule itself is in
//! [`aitvaras_store::restricted`].

use aitvaras_store::restricted::{self, Access, Mark, Reach};

use super::*;

impl Session {
    /// Whether the running agent was started so that it may get the text of a
    /// chat with `mark`.
    pub(super) fn may_get(&self, mark: Mark) -> bool {
        let web = lock(&self.launched).is_none_or(|mode| mode.web);
        let local = self.launched_local.load(Ordering::SeqCst);
        (!web || restricted::may_browse(mark)) && (!mark.restricted || local)
    }
}

impl ChatService {
    /// Refuses to give a chat's text to `backend` with `model`, if the chat
    /// is restricted and that doesn't count as local now.
    pub(super) async fn check_restricted(
        &self,
        chat: ChatId,
        backend: &Backend,
        model: &str,
    ) -> Result<(), ChatError> {
        let mark = self
            .read(move |store| store.read(|conn| restricted::mark(conn, chat)))
            .await?;
        // Its server is asked only where it matters.
        let local =
            mark.restricted && self.launcher.counts_as_local(backend, model).await == Some(true);
        Ok(restricted::may_run(mark, local)?)
    }

    /// Whether [`ChatService::start_chat_with`] may give a new chat text of
    /// one with `options.mark`.
    pub async fn may_start(
        &self,
        project: ProjectId,
        backend: &Backend,
        options: &StartOptions,
    ) -> Result<(), ChatError> {
        let (model, _) = self.new_chat_model(project, backend, options).await?;
        self.check_start(backend, &model, options.mark).await
    }

    pub(super) async fn check_start(
        &self,
        backend: &Backend,
        model: &str,
        mark: Mark,
    ) -> Result<(), ChatError> {
        if mark.restricted && self.launcher.counts_as_local(backend, model).await != Some(true) {
            return Err(StoreError::Refused(
                "The message comes from a chat with sensitive text, so the new chat needs a model \
                 that counts as local, and new chats in that project don't start on one.",
            )
            .into());
        }
        Ok(())
    }

    /// The last check before a turn's text goes to the agent: the model it
    /// runs on, and that it wasn't started before the mark with web access or
    /// on a model that didn't count as local then.
    pub(super) async fn check_turn(&self, session: &Session) -> Result<(), ChatError> {
        self.check_restricted(session.chat, &session.backend, &session.model())
            .await?;
        if !session.may_get(self.record(session.chat).await?.mark) {
            return Err(StoreError::Refused(
                "This chat got sensitive text while its agent was starting. Send the message \
                 again.",
            )
            .into());
        }
        Ok(())
    }

    /// Refuses a turn that would take a restricted chat to a cloud model: the
    /// one it runs on, or the one that was picked for its next turn.
    pub(super) async fn check_next_model(&self, record: &ChatRecord) -> Result<(), ChatError> {
        let backend = parse_backend(&record.agent)?;
        self.check_restricted(record.id, &backend, &record.model)
            .await?;
        lock(&self.local_waits).remove(&record.id);
        Ok(())
    }

    /// The chat's own work waits for a local model. The user hears it once,
    /// until it goes on.
    pub(super) async fn wait_for_local(&self, chat: ChatId) {
        let again = self.store.now_ms() + flow::TRIGGER_POLL.as_millis() as u64;
        if lock(&self.local_waits).insert(chat, again).is_none() {
            let _ = self.notice(chat, restricted::NEEDS_LOCAL).await;
        }
    }

    /// Lets the queues go on of chats whose model may have come back.
    pub(super) async fn retry_local_waits(self: &Arc<Self>) {
        let now = self.store.now_ms();
        let due: Vec<ChatId> = lock(&self.local_waits)
            .iter()
            .filter(|(_, again)| **again <= now)
            .map(|(chat, _)| *chat)
            .collect();
        for chat in due {
            match self.record(chat).await {
                Ok(record) => {
                    if self.wakes_now(&record).await {
                        self.kick_queue(chat);
                    }
                }
                Err(ChatError::NotFound(_)) => {
                    lock(&self.local_waits).remove(&chat);
                }
                Err(_) => {}
            }
        }
    }

    /// Whether the chat's model may get a turn that nobody typed. A server
    /// that doesn't answer is asked again in a minute, not at every change.
    pub(super) async fn wakes_now(&self, record: &ChatRecord) -> bool {
        let again = lock(&self.local_waits).get(&record.id).copied();
        if again.is_some_and(|again| self.store.now_ms() < again) {
            return false;
        }
        match self.check_next_model(record).await {
            Err(ChatError::Store(StoreError::Refused(_))) => {
                self.wait_for_local(record.id).await;
                false
            }
            // Anything else is for the turn's start to say.
            _ => true,
        }
    }

    /// What the chat's agent runs with. With a switch waiting, both models
    /// have to count as local: either may get what comes in now. `None` while
    /// that can't be said.
    async fn reach(&self, record: &ChatRecord) -> Option<Reach> {
        let mut local = Some(true);
        for (agent, model) in [
            (record.running_agent(), record.running_model().0),
            (&record.agent, record.model.clone()),
        ] {
            let counts = match parse_backend(agent) {
                Ok(backend) => self.launcher.counts_as_local(&backend, &model).await,
                Err(_) => Some(false),
            };
            local = match (local, counts) {
                (Some(false), _) | (_, Some(false)) => Some(false),
                (Some(true), Some(true)) => Some(true),
                _ => None,
            };
        }
        // An agent that runs since before its model counted as local would
        // keep the text if that changed again. Its next turn starts it anew.
        let session = lock(&self.sessions).get(&record.id).cloned();
        if local == Some(true)
            && record.status == ChatStatus::Running
            && session.is_some_and(|session| {
                session.agent().is_some() && !session.launched_local.load(Ordering::SeqCst)
            })
        {
            return None;
        }
        Some(Reach {
            local: local?,
            // A restricted chat has none without the user's yes, whatever the
            // setting says. Unreadable counts as on.
            web: restricted::may_browse(record.mark) && self.web_setting().await.unwrap_or(true),
        })
    }

    /// Whether a chat on this model may have sensitive text.
    pub async fn counts_as_local(&self, backend: &Backend, model: &str) -> bool {
        self.launcher.counts_as_local(backend, model).await == Some(true)
    }

    /// Whether text of a restricted chat may come into this one now.
    pub async fn takes_restricted(&self, chat: ChatId) -> Result<Access, ChatError> {
        let record = self.record(chat).await?;
        Ok(match self.reach(&record).await {
            Some(reach) => restricted::access(record.mark, reach),
            None => Access::NotAllowed,
        })
    }

    /// Lets text of a restricted chat into the one in `record`, in the write
    /// that stores it.
    pub(super) async fn admits(
        &self,
        record: &ChatRecord,
    ) -> impl FnOnce(&mut aitvaras_store::WriteCtx<'_>) -> Result<(), StoreError> + Send + use<>
    {
        let reach = self.reach(record).await;
        let asked = models_of(record);
        let chat = record.id;
        move |ctx| {
            let now = chats::get(ctx.conn(), chat)?.ok_or(StoreError::NotFound("chat"))?;
            if models_of(&now) != asked {
                return Err(StoreError::Refused("The chat's model changed"));
            }
            restricted::pass(ctx, true, chat, reach.unwrap_or_default())
        }
    }
}

fn models_of(record: &ChatRecord) -> [String; 4] {
    [&record.agent, &record.model, &record.ran, &record.ran_model].map(Clone::clone)
}
