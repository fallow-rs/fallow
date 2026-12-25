/// Keep the comparison mode explicit for saved and reviewed groups,
/// identifier normalization, and explicit percentage gates (including 0%).
pub(super) fn pin_duplication_mode(config: &mut serde_json::Value) {
    let needs_mode = config.pointer("/baselines/duplication").is_some()
        || config.pointer("/duplication/ignoredClones").is_some()
        || config
            .pointer("/duplication/threshold")
            .and_then(serde_json::Value::as_f64)
            .is_some()
        || config.pointer("/duplication/normalization/ignoreIdentifiers") == Some(&true.into());
    if needs_mode && config["duplication"]["mode"].is_null() {
        config["duplication"]["mode"] = "exact".into();
    }
}
