/// Keep the comparison mode explicit for saved and reviewed groups and percentage gates.
pub(super) fn pin_duplication_mode(config: &mut serde_json::Value) {
    let needs_mode = config.pointer("/baselines/dupes").is_some()
        || config.pointer("/audit/dupesBaseline").is_some()
        || config.pointer("/duplicates/ignoredClones").is_some()
        || config
            .pointer("/duplicates/threshold")
            .and_then(serde_json::Value::as_f64)
            .is_some_and(|value| value > 0.0);
    if needs_mode && config["duplicates"]["mode"].is_null() {
        config["duplicates"]["mode"] = "exact".into();
    }
}
