mod baseline;
mod counts;
mod entry_weight;
mod flags;
mod outcome;
mod recovery;
mod tolerance;

pub use baseline::{
    RegressionOpts, SaveRegressionTarget, compare_check_regression_with_identity,
    save_flags_regression_baseline, save_regression_baseline_with_identity,
};
pub use counts::{CheckCounts, EntryWeightCounts, FlagsCounts};
pub use entry_weight::{
    EntryWeightGate, compare_entry_weight, load_entry_weight_baseline, save_entry_weight_baseline,
};
pub use flags::{compare_flags_regression, print_flags_regression};
pub use outcome::{RegressionOutcome, print_regression_outcome};
pub use recovery::RegressionArgs;
pub use tolerance::Tolerance;

pub fn note_kept_regression_baseline(path: &std::path::Path) {
    errln!(
        "Fallow did not save the regression baseline to {} because the regression check did not pass. \
         To accept the new counts, save them without --fail-on-regression.",
        fallow_output::display_path(path)
    );
}

/// The regression format written by the 3.59 bridge and read by v4.
const V4_SCHEMA_VERSION: u32 = 3;
const _: () = assert!(V4_SCHEMA_VERSION == counts::REGRESSION_SCHEMA_VERSION);

/// Convert embedded counts to the file accepted by --regression-baseline.
pub fn external_baseline(
    input: &fallow_config::RegressionBaseline,
    modified: std::time::SystemTime,
) -> Result<String, String> {
    let file = counts::RegressionBaseline {
        schema_version: counts::REGRESSION_SCHEMA_VERSION,
        fallow_version: env!("CARGO_PKG_VERSION").into(),
        timestamp: baseline::timestamp(modified),
        git_sha: None,
        analysis_identity: input.analysis_identity.clone(),
        count_settings: None,
        dead_code: Some(CheckCounts::from_config_baseline(input)),
        duplication: None,
        entry_weight: None,
        flags: None,
    };
    serde_json::to_string_pretty(&file)
        .map(|mut text| {
            text.push('\n');
            text
        })
        .map_err(|e| e.to_string())
}

/// Upgrade count keys in place. Keep the saved identity, metadata and unknown fields.
pub fn upgrade_external_baseline(source: &str) -> Result<Option<String>, String> {
    use serde_json::Value;

    let mut file: Value = serde_json::from_str(source).map_err(|e| e.to_string())?;
    let fields = file.as_object_mut().ok_or("Expected a regression object")?;
    let mut changed = match fields.get("schema_version").and_then(Value::as_u64) {
        Some(1 | 2) => true,
        Some(version)
            if version == u64::from(V4_SCHEMA_VERSION) && !fields.contains_key("check") =>
        {
            false
        }
        _ => return Err("Expected a regression baseline with schema_version 1, 2 or 3.".into()),
    };
    for (old, new) in [("check", "dead_code"), ("dupes", "duplication")] {
        if let Some(counts) = fields.remove(old) {
            changed = true;
            if counts.is_null() {
                continue;
            }
            if !counts.is_object() || fields.insert(new.into(), counts).is_some() {
                return Err(format!("Invalid or conflicting {new} counts."));
            }
        }
    }
    if let Some(counts) = fields.get_mut("dead_code").and_then(Value::as_object_mut)
        && let Some(total) = counts.remove("total_issues")
    {
        if counts.insert("total_findings".into(), total).is_some() {
            return Err("Conflicting total_findings counts.".into());
        }
        changed = true;
    }
    fields.insert(
        "schema_version".into(),
        counts::REGRESSION_SCHEMA_VERSION.into(),
    );
    let text = serde_json::to_string_pretty(&file).map_err(|e| e.to_string())?;
    serde_json::from_str::<counts::RegressionBaseline>(&text).map_err(|e| e.to_string())?;
    Ok(changed.then(|| format!("{text}\n")))
}
