use std::env;
use sugar_ocr_onnx::{ModelConfig, ModelHashes};

pub fn models() -> ModelConfig {
    let profile: serde_json::Value =
        serde_json::from_str(include_str!("../../../../docs/portable-ocr-models.json")).unwrap();
    let hash = |name: &str| {
        let hex = profile[name]["sha256"].as_str().unwrap();
        assert_eq!(hex.len(), 64);
        std::array::from_fn(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
    };
    let mut config = ModelConfig::from_directory(
        env::var_os("SUGAR_AUDIT_OCR").expect("set SUGAR_AUDIT_OCR"),
        ModelHashes {
            detector: hash("detector"),
            recognizer: hash("recognizer"),
            dictionary: hash("dictionary"),
            runtime: hash("runtime"),
        },
    );
    let directml = env::var("SUGAR_AUDIT_DIRECTML").as_deref() == Ok("1");
    if directml {
        config = config.prefer_directml();
    }
    config
}
