//! The speech model: NVIDIA's Parakeet TDT 0.6B v3 (25 languages, German and
//! English among them).

use aitvaras_models::installed::ModelFile;

/// The one in `model.json`; `None` if that is broken, so nothing is
/// downloaded or loaded then.
pub fn shipped() -> Option<ModelFile> {
    let model: ModelFile = serde_json::from_str(include_str!("../model.json")).ok()?;
    model.is_valid().then_some(model)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_shipped_model_is_one_fixed_file() {
        let model = super::shipped().unwrap();
        assert!(model.size > 100_000_000 && model.memory > model.size);
    }

    /// Its license asks for who made it, the license itself and what changed.
    #[test]
    fn the_notices_name_the_model_and_the_engine_as_pinned() {
        let model = super::shipped().unwrap();
        assert_eq!(model.license, "CC-BY-4.0");
        let source: serde_json::Value =
            serde_json::from_str(include_str!("../engine/source.json")).unwrap();
        let engine = format!(
            "whisper.cpp {} with ggml",
            source["version"].as_str().unwrap()
        );
        for named in [
            "By NVIDIA.",
            "https://creativecommons.org/licenses/by/4.0/",
            &format!("https://huggingface.co/{}", model.repository),
            "ggml-org converted it",
            &engine,
        ] {
            assert!(crate::engine::NOTICES.contains(named), "{named}");
        }
    }
}
