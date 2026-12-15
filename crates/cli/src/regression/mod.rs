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

/// Upgrade the schema 2 file from the v3 migrator. Preserve its timestamp,
/// analysis identity and any counts that this build does not use.
pub fn upgrade_external_baseline(source: &str) -> Result<Option<String>, String> {
    let mut file: serde_json::Value = serde_json::from_str(source).map_err(|e| e.to_string())?;
    if file["schema_version"] != 2 {
        return Ok(None);
    }
    let fields = file.as_object_mut().ok_or("Expected a regression object")?;
    if !fields.contains_key("check")
        && !fields.contains_key("dupes")
        && fields
            .get("dead_code")
            .is_none_or(|section| section.get("total_issues").is_none())
    {
        return Ok(None);
    }
    for (old, new) in [("check", "dead_code"), ("dupes", "duplication")] {
        if let Some(section) = fields.remove(old) {
            if !section.is_object() || fields.contains_key(new) {
                return Err(format!(
                    "Invalid or conflicting {old} and {new} regression sections"
                ));
            }
            fields.insert(new.into(), section);
        }
    }
    if let Some(counts) = fields
        .get_mut("dead_code")
        .and_then(serde_json::Value::as_object_mut)
        && let Some(total) = counts.remove("total_issues")
        && counts.insert("total_findings".into(), total).is_some()
    {
        return Err("Conflicting total_issues and total_findings regression counts".into());
    }
    file["schema_version"] = counts::REGRESSION_SCHEMA_VERSION.into();
    let text = serde_json::to_string_pretty(&file).map_err(|e| e.to_string())?;
    serde_json::from_str::<counts::RegressionBaseline>(&text).map_err(|e| e.to_string())?;
    Ok(Some(format!("{text}\n")))
}
