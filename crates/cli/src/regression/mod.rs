mod baseline;
mod counts;
mod entry_weight;
mod flags;
mod outcome;
mod recovery;
mod tolerance;

pub use baseline::{
    RegressionOpts, SaveRegressionTarget, compare_check_regression_with_identity,
    save_baseline_to_config_with_identity, save_flags_regression_baseline,
    save_regression_baseline_with_identity,
};
pub use counts::{CheckCounts, EntryWeightCounts, FlagsCounts};
pub use entry_weight::{
    EntryWeightGate, compare_entry_weight, load_entry_weight_baseline, save_entry_weight_baseline,
};
pub use flags::{compare_flags_regression, print_flags_regression};
pub use outcome::{RegressionOutcome, print_regression_outcome};
pub use recovery::RegressionArgs;
pub use tolerance::Tolerance;

/// The config file that a flag-only `--save-regression-baseline` rewrites:
/// the `--config` path, else the discovered config file, else a new
/// `.fallowrc.json` in the root. The save check and the write both use this
/// function, so they name the same file.
pub fn regression_config_target(
    config: Option<&std::path::Path>,
    root: &std::path::Path,
) -> std::path::PathBuf {
    config.map_or_else(
        || {
            fallow_engine::project_config::find_config_file(root)
                .unwrap_or_else(|| root.join(".fallowrc.json"))
        },
        std::path::Path::to_path_buf,
    )
}

/// The schema version of the regression file that v4 reads.
const V4_SCHEMA_VERSION: u32 = 3;

/// Convert embedded counts to the regression file that v4 reads.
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
        check: Some(CheckCounts::from_config_baseline(input)),
        dupes: None,
        entry_weight: None,
        flags: None,
    };
    let source = serde_json::to_string(&file).map_err(|e| e.to_string())?;
    upgrade_external_baseline(&source)?.ok_or_else(|| "Cannot convert the regression counts".into())
}

/// Convert a schema 1 or 2 regression file to the schema 3 file that v4
/// reads. Schema 3 names the dead-code counts `dead_code`, not `check`. The
/// conversion keeps the timestamp, the analysis identity and all other counts.
/// A schema 3 file needs no edit.
///
/// # Errors
///
/// Refuse a file that is not a regression baseline of a known schema.
pub fn upgrade_external_baseline(source: &str) -> Result<Option<String>, String> {
    let invalid = |detail: String| {
        format!(
            "Expected a regression baseline with schema_version 1 or 2 ({detail}). Save the counts again with fallow v3 on the original revision."
        )
    };
    let mut file: serde_json::Value = serde_json::from_str(source).map_err(|e| e.to_string())?;
    let fields = file
        .as_object_mut()
        .ok_or_else(|| invalid("not an object".into()))?;
    match fields
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
    {
        Some(3) if !fields.contains_key("check") => return Ok(None),
        Some(1 | 2) => {}
        _ => return Err(invalid("unknown schema_version".into())),
    }
    // The v3 reader checks the metadata and the shape of the counts.
    serde_json::from_str::<counts::RegressionBaseline>(source)
        .map_err(|error| invalid(error.to_string()))?;
    match fields.remove("check") {
        None | Some(serde_json::Value::Null) => {}
        Some(check) if !check.is_object() => {
            return Err(invalid("check is not an object".into()));
        }
        Some(check) => {
            if fields.insert("dead_code".into(), check).is_some() {
                return Err(invalid("conflicting dead_code counts".into()));
            }
        }
    }
    fields.insert("schema_version".into(), V4_SCHEMA_VERSION.into());
    serde_json::to_string_pretty(&file)
        .map(|text| Some(format!("{text}\n")))
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod v4_tests {
    use super::*;

    #[test]
    fn a_file_without_dead_code_counts_keeps_its_other_counts() {
        let old = r#"{"schema_version":2,"fallow_version":"3.58.0","timestamp":"t","check":null,"entry_weight":{"entries":[]}}"#;
        let file: serde_json::Value =
            serde_json::from_str(&upgrade_external_baseline(old).unwrap().unwrap()).unwrap();
        assert_eq!(
            file,
            serde_json::json!({"schema_version":3,"fallow_version":"3.58.0","timestamp":"t",
                "entry_weight":{"entries":[]}})
        );
    }

    #[test]
    fn schema_1_and_2_files_get_the_v4_names() {
        for version in [1, 2] {
            let old = serde_json::json!({"schema_version":version,"fallow_version":"3.0.0",
                "timestamp":"2026-01-01T00:00:00Z","check":{"total_issues":2,"unused_exports":2},
                "entry_weight":{"entries":[]}});
            let text = upgrade_external_baseline(&old.to_string())
                .unwrap()
                .unwrap();
            let file: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert_eq!(file["schema_version"], 3);
            assert_eq!(file["dead_code"], old["check"]);
            assert!(file.get("check").is_none());
            assert_eq!(file["timestamp"], old["timestamp"]);
            assert_eq!(file["entry_weight"], old["entry_weight"]);
            assert!(upgrade_external_baseline(&text).unwrap().is_none());
        }
        for invalid in [
            r#"{"check":{}}"#,
            r#"{"schema_version":2,"check":{}}"#,
            r#"{"schema_version":2,"fallow_version":"3.0.0","timestamp":"t","check":[]}"#,
            r#"{"schema_version":4,"dead_code":{}}"#,
            r#"{"schema_version":2,"check":{},"dead_code":{}}"#,
            r#"{"schema_version":3,"check":{}}"#,
            "[]",
        ] {
            assert!(upgrade_external_baseline(invalid).is_err(), "{invalid}");
        }
    }
}
