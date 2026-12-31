//! Dictation through the core: what the app sees without the engine, and
//! that the model comes and goes through the policy. The recordings' own
//! tests are in `aitvaras-dictation`.
#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use aitvaras_model::NoNotifier;
use aitvaras_viewmodels::*;
use tokio::sync::mpsc;

struct Views(mpsc::UnboundedSender<DictationView>);

impl DictationListener for Views {
    fn on_dictation(&self, view: DictationView) {
        let _ = self.0.send(view);
    }
}

async fn core(dir: &tempfile::TempDir, speech_engine: Option<PathBuf>) -> Arc<Core> {
    let mut config = CoreConfig::new(dir.path().join("aitvaras.sqlite"));
    config.agents = AgentSource::Disabled;
    config.home = Some(dir.path().join("home"));
    config.speech_engine = speech_engine;
    Core::open(config, Arc::new(NoNotifier)).await.unwrap()
}

async fn first(core: &Core) -> DictationView {
    let (sender, mut views) = mpsc::unbounded_channel();
    let subscription = core.subscribe_dictation(Arc::new(Views(sender)));
    let view = tokio::time::timeout(Duration::from_secs(20), views.recv()).await;
    subscription.close().await;
    view.unwrap().unwrap()
}

#[tokio::test]
async fn without_the_engine_there_is_no_mic() {
    let dir = tempfile::tempdir().unwrap();
    for program in [None, Some(dir.path().join("missing"))] {
        let core = core(&dir, program).await;
        let view = first(&core).await;
        assert_eq!((view.model, view.recordings), (None, vec![]));
        assert!(core.download_speech_model().await.is_err());
        let place = DraftPlace::NewChat { project: None };
        assert!(core.begin_dictation(place).await.is_err());
        core.shutdown().await;
    }
}

#[tokio::test]
async fn a_recording_left_behind_is_offered_again_in_its_chat() {
    let dir = tempfile::tempdir().unwrap();
    let engine = dir.path().join("engine");
    std::fs::write(&engine, "").unwrap();
    let place = DraftPlace::Chat { id: "a".into() };
    let folder = dir.path().join("dictation/recordings");
    std::fs::create_dir_all(&folder).unwrap();
    let id = "00000000-0000-0000-0000-000000000001";
    let note = serde_json::json!({ "place": serde_json::to_string(&place).unwrap() });
    std::fs::write(folder.join(format!("{id}.json")), note.to_string()).unwrap();
    std::fs::write(folder.join(format!("{id}.pcm")), vec![0; 96_000]).unwrap();

    let core = core(&dir, Some(engine)).await;
    let view = first(&core).await;
    assert_eq!(view.model.unwrap().state, SpeechModelState::Missing);
    let stage = DictationStage::Failed {
        problem: DictationProblem::Closed,
    };
    let left = DictationRecording {
        id: id.into(),
        place: place.clone(),
        seconds: 3,
        stage,
    };
    assert_eq!(view.recordings, [left]);
    // No model, so no new one either.
    assert!(core.begin_dictation(place).await.is_err());

    core.discard_dictation(id).unwrap();
    assert!(first(&core).await.recordings.is_empty());
    assert_eq!(std::fs::read_dir(folder).unwrap().count(), 0);
    core.shutdown().await;
}

#[tokio::test]
async fn removing_the_model_passes_the_policy() {
    let dir = tempfile::tempdir().unwrap();
    let engine = dir.path().join("engine");
    std::fs::write(&engine, "").unwrap();
    let core = core(&dir, Some(engine)).await;
    core.remove_speech_model().await.unwrap();

    let found = core.search_activity("speech".into(), 10).await.unwrap();
    assert!(format!("{found:?}").contains("speech model"), "{found:?}");
    core.shutdown().await;
}
