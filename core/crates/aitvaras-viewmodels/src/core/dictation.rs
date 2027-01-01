//! Dictation in the composers (voice-and-meetings.md, "Dictation"). Only this
//! device's own app has it: what is said is never sent to another device, so
//! nothing here is part of the remote protocol.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use aitvaras_dictation::{
    Dictation, DictationError, ModelState, Problem, Setup, Stage, engine::Engine, model,
};
use aitvaras_model::{Risk, Tool, ToolDefinition, ToolError, ToolOutput};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{Core, supervised};
use crate::{CoreError, DraftPlace, Subscription};

/// The policy tool that downloads and removes the speech model.
pub const SPEECH_MODEL_TOOL: &str = "dictation.model";

/// How often a download's progress is told.
const PROGRESS: Duration = Duration::from_millis(500);

/// The licenses of the speech model and its engine.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn dictation_notices() -> String {
    aitvaras_dictation::engine::NOTICES.to_owned()
}

/// The speech model on this device.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum SpeechModelState {
    Missing,
    Downloading {
        done: u64,
    },
    /// It goes on from `done`. `why` if the user didn't stop it.
    Paused {
        done: u64,
        why: Option<String>,
    },
    Ready,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct SpeechModel {
    pub name: String,
    /// Bytes to download, and on the disk.
    pub size: u64,
    pub state: SpeechModelState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum DictationProblem {
    /// Something else took the microphone, such as a call.
    Interrupted,
    /// Aitvaras ended before the text was there.
    Closed,
    Failed,
    Slow,
    /// The model isn't here any more, or is damaged.
    NoModel,
}

#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum DictationStage {
    Recording,
    Transcribing {
        send: bool,
    },
    /// The recording is kept, for the user to try again or delete.
    Failed {
        problem: DictationProblem,
    },
    /// The app puts it into the message, sends that if `send`, and then
    /// discards the recording. Empty when nothing was said.
    Text {
        text: String,
        /// What was written as a term of the chat, in the order of the text.
        changes: Vec<DictatedTerm>,
        send: bool,
    },
}

/// A term in a dictated text, in place of what the engine heard.
#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct DictatedTerm {
    /// Where it is in the text, in UTF-16 units.
    pub start: u32,
    pub length: u32,
    /// What undoing it puts back.
    pub heard: String,
}

/// Without what was said.
impl std::fmt::Debug for DictatedTerm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DictatedTerm")
    }
}

/// Without what was said.
impl std::fmt::Debug for DictationStage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            DictationStage::Recording => "Recording",
            DictationStage::Transcribing { .. } => "Transcribing",
            DictationStage::Failed { .. } => "Failed",
            DictationStage::Text { .. } => "Text",
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct DictationRecording {
    pub id: String,
    /// Whose message its text goes into.
    pub place: DraftPlace,
    pub seconds: u64,
    pub stage: DictationStage,
}

/// Everything about dictation on this device.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct DictationView {
    /// `None` when this copy of Aitvaras came without the speech engine:
    /// then there is no mic.
    pub model: Option<SpeechModel>,
    /// The oldest first.
    pub recordings: Vec<DictationRecording>,
}

#[cfg_attr(feature = "ffi", uniffi::export(with_foreign))]
pub trait DictationListener: Send + Sync {
    fn on_dictation(&self, view: DictationView);
}

impl From<Problem> for DictationProblem {
    fn from(problem: Problem) -> Self {
        match problem {
            Problem::Interrupted => DictationProblem::Interrupted,
            Problem::Closed => DictationProblem::Closed,
            Problem::Failed => DictationProblem::Failed,
            Problem::Slow => DictationProblem::Slow,
            Problem::NoModel => DictationProblem::NoModel,
        }
    }
}

impl From<Stage> for DictationStage {
    fn from(stage: Stage) -> Self {
        match stage {
            Stage::Recording => DictationStage::Recording,
            Stage::Transcribing { send } => DictationStage::Transcribing { send },
            Stage::Failed(problem) => DictationStage::Failed {
                problem: problem.into(),
            },
            Stage::Text {
                text,
                changes,
                send,
            } => DictationStage::Text {
                text,
                changes: changes
                    .into_iter()
                    .map(|one| DictatedTerm {
                        start: one.start,
                        length: one.length,
                        heard: one.heard,
                    })
                    .collect(),
                send,
            },
        }
    }
}

impl From<DictationError> for CoreError {
    fn from(error: DictationError) -> Self {
        let message = error.to_string();
        match error {
            DictationError::Gone => CoreError::NotFound { message },
            DictationError::Disk(_) => CoreError::Storage { message },
            _ => CoreError::Invalid { message },
        }
    }
}

/// `None` where the engine's program or its model isn't known.
pub(super) fn open(
    program: Option<PathBuf>,
    state_dir: Option<&PathBuf>,
    home: &std::path::Path,
    store: &aitvaras_store::Store,
) -> Option<Arc<Dictation>> {
    let (program, state_dir) = (program.filter(|path| path.is_file())?, state_dir?);
    Some(Dictation::new(Setup {
        folder: state_dir.join("dictation"),
        model: model::shipped()?,
        engine: Engine {
            program,
            args: Vec::new(),
            private: vec![home.to_owned(), state_dir.clone()],
            loading: Duration::from_secs(60),
        },
        downloader: aitvaras_models::installed::Downloader::new().ok()?,
        system: Arc::new(aitvaras_models::installed::ThisSystem),
        terms: Arc::new(super::dictation_terms::ChatTerms(store.clone())),
    }))
}

fn place_text(place: &DraftPlace) -> Result<String, CoreError> {
    serde_json::to_string(place).map_err(|error| CoreError::Invalid {
        message: error.to_string(),
    })
}

async fn view(dictation: Option<&Dictation>) -> Result<DictationView, CoreError> {
    let Some(dictation) = dictation else {
        return Ok(DictationView {
            model: None,
            recordings: Vec::new(),
        });
    };
    let state = dictation.state().await?;
    let model = dictation.model();
    let recordings = state
        .recordings
        .into_iter()
        .filter_map(|one| {
            Some(DictationRecording {
                id: one.id.to_string(),
                place: serde_json::from_str(&one.place).ok()?,
                seconds: one.seconds,
                stage: one.stage.into(),
            })
        })
        .collect();
    Ok(DictationView {
        model: Some(SpeechModel {
            name: model.name.clone(),
            size: model.size,
            state: match state.model {
                ModelState::Missing => SpeechModelState::Missing,
                ModelState::Downloading { done } => SpeechModelState::Downloading { done },
                ModelState::Paused { done, why } => SpeechModelState::Paused { done, why },
                ModelState::Ready => SpeechModelState::Ready,
            },
        }),
        recordings,
    })
}

fn recording(id: &str) -> Result<Uuid, CoreError> {
    id.parse().map_err(|_| CoreError::not_found("recording"))
}

impl Core {
    fn dictation(&self) -> Result<&Arc<Dictation>, CoreError> {
        self.dictation
            .as_ref()
            .ok_or_else(|| DictationError::NotHere.into())
    }

    /// Dictation on this device, now and whenever it changes.
    pub fn subscribe_dictation(&self, listener: Arc<dyn DictationListener>) -> Subscription {
        let dictation = self.dictation.clone();
        Subscription::from_task(self.runtime.spawn(supervised(move || {
            let (dictation, listener) = (dictation.clone(), listener.clone());
            async move {
                let mut news = dictation.as_ref().map(|dictation| dictation.watch());
                let mut last = None;
                loop {
                    if let Some((own, model)) = &mut news {
                        own.mark_unchanged();
                        model.mark_unchanged();
                    }
                    if let Ok(view) = view(dictation.as_deref()).await
                        && last.as_ref() != Some(&view)
                    {
                        listener.on_dictation(view.clone());
                        last = Some(view);
                    }
                    let Some((own, model)) = &mut news else {
                        return;
                    };
                    let loads = matches!(
                        last.as_ref().and_then(|view| view.model.as_ref()),
                        Some(SpeechModel {
                            state: SpeechModelState::Downloading { .. },
                            ..
                        })
                    );
                    tokio::select! {
                        _ = own.changed() => {}
                        _ = model.changed() => {}
                        () = tokio::time::sleep(PROGRESS), if loads => {}
                    }
                }
            }
        })))
    }

    /// Starts the speech model's download, or goes on with it. The user
    /// confirmed its size.
    pub async fn download_speech_model(&self) -> Result<(), CoreError> {
        self.speech_model(Change::Download).await
    }

    /// Stops the download; what is there stays.
    pub async fn pause_speech_model(&self) -> Result<(), CoreError> {
        self.dictation()?.pause_model().await;
        Ok(())
    }

    pub async fn remove_speech_model(&self) -> Result<(), CoreError> {
        self.speech_model(Change::Remove).await
    }

    async fn speech_model(&self, change: Change) -> Result<(), CoreError> {
        self.dictation()?;
        let input = serde_json::json!({ "do": change });
        self.user_call(SPEECH_MODEL_TOOL, input, None, None).await
    }

    /// Starts a recording for the message at `place`.
    pub async fn begin_dictation(&self, place: DraftPlace) -> Result<String, CoreError> {
        let id = self.dictation()?.begin(place_text(&place)?).await?;
        Ok(id.to_string())
    }

    /// Adds sound: 16-bit little-endian samples, one channel, 16,000 a
    /// second. False once the longest recording is reached.
    pub fn append_dictation(&self, id: &str, sound: &[u8]) -> Result<bool, CoreError> {
        Ok(self.dictation()?.append(recording(id)?, sound)?)
    }

    pub fn finish_dictation(&self, id: &str, send: bool) -> Result<(), CoreError> {
        Ok(self.dictation()?.finish(recording(id)?, send)?)
    }

    /// Something else took the microphone; what was said is kept.
    pub fn interrupt_dictation(&self, id: &str) -> Result<(), CoreError> {
        Ok(self.dictation()?.interrupt(recording(id)?)?)
    }

    pub fn retry_dictation(&self, id: &str) -> Result<(), CoreError> {
        Ok(self.dictation()?.retry(recording(id)?)?)
    }

    /// Deletes a recording: the user doesn't want it, or its text is where
    /// it belongs.
    pub fn discard_dictation(&self, id: &str) -> Result<(), CoreError> {
        Ok(self.dictation()?.discard(recording(id)?)?)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Change {
    Download,
    Remove,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    r#do: Change,
}

/// Downloads or removes the speech model, for the user only.
#[derive(Debug)]
pub(super) struct SpeechModelTool {
    dictation: Option<Arc<Dictation>>,
    definition: ToolDefinition,
}

impl SpeechModelTool {
    pub(super) fn new(dictation: Option<Arc<Dictation>>) -> Arc<Self> {
        Arc::new(Self {
            dictation,
            definition: ToolDefinition {
                name: SPEECH_MODEL_TOOL.to_owned(),
                title: "Change this device's speech model".to_owned(),
                description: "Downloads or removes the speech model that dictation uses."
                    .to_owned(),
                risk: Risk::ReversibleWrite,
                input_schema: serde_json::json!({
                    "type": "object",
                    "properties": { "do": {"enum": ["download", "remove"]} },
                    "required": ["do"],
                    "additionalProperties": false
                }),
                always_asks: false,
                annotations: Default::default(),
            },
        })
    }
}

#[async_trait]
impl Tool for SpeechModelTool {
    fn definition(&self) -> &ToolDefinition {
        &self.definition
    }

    fn describe(&self, input: &serde_json::Value) -> String {
        match serde_json::from_value(input.clone()) {
            Ok(Input {
                r#do: Change::Download,
            }) => "Download the speech model for dictation",
            Ok(Input {
                r#do: Change::Remove,
            }) => "Remove the speech model for dictation",
            Err(_) => "Change the speech model for dictation",
        }
        .to_owned()
    }

    async fn run(&self, input: serde_json::Value) -> Result<ToolOutput, ToolError> {
        let input: Input = serde_json::from_value(input)
            .map_err(|_| ToolError::InvalidInput("download or remove".to_owned()))?;
        let failed = |error: DictationError| ToolError::Failed(error.to_string());
        let dictation = self
            .dictation
            .as_ref()
            .ok_or_else(|| failed(DictationError::NotHere))?;
        let summary = match input.r#do {
            Change::Download => {
                dictation.download_model().await.map_err(failed)?;
                "The download started"
            }
            Change::Remove => {
                dictation.remove_model().await.map_err(failed)?;
                "The speech model is removed"
            }
        };
        Ok(ToolOutput {
            summary: summary.to_owned(),
            detail: None,
        })
    }
}
