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
//!   answer names it, and counts once; on an accepted proposal, whose servers
//!   are finished in steps, once per step.

use std::collections::HashSet;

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
    /// The IDs of all its waiting approvals, also those of no chat. Only
    /// [`WaitingView::number`] counts them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approvals: Vec<String>,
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

impl WaitingCard {
    /// Servers of an accepted proposal are finished in several steps, each on
    /// its own, and Reject stays usable meanwhile (mcp-servers.md, "Declining
    /// later"). So an answer there locks out only a double click.
    fn has_steps(&self) -> bool {
        matches!(self, WaitingCard::Proposal { proposal } if proposal.status == "approved")
    }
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
    /// Everything that waits for the user's answer, for the app's icon: the
    /// cards of every chat, the open one too, and the devices that ask.
    pub number: u32,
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
    cards(chat) > 0
}

/// How many cards of the chat wait for an answer.
pub(crate) fn cards(chat: &SubchatRow) -> usize {
    chat.approvals.len()
        + chat.cards.iter().filter(|row| waits(row)).count()
        + chat.proposals.iter().filter(|p| undecided(p)).count()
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

/// Every chat with a card that can be answered now, once.
fn chats(places: &[WaitingPlace]) -> Vec<(Option<String>, String, SubchatRow)> {
    let mut chats: Vec<(Option<String>, String, SubchatRow)> = Vec::new();
    for place in places.iter().filter(|place| place.can_answer) {
        for chat in &place.chats {
            // While a chat moves, two devices may send it.
            if !chats
                .iter()
                .any(|(_, _, known)| known.chat.id == chat.chat.id)
            {
                chats.push((place.device.clone(), place.name.clone(), chat.clone()));
            }
        }
    }
    // Chat IDs are in the order the chats were started.
    chats.sort_by(|a, b| a.2.chat.id.cmp(&b.2.chat.id));
    chats
}

/// How many answers are waited for. An approval that a chat shows is also in
/// its device's list, and counts once.
fn number(places: &[WaitingPlace], chats: &[(Option<String>, String, SubchatRow)]) -> u32 {
    let mut approvals: HashSet<&str> = places
        .iter()
        .filter(|place| place.can_answer)
        .flat_map(|place| place.approvals.iter().map(String::as_str))
        .collect();
    let mut others = 0;
    for (_, _, chat) in chats {
        approvals.extend(chat.approvals.iter().map(|card| card.id.as_str()));
        for row in chat.cards.iter().filter(|row| waits(row)) {
            match &row.item {
                TranscriptItem::Approval {
                    card_id: Some(id), ..
                } => {
                    approvals.insert(id);
                }
                _ => others += 1,
            }
        }
        others += chat.proposals.iter().filter(|p| undecided(p)).count();
    }
    u32::try_from(approvals.len() + others).unwrap_or(u32::MAX)
}

fn items(chats: Vec<(Option<String>, String, SubchatRow)>) -> Vec<Item> {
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
    number: u32,
    open_chat: Option<String>,
    top: Option<Top>,
    turns: u64,
}

impl WaitingDesk {
    /// What the devices have now, the chat the user looks at, and how many
    /// devices ask for something the user can answer here.
    pub fn update(
        &mut self,
        places: Vec<WaitingPlace>,
        open_chat: Option<String>,
        devices: u32,
        now: u64,
    ) {
        let before = self.at();
        let moved = self.open_chat != open_chat;
        let mut chats = chats(&places);
        self.number = devices.saturating_add(number(&places, &chats));
        // The open chat shows its own cards and those of its subchats.
        chats.retain(|(_, _, chat)| {
            open_chat.as_deref().is_none_or(|open| {
                chat.chat.id != open && chat.chat.parent.as_deref() != Some(open)
            })
        });
        self.items = items(chats);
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
        let steps = self
            .items
            .iter()
            .find(|item| item.key == top.key)
            .is_some_and(|item| item.card.has_steps());
        top.armed_at = now.saturating_add(if steps { ARM_MS } else { RETRY_MS });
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
        WaitingView {
            bar,
            number: self.number,
            shown,
        }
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
