//! The circle at a folded project's icon: the most urgent status of its
//! chats (shell-and-sidebar.md, "Sidebar, top to bottom"). The apps merge
//! the chats of several devices, so they ask with what each row shows; the
//! order and the words are the same in all of them.

use serde::{Deserialize, Serialize};

use crate::chats::ChatState;

/// What one chat's mark depends on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ChatSignal {
    pub state: ChatState,
    /// `ChatSummary::proposal_waits`.
    pub proposal_waits: bool,
    /// `ChatSummary::stuck` is set.
    pub stuck: bool,
}

/// Most urgent first: this is the order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum ProjectStatusKind {
    NeedsYou,
    Failed,
    /// A running turn that doesn't get on.
    Stuck,
    Running,
    /// Finished, and the user hasn't looked yet.
    Finished,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ProjectStatus {
    pub kind: ProjectStatusKind,
    /// The hover text, such as "1 chat needs you".
    pub text: String,
}

/// `None` when nothing goes on in the project.
pub fn project_status(chats: &[ChatSignal]) -> Option<ProjectStatus> {
    let kinds = || chats.iter().filter_map(|chat| kind(*chat));
    let kind = kinds().min()?;
    let count = kinds().filter(|other| *other == kind).count();
    let one = count == 1;
    let says = match kind {
        ProjectStatusKind::NeedsYou if one => "needs you",
        ProjectStatusKind::NeedsYou => "need you",
        ProjectStatusKind::Failed => "failed",
        ProjectStatusKind::Stuck if one => "is not responding",
        ProjectStatusKind::Stuck => "are not responding",
        ProjectStatusKind::Running if one => "is running",
        ProjectStatusKind::Running => "are running",
        ProjectStatusKind::Finished => "finished",
    };
    let chats = if one { "chat" } else { "chats" };
    Some(ProjectStatus {
        kind,
        text: format!("{count} {chats} {says}"),
    })
}

fn kind(chat: ChatSignal) -> Option<ProjectStatusKind> {
    // A proposal waits for the user whatever the turn does.
    if chat.proposal_waits {
        return Some(ProjectStatusKind::NeedsYou);
    }
    match chat.state {
        ChatState::NeedsYou => Some(ProjectStatusKind::NeedsYou),
        ChatState::Failed => Some(ProjectStatusKind::Failed),
        ChatState::Running if chat.stuck => Some(ProjectStatusKind::Stuck),
        ChatState::Running => Some(ProjectStatusKind::Running),
        ChatState::Finished => Some(ProjectStatusKind::Finished),
        ChatState::Stopped | ChatState::Moving | ChatState::Seen => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(state: ChatState) -> ChatSignal {
        ChatSignal {
            state,
            proposal_waits: false,
            stuck: false,
        }
    }

    fn text(chats: &[ChatSignal]) -> Option<String> {
        project_status(chats).map(|status| status.text)
    }

    #[test]
    fn the_most_urgent_chat_wins_in_any_order() {
        let stuck = ChatSignal {
            stuck: true,
            ..chat(ChatState::Running)
        };
        // Least urgent first: each one added wins over all before it.
        let louder = [
            (chat(ChatState::Finished), ProjectStatusKind::Finished),
            (chat(ChatState::Running), ProjectStatusKind::Running),
            (stuck, ProjectStatusKind::Stuck),
            (chat(ChatState::Failed), ProjectStatusKind::Failed),
            (chat(ChatState::NeedsYou), ProjectStatusKind::NeedsYou),
        ];
        let mut chats = vec![chat(ChatState::Seen)];
        for (next, kind) in louder {
            chats.push(next);
            assert_eq!(project_status(&chats).unwrap().kind, kind);
            chats.rotate_left(1);
            assert_eq!(project_status(&chats).unwrap().kind, kind);
        }
    }

    #[test]
    fn a_quiet_project_shows_nothing() {
        assert_eq!(project_status(&[]), None);
        let quiet = [ChatState::Seen, ChatState::Stopped, ChatState::Moving];
        assert_eq!(project_status(&quiet.map(chat)), None);
        // Left over from a turn that ended.
        let ended = ChatSignal {
            stuck: true,
            ..chat(ChatState::Seen)
        };
        assert_eq!(project_status(&[ended]), None);
    }

    #[test]
    fn a_waiting_proposal_needs_the_user_whatever_the_turn_does() {
        let waits = |state| ChatSignal {
            state,
            proposal_waits: true,
            stuck: true,
        };
        for state in [ChatState::Seen, ChatState::Running, ChatState::Failed] {
            assert_eq!(text(&[waits(state)]).unwrap(), "1 chat needs you");
        }
    }

    #[test]
    fn the_text_counts_only_the_chats_with_that_status() {
        use ChatState::*;
        assert_eq!(
            text(&[NeedsYou, Running, NeedsYou].map(chat)).unwrap(),
            "2 chats need you"
        );
        assert_eq!(
            text(&[Running, Finished].map(chat)).unwrap(),
            "1 chat is running"
        );
        assert_eq!(
            text(&[Running, Running].map(chat)).unwrap(),
            "2 chats are running"
        );
        assert_eq!(text(&[Failed, Running].map(chat)).unwrap(), "1 chat failed");
        assert_eq!(text(&[Finished].map(chat)).unwrap(), "1 chat finished");
        let stuck = ChatSignal {
            stuck: true,
            ..chat(Running)
        };
        assert_eq!(text(&[stuck]).unwrap(), "1 chat is not responding");
        assert_eq!(text(&[stuck, stuck]).unwrap(), "2 chats are not responding");
    }
}
