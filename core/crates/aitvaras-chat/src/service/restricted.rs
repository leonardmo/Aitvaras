//! Restricted chats (local-models.md): the chat's own model, and what may
//! come in from another restricted chat. The rule itself is in
//! [`aitvaras_store::restricted`].

use aitvaras_store::restricted::{self, Access, Reach};

use super::*;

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
        let local = mark.restricted && self.launcher.counts_as_local(backend, model).await;
        Ok(restricted::may_run(mark, local)?)
    }

    /// The last check before a turn's text goes to the agent: the model it
    /// runs on, and that it hasn't got web access from before the mark.
    pub(super) async fn check_turn(&self, session: &Session) -> Result<(), ChatError> {
        self.check_restricted(session.chat, &session.backend, &session.model())
            .await?;
        let web = lock(&session.launched).is_none_or(|mode| mode.web);
        let mark = self.record(session.chat).await?.mark;
        if web && !restricted::may_browse(mark) {
            return Err(StoreError::Refused(
                "This chat got sensitive text while its agent had web access. Send the message \
                 again to go on without the web.",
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
            .await
    }

    /// What the chat's agent runs with. With a switch waiting, both models
    /// have to count as local: either may get what comes in now.
    async fn reach(&self, record: &ChatRecord) -> Reach {
        let mut local = true;
        for (agent, model) in [
            (record.running_agent(), record.running_model().0),
            (&record.agent, record.model.clone()),
        ] {
            local &= match parse_backend(agent) {
                Ok(backend) => self.launcher.counts_as_local(&backend, &model).await,
                Err(_) => false,
            };
        }
        Reach {
            local,
            // A restricted chat has none without the user's yes, whatever the
            // setting says. Unreadable counts as on.
            web: restricted::may_browse(record.mark) && self.web_setting().await.unwrap_or(true),
        }
    }

    /// Whether text of a restricted chat may come into this one now.
    pub async fn takes_restricted(&self, chat: ChatId) -> Result<Access, ChatError> {
        let record = self.record(chat).await?;
        Ok(restricted::access(record.mark, self.reach(&record).await))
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
            restricted::pass(ctx, true, chat, reach)
        }
    }
}

fn models_of(record: &ChatRecord) -> [String; 4] {
    [&record.agent, &record.model, &record.ran, &record.ran_model].map(Clone::clone)
}
