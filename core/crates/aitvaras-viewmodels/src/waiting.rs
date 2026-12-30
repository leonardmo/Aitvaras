//! What waits for the user in other chats, one card at a time over the one
//! they look at (#700; transcript-and-cards.md, "From any chat").
//!
//! The apps draw what [`WaitingDesk`] says and send an answer only after it
//! took it. It decides here, once for every app, what makes an answer count:
//!
//! - The card on top never changes by itself while it still waits. New ones
//!   go behind it.
//! - A card that appears, or whose content changes, can't be answered for
//!   [`ARM_MS`]. So a click or tap meant for what was there before, or the
//!   second half of a double one, answers nothing.
//! - Each appearance has a number of its own ([`WaitingShown::turn`]). An
//!   answer names it, and counts once.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::ApprovalCardView;
use crate::chats::ChatSummary;
use crate::proposals::ProposalView;
use crate::subchats::SubchatRow;
use crate::transcript::{TranscriptItem, TranscriptRow};

/// Longer than the pause within a double click or a double tap.
pub const ARM_MS: u64 = 800;
/// When nothing came of an answer (the device couldn't be reached), it can be
/// given again.
const RETRY_MS: u64 = 8_000;

/// One device and its chats with a card, as the app has them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct WaitingPlace {
    /// Its device ID; `None` is the device the app runs on.
    pub device: Option<String>,
    pub name: String,
    /// It can be reached and lets this device use it (D35).
    pub can_answer: bool,
    pub chats: Vec<SubchatRow>,
}

/// One card, the same one its chat shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
// One or none at a time, so its size doesn't matter.
#[allow(clippy::large_enum_variant)]
pub enum WaitingCard {
    /// An approval, a plan or questions of the chat's transcript.
    Row {
        row: TranscriptRow,
    },
    /// An approval of one of Aitvaras's own tools.
    Approval {
        card: ApprovalCardView,
    },
    Proposal {
        proposal: ProposalView,
    },
}

/// The card on top.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct WaitingShown {
    /// Changes with every appearance and every change of the card. An
    /// answer names it.
    pub turn: u64,
    /// The device that runs the chat, as in [`WaitingPlace`].
    pub device: Option<String>,
    pub device_name: String,
    pub chat: ChatSummary,
    pub card: WaitingCard,
    /// "1 of 3"; nothing when it's the only one.
    pub count: Option<String>,
    /// Its buttons work now.
    pub armed: bool,
    /// Otherwise: when to look again, in ms.
    pub look_in_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct WaitingView {
    /// "2 chats need you"; nothing when none does, or the open chat shows it.
    pub bar: Option<String>,
    /// While the user has the cards open.
    pub shown: Option<WaitingShown>,
}

/// Whether the user can answer `row`'s item now.
fn waits(row: &TranscriptRow) -> bool {
    match &row.item {
        TranscriptItem::Approval {
            actionable,
            card_id,
            ..
        } => *actionable && card_id.is_some(),
        TranscriptItem::Plan { actionable, .. } | TranscriptItem::Questions { actionable, .. } => {
            *actionable
        }
        _ => false,
    }
}

/// Servers that just connected only tell so.
fn undecided(proposal: &ProposalView) -> bool {
    proposal.status == "pending"
        || proposal.status == "approved"
            && (proposal.servers.is_empty()
                || proposal.servers.iter().any(|s| s.status != "enabled"))
}

pub(crate) fn has_card(chat: &SubchatRow) -> bool {
    !chat.approvals.is_empty()
        || chat.cards.iter().any(waits)
        || chat.proposals.iter().any(undecided)
}

#[derive(Clone, Debug)]
struct Item {
    /// The device, the chat and the card.
    key: String,
    /// Everything the card says and does.
    content: [u8; 32],
    device: Option<String>,
    device_name: String,
    chat: ChatSummary,
    card: WaitingCard,
}

fn items(places: Vec<WaitingPlace>, open: Option<&str>) -> Vec<Item> {
    let mut chats: Vec<(Option<String>, String, SubchatRow)> = Vec::new();
    for place in places.into_iter().filter(|place| place.can_answer) {
        for chat in place.chats {
            // The open chat shows its own cards and those of its subchats.
            let shown = open.is_some_and(|open| {
                chat.chat.id == open || chat.chat.parent.as_deref() == Some(open)
            });
            // While a chat moves, two devices may send it.
            if !shown
                && !chats
                    .iter()
                    .any(|(_, _, known)| known.chat.id == chat.chat.id)
            {
                chats.push((place.device.clone(), place.name.clone(), chat));
            }
        }
    }
    // Chat IDs are in the order the chats were started.
    chats.sort_by(|a, b| a.2.chat.id.cmp(&b.2.chat.id));
    let mut items = Vec::new();
    for (device, device_name, chat) in chats {
        let summary = chat.chat;
        let rows = chat.cards.into_iter().filter(waits).map(|row| {
            let request = match &row.item {
                TranscriptItem::Approval { request, .. }
                | TranscriptItem::Plan { request, .. }
                | TranscriptItem::Questions { request, .. } => request.as_str(),
                _ => "",
            };
            let key = format!("row {} {request}", row.seq);
            (key, WaitingCard::Row { row })
        });
        let approvals = chat
            .approvals
            .into_iter()
            .map(|card| (format!("card {}", card.id), WaitingCard::Approval { card }));
        let proposals = chat
            .proposals
            .into_iter()
            .filter(undecided)
            .map(|proposal| {
                (
                    format!("proposal {}", proposal.id),
                    WaitingCard::Proposal { proposal },
                )
            });
        for (key, card) in rows.chain(approvals).chain(proposals) {
            let text = serde_json::to_vec(&card).unwrap_or_default();
            items.push(Item {
                key: format!("{device:?} {} {key}", summary.id),
                content: Sha256::digest(&text).into(),
                device: device.clone(),
                device_name: device_name.clone(),
                chat: summary.clone(),
                card,
            });
        }
    }
    items
}

#[derive(Clone, Debug)]
struct Top {
    key: String,
    content: [u8; 32],
    turn: u64,
    /// Its buttons work from then on.
    armed_at: u64,
}

/// What waits, and which card is on top. Times are milliseconds of any clock
/// that only goes forward.
#[derive(Debug, Default)]
pub struct WaitingDesk {
    items: Vec<Item>,
    open_chat: Option<String>,
    top: Option<Top>,
    turns: u64,
}

impl WaitingDesk {
    /// What the devices have now, and the chat the user looks at.
    pub fn update(&mut self, places: Vec<WaitingPlace>, open_chat: Option<String>, now: u64) {
        let before = self.at();
        let moved = self.open_chat != open_chat;
        self.items = items(places, open_chat.as_deref());
        self.open_chat = open_chat;
        let Some(top) = &self.top else { return };
        // Going to another chat puts the cards away.
        if moved || self.items.is_empty() {
            self.top = None;
            return;
        }
        match self.items.iter().position(|item| item.key == top.key) {
            Some(at) if self.items[at].content == top.content => {}
            Some(at) => self.show(at, now),
            // Answered, here or elsewhere, or it ended: the one after it.
            None => self.show(before.unwrap_or(0) % self.items.len(), now),
        }
    }

    /// The user opens the cards.
    pub fn open(&mut self, now: u64) {
        if self.top.is_none() && !self.items.is_empty() {
            self.show(0, now);
        }
    }

    /// The user puts them away. Nothing is answered.
    pub fn close(&mut self) {
        self.top = None;
    }

    /// The next card, without answering this one.
    pub fn next(&mut self, now: u64) {
        if let Some(at) = self.at()
            && self.items.len() > 1
        {
            self.show((at + 1) % self.items.len(), now);
        }
    }

    /// Whether an answer to the card that appeared as `turn` counts. The app
    /// sends it only then.
    pub fn answer(&mut self, turn: u64, now: u64) -> bool {
        let Some(top) = &mut self.top else {
            return false;
        };
        if top.turn != turn || now < top.armed_at {
            return false;
        }
        top.armed_at = now.saturating_add(RETRY_MS);
        true
    }

    pub fn view(&self, now: u64) -> WaitingView {
        let mut chats: Vec<&str> = self.items.iter().map(|i| i.chat.id.as_str()).collect();
        chats.dedup();
        let bar = match chats.len() {
            0 => None,
            1 => Some("1 chat needs you".to_owned()),
            n => Some(format!("{n} chats need you")),
        };
        let shown = self.at().zip(self.top.as_ref()).map(|(at, top)| {
            let item = &self.items[at];
            let total = self.items.len();
            WaitingShown {
                turn: top.turn,
                device: item.device.clone(),
                device_name: item.device_name.clone(),
                chat: item.chat.clone(),
                card: item.card.clone(),
                count: (total > 1).then(|| format!("{} of {total}", at + 1)),
                armed: now >= top.armed_at,
                look_in_ms: top.armed_at.checked_sub(now).filter(|left| *left > 0),
            }
        });
        WaitingView { bar, shown }
    }

    fn at(&self) -> Option<usize> {
        let top = self.top.as_ref()?;
        self.items.iter().position(|item| item.key == top.key)
    }

    fn show(&mut self, at: usize, now: u64) {
        self.turns += 1;
        self.top = Some(Top {
            key: self.items[at].key.clone(),
            content: self.items[at].content,
            turn: self.turns,
            armed_at: now.saturating_add(ARM_MS),
        });
    }
}
