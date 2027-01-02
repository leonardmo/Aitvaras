//! Recordings on their way to text.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use aitvaras_models::installed::{
    Downloader, Library, LibraryError, ModelFile, ModelState as Installed, Sha256Hex, System,
};
use tokio::sync::{Semaphore, oneshot, watch};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::BYTES_PER_SECOND;
use crate::engine::{Engine, EngineError, Loaded};
use crate::recordings::{Folder, Note};
use crate::terms::{self, Change, Terms, Text};

/// The longest recording. What was said until then becomes text.
pub const MAX_SECONDS: u64 = 30 * 60;
/// Less than this has no word in it; a click on the mic by mistake.
const SHORTEST: u64 = BYTES_PER_SECOND / 4;
/// Then the text comes as it was heard. A folder on a network can hang.
const TERMS_WITHIN: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DictationError {
    #[error("The speech model isn't on this device yet.")]
    NoModel,
    #[error("Another recording is still running.")]
    Busy,
    #[error("This recording is gone.")]
    Gone,
    #[error("The recording can't be saved: {0}")]
    Disk(String),
    #[error("Dictation isn't part of this copy of Aitvaras.")]
    NotHere,
    #[error(transparent)]
    Model(#[from] LibraryError),
}

impl From<io::Error> for DictationError {
    fn from(error: io::Error) -> Self {
        DictationError::Disk(error.to_string())
    }
}

/// Why a recording isn't text. It is still there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// Something else took the microphone, such as a call.
    Interrupted,
    /// The app ended before the text was there.
    Closed,
    /// The speech engine crashed or answered nonsense.
    Failed,
    /// It took too long.
    Slow,
    /// The model isn't here, or its file isn't the one it was.
    NoModel,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stage {
    Recording,
    Transcribing {
        /// The text is sent as soon as it is there.
        send: bool,
    },
    Failed(Problem),
    /// Empty when nothing was said.
    Text {
        text: String,
        /// The words in it that were replaced by terms.
        changes: Vec<Change>,
        send: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recording {
    pub id: Uuid,
    /// Whose message it is for, as the app names it.
    pub place: String,
    pub seconds: u64,
    pub stage: Stage,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelState {
    /// Nothing of it is here.
    Missing,
    Downloading {
        done: u64,
    },
    /// It stopped at `done`; `why` if the user didn't stop it.
    Paused {
        done: u64,
        why: Option<String>,
    },
    Ready,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct State {
    pub model: ModelState,
    /// The oldest first.
    pub recordings: Vec<Recording>,
}

/// What [`Dictation::new`] needs.
#[derive(Debug)]
pub struct Setup {
    /// Recordings and the model, each in a folder of its own in here.
    pub folder: PathBuf,
    pub model: ModelFile,
    pub engine: Engine,
    pub downloader: Downloader,
    pub system: Arc<dyn System>,
    pub terms: Arc<dyn Terms>,
}

#[derive(Debug)]
struct Entry {
    place: String,
    bytes: u64,
    stage: Stage,
    /// Only while it records.
    file: Option<File>,
    /// Tells the job that the sound is whole.
    finished: Option<oneshot::Sender<()>>,
    /// Dropping it ends the engine.
    job: Option<Job>,
}

#[derive(Debug)]
struct Job(JoinHandle<()>);

impl Drop for Job {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[derive(Debug)]
pub struct Dictation {
    folder: Folder,
    model: ModelFile,
    engine: Engine,
    library: Arc<Library>,
    terms: Arc<dyn Terms>,
    /// By ID, which grow with time.
    recordings: Mutex<BTreeMap<Uuid, Entry>>,
    /// One engine at a time: each holds the whole model in memory.
    turn: Arc<Semaphore>,
    changed: watch::Sender<()>,
}

impl Dictation {
    /// Finds what was left when the app ended. Blocks.
    pub fn new(setup: Setup) -> Arc<Self> {
        let folder = Folder(setup.folder.join("recordings"));
        let left = folder.left(SystemTime::now()).into_iter();
        let recordings = left
            .map(|(id, note, bytes)| {
                let entry = Entry {
                    place: note.place,
                    bytes,
                    stage: Stage::Failed(Problem::Closed),
                    file: None,
                    finished: None,
                    job: None,
                };
                (id, entry)
            })
            .collect();
        Arc::new(Self {
            folder,
            library: Library::new(setup.folder.join("model"), setup.downloader, setup.system),
            model: setup.model,
            engine: setup.engine,
            terms: setup.terms,
            recordings: Mutex::new(recordings),
            turn: Arc::new(Semaphore::new(1)),
            changed: watch::Sender::new(()),
        })
    }

    /// The model, for what the user reads before downloading it.
    pub fn model(&self) -> &ModelFile {
        &self.model
    }

    /// Whether the engine came with this copy of the app.
    pub fn is_here(&self) -> bool {
        self.engine.program.is_file()
    }

    /// Tells of every change but a download's bytes and a recording's length.
    pub fn watch(&self) -> (watch::Receiver<()>, watch::Receiver<()>) {
        (self.changed.subscribe(), self.library.watch())
    }

    pub async fn state(&self) -> Result<State, DictationError> {
        let model = self.model_state().await?;
        let recordings = self
            .lock()
            .iter()
            .map(|(id, entry)| Recording {
                id: *id,
                place: entry.place.clone(),
                seconds: entry.bytes / BYTES_PER_SECOND,
                stage: entry.stage.clone(),
            })
            .collect();
        Ok(State { model, recordings })
    }

    async fn model_state(&self) -> Result<ModelState, DictationError> {
        let list = self.library.list().await?;
        let found = list
            .into_iter()
            .find(|one| one.model.sha256 == self.model.sha256);
        Ok(match found.map(|one| one.state) {
            None => ModelState::Missing,
            Some(Installed::Downloading { done }) => ModelState::Downloading { done },
            Some(Installed::Paused { done, why }) => ModelState::Paused {
                done,
                why: why.map(|why| why.to_string()),
            },
            Some(Installed::Ready) => ModelState::Ready,
        })
    }

    /// Starts the model's download, or goes on with it.
    pub async fn download_model(&self) -> Result<(), DictationError> {
        if !self.is_here() {
            return Err(DictationError::NotHere);
        }
        Ok(self.library.download(self.model.clone()).await?)
    }

    pub async fn pause_model(&self) {
        self.library.pause(&self.model.sha256).await;
    }

    /// Deletes the model. Recordings stay.
    pub async fn remove_model(&self) -> Result<(), DictationError> {
        // An engine that has it open goes on with it to its end. An older
        // version of Aitvaras may have left another one.
        for one in self.library.list().await? {
            self.library.delete(&one.model.sha256).await?;
        }
        self.library.delete(&self.model.sha256).await?;
        Ok(())
    }

    /// Starts a recording for the message at `place`. The model is loaded
    /// while the user speaks.
    pub async fn begin(self: &Arc<Self>, place: String) -> Result<Uuid, DictationError> {
        if !self.is_here() {
            return Err(DictationError::NotHere);
        }
        if self.model_state().await? != ModelState::Ready {
            return Err(DictationError::NoModel);
        }
        let mut recordings = self.lock();
        if recordings.values().any(|one| one.stage == Stage::Recording) {
            return Err(DictationError::Busy);
        }
        let id = Uuid::now_v7();
        let file = self.folder.create(
            id,
            &Note {
                place: place.clone(),
            },
        )?;
        let (finished, whole) = oneshot::channel();
        let message = place.clone();
        let entry = Entry {
            place,
            bytes: 0,
            stage: Stage::Recording,
            file: Some(file),
            finished: Some(finished),
            job: Some(self.start(id, message, whole)),
        };
        recordings.insert(id, entry);
        drop(recordings);
        self.tell();
        Ok(id)
    }

    /// Adds sound. False once the longest recording is reached; the caller
    /// then finishes it. A short write to a file: call it off the main thread.
    pub fn append(&self, id: Uuid, sound: &[u8]) -> Result<bool, DictationError> {
        let mut recordings = self.lock();
        let entry = recordings.get_mut(&id).ok_or(DictationError::Gone)?;
        let file = entry.file.as_mut().ok_or(DictationError::Gone)?;
        let room = (MAX_SECONDS * BYTES_PER_SECOND).saturating_sub(entry.bytes);
        let fits = sound.len().min(usize::try_from(room).unwrap_or(usize::MAX));
        file.write_all(&sound[..fits])?;
        entry.bytes += fits as u64;
        Ok(entry.bytes < MAX_SECONDS * BYTES_PER_SECOND)
    }

    /// The user stopped speaking. With `send` the text is sent when it is
    /// there, otherwise it goes into the message.
    pub fn finish(&self, id: Uuid, send: bool) -> Result<(), DictationError> {
        let mut recordings = self.lock();
        let entry = recordings.get_mut(&id).ok_or(DictationError::Gone)?;
        if entry.stage != Stage::Recording {
            return Err(DictationError::Gone);
        }
        entry.file = None;
        if entry.bytes < SHORTEST {
            entry.job = None;
            entry.stage = Stage::Text {
                text: String::new(),
                changes: Vec::new(),
                send,
            };
        } else {
            entry.stage = Stage::Transcribing { send };
            if let Some(finished) = entry.finished.take() {
                let _ = finished.send(());
            }
        }
        drop(recordings);
        self.tell();
        Ok(())
    }

    /// Something else ended the recording. What there is stays, for the user
    /// to try or delete.
    pub fn interrupt(&self, id: Uuid) -> Result<(), DictationError> {
        let mut recordings = self.lock();
        let entry = recordings.get_mut(&id).ok_or(DictationError::Gone)?;
        if entry.stage != Stage::Recording {
            return Ok(());
        }
        entry.file = None;
        entry.finished = None;
        entry.job = None;
        entry.stage = Stage::Failed(Problem::Interrupted);
        let empty = entry.bytes < SHORTEST;
        drop(recordings);
        if empty {
            return self.discard(id);
        }
        self.tell();
        Ok(())
    }

    /// Tries a kept recording again. Its text goes into the message and is
    /// never sent by itself: time has passed since the user said so.
    pub fn retry(self: &Arc<Self>, id: Uuid) -> Result<(), DictationError> {
        let mut recordings = self.lock();
        let entry = recordings.get_mut(&id).ok_or(DictationError::Gone)?;
        if !matches!(entry.stage, Stage::Failed(_)) {
            return Ok(());
        }
        let (finished, whole) = oneshot::channel();
        let _ = finished.send(());
        entry.stage = Stage::Transcribing { send: false };
        entry.job = Some(self.start(id, entry.place.clone(), whole));
        drop(recordings);
        self.tell();
        Ok(())
    }

    /// Deletes a recording and whatever became of it: the user doesn't want
    /// it, or the app has put its text where it belongs.
    pub fn discard(&self, id: Uuid) -> Result<(), DictationError> {
        let entry = self.lock().remove(&id);
        // The engine ends and the file is closed before it goes.
        drop(entry);
        self.folder.delete(id)?;
        self.tell();
        Ok(())
    }

    fn start(self: &Arc<Self>, id: Uuid, place: String, whole: oneshot::Receiver<()>) -> Job {
        // Not kept alive by its jobs, so a closed core is really gone.
        let dictation = Arc::downgrade(self);
        let work = Work {
            engine: self.engine.clone(),
            model: self.library.path(&self.model),
            sha256: self.model.sha256.clone(),
            sound: self.folder.sound(id),
            turn: self.turn.clone(),
            library: self.library.clone(),
            terms: self.terms.clone(),
            place,
        };
        Job(tokio::spawn(async move {
            let result = work.run(whole).await;
            if let Some(dictation) = dictation.upgrade() {
                dictation.done(id, result);
            }
        }))
    }

    fn done(&self, id: Uuid, result: Result<Text, Problem>) {
        let mut recordings = self.lock();
        let Some(entry) = recordings.get_mut(&id) else {
            return;
        };
        let Stage::Transcribing { send } = entry.stage else {
            return;
        };
        entry.stage = match result {
            Ok(Text { text, changes }) => Stage::Text {
                text,
                changes,
                send,
            },
            Err(problem) => Stage::Failed(problem),
        };
        drop(recordings);
        self.tell();
    }

    fn tell(&self) {
        self.changed.send_replace(());
    }

    fn lock(&self) -> MutexGuard<'_, BTreeMap<Uuid, Entry>> {
        self.recordings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// One recording's way to text.
struct Work {
    engine: Engine,
    model: PathBuf,
    sha256: Sha256Hex,
    sound: PathBuf,
    turn: Arc<Semaphore>,
    library: Arc<Library>,
    terms: Arc<dyn Terms>,
    place: String,
}

impl Work {
    async fn run(self, whole: oneshot::Receiver<()>) -> Result<Text, Problem> {
        let _turn = self.turn.acquire().await.map_err(|_| Problem::Failed)?;
        let loaded = self.load().await;
        // A failed start is told only now: the user is still speaking, and
        // what they say is kept.
        if whole.await.is_err() {
            return Err(Problem::Interrupted);
        }
        let bytes = tokio::fs::metadata(&self.sound)
            .await
            .map_or(0, |meta| meta.len());
        // Far more than any device that can hold the model needs.
        let limit = Duration::from_secs(60 + 2 * bytes / BYTES_PER_SECOND);
        let heard = loaded?.transcribe(&self.sound, limit).await?;
        let (terms, place) = (self.terms.clone(), self.place.clone());
        let terms = tokio::task::spawn_blocking(move || terms.terms(&place));
        let text = heard.text.clone();
        let Ok(Ok(terms)) = tokio::time::timeout(TERMS_WITHIN, terms).await else {
            return Ok(text.into());
        };
        // The terms only help: whatever goes wrong, what was said is there.
        let written = tokio::task::spawn_blocking(move || terms::write(&heard, &terms));
        Ok(written.await.unwrap_or_else(|_| text.into()))
    }

    /// The file is checked each time it is loaded, not only once it was
    /// downloaded: native code reads it.
    async fn load(&self) -> Result<Loaded, Problem> {
        let (file, wanted) = (self.model.clone(), self.sha256.clone());
        let right = tokio::task::spawn_blocking(move || {
            Ok::<_, io::Error>(Sha256Hex::of_file(&file)? == wanted)
        });
        match right.await {
            Ok(Ok(true)) => {}
            // Damaged. Gone, it can be downloaded again; kept, it would
            // count as there and fail every time.
            Ok(Ok(false)) => {
                let _ = self.library.delete(&self.sha256).await;
                return Err(Problem::NoModel);
            }
            _ => return Err(Problem::NoModel),
        }
        Ok(self.engine.load(&self.model).await?)
    }
}

impl From<EngineError> for Problem {
    fn from(error: EngineError) -> Self {
        match error {
            EngineError::Slow => Problem::Slow,
            EngineError::Missing | EngineError::Stopped => Problem::Failed,
        }
    }
}
