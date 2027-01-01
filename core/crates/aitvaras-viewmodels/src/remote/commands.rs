//! Commands the user runs from a chat on another device (D43).
//!
//! The device that has the chat runs the command and keeps everything:
//! which command it was, its output and its end. It takes a click only from
//! a device with a screen that may use it (D35), and checks it like one of
//! its own ([`Core::run_command`]). The other device sends clicks and keys
//! and gets the panel's lines.
//!
//! **What is typed arrives once and in order, or not at all.** It goes out
//! one message after the other. A message without an answer isn't sent
//! again, and what waited behind it is dropped: typed late, it could answer
//! another question than the one the user saw.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};
use std::time::Duration;

use aitvaras_contain::lock;
use aitvaras_mesh::{DeviceId, Mesh};
use aitvaras_store::accepted::{self, DeviceRole};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, watch};
use uuid::Uuid;

use super::client::RemoteClient;
use super::devices::DeviceLink;
use super::host::send;
use super::wire::{Action, AppMessage, Reply, ScreenSpec};
use crate::commands::output::{Shown, TerminalLine, TerminalPatch};
use crate::commands::runs::{Runs, Screen};
use crate::commands::{
    CommandRow, CommandsListener, TerminalInput, TerminalListener, keys, screen,
};
use crate::core::commands::{CommandStart, CommandStop, RunCommand, run_id, size};
use crate::core::{Core, RemoteDevice, unexpected};
use crate::error::CoreError;
use crate::subscription::Subscription;

/// The least time between two updates of a panel on another device.
const FRAME: Duration = Duration::from_millis(50);
/// Of the output, a panel elsewhere gets the end first: about this much.
const FIRST: usize = 1024 * 1024;
/// How much one message has of it. A line takes far less.
const PIECE: usize = 256 * 1024;
/// Commands per message; one is at most 64 KB long, and twice that as JSON.
const ROWS: usize = 4;
/// What may wait to be typed.
const TYPED: usize = 256;
/// Typed at once.
const TOGETHER: usize = 64;
/// The longest paste one message can carry.
const MAX_PASTE: usize = 256 * 1024;
/// How often a Stop that didn't arrive is tried again, at first and at last.
const STOP_AGAIN: Duration = Duration::from_secs(1);
const STOP_AGAIN_MAX: Duration = Duration::from_secs(30);
/// How long an equal click counts as the one whose answer never came.
const SAME_CLICK_MS: u64 = 60 * 60 * 1000;

/// What the user does in an app on another device.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum CommandAction {
    Run {
        click: RunCommand,
    },
    /// Keys, and the panel's size before them when it changed. `number`
    /// counts up for each `writer`, so one never arrives twice.
    Type {
        run: String,
        writer: Uuid,
        number: u64,
        size: Option<(u16, u16)>,
        inputs: Vec<TerminalInput>,
    },
    Stop {
        run: String,
    },
    Forget {
        run: String,
    },
    /// Send to Chat: the output goes from there into the chat there.
    Send {
        run: String,
    },
}

/// The list of commands on its way, always all of it: one message may be
/// too short for it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommandsPart {
    pub first: bool,
    pub commands: Vec<CommandRow>,
    pub last: bool,
}

/// Whether `from` has a screen, so that a user can click there. One that
/// can't be read, or never said so, has none.
async fn has_screen(core: &Core, from: DeviceId) -> bool {
    let id = from.to_hex();
    core.read_blocking(move |conn| accepted::accepted(conn, &id))
        .await
        .ok()
        .flatten()
        .is_some_and(|device| device.role == Some(DeviceRole::Screen))
}

fn no_screen() -> CoreError {
    CoreError::NotAllowed {
        message: "Only a device with a screen can run commands on another one.".into(),
    }
}

/// For what only a user in an app asks: not a server, which has none.
pub(super) async fn needs_screen(core: &Core, from: DeviceId) -> Result<(), CoreError> {
    if has_screen(core, from).await {
        return Ok(());
    }
    Err(CoreError::NotAllowed {
        message: "Only a device with a screen can do this on another one.".into(),
    })
}

/// Whether `from` may see `screen`, as far as commands and the activity log
/// go. Everything else was checked before.
pub(super) async fn may_see(
    core: &Core,
    from: DeviceId,
    spec: &ScreenSpec,
) -> Result<(), CoreError> {
    let commands = matches!(
        spec,
        ScreenSpec::Commands | ScreenSpec::CommandOutput { .. }
    );
    if commands && !has_screen(core, from).await {
        return Err(no_screen());
    }
    if matches!(spec, ScreenSpec::Activity { .. }) {
        needs_screen(core, from).await?;
    }
    Ok(())
}

/// Does what the user pressed or typed on `from`.
pub(super) async fn act(
    core: &Core,
    from: DeviceId,
    action: CommandAction,
) -> Result<Reply, CoreError> {
    if !has_screen(core, from).await {
        return Err(no_screen());
    }
    match action {
        CommandAction::Run { click } => {
            let start = core.run_command_for(click, Some(from)).await?;
            return Ok(Reply::Command { start });
        }
        CommandAction::Type {
            run,
            writer,
            number,
            size: to,
            inputs,
        } => {
            let id = run_id(&run)?;
            let runs = core.commands();
            if !runs.is_next(id, (from, writer), number) {
                return Err(CoreError::Invalid {
                    message: "This was typed before.".into(),
                });
            }
            if let Some((columns, rows)) = to {
                runs.resize(id, size(columns, rows));
            }
            for input in &inputs {
                // A key that means nothing to a terminal takes no other with it.
                if keys::known(input) {
                    runs.write(id, input)?;
                }
            }
        }
        CommandAction::Stop { run } => {
            core.stop_command(&run).await?;
        }
        CommandAction::Forget { run } => core.forget_command(&run)?,
        CommandAction::Send { run } => core.send_command_output(&run).await?,
    }
    Ok(Reply::Done)
}

/// Sends the list of commands to `to`, now and after changes, until one
/// message doesn't arrive.
pub(super) async fn forward_list(mesh: Arc<dyn Mesh>, to: DeviceId, sub: u64, runs: Arc<Runs>) {
    let mut changed = runs.subscribe();
    let mut before = None;
    let mut seq = 0;
    loop {
        changed.borrow_and_update();
        let now = runs.read(screen::rows);
        if before.as_ref() != Some(&now) {
            let parts: Vec<CommandsPart> = if now.is_empty() {
                vec![CommandsPart {
                    first: true,
                    commands: Vec::new(),
                    last: true,
                }]
            } else {
                let count = now.len().div_ceil(ROWS);
                now.chunks(ROWS)
                    .enumerate()
                    .map(|(at, rows)| CommandsPart {
                        first: at == 0,
                        commands: rows.to_vec(),
                        last: at + 1 == count,
                    })
                    .collect()
            };
            for part in parts {
                if !batch(&mesh, to, sub, &mut seq, vec![part]).await {
                    return;
                }
            }
            before = Some(now);
        }
        tokio::time::sleep(FRAME).await;
        if changed.changed().await.is_err() {
            return;
        }
    }
}

/// Sends one command's output to `to` until one message doesn't arrive. The
/// next is made only then, so a slow connection skips what was replaced
/// meanwhile and holds up nothing here.
pub(super) async fn forward_output(
    mesh: Arc<dyn Mesh>,
    to: DeviceId,
    sub: u64,
    output: Arc<Screen>,
) {
    let mut changed = output.subscribe();
    let mut shown = Shown::default();
    let mut seq = 0;
    loop {
        changed.borrow_and_update();
        let screen = output.clone();
        let read = tokio::task::spawn_blocking(move || {
            let patches = screen.with(|output| shown.next(output));
            // Much at once, such as the whole output at the start: its end
            // is enough.
            let patches = pieces(patches).unwrap_or_else(|| {
                shown = Shown::default();
                pieces(cut(screen.with(|output| shown.next(output)))).unwrap_or_default()
            });
            (shown, patches)
        });
        let Ok((next, patches)) = read.await else {
            return;
        };
        shown = next;
        for patch in patches {
            if !batch(&mesh, to, sub, &mut seq, patch).await {
                return;
            }
        }
        tokio::time::sleep(FRAME).await;
        if changed.changed().await.is_err() {
            return;
        }
    }
}

async fn batch<P: Serialize>(
    mesh: &Arc<dyn Mesh>,
    to: DeviceId,
    sub: u64,
    seq: &mut u64,
    patches: Vec<P>,
) -> bool {
    let Ok(patches) = serde_json::to_value(patches) else {
        return false;
    };
    *seq += 1;
    let message = AppMessage::Batch {
        sub,
        seq: *seq,
        patches,
    };
    send(mesh, to, &message).await.is_ok()
}

/// How much `line` takes in a message.
fn weight(line: &TerminalLine) -> usize {
    serde_json::to_vec(line).map_or(0, |bytes| bytes.len() + 1)
}

/// The patches in messages of at most [`PIECE`], or `None` when they are
/// more than [`FIRST`] together.
fn pieces(patches: Vec<TerminalPatch>) -> Option<Vec<Vec<TerminalPatch>>> {
    let mut messages = vec![Vec::new()];
    let (mut all, mut here) = (0, 0);
    for patch in patches {
        let (mut from, lines, mut head) = match patch {
            TerminalPatch::Reset {
                first,
                lines,
                cursor,
                takes_paste,
            } => {
                let head = TerminalPatch::Reset {
                    first,
                    lines: Vec::new(),
                    cursor,
                    takes_paste,
                };
                (first, lines, head)
            }
            TerminalPatch::Lines { from, lines } => {
                let head = TerminalPatch::Lines {
                    from,
                    lines: Vec::new(),
                };
                (from, lines, head)
            }
            other => {
                messages.last_mut()?.push(other);
                continue;
            }
        };
        for line in lines {
            let weight = weight(&line);
            all += weight;
            if all > FIRST {
                return None;
            }
            if here + weight > PIECE {
                let next = TerminalPatch::Lines {
                    from,
                    lines: Vec::new(),
                };
                messages
                    .last_mut()?
                    .push(std::mem::replace(&mut head, next));
                messages.push(Vec::new());
                here = 0;
            }
            here += weight;
            from += 1;
            if let TerminalPatch::Reset { lines, .. } | TerminalPatch::Lines { lines, .. } =
                &mut head
            {
                lines.push(line);
            }
        }
        messages.last_mut()?.push(head);
    }
    messages.retain(|message| !message.is_empty());
    Some(messages)
}

/// A `Reset` without the lines at its start that are too many.
fn cut(mut patches: Vec<TerminalPatch>) -> Vec<TerminalPatch> {
    if let Some(TerminalPatch::Reset { first, lines, .. }) = patches.first_mut() {
        let mut room = FIRST;
        let kept = lines
            .iter()
            .rev()
            .take_while(|line| match room.checked_sub(weight(line)) {
                Some(left) => {
                    room = left;
                    true
                }
                None => false,
            })
            .count();
        let gone = lines.len() - kept;
        lines.drain(..gone);
        *first += gone as u64;
    }
    patches
}

/// What an app here has under way on other devices.
#[derive(Default)]
pub(super) struct Away {
    typing: HashMap<(DeviceId, String), Typing>,
    /// Stops that wait for their device.
    stops: HashSet<(DeviceId, String)>,
    /// Clicks whose answer never came, by the suggestion, with when (ms).
    clicks: HashMap<(DeviceId, String, u64, String), (String, u64)>,
}

struct Typing {
    to: mpsc::Sender<Typed>,
    failed: watch::Receiver<Option<CoreError>>,
}

enum Typed {
    Input(TerminalInput),
    Size(u16, u16),
}

/// Sends what is typed into one command until something doesn't arrive or
/// the app is done with the panel.
async fn send_typed(
    client: Weak<RemoteClient>,
    device: DeviceId,
    run: String,
    mut typed: mpsc::Receiver<Typed>,
    failed: watch::Sender<Option<CoreError>>,
) {
    let writer = Uuid::new_v4();
    let mut number = 0;
    let mut waits = None;
    loop {
        let first = match waits.take() {
            Some(typed) => typed,
            None => match typed.recv().await {
                Some(typed) => typed,
                None => return,
            },
        };
        let mut size = None;
        let mut inputs = Vec::new();
        let mut next = Some(first);
        while let Some(now) = next {
            match now {
                // The size counts for what comes after it.
                Typed::Size(..) if !inputs.is_empty() => {
                    waits = Some(now);
                    break;
                }
                Typed::Size(columns, rows) => size = Some((columns, rows)),
                Typed::Input(input) => {
                    // A paste goes alone: it may fill the message.
                    let long = matches!(input, TerminalInput::Paste { .. });
                    if long && !inputs.is_empty() {
                        waits = Some(Typed::Input(input));
                        break;
                    }
                    inputs.push(input);
                    if long || inputs.len() >= TOGETHER {
                        break;
                    }
                }
            }
            next = typed.try_recv().ok();
        }
        number += 1;
        let action = Action::Command {
            action: CommandAction::Type {
                run: run.clone(),
                writer,
                number,
                size,
                inputs,
            },
        };
        let Some(client) = client.upgrade() else {
            return;
        };
        if let Err(error) = client.act(device, action).await {
            failed.send_replace(Some(error));
            return;
        }
    }
}

impl RemoteClient {
    fn type_there(
        self: &Arc<Self>,
        device: DeviceId,
        run: &str,
        typed: Typed,
    ) -> Result<(), CoreError> {
        let key = (device, run.to_owned());
        let mut away = lock(&self.away);
        if let Some(typing) = away.typing.get(&key) {
            let failed = typing.failed.borrow().clone();
            if let Some(error) = failed {
                // Said once. What is typed from now on is new.
                away.typing.remove(&key);
                return Err(error);
            }
        } else {
            away.typing.retain(|_, typing| !typing.to.is_closed());
            let (to, receiver) = mpsc::channel(TYPED);
            let (sender, failed) = watch::channel(None);
            let client = Arc::downgrade(self);
            tokio::spawn(send_typed(client, device, run.to_owned(), receiver, sender));
            away.typing.insert(key.clone(), Typing { to, failed });
        }
        let sent = away
            .typing
            .get(&key)
            .map(|typing| typing.to.try_send(typed));
        match sent {
            Some(Ok(())) => Ok(()),
            _ => Err(CoreError::Unreachable {
                message: format!("{} doesn't answer.", self.name(&device)),
            }),
        }
    }

    /// The ID for a click: that of an equal one whose answer never came, so
    /// pressing again never runs the command twice.
    fn name_click(&self, device: DeviceId, click: &mut RunCommand) {
        let now = self.store().now_ms();
        let mut away = lock(&self.away);
        away.clicks
            .retain(|_, (_, since)| now.checked_sub(*since).is_some_and(|ms| ms < SAME_CLICK_MS));
        if let Some((id, _)) = away.clicks.remove(&suggestion(device, click)) {
            click.click = id;
        }
    }

    /// The user sees the command, which answers its click: the next press is
    /// a new one.
    fn shown(&self, device: DeviceId, run: Uuid) {
        lock(&self.away)
            .clicks
            .retain(|(on, ..), (click, _)| *on != device || Uuid::parse_str(click) != Ok(run));
    }

    async fn stop_until_heard(client: Weak<Self>, device: DeviceId, run: String) {
        let mut wait = STOP_AGAIN;
        loop {
            let Some(this) = client.upgrade() else { return };
            let mut devices = this.devices();
            let stop = Action::Command {
                action: CommandAction::Stop { run: run.clone() },
            };
            let heard = !matches!(
                this.act(device, stop).await,
                Err(CoreError::Unreachable { .. })
            );
            if heard || !this.paired().contains(&device) {
                lock(&this.away).stops.remove(&(device, run));
                return;
            }
            drop(this);
            // Again at once when it's back.
            let hex = device.to_hex();
            let back = async move {
                let online = |rows: &Vec<super::devices::DeviceRow>| {
                    rows.iter()
                        .any(|row| row.id == hex && row.link == DeviceLink::Online)
                };
                let _ = devices.wait_for(online).await.map(drop);
                tokio::time::sleep(STOP_AGAIN).await;
            };
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = back => {}
            }
            wait = (wait * 2).min(STOP_AGAIN_MAX);
        }
    }
}

fn suggestion(device: DeviceId, click: &RunCommand) -> (DeviceId, String, u64, String) {
    (device, click.chat.clone(), click.seq, click.command.clone())
}

/// The same calls as [`Core`] has for this device's own commands.
impl RemoteDevice {
    async fn command(&self, action: CommandAction) -> Result<Reply, CoreError> {
        self.act(Action::Command { action }).await
    }

    /// Only for the user's own click.
    pub async fn run_command(&self, mut click: RunCommand) -> Result<CommandStart, CoreError> {
        let device = self.device();
        self.client.name_click(device, &mut click);
        let run = CommandAction::Run {
            click: click.clone(),
        };
        match self.command(run).await {
            Ok(Reply::Command { start }) => Ok(start),
            Ok(_) => Err(unexpected()),
            Err(error) => {
                if matches!(error, CoreError::Unreachable { .. }) {
                    let now = self.client.store().now_ms();
                    let key = suggestion(device, &click);
                    lock(&self.client.away)
                        .clicks
                        .insert(key, (click.click, now));
                }
                Err(error)
            }
        }
    }

    /// Asks the command to end. When the device can't be reached, it gets
    /// the Stop as soon as it can.
    pub async fn stop_command(&self, run: &str) -> Result<CommandStop, CoreError> {
        let run = run.to_owned();
        match self.command(CommandAction::Stop { run: run.clone() }).await {
            Ok(_) => Ok(CommandStop::Asked),
            Err(CoreError::Unreachable { .. }) => {
                let device = self.device();
                let new = lock(&self.client.away).stops.insert((device, run.clone()));
                if new {
                    let client = Arc::downgrade(&self.client);
                    self.runtime
                        .spawn(RemoteClient::stop_until_heard(client, device, run));
                }
                Ok(CommandStop::Waits)
            }
            Err(error) => Err(error),
        }
    }

    /// Types into a command there, in the order of the calls. An error is
    /// about what was typed before, too: it may not have arrived.
    pub fn type_into_command(&self, run: &str, input: TerminalInput) -> Result<(), CoreError> {
        if matches!(&input, TerminalInput::Paste { text } | TerminalInput::Text { text } if text.len() > MAX_PASTE)
        {
            return Err(CoreError::Invalid {
                message: "This is too long to paste on another device.".into(),
            });
        }
        let _guard = self.runtime.enter();
        self.client
            .type_there(self.device(), run, Typed::Input(input))
    }

    pub fn resize_command(&self, run: &str, columns: u16, rows: u16) -> Result<(), CoreError> {
        let _guard = self.runtime.enter();
        self.client
            .type_there(self.device(), run, Typed::Size(columns, rows))
    }

    pub fn forget_command(&self, run: &str) -> Result<(), CoreError> {
        let (remote, run) = (self.clone(), run.to_owned());
        // One that stays makes room for newer ones there.
        self.runtime.spawn(async move {
            let _ = remote.command(CommandAction::Forget { run }).await;
        });
        Ok(())
    }

    pub async fn send_command_output(&self, run: &str) -> Result<(), CoreError> {
        self.command(CommandAction::Send {
            run: run.to_owned(),
        })
        .await
        .map(drop)
    }

    /// The commands on that device.
    pub fn subscribe_commands(&self, listener: Arc<dyn CommandsListener>) -> Subscription {
        let _guard = self.runtime.enter();
        let coming = std::sync::Mutex::new(Vec::new());
        self.client.subscribe(
            self.device(),
            ScreenSpec::Commands,
            None,
            move |parts: Vec<CommandsPart>| {
                for part in parts {
                    let mut coming = lock(&coming);
                    // The rest of the last one never came.
                    if part.first {
                        coming.clear();
                    }
                    coming.extend(part.commands);
                    if part.last {
                        let commands = std::mem::take(&mut *coming);
                        drop(coming);
                        listener.on_commands(commands);
                    }
                }
            },
        )
    }

    /// One command's output. It has at least its end.
    pub fn subscribe_command_output(
        &self,
        run: &str,
        listener: Arc<dyn TerminalListener>,
    ) -> Result<Subscription, CoreError> {
        let _guard = self.runtime.enter();
        let run = run_id(run)?;
        self.client.shown(self.device(), run);
        let spec = ScreenSpec::CommandOutput {
            run: run.to_string(),
        };
        Ok(self
            .client
            .subscribe(self.device(), spec, None, move |patches| {
                listener.on_patches(patches)
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::output::{TerminalSpan, TerminalStyle};

    fn line(text: String) -> TerminalLine {
        TerminalLine {
            spans: vec![TerminalSpan {
                text,
                style: TerminalStyle::default(),
            }],
            wrapped: false,
        }
    }

    fn reset(lines: Vec<TerminalLine>) -> TerminalPatch {
        TerminalPatch::Reset {
            first: 7,
            lines,
            cursor: None,
            takes_paste: true,
        }
    }

    /// The lines a panel has after `messages`, and the number of the first.
    fn mirror(messages: &[Vec<TerminalPatch>]) -> (u64, Vec<TerminalLine>) {
        let (mut start, mut all) = (0, Vec::new());
        for patch in messages.iter().flatten() {
            match patch {
                TerminalPatch::Reset { first, lines, .. } => {
                    (start, all) = (*first, lines.clone());
                }
                TerminalPatch::Lines { from, lines } => {
                    all.truncate(usize::try_from(from - start).unwrap());
                    all.extend(lines.iter().cloned());
                }
                _ => {}
            }
        }
        (start, all)
    }

    #[test]
    fn output_in_pieces_is_the_same_output_and_every_piece_fits() {
        let lines: Vec<_> = (0..900)
            .map(|n| line(format!("{n} {}", "\"".repeat(400))))
            .collect();
        let messages = pieces(vec![reset(lines.clone())]).unwrap();
        assert!(messages.len() > 2);
        for message in &messages {
            let size = serde_json::to_vec(message).unwrap().len();
            assert!(size < PIECE + 1024, "{size}");
        }
        assert_eq!(mirror(&messages), (7, lines));
        assert_eq!(pieces(Vec::new()), Some(Vec::new()));
    }

    #[test]
    fn of_too_much_output_the_end_is_kept() {
        let lines: Vec<_> = (0..3_000)
            .map(|n| line(format!("{n} {:500}", "")))
            .collect();
        assert_eq!(pieces(vec![reset(lines.clone())]), None);
        let messages = pieces(cut(vec![reset(lines.clone())])).unwrap();
        let (first, kept) = mirror(&messages);
        assert_eq!(kept.last(), lines.last());
        assert!(kept.len() > 1_000, "{}", kept.len());
        assert_eq!(first, 7 + (lines.len() - kept.len()) as u64);
        // One line that is too long alone leaves none, and no panic.
        let long = cut(vec![reset(vec![line("x".repeat(FIRST + 1))])]);
        assert_eq!(mirror(&pieces(long).unwrap()), (8, Vec::new()));
    }
}
