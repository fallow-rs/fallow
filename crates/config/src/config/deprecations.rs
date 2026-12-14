//! Check explicit spellings before serde replaces aliases and applies defaults.

use std::path::Path;
use std::sync::{LazyLock, Mutex};

use rustc_hash::FxHashSet;
use serde_json::Value;

use fallow_types::ANALYSIS_DIAGNOSTIC_LOG_TARGET;

pub(super) fn warn(path: &Path, config: &Value) {
    // A combined run can load one config for several analyses.
    static WARNED: LazyLock<Mutex<FxHashSet<(std::path::PathBuf, &'static str)>>> =
        LazyLock::new(Mutex::default);
    if !tracing::enabled!(target: ANALYSIS_DIAGNOSTIC_LOG_TARGET, tracing::Level::WARN) {
        return;
    }
    for message in messages(config) {
        if let Ok(mut seen) = WARNED.lock()
            && !seen.insert((path.to_owned(), message))
        {
            continue;
        }
        tracing::warn!(target: ANALYSIS_DIAGNOSTIC_LOG_TARGET, "{} in {}", message, path.display());
    }
}

fn messages(config: &Value) -> Vec<&'static str> {
    let mut warnings = Vec::new();
    for (pointer, message) in [
        (
            "/workspaces/packages",
            "workspaces.packages is deprecated. Use workspaces.patterns",
        ),
        (
            "/audit/deadCodeBaseline",
            "audit.deadCodeBaseline is deprecated. Use baselines.deadCode",
        ),
        (
            "/audit/healthBaseline",
            "audit.healthBaseline is deprecated. Use baselines.health",
        ),
        (
            "/audit/dupesBaseline",
            "audit.dupesBaseline is deprecated. Use baselines.dupes",
        ),
        (
            "/regression/baseline",
            "regression.baseline is deprecated. Save the counts in a file and use --regression-baseline",
        ),
    ] {
        if config
            .pointer(pointer)
            .is_some_and(|value| !value.is_null())
        {
            warnings.push(message);
        }
    }
    match config.pointer("/duplicates/mode").and_then(Value::as_str) {
        Some("strict" | "mild") => warnings.push("duplicates.mode values strict and mild become deprecated aliases for exact in v4"),
        Some("weak") => warnings.push("duplicates.mode weak becomes a deprecated alias in v4. In v4 use exact with ignoreStringValues"),
        Some("semantic") => warnings.push("duplicates.mode semantic becomes a deprecated alias in v4. Review identifier and literal matching before you upgrade"),
        _ => {}
    }
    if config
        .pointer("/duplicates/ignoredClones")
        .and_then(Value::as_array)
        .is_some_and(|keys| {
            keys.iter().filter_map(Value::as_str).any(|key| {
                super::duplicates_config::is_valid_ignored_clone_key(key)
                    && key.contains('-')
                    && !key.contains("-r")
            })
        })
    {
        warnings.push("The dup:<16hex>-N handle in duplicates.ignoredClones is deprecated. Use the current fingerprint from fallow dupes");
    }
    let rules = config.get("rules").into_iter().chain(
        config
            .get("overrides")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.get("rules")),
    );
    for severity in rules
        .filter_map(Value::as_object)
        .flat_map(serde_json::Map::values)
        .filter_map(Value::as_str)
    {
        match severity {
            "warning" => warnings.push("Rule severity warning is deprecated. Use warn"),
            "none" => warnings.push("Rule severity none is deprecated. Use off"),
            _ => {}
        }
    }
    warnings
}
