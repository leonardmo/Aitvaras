//! Reviews with fresh eyes in the service (chat.md): the start, what came of
//! it, and passing the findings on. What a review may do is decided in
//! [`crate::bridge::review_may`] and by its sandbox
//! ([`aitvaras_agents::sandbox::Preset::ReadOnly`]).

use aitvaras_model::handed;
use aitvaras_model::settings::id;
use aitvaras_store::reviews::{self, ReviewResult};

use super::*;
use crate::bridge::{REVIEW_REFUSED, edited_paths, review_may};
use crate::findings;

/// How many of the user's messages a reviewer gets.
const MESSAGES: usize = 10;

/// Why no review of a chat can start.
const SUBCHAT: &str = "A subchat's changes can't be reviewed on their own.";
const UNCHANGED: &str = "No file was changed since the last review.";
pub const NEEDS_LOCAL_REVIEWER: &str = "This chat has sensitive information, so only a local \
                                        model may review it. Choose one in the project's settings.";

/// The files the chat's agents edited after the row `after`, each once.
pub fn files_changed(
    conn: &rusqlite::Connection,
    chat: ChatId,
    after: u64,
) -> Result<Vec<String>, StoreError> {
    let last = chats::get(conn, chat)?.map_or(0, |record| record.rows);
    let mut files = BTreeSet::new();
    for stored in chats::range(conn, chat, after + 1, last)? {
        let Ok(Row::Tool {
            name,
            input,
            state: aitvaras_agents::transcript::ToolState::Succeeded,
            ..
        }) = serde_json::from_str(&stored.json)
        else {
            continue;
        };
        // The chat may have had another agent then. Their tools' names differ.
        for &kind in AgentKind::ALL {
            files.extend(
                edited_paths(kind, &name, &input)
                    .into_iter()
                    .map(str::to_owned),
            );
        }
    }
    Ok(files.into_iter().collect())
}

/// The agent, model and effort that review a chat of the project: what the
/// project's settings say, else the chat's own.
pub fn reviewer_of(
    conn: &rusqlite::Connection,
    record: &ChatRecord,
) -> Result<(String, String, String), StoreError> {
    let own = |id| -> Result<String, StoreError> {
        let value = aitvaras_store::settings::value(conn, id, Some(record.project))?;
        Ok(value.as_str().unwrap_or_default().to_owned())
    };
    let agent = own(id::REVIEW_AGENT)?;
    if agent.is_empty() {
        let (model, effort) = record.running_model();
        return Ok((record.running_agent().to_owned(), model, effort));
    }
    Ok((agent, own(id::REVIEW_MODEL)?, own(id::REVIEW_EFFORT)?))
}

/// What a turn of a review came to, for its card.
pub(super) fn result(report: &super::subchats::TurnReport) -> ReviewResult {
    use aitvaras_model::conversation::Outcome;
    match (report.outcome, &report.answer) {
        (Outcome::Finished, Some(answer)) => findings::read(answer),
        (Outcome::Finished, None) => ReviewResult::Failed("It ended without an answer.".into()),
        (Outcome::Stopped, _) => ReviewResult::Stopped,
        _ => ReviewResult::Failed(report.text.clone()),
    }
}

impl ChatService {
    /// Starts a review of the chat's changes: the user's click, or
    /// (`by_itself`) their standing choice, which is for local models only.
    pub async fn start_review(
        self: &Arc<Self>,
        chat: ChatId,
        by_itself: bool,
    ) -> Result<ChatId, ChatError> {
        let refuse = |why: &str| Err(ChatError::Invalid(why.into()));
        // Two clicks at once, from two devices: the second finds the first.
        let (_session, _sending) = self.locked_session(chat).await?;
        let record = self.record(chat).await?;
        if record.parent.is_some() || record.reads_only {
            return refuse(SUBCHAT);
        }
        if record.status.is_active() {
            return Err(ChatError::Busy);
        }
        let reviewed = record.clone();
        let (reviewer, words, earlier, mut files) = self
            .read(move |store| {
                store.read(|conn| {
                    let after = reviews::reviewed_to(conn, chat)?;
                    let (words, earlier) = chats::user_messages(conn, chat, MESSAGES)?;
                    Ok((
                        reviewer_of(conn, &reviewed)?,
                        words,
                        earlier,
                        files_changed(conn, chat, after)?,
                    ))
                })
            })
            .await?;
        self.no_review_runs(chat).await?;
        if files.is_empty() {
            return refuse(UNCHANGED);
        }
        let folder = self
            .chat_folder(chat, record.project)
            .await
            .map_err(ChatError::Invalid)?;
        for file in &mut files {
            if let Ok(inside) = std::path::Path::new(file).strip_prefix(&folder) {
                *file = inside.to_string_lossy().into_owned();
            }
        }
        let (agent, model, effort) = reviewer;
        let backend = parse_backend(&agent)?;
        if (by_itself || record.mark.restricted)
            && self.launcher.counts_as_local(&backend, &model).await != Some(true)
        {
            return refuse(NEEDS_LOCAL_REVIEWER);
        }
        let task = findings::task(&words, earlier, &files);
        let task = handed::review(chat, findings::RULES, &task);
        let id = ChatId::new(self.store.ids().as_ref());
        let started = self.start_chat_with(
            record.project,
            backend,
            &task,
            StartOptions {
                id: Some(id),
                mode: Some(Mode::Auto),
                model: Some(model),
                effort: Some(effort),
                mark: record.mark.for_subchat(),
                parent: Some(chat),
                review: Some(format!("Review: {}", record.title)),
                ..StartOptions::default()
            },
        );
        if let Err(error) = started.await {
            // If its chat exists already, the card says what went wrong.
            let failed = ReviewResult::Failed(error.to_string());
            let _ = self
                .store
                .write(move |ctx| reviews::finish(ctx, id, &failed))
                .await;
            return Err(error);
        }
        Ok(id)
    }

    /// The user wants the findings fixed: the chat's agent gets them, and the
    /// card goes.
    pub async fn fix_review(self: &Arc<Self>, chat: ChatId) -> Result<(), ChatError> {
        if self.record(chat).await?.status.is_active() {
            return Err(ChatError::Busy);
        }
        let taken = self
            .store
            .write(move |ctx| reviews::set_dismissed(ctx, chat, true))
            .await?;
        let Some(review) = taken else {
            return Err(ChatError::NotFound("review"));
        };
        let sent = match review.result.as_ref().and_then(findings::passed_on) {
            Some(found) => {
                let text = handed::findings(review.reviewer, &found);
                self.send(chat, &text).await.map(|_| ())
            }
            None => Err(ChatError::Invalid(
                "This review found nothing to fix.".into(),
            )),
        };
        if sent.is_err() {
            self.store
                .write(move |ctx| reviews::set_dismissed(ctx, chat, false).map(|_| ()))
                .await?;
        }
        sent
    }

    pub async fn dismiss_review(&self, chat: ChatId) -> Result<(), ChatError> {
        self.store
            .write(move |ctx| reviews::set_dismissed(ctx, chat, true).map(|_| ()))
            .await?;
        Ok(())
    }

    /// "Always review changes": after a turn that changed files, but not one
    /// that fixed the findings of a review, so it never goes round and round.
    /// `opened` is the turn's first row.
    pub(super) fn review_by_itself(self: &Arc<Self>, chat: ChatId, opened: Option<u64>) {
        let Some(opened) = opened else {
            return;
        };
        let service = Arc::clone(self);
        self.runtime.spawn(async move {
            let wanted = service
                .read(move |store| store.read(|conn| reviews_by_itself(conn, chat, opened)))
                .await
                .unwrap_or(false);
            if wanted {
                // A cloud reviewer, or a chat that works again: the button is
                // still there.
                let _ = service.start_review(chat, true).await;
            }
        });
    }

    /// Refuses what would take the folder away from a review that runs.
    pub(super) async fn no_review_runs(&self, chat: ChatId) -> Result<(), ChatError> {
        match self
            .read(move |store| store.read(|conn| reviews::runs(conn, chat)))
            .await?
        {
            true => Err(ChatError::Invalid(reviews::RUNS.into())),
            false => Ok(()),
        }
    }

    /// Answers a request a review may not do, without the user: nobody has to
    /// sit by one. False: it may.
    pub(super) async fn refuse_in_review(
        &self,
        session: &Session,
        agent: &Arc<dyn Agent>,
        id: &RequestId,
        kind: &RequestKind,
        seq: Option<u64>,
    ) -> bool {
        if !session.reads_only {
            return false;
        }
        if let RequestKind::Approval { tool, input } = kind
            && review_may(
                session.judge(tool, input),
                is_command(session.kind, tool),
                &session.warnings(tool, input),
            )
        {
            return false;
        }
        let how = Decided::Denied;
        lock(&session.live).open_requests.push(OpenRequest {
            id: id.0.clone(),
            seq,
            invocation: None,
            reviewing: None,
            with_parent: None,
            decision: Some(CardDecision { how, on: None }),
            gate: None,
        });
        let reason = REVIEW_REFUSED.to_owned();
        let answer = match kind {
            RequestKind::Plan { .. } => Answer::RejectPlan { feedback: reason },
            _ => Answer::Deny { reason },
        };
        let mut answered = agent.answer(id, answer).await;
        if let (Err(_), RequestKind::Questions { questions }) = (&answered, kind) {
            // Codex's questions only take answers.
            let answers = questions
                .iter()
                .map(|question| (question.id.clone(), vec![REVIEW_REFUSED.to_owned()]))
                .collect();
            answered = agent.answer(id, Answer::Answers(answers)).await;
        }
        if answered.is_err() {
            // It waits for an answer that can't come.
            let _ = agent.interrupt().await;
        }
        true
    }
}

fn reviews_by_itself(
    conn: &rusqlite::Connection,
    chat: ChatId,
    opened: u64,
) -> Result<bool, StoreError> {
    let Some(record) = chats::get(conn, chat)? else {
        return Ok(false);
    };
    let on = aitvaras_store::settings::value(conn, id::REVIEW_ALWAYS, Some(record.project))?;
    if on != true || record.parent.is_some() || record.automation_paused {
        return Ok(false);
    }
    let upto = reviews::reviewed_to(conn, chat)?;
    // What the turn is for: the message that opened it, not one sent into it.
    // A turn that goes on with another is for what that one was.
    let opening = chats::range(conn, chat, upto + 1, opened)?
        .into_iter()
        .rev()
        .find_map(|stored| match serde_json::from_str(&stored.json) {
            Ok(Row::User { text, .. }) if text != handed::CONTINUE => Some((stored.seq, text)),
            _ => None,
        });
    let (from, text) = opening.unwrap_or((upto, String::new()));
    let fixes = matches!(
        handed::read(&text).map(|handed| handed.kind),
        Some(handed::Kind::Findings { .. })
    );
    Ok(!fixes && !files_changed(conn, chat, from)?.is_empty())
}
