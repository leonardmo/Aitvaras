//! What waits in other chats, over the open one (#700).

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use aitvaras_viewmodels::{WaitingDesk, WaitingPlace, WaitingView};

/// Which card is on top and which answers count. See
/// `aitvaras_viewmodels::waiting`. Every call returns what to draw now.
#[derive(Debug, uniffi::Object)]
pub struct CardDesk {
    desk: Mutex<WaitingDesk>,
    started: Instant,
}

impl CardDesk {
    fn with(&self, act: impl FnOnce(&mut WaitingDesk, u64)) -> WaitingView {
        let mut desk = self.desk.lock().unwrap_or_else(PoisonError::into_inner);
        let now = u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        act(&mut desk, now);
        desk.view(now)
    }
}

#[uniffi::export]
impl CardDesk {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            desk: Mutex::default(),
            started: Instant::now(),
        })
    }

    /// What the devices have now, and the chat the user looks at (`None` in
    /// a new one). `devices`: how many devices wait to join or ask to use
    /// another one, where the user can say yes here.
    pub fn update(
        &self,
        places: Vec<WaitingPlace>,
        open_chat: Option<String>,
        devices: u32,
    ) -> WaitingView {
        self.with(|desk, now| desk.update(places, open_chat, devices, now))
    }

    pub fn view(&self) -> WaitingView {
        self.with(|_, _| {})
    }

    pub fn open(&self) -> WaitingView {
        self.with(|desk, now| desk.open(now))
    }

    /// Puts the cards away. Nothing is answered.
    pub fn put_away(&self) -> WaitingView {
        self.with(|desk, _| desk.close())
    }

    pub fn next(&self) -> WaitingView {
        self.with(|desk, now| desk.next(now))
    }

    /// Whether an answer to the card shown as `turn` counts. Ask right
    /// before sending it, and send nothing on a no.
    pub fn answer(&self, turn: u64) -> bool {
        let mut counts = false;
        self.with(|desk, now| counts = desk.answer(turn, now));
        counts
    }
}
