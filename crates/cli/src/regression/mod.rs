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

/// Convert a regression file to the schema 3 file that v4 reads. Schema 3
/// has the members `dead_code` (v3: `check`), `duplication` (v3: `dupes`) and
/// `dead_code.total_findings` (v3: `total_issues`). The conversion keeps the
/// timestamp, the analysis identity and all other counts. A schema 3 file
/// from an earlier v3 build gets the same names.
///
/// # Errors
///
/// Refuse a file that is not a regression baseline of a known schema.
pub fn upgrade_external_baseline(source: &str) -> Result<Option<String>, String> {
    let invalid = |detail: String| {
        format!(
            "Expected a regression baseline with schema_version 1, 2 or 3 ({detail}). Save the counts again with fallow v3 on the original revision."
        )
    };
    let mut file: serde_json::Value = serde_json::from_str(source).map_err(|e| e.to_string())?;
    let fields = file
        .as_object_mut()
        .ok_or_else(|| invalid("not an object".into()))?;
    let mut changed = match fields
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
    {
        Some(3) if !fields.contains_key("check") => false,
        Some(1 | 2) => {
            // The v3 reader checks the metadata and the shape of the counts.
            serde_json::from_str::<counts::RegressionBaseline>(source)
                .map_err(|error| invalid(error.to_string()))?;
            true
        }
        _ => return Err(invalid("unknown schema_version".into())),
    };
    for (old, new) in [("check", "dead_code"), ("dupes", "duplication")] {
        match fields.remove(old) {
            None => {}
            Some(serde_json::Value::Null) => changed = true,
            Some(counts) if !counts.is_object() => {
                return Err(invalid(format!("{old} is not an object")));
            }
            Some(counts) => {
                if fields.insert(new.into(), counts).is_some() {
                    return Err(invalid(format!("conflicting {new} counts")));
                }
                changed = true;
            }
        }
    }
    if let Some(counts) = fields
        .get_mut("dead_code")
        .and_then(serde_json::Value::as_object_mut)
        && let Some(total) = counts.remove("total_issues")
    {
        if counts.insert("total_findings".into(), total).is_some() {
            return Err(invalid("conflicting total_findings counts".into()));
        }
        changed = true;
    }
    if !changed {
        return Ok(None);
    }
    fields.insert("schema_version".into(), V4_SCHEMA_VERSION.into());
    serde_json::to_string_pretty(&file)
        .map(|text| Some(format!("{text}\n")))
        .map_err(|e| e.to_string())
}

/// Read a schema 3 file from `fallow migrate v4` as the schema 2 file of this
/// build, with the v3 member names. Return any other input unchanged.
pub fn v3_view(content: &str) -> std::borrow::Cow<'_, str> {
    let Ok(serde_json::Value::Object(mut fields)) = serde_json::from_str(content) else {
        return std::borrow::Cow::Borrowed(content);
    };
    if fields
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
        != Some(u64::from(V4_SCHEMA_VERSION))
    {
        return std::borrow::Cow::Borrowed(content);
    }
    for (new, old) in [("dead_code", "check"), ("duplication", "dupes")] {
        if let Some(counts) = fields.remove(new) {
            fields.insert(old.into(), counts);
        }
    }
    if let Some(counts) = fields
        .get_mut("check")
        .and_then(serde_json::Value::as_object_mut)
        && let Some(total) = counts.remove("total_findings")
    {
        counts.insert("total_issues".into(), total);
    }
    fields.insert(
        "schema_version".into(),
        counts::REGRESSION_SCHEMA_VERSION.into(),
    );
    std::borrow::Cow::Owned(serde_json::Value::Object(fields).to_string())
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

    // These are the v4 member names after the finding and duplication
    // renames.
    #[test]
    fn v3_files_get_the_v4_names() {
        let expected = serde_json::json!({"schema_version":3,"fallow_version":"3.0.0",
            "timestamp":"2026-01-01T00:00:00Z","dead_code":{"total_findings":2,"unused_exports":2},
            "duplication":{"clone_groups":1,"duplication_percentage":0.5},
            "entry_weight":{"entries":[]}});
        for version in [1, 2, 3] {
            let counts = if version == 3 { "dead_code" } else { "check" };
            let old = serde_json::json!({"schema_version":version,"fallow_version":"3.0.0",
                "timestamp":"2026-01-01T00:00:00Z",(counts):{"total_issues":2,"unused_exports":2},
                "dupes":{"clone_groups":1,"duplication_percentage":0.5},
                "entry_weight":{"entries":[]}});
            let text = upgrade_external_baseline(&old.to_string())
                .unwrap()
                .unwrap();
            let file: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert_eq!(file, expected, "{version}");
            assert!(upgrade_external_baseline(&text).unwrap().is_none());
            if version == 2 {
                let read: serde_json::Value = serde_json::from_str(&v3_view(&text)).unwrap();
                assert_eq!(read, old);
            }
        }
        for invalid in [
            r#"{"check":{}}"#,
            r#"{"schema_version":2,"check":{}}"#,
            r#"{"schema_version":2,"fallow_version":"3.0.0","timestamp":"t","check":[]}"#,
            r#"{"schema_version":4,"dead_code":{}}"#,
            r#"{"schema_version":3,"dupes":{},"duplication":{}}"#,
            r#"{"schema_version":2,"check":{},"dead_code":{}}"#,
            r#"{"schema_version":3,"check":{}}"#,
            "[]",
        ] {
            assert!(upgrade_external_baseline(invalid).is_err(), "{invalid}");
        }
    }
}
