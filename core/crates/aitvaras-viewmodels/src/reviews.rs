//! A review with fresh eyes as its chat shows it
//! (design/components/transcript-and-cards.md, "The review card").

use aitvaras_chat::agent_title;
use aitvaras_model::ChatId;
use aitvaras_store::chats::{self, ChatRecord};
use aitvaras_store::reviews::{self, Review, ReviewResult};
use aitvaras_store::{StoreError, agent_models};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::markdown::{MdBlock, Places};
use crate::said;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum ReviewState {
    Running,
    Findings,
    /// The reviewer's answer in another form.
    Answer,
    Clean,
    Failed,
    Stopped,
}

/// Findings of one kind: each in the reviewer's words (D19).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ReviewGroup {
    pub title: String,
    pub findings: Vec<Vec<MdBlock>>,
}

/// The card at the end of the chat that was reviewed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ReviewView {
    /// The reviewer's chat, for Open. `None` once it was deleted.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub chat: Option<String>,
    pub state: ReviewState,
    pub headline: String,
    /// "By Claude Code, Opus".
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub by: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub groups: Vec<ReviewGroup>,
    /// An answer in another form.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub answer: Vec<MdBlock>,
    /// Why it failed.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub reason: Option<String>,
    /// "Fix These" would reach the agent now.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub can_fix: bool,
}

/// The chat changed files nobody reviewed yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ReviewOffer {
    /// Why it can't be reviewed now.
    #[serde(default)]
    #[cfg_attr(feature = "ffi", uniffi(default))]
    pub blocked: Option<String>,
}

/// "By" and whether the reviewer works, `None` without its chat.
type Reviewer = Option<(String, bool)>;

/// What a chat's screen keeps of its review between two reads.
#[derive(Default)]
pub(crate) struct Kept {
    /// The reviewer's record and the review the card was made from.
    card: Option<(Review, Reviewer, ReviewView)>,
    /// The chat's revision and the row after which files count, and whether
    /// any changed since.
    changed: Option<((u64, u64), bool)>,
}

impl Kept {
    /// The card waits for its reviewer, so a change of any chat may end it.
    pub(crate) fn runs(&self) -> bool {
        self.card
            .as_ref()
            .is_some_and(|(_, _, view)| view.state == ReviewState::Running)
    }

    /// The card and the offer of a chat this device runs.
    pub(crate) fn load(
        &mut self,
        conn: &Connection,
        record: &ChatRecord,
        asks: bool,
        places: &Places,
    ) -> Result<(Option<ReviewView>, Option<ReviewOffer>), StoreError> {
        if record.parent.is_some() || record.reads_only {
            return Ok((None, None));
        }
        let idle = !record.status.is_active() && !record.archived;
        let review = reviews::get(conn, record.id)?;
        let reviewed = review.as_ref().map_or(0, Review::reviewed_to);
        let card = match review.filter(|review| !review.dismissed) {
            // Nothing to do about it, so it goes once the chat goes on.
            Some(review)
                if review.result == Some(ReviewResult::Clean) && record.rows > review.upto =>
            {
                None
            }
            Some(review) => {
                let reviewer = chats::get(conn, review.reviewer)?;
                let key = reviewer
                    .as_ref()
                    .map(|chat| (by(conn, chat).unwrap_or_default(), chat.status.is_active()));
                let held = self
                    .card
                    .take()
                    .filter(|(old, by, _)| *old == review && *by == key && review.result.is_some());
                let mut view = match held {
                    Some((_, _, view)) => view,
                    None => view(&review, reviewer.as_ref(), key.as_ref(), places),
                };
                view.can_fix =
                    idle && matches!(view.state, ReviewState::Findings | ReviewState::Answer);
                self.card = Some((review, key, view.clone()));
                Some(view)
            }
            None => None,
        };
        if card.is_none() {
            self.card = None;
        }
        let running = card
            .as_ref()
            .is_some_and(|card| card.state == ReviewState::Running);
        if !idle || asks || running {
            return Ok((card, None));
        }
        let key = (record.rev, reviewed);
        let changed = match self.changed {
            Some((held, changed)) if held == key => changed,
            _ => !aitvaras_chat::files_changed(conn, record.id, reviewed)?.is_empty(),
        };
        self.changed = Some((key, changed));
        if !changed {
            return Ok((card, None));
        }
        // Whether a local model counts as one is checked at the start.
        let cloud = record.mark.restricted
            && !aitvaras_chat::reviewer_of(conn, record)
                .ok()
                .and_then(|(agent, ..)| aitvaras_chat::parse_agent(&agent).ok())
                .is_some_and(|kind| kind == aitvaras_agents::AgentKind::Pi);
        let blocked = cloud.then(|| aitvaras_chat::NEEDS_LOCAL_REVIEWER.to_owned());
        Ok((card, Some(ReviewOffer { blocked })))
    }
}

fn by(conn: &Connection, reviewer: &ChatRecord) -> Result<String, StoreError> {
    let (model, _) = reviewer.running_model();
    let agent = aitvaras_chat::parse_agent(reviewer.running_agent())
        .map_or_else(|_| reviewer.agent.clone(), |kind| agent_title(kind).into());
    if model.is_empty() {
        return Ok(format!("By {agent}"));
    }
    let listed = agent_models::get(conn, reviewer.running_agent())?
        .and_then(|list| {
            serde_json::from_str::<Vec<aitvaras_agents::models::ModelInfo>>(&list.models).ok()
        })
        .and_then(|models| models.into_iter().find(|info| info.id == model))
        .map(|info| info.name);
    Ok(format!("By {agent}, {}", listed.unwrap_or(model)))
}

fn view(
    review: &Review,
    reviewer: Option<&ChatRecord>,
    key: Option<&(String, bool)>,
    places: &Places,
) -> ReviewView {
    let mut view = ReviewView {
        chat: reviewer.map(|chat| ChatId::to_string(&chat.id)),
        state: ReviewState::Running,
        headline: "Reviewing the changes".into(),
        by: key.map(|(by, _)| by.clone()),
        groups: Vec::new(),
        answer: Vec::new(),
        reason: None,
        can_fix: false,
    };
    match &review.result {
        None if reviewer.is_some() => {}
        None | Some(ReviewResult::Stopped) => {
            view.state = ReviewState::Stopped;
            view.headline = "The review was stopped".into();
        }
        // Reviewed again in its own chat after it failed.
        Some(ReviewResult::Failed(_)) if key.is_some_and(|(_, active)| *active) => {}
        Some(ReviewResult::Failed(why)) => {
            view.state = ReviewState::Failed;
            view.headline = "The review failed".into();
            view.reason = Some(why.clone());
        }
        Some(ReviewResult::Clean) => {
            view.state = ReviewState::Clean;
            view.headline = "Nothing to fix".into();
        }
        Some(ReviewResult::Answer(text)) => {
            view.state = ReviewState::Answer;
            view.headline = "The review".into();
            view.answer = said::blocks(text, places);
        }
        Some(ReviewResult::Findings(found)) => {
            view.state = ReviewState::Findings;
            let mut counts = Vec::new();
            for (title, one, many, items) in [
                ("Must fix", "must fix", "must fix", &found.must),
                ("Should fix", "should fix", "should fix", &found.should),
                ("Questions", "question", "questions", &found.questions),
            ] {
                if items.is_empty() {
                    continue;
                }
                let word = if items.len() == 1 { one } else { many };
                counts.push(format!("{} {word}", items.len()));
                view.groups.push(ReviewGroup {
                    title: title.into(),
                    findings: items
                        .iter()
                        .map(|item| said::blocks(item, places))
                        .collect(),
                });
            }
            view.headline = counts.join(", ");
        }
    }
    view
}
