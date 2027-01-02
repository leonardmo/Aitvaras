//! What starts a chat by itself next (design/components/composer.md, "Starts
//! by itself"). A chat's subchats can be on several devices, so the device that
//! has the chat can't tell alone: an app asks with the rows of all of them.

use serde::{Deserialize, Serialize};

use crate::chats::{ChatState, ChatSummary};
use crate::transcript::TranscriptLive;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum NextStart {
    /// A wake-up its agent set (Unix ms). Once it is due it waits for the chat.
    WakeUp { due_ms: u64 },
    /// That many subchats work on something whose end wakes the chat.
    Subchats { count: u32 },
    /// Nothing does until the user resumes the chat or sends a message.
    Never,
}

/// `None`: nothing is planned, or a turn runs. `subchats`: the chat's, from
/// every device in reach.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn next_start(live: TranscriptLive, subchats: Vec<ChatSummary>) -> Option<NextStart> {
    match live.state {
        ChatState::Running | ChatState::NeedsYou | ChatState::Moving => return None,
        ChatState::Finished | ChatState::Seen | ChatState::Failed | ChatState::Stopped => {}
    }
    if live.automation_paused {
        return Some(NextStart::Never);
    }
    if let Some(due_ms) = live.next_wakeup_ms {
        return Some(NextStart::WakeUp { due_ms });
    }
    // After a stop or an error a report waits for the user.
    if !matches!(live.state, ChatState::Finished | ChatState::Seen) {
        return None;
    }
    let count = subchats.iter().filter(|chat| chat.wakes_parent).count();
    (count > 0).then_some(NextStart::Subchats {
        count: count.try_into().unwrap_or(u32::MAX),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn live(state: ChatState, wakeup: Option<u64>, paused: bool) -> TranscriptLive {
        let mut live: TranscriptLive = serde_json::from_value(json!({ "state": "seen" })).unwrap();
        live.state = state;
        live.next_wakeup_ms = wakeup;
        live.automation_paused = paused;
        live
    }

    fn subchat(wakes_parent: bool) -> ChatSummary {
        serde_json::from_value(json!({
            "id": "a", "projectId": "p", "title": "T", "glyph": "chat", "archived": false,
            "agentTitle": "Claude Code", "state": "running", "unseen": false, "updatedMs": 0,
            "mode": "ask", "sandboxed": true, "wakesParent": wakes_parent,
        }))
        .unwrap()
    }

    #[test]
    fn only_something_planned_is_said() {
        let two = || vec![subchat(true), subchat(false), subchat(true)];
        let start = |state, wakeup, paused| next_start(live(state, wakeup, paused), two());
        let waits = Some(NextStart::Subchats { count: 2 });
        assert_eq!(start(ChatState::Finished, None, false), waits);
        assert_eq!(start(ChatState::Seen, None, false), waits);
        let idle = live(ChatState::Seen, None, false);
        assert_eq!(next_start(idle.clone(), vec![subchat(false)]), None);
        assert_eq!(next_start(idle, Vec::new()), None);

        let due = Some(NextStart::WakeUp { due_ms: 5 });
        for state in [ChatState::Seen, ChatState::Failed, ChatState::Stopped] {
            assert_eq!(start(state, Some(5), false), due, "its time is known");
            assert_eq!(start(state, Some(5), true), Some(NextStart::Never));
        }
        for state in [ChatState::Failed, ChatState::Stopped] {
            assert_eq!(start(state, None, false), None, "a report waits there");
        }
        for state in [ChatState::Running, ChatState::NeedsYou, ChatState::Moving] {
            assert_eq!(start(state, Some(5), true), None);
        }
    }
}
