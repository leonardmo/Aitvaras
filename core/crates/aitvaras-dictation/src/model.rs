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
}
