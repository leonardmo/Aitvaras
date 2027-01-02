//! Subchats in the service (#595; chat.md, "Subchats"): the parent's cap on
//! running chats, the report at the end of a turn, and questions the parent
//! has first. What is stored is in [`aitvaras_store::subchats`].

use aitvaras_agents::{FailureKind, Question};
use aitvaras_model::conversation::Outcome;
use aitvaras_store::subchats::{self, AskKind, Post, cut};
use rusqlite::Connection;

use super::*;
use crate::bridge::edited_paths;

/// How much of a subchat's answer its parent gets, in bytes.
pub const ANSWER_LIMIT: usize = 8 * 1024;
/// Changed files named in a report, and how many bytes they take at most.
const MAX_FILES: usize = 20;
const MAX_FILES_LEN: usize = 3 * 1024;
const MAX_REASON: usize = 500;
/// How much of a question or proposal the parent gets, in bytes.
const ASK_LIMIT: usize = 8 * 1024;

/// What the end of a turn says to the parent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TurnReport {
    pub(super) outcome: Outcome,
    pub(super) text: String,
    /// The last answer, whole: a review's has its findings.
    pub(super) answer: Option<String>,
    /// The user started the turn, so the parent isn't woken.
    pub(super) by_user: bool,
    /// The chat's first turn: it is the parent's unless the user started the
    /// subchat.
    pub(super) opening: bool,
    /// It went on with the turn before: it is whose that one was.
    pub(super) goes_on: bool,
    /// The turn is about to go on by itself, so the report waits.
    pub(super) held: bool,
}

/// The report of a turn from its rows, however it ended.
pub(super) fn turn_report(
    rows: &[Row],
    kind: AgentKind,
    status: ChatStatus,
    opening: bool,
    took_ms: Option<u64>,
) -> TurnReport {
    let ended = rows.iter().rev().find_map(|row| match row {
        Row::Marker(Marker::Stopped(outcome)) => Some(outcome),
        _ => None,
    });
    let answer = rows.iter().rev().find_map(|row| match row {
        Row::Assistant {
            text,
            commentary: false,
            ..
        } if !text.trim().is_empty() => Some(text.trim()),
        _ => None,
    });
    let (outcome, mut text) = match ended {
        Some(TurnOutcome::UsageLimit { resets_at, limit }) => {
            let which = limit
                .as_ref()
                .map(|limit| format!(" ({limit})"))
                .unwrap_or_default();
            let then = match resets_at {
                Some(at) => {
                    format!("It goes on by itself when the limit resets (Unix time {at}).")
                }
                None => "It isn't known when the limit resets.".to_owned(),
            };
            (
                Outcome::UsageLimit,
                format!("Reached a usage limit{which}. {then}"),
            )
        }
        Some(TurnOutcome::Failed(why)) => (
            Outcome::Failed,
            format!("The turn failed: {}.", reason(*why)),
        ),
        Some(TurnOutcome::Interrupted) => (Outcome::Stopped, String::new()),
        Some(TurnOutcome::Completed) | None => match status {
            ChatStatus::Failed => {
                // One that never ran says why in a notice.
                let why = rows.iter().rev().find_map(|row| match row {
                    Row::Marker(Marker::Notice(text)) => Some(cut(text, MAX_REASON)),
                    _ => None,
                });
                let text = match why {
                    Some(why) => format!("The turn failed: {why}"),
                    None => "The turn failed.".into(),
                };
                (Outcome::Failed, text)
            }
            ChatStatus::Stopped => (Outcome::Stopped, String::new()),
            _ => (Outcome::Finished, "The turn is done.".into()),
        },
    };
    if let Some(ms) = took_ms.filter(|_| outcome == Outcome::Finished) {
        text.push_str(&format!(" It took {} seconds.", ms / 1000));
    }
    let files: BTreeSet<&str> = rows
        .iter()
        .filter_map(|row| match row {
            Row::Tool {
                name,
                input,
                state: aitvaras_agents::transcript::ToolState::Succeeded,
                ..
            } => Some(edited_paths(kind, name, input)),
            _ => None,
        })
        .flatten()
        .collect();
    if !files.is_empty() {
        let mut named: Vec<String> = files
            .iter()
            .take(MAX_FILES)
            .map(|file| cut(file, 200).to_owned())
            .collect();
        if files.len() > MAX_FILES {
            named.push(format!("and {} more", files.len() - MAX_FILES));
        }
        // With the answer it has to fit into one message.
        let named = named.join(", ");
        text.push_str(&format!("\nChanged files: {}", cut(&named, MAX_FILES_LEN)));
    }
    if let Some(answer) = answer.filter(|_| outcome != Outcome::Stopped) {
        let shown = cut(answer, ANSWER_LIMIT);
        text.push_str("\nAnswer:\n");
        text.push_str(shown);
        if shown.len() < answer.len() {
            text.push_str(
                "\n[Cut after 8 KB. aitvaras_read_project_chat with this chat's ID has the rest.]",
            );
        }
    }
    TurnReport {
        outcome,
        text,
        answer: answer.map(str::to_owned),
        by_user: opened_by_user(rows),
        opening,
        goes_on: false,
        held: false,
    }
}

/// Whether the user started the turn with these rows.
pub(super) fn opened_by_user(rows: &[Row]) -> bool {
    rows.iter()
        .find_map(|row| match row {
            Row::User { .. } | Row::Marker(Marker::Notice(_)) => Some(true),
            Row::Marker(Marker::Autonomous(_)) => Some(false),
            _ => None,
        })
        .unwrap_or(false)
}

fn reason(why: FailureKind) -> &'static str {
    match why {
        FailureKind::SignedOut => "its agent is signed out",
        FailureKind::Offline => "no network",
        FailureKind::Provider => "the provider answered with an error",
        FailureKind::ModelServer => "the local model's server didn't answer",
        FailureKind::Crashed => "its agent process ended",
        FailureKind::Protocol => "its agent sent something unreadable",
        FailureKind::ApiKey => "its agent uses an API key",
    }
}

/// The turn's edits, and with a status its end. That write may be repeated
/// when the app quits before it heard that it was stored: the chat's record
/// of the turn goes with the first one, so the parent gets one report.
pub(super) fn store_log(
    ctx: &mut aitvaras_store::WriteCtx<'_>,
    chat: ChatId,
    log: super::PendingEditLog,
) -> Result<(), StoreError> {
    let ends = chats::edit_audit(ctx.conn(), chat)?.is_some();
    crate::edit_audit::finish(ctx, chat, log.entries)?;
    if let Some(status) = log.status {
        chats::set_status(ctx, chat, status, Some(true))?;
        store_turn_end(ctx, chat, status, log.report.as_ref().filter(|_| ends))?;
        if status != ChatStatus::Idle {
            aitvaras_store::turns::leave_turn(ctx, chat)?;
        }
    } else if let Some(report) = log.report.as_ref().filter(|_| ends) {
        // The app quits: the next start reports the turn.
        whose_turn(ctx, chat, report)?;
    }
    Ok(())
}

/// Stores whether the turn is the parent's, and says so.
fn whose_turn(
    ctx: &mut aitvaras_store::WriteCtx<'_>,
    chat: ChatId,
    report: &TurnReport,
) -> Result<bool, StoreError> {
    // The brief is the parent's, although it is stored as a message.
    let brief =
        report.opening && chats::get(ctx.conn(), chat)?.is_some_and(|record| !record.user_started);
    let own = (!report.goes_on).then_some(brief || !report.by_user);
    subchats::parents_turn(ctx, chat, own)
}

/// Whether the turn that runs in `chat` now wakes its parent when it ends, by
/// the same rule as [`whose_turn`]. False for any other chat, and for a
/// review, which wakes nobody.
pub fn wakes_parent(conn: &Connection, chat: &ChatRecord) -> Result<bool, StoreError> {
    if chat.parent.is_none() || chat.reads_only || !chat.status.is_active() {
        return Ok(false);
    }
    let Some(json) = chats::edit_audit(conn, chat.id)? else {
        return Ok(false);
    };
    let Ok(audit) = serde_json::from_str::<crate::edit_audit::EditAudit>(&json) else {
        return Ok(false);
    };
    if audit.goes_on {
        return subchats::last_was_parents(conn, chat.id);
    }
    if audit.first_seq == 1 && !chat.user_started {
        return Ok(true);
    }
    // Its first row that says so, never the whole turn.
    for row in chats::range(conn, chat.id, audit.first_seq, audit.first_seq + 20)? {
        match serde_json::from_str::<Row>(&row.json) {
            Ok(Row::User { .. } | Row::Marker(Marker::Notice(_))) => return Ok(false),
            Ok(Row::Marker(Marker::Autonomous(_))) => return Ok(true),
            _ => {}
        }
    }
    Ok(true)
}

/// The end of a turn as its chat's parent and its own subchats need it. In
/// the write that ends the turn, so neither happens alone. Does nothing for a
/// chat that is neither.
pub(super) fn store_turn_end(
    ctx: &mut aitvaras_store::WriteCtx<'_>,
    chat: ChatId,
    status: ChatStatus,
    report: Option<&TurnReport>,
) -> Result<(), StoreError> {
    if chats::get(ctx.conn(), chat)?.is_some_and(|record| record.reads_only) {
        // Its card gets the result, never the agent it reviews.
        // Also when it may go on after an outage: nobody knows whether it
        // will, and what it then finds replaces this.
        return match report {
            Some(report) => {
                aitvaras_store::reviews::finish(ctx, chat, &super::reviews::result(report))
            }
            None => Ok(()),
        };
    }
    // What its agent asked ends with the turn.
    subchats::close_asks(ctx, chat, Some(AskKind::Question))?;
    if let Some(report) = report {
        let theirs = whose_turn(ctx, chat, report)?;
        let wakes = theirs && report.outcome != Outcome::UsageLimit;
        if report.held {
            let (outcome, text) = match report.outcome {
                // To go on with it, not by the user.
                Outcome::Stopped => (
                    Outcome::Failed,
                    "The turn was stopped to go on with it, and that didn't work.".to_owned(),
                ),
                outcome => (outcome, report.text.clone()),
            };
            subchats::hold_report(ctx, chat, outcome, text, wakes)?;
        } else if report.outcome == Outcome::Stopped {
            subchats::report_end(ctx, chat, Outcome::Stopped)?;
            subchats::answered(ctx, chat)?;
        } else {
            subchats::report(ctx, chat, report.outcome, report.text.clone(), wakes)?;
            if wakes {
                subchats::answered(ctx, chat)?;
            }
        }
    }
    // As a parent: what it read and didn't answer is the user's now.
    subchats::pass_on_open(ctx, chat, status != ChatStatus::Idle)
}

fn question_text(questions: &[Question]) -> String {
    let mut text = String::from("Its agent asks, and waits for the answer:");
    for (index, question) in questions.iter().enumerate() {
        text.push_str(&format!("\n{}. {}", index + 1, question.prompt));
        for option in &question.options {
            text.push_str(&format!("\n   - {}", option.label));
        }
    }
    cut(&text, ASK_LIMIT).to_owned()
}

impl ChatService {
    /// The chats under `parent` that run here follow what counts of it now,
    /// from their next call on.
    pub async fn follow_children(&self, parent: ChatId) {
        let children = self
            .read(move |store| store.read(|conn| subchats::here(conn, parent)))
            .await
            .unwrap_or_default();
        for child in children {
            self.follow_parent(child).await;
        }
    }

    /// The parent's Full access is about to end: calls of its subchats here
    /// count as after it from now on, so none slips through between the write
    /// that ends it and [`ChatService::follow_children`], which has to follow
    /// also when the write failed.
    pub async fn end_childrens_full_access(&self, parent: ChatId) {
        let children = self
            .read(move |store| store.read(|conn| subchats::here(conn, parent)))
            .await
            .unwrap_or_default();
        for child in children {
            let Some(session) = lock(&self.sessions).get(&child).cloned() else {
                continue;
            };
            {
                let mut live = lock(&session.mode);
                *live = live.without_full_access();
            }
            self.apply_mode(&session);
        }
    }

    /// The chat's calls go by what this device knows about its parent now.
    pub async fn follow_parent(&self, child: ChatId) {
        let Ok(mut record) = self.record(child).await else {
            return;
        };
        loop {
            let Some(session) = lock(&self.sessions).get(&child).cloned() else {
                return;
            };
            self.follow_mode(&session, &record);
            // The user may have changed the chat since it was read. That one
            // counts, whoever came first.
            match self.record(child).await {
                Ok(now) if LiveMode::of(&now) != LiveMode::of(&record) => record = now,
                _ => return,
            }
        }
    }

    /// Whether a question or proposal of the chat goes to its parent first:
    /// not to one that is archived, nor one whose text its own model may not
    /// have.
    pub(super) async fn asks_parent(&self, session: &Session) -> bool {
        let Ok(record) = self.record(session.chat).await else {
            return false;
        };
        record.parent.is_some_and(|parent| {
            !parent.state.archived
                && (!parent.state.restricted || session.launched_local.load(Ordering::SeqCst))
        })
    }

    /// Gives the agent's questions, which are open as `ask` already, to the
    /// parent. False: the user has them.
    pub(super) async fn ask_parent(
        &self,
        session: &Session,
        ask: Uuid,
        questions: &[Question],
    ) -> bool {
        let chat = session.chat;
        let text = question_text(questions);
        let asked = self
            .store
            .write(move |ctx| subchats::ask(ctx, chat, ask, AskKind::Question, text))
            .await;
        let asked = matches!(asked, Ok(true));
        if !asked {
            lock(&session.live).leave_to_user(ask);
        }
        asked
    }

    /// The user has the question from now on: the parent passed it on, or
    /// kept it too long. Does nothing once it is answered.
    pub async fn ask_user(&self, chat: ChatId, ask: Uuid) -> Result<(), ChatError> {
        let closed = self
            .store
            .write(move |ctx| {
                let closed = subchats::close_ask(ctx, chat, ask)?;
                if closed {
                    // The parent can't answer it any more.
                    subchats::post_up(ctx, chat, Post::Closed { ask })?;
                }
                Ok(closed)
            })
            .await?;
        if closed {
            self.question_waits(chat, ask).await;
        }
        Ok(())
    }

    /// The open question behind `ask` waits for the user.
    async fn question_waits(&self, chat: ChatId, ask: Uuid) {
        let session = lock(&self.sessions).get(&chat).cloned();
        let Some(session) = session else { return };
        if !lock(&session.live).leave_to_user(ask) {
            return;
        }
        let _ = self
            .store
            .write(move |ctx| {
                let waits = lock(&session.live).asks_the_user();
                if waits
                    && chats::get(ctx.conn(), chat)?
                        .is_some_and(|record| record.status == ChatStatus::Running)
                {
                    chats::set_status(ctx, chat, ChatStatus::NeedsYou, None)?;
                }
                Ok(())
            })
            .await;
        self.store.announce(Change::Chat(chat));
    }

    /// The parent's answer to a question of the chat's agent. It is never the
    /// user's: it says so, and allows nothing. False once somebody else
    /// answered, or the user has the question.
    pub async fn parent_answers(
        &self,
        chat: ChatId,
        ask: Uuid,
        answers: &[String],
        restricted: bool,
    ) -> Result<bool, ChatError> {
        let session = lock(&self.sessions).get(&chat).cloned();
        let open = session.as_ref().and_then(|session| {
            lock(&session.live)
                .open_requests
                .iter()
                .find(|open| open.with_parent == Some(ask))
                .cloned()
        });
        let closed = self
            .store
            .write(move |ctx| subchats::close_ask(ctx, chat, ask))
            .await?;
        let (true, Some(session), Some(open)) = (closed, session, open) else {
            return Ok(false);
        };
        let request = RequestId(open.id.clone());
        let questions = {
            let state = session.state.lock().await;
            state
                .transcript
                .rows()
                .iter()
                .rev()
                .find_map(|row| match row {
                    Row::Card {
                        request: id,
                        kind: RequestKind::Questions { questions },
                        ..
                    } if *id == request => Some(questions.clone()),
                    _ => None,
                })
                .unwrap_or_default()
        };
        let said = |index: usize| {
            answers
                .get(index)
                .or(answers.first().filter(|_| answers.len() == 1))
                .map_or("No answer.", |text| cut(text, ASK_LIMIT))
                .to_owned()
        };
        let map = questions
            .iter()
            .enumerate()
            .map(|(index, question)| {
                let text = format!(
                    "From the parent chat's agent, not from the user: {}",
                    said(index)
                );
                (question.id.clone(), vec![text])
            })
            .collect();
        let given = async {
            if restricted {
                // Into a running turn, so with what counts before one.
                let record = self.record(chat).await?;
                let admits = self.admits(&record).await;
                self.store.write(admits).await?;
                self.check_turn(&session).await?;
            }
            self.answer(chat, &open.id, Answer::Answers(map), None)
                .await
        };
        if let Err(error) = given.await {
            // It couldn't be given: then it is the user's.
            self.question_waits(chat, ask).await;
            return Err(error);
        }
        let all: Vec<String> = (0..questions.len()).map(said).collect();
        let by = self.parents_title(chat).await;
        let _ = self
            .notice(chat, &format!("Answered by {by}: {}", all.join(" / ")))
            .await;
        Ok(true)
    }

    /// What the chat's parent is called, for a line in its own transcript.
    async fn parents_title(&self, chat: ChatId) -> String {
        let title = self
            .read(move |store| {
                store.read(|conn| {
                    let Some(parent) = subchats::parent(conn, chat)? else {
                        return Ok(None);
                    };
                    if let Some(record) = chats::get(conn, parent)? {
                        return Ok(Some(record.title));
                    }
                    Ok(aitvaras_store::mirrors::get(conn, parent)?.map(|copy| copy.head.title))
                })
            })
            .await;
        let title = title.ok().flatten().unwrap_or_default();
        match title.split_whitespace().collect::<Vec<_>>().join(" ") {
            title if title.is_empty() => "the parent chat".into(),
            title => title,
        }
    }

    /// Questions and proposals a parent kept too long go to the user.
    pub(super) async fn pass_on_overdue(&self) {
        let now = self.store.now_ms();
        let overdue = self
            .read(move |store| store.read(|conn| subchats::overdue(conn, now)))
            .await
            .unwrap_or_default();
        for (chat, ask) in overdue {
            let _ = self.ask_user(chat, ask).await;
        }
    }

    pub(super) async fn next_overdue(&self) -> Option<u64> {
        self.read(|store| store.read(subchats::next_overdue))
            .await
            .ok()
            .flatten()
    }

    /// The agent has been silent for long: its parent hears it once.
    pub(super) async fn report_silent(&self, chat: ChatId, minutes: u64) {
        let text = format!("Its agent gave no sign of life for {minutes} minutes.");
        let _ = self
            .store
            .write(move |ctx| subchats::report(ctx, chat, Outcome::Silent, text, true))
            .await;
    }

    /// The chat doesn't go on by itself after an outage: its parent hears
    /// that the turn failed, or that the one that still runs is stuck.
    pub(super) async fn report_gave_up(&self, chat: ChatId) {
        let _ = self
            .store
            .write(move |ctx| {
                subchats::send_held(ctx, chat, false)?;
                if chats::get(ctx.conn(), chat)?.is_some_and(|r| r.status.is_active()) {
                    let text = "Its agent lost the connection and doesn't go on by itself.";
                    subchats::report(ctx, chat, Outcome::Silent, text.into(), true)?;
                }
                Ok(())
            })
            .await;
    }

    /// Whatever the try to go on came to: a report that still waits is due.
    /// Any Stop after `revision` was the user's.
    pub(super) async fn settle_held(&self, chat: ChatId, revision: i64) {
        let _ = self
            .store
            .write(move |ctx| {
                let stopped = chats::get(ctx.conn(), chat)?
                    .is_some_and(|record| record.stop_revision > revision);
                subchats::send_held(ctx, chat, stopped)
            })
            .await;
    }

    /// Stops the chat and every subchat of it that runs here, and takes back
    /// the starts no device has claimed.
    pub async fn stop_all(self: &Arc<Self>, parent: ChatId) -> Result<(), ChatError> {
        self.store
            .write(move |ctx| aitvaras_store::workers::cancel_waiting(ctx, parent))
            .await?;
        let children = self
            .read(move |store| store.read(|conn| subchats::here(conn, parent)))
            .await?;
        let mut result = self.stop(parent).await;
        for child in children {
            let stopped = self.stop(child).await;
            result = result.and(stopped);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aitvaras_agents::transcript::ToolState;

    fn user() -> Row {
        Row::User {
            input: InputId(Uuid::nil()),
            text: "Go".into(),
            accepted: true,
            attachments: Vec::new(),
            into_turn: false,
        }
    }

    fn said(text: &str, commentary: bool) -> Row {
        Row::Assistant {
            item: "i".into(),
            text: text.into(),
            commentary,
            suggestions: Vec::new(),
        }
    }

    fn report(rows: &[Row], first: bool) -> TurnReport {
        turn_report(
            rows,
            AgentKind::Claude,
            ChatStatus::Idle,
            first,
            Some(3_400),
        )
    }

    #[test]
    fn a_report_has_the_last_answer_the_files_and_the_time() {
        let edit = Row::Tool {
            call: "c".into(),
            name: "Edit".into(),
            input: serde_json::json!({"file_path": "/work/a.rs"}),
            state: ToolState::Succeeded,
            output: String::new(),
            warnings: Vec::new(),
            flagged: None,
        };
        let rows = [
            user(),
            said("Looking", true),
            said("First", false),
            edit,
            said("All tests pass.", false),
        ];
        let report = report(&rows, true);
        assert_eq!(report.outcome, Outcome::Finished);
        assert_eq!(
            report.text,
            "The turn is done. It took 3 seconds.\nChanged files: /work/a.rs\n\
             Answer:\nAll tests pass."
        );
        assert!(report.opening);
    }

    #[test]
    fn a_long_answer_is_cut_at_a_character_and_fits_a_message() {
        let long = "ä".repeat(ANSWER_LIMIT);
        let report = report(&[user(), said(&long, false)], false);
        assert!(report.by_user);
        assert!(report.text.contains("[Cut after 8 KB."));
        assert!(report.text.len() < aitvaras_model::conversation::TOPIC_LIMIT);
    }

    /// The app may quit before it hears that the end was stored, and write it
    /// again: the parent gets one report.
    #[test]
    fn a_turn_end_written_twice_is_reported_once() {
        use aitvaras_store::{Store, StoreConfig};
        use aitvaras_testkit::{ManualClock, SequentialIds};
        let dir = tempfile::tempdir().unwrap();
        let ids = SequentialIds::new();
        let store = Store::open(StoreConfig {
            path: dir.path().join("core.sqlite"),
            clock: ManualClock::new(),
            ids: ids.clone(),
            readers: 1,
        })
        .unwrap();
        let (parent, child) = (ChatId::new(ids.as_ref()), ChatId::new(ids.as_ref()));
        let project = aitvaras_model::ProjectId::GENERAL;
        store
            .write_blocking(move |ctx| {
                for id in [parent, child] {
                    chats::create(ctx, &chats::NewChat::by_user(id, project, "claude", "Chat"))?;
                }
                subchats::record(ctx, parent, child, None)?;
                subchats::attach(ctx, child, parent, None, None)?;
                chats::set_edit_audit(ctx, child, Some("{}"))
            })
            .unwrap();
        for _ in 0..2 {
            let log = super::super::PendingEditLog {
                entries: Vec::new(),
                status: Some(ChatStatus::Idle),
                report: Some(report(&[user(), said("Done", false)], false)),
            };
            store
                .write_blocking(move |ctx| store_log(ctx, child, log))
                .unwrap();
        }
        assert_eq!(store.read(subchats::posts).unwrap().len(), 1);
    }

    #[test]
    fn a_turn_that_never_ran_says_why() {
        let rows = [
            user(),
            Row::Marker(Marker::Notice("Codex isn't installed.".into())),
        ];
        let report = turn_report(&rows, AgentKind::Codex, ChatStatus::Failed, false, None);
        assert_eq!(report.text, "The turn failed: Codex isn't installed.");
    }

    #[test]
    fn how_a_turn_ended_comes_from_its_last_stop() {
        let ended = |outcome| {
            let rows = [
                Row::Marker(Marker::Autonomous(WakeReason::Conversation)),
                said("Half", false),
                Row::Marker(Marker::Stopped(outcome)),
                Row::Marker(Marker::Notice("Later".into())),
            ];
            let report = report(&rows, false);
            assert!(!report.by_user);
            report
        };
        assert_eq!(
            ended(TurnOutcome::Failed(FailureKind::Crashed)).text,
            "The turn failed: its agent process ended.\nAnswer:\nHalf"
        );
        let limit = ended(TurnOutcome::UsageLimit {
            resets_at: Some(12),
            limit: Some("Weekly limit".into()),
        });
        assert_eq!(limit.outcome, Outcome::UsageLimit);
        assert!(limit.text.contains("(Unix time 12)"));
        assert_eq!(ended(TurnOutcome::Interrupted).outcome, Outcome::Stopped);
    }
}
