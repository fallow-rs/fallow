//! Translate saved identities without accepting new findings.

#[path = "upgrade_clones.rs"]
mod clones;
#[path = "upgrade_keys.rs"]
mod keys;
pub use clones::CloneKeys;

use fallow_config::{FallowConfig, ResolvedNormalization};
use fallow_output::BaselineMode;
use fallow_types::semantic::SemanticAnalysisMode;
use serde_json::{Value, json};

use super::{
    BASELINE_KEY_SCHEME, BaselineData, BaselineFileKind, BaselineKind, DuplicationBaselineData,
    HealthBaselineData, classify_baseline_value,
};

/// Return the settings-aware replacement for a v3 baseline, or no edit for v4.
/// The mode names and normalization flags come from the upgraded config.
///
/// # Errors
///
/// Refuse foreign files and baselines without enough information to match identities.
pub fn upgrade_baseline(
    source: &str,
    kind: BaselineKind,
    config: &FallowConfig,
    mode: &str,
    clones: &mut CloneKeys<'_>,
) -> Result<Option<String>, String> {
    let value: Value =
        serde_json::from_str(source).map_err(|e| crate::saved_file::json_error_position(&e))?;
    let name = match kind {
        BaselineKind::DeadCode => "deadCode",
        BaselineKind::Health => "health",
        BaselineKind::Dupes => "dupes",
    };
    if value.get("version").is_some() {
        if value["version"] == 4 && value[name]["settings"].is_object() {
            return Ok(None);
        }
        return Err(format!(
            "Expected a version 4 baseline with a {name} section"
        ));
    }
    if !matches!(classify_baseline_value(&value, kind), BaselineFileKind::Own)
        || value.get("kind").is_some_and(|k| k != kind.as_str())
        || !value_declares_kind(&value, kind)
    {
        return Err(format!("Expected a {} baseline", kind.as_str()));
    }
    let section = match kind {
        BaselineKind::DeadCode => dead_code(value)?,
        BaselineKind::Health => health(value, config)?,
        BaselineKind::Dupes => dupes(value, config, mode, clones)?,
    };
    let file = json!({"version": 4, (name): section});
    serde_json::to_string_pretty(&file)
        .map(|mut text| {
            text.push('\n');
            Some(text)
        })
        .map_err(|e| e.to_string())
}

fn value_declares_kind(value: &Value, kind: BaselineKind) -> bool {
    let Some(map) = value.as_object() else {
        return false;
    };
    let fields = match kind {
        BaselineKind::DeadCode => BaselineData::FINDING_FIELDS,
        _ => kind.declared_keys(),
    };
    map.keys().any(|key| fields.contains(&key.as_str()))
        && map.keys().all(|key| {
            matches!(key.as_str(), "scope_reasons" | "kind")
                || fields.contains(&key.as_str())
                || (kind == BaselineKind::DeadCode
                    && matches!(key.as_str(), "analysis_identity" | "identity"))
                || (kind == BaselineKind::Health && key == "file_lines_categories")
        })
}

fn decode<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(|error| error.to_string())
}

fn dead_code(mut value: Value) -> Result<Value, String> {
    if value.get("identity").is_none() {
        convert_legacy_keys(&mut value)?;
    }
    let data: BaselineData = decode(value.clone())?;
    if data.identity.as_deref() != Some(BASELINE_KEY_SCHEME) {
        return Err("Unknown dead-code identity scheme. Use a dc1 baseline.".into());
    }
    let scope = BaselineMode::from_saved_names(&data.scope_reasons);
    value
        .as_object_mut()
        .ok_or("Expected a baseline object")?
        .remove("kind");
    value["analysis_identity"] = json!(data.analysis_identity);
    value["settings"] = json!({
        "mode": "dead-code", "production": scope.production,
        "typeAware": data.analysis_identity().mode == SemanticAnalysisMode::TypeAware,
        "thresholds": {"includeEntryExports": scope.include_entry_exports}
    });
    Ok(value)
}

fn convert_legacy_keys(value: &mut Value) -> Result<(), String> {
    for &field in BaselineData::FINDING_FIELDS {
        let Some(keys) = value.get_mut(field).and_then(Value::as_array_mut) else {
            continue;
        };
        for key in keys {
            let text = key.as_str().ok_or("Expected a string baseline key")?;
            let canonical = keys::canonical_from_legacy(field, text).ok_or_else(|| format!(
                "Cannot infer dc1 identities for {field}. Run fallow dead-code --save-baseline <path> with v3 on the original revision first."
            ))?;
            *key = Value::String(canonical);
        }
    }
    value["identity"] = BASELINE_KEY_SCHEME.into();
    Ok(())
}

fn health(value: Value, config: &FallowConfig) -> Result<Value, String> {
    let data: HealthBaselineData = decode(value)?;
    if data.lacks_identity_data()
        || data
            .identity_finding_counts
            .keys()
            .any(|k| !k.contains('\0'))
    {
        return Err("Health counts do not identify functions. Run fallow health --baseline-mode identity --save-baseline <path> with v3 on the original revision first.".into());
    }
    if !data.file_lines_categories && !data.identity_finding_counts.is_empty() {
        return Err("Health categories do not distinguish file length from complexity. Run fallow health --baseline-mode identity --save-baseline <path> with v3 on the original revision first.".into());
    }
    let h = &config.health;
    let mut overrides = h.threshold_overrides.clone();
    for entry in &mut overrides {
        entry.reason = None;
    }
    Ok(json!({
        "settings": {
            "mode":"identity", "production":data.saved_mode().production, "typeAware":config.type_aware.enabled,
            "thresholds": {
                "maxCyclomatic":h.max_cyclomatic, "maxCognitive":h.max_cognitive, "maxCrap":h.max_crap,
                "maxFileLines":h.max_file_lines, "maxUnitSize":h.max_unit_size, "cyclomaticPolicy":h.cyclomatic_policy,
                "ignore":h.ignore, "crapCoverage":h.crap_coverage,
                "thresholdOverrides":overrides, "inlineThresholdOverrides":h.inline_threshold_overrides
            }
        },
        "identity_finding_counts":data.identity_finding_counts,
        "runtime_coverage_findings":data.runtime_coverage_findings,
        "runtime_coverage_source_hashes":data.runtime_coverage_source_hashes,
        "target_keys":data.target_keys
    }))
}

fn dupes(
    value: Value,
    settings: &FallowConfig,
    mode: &str,
    clones: &mut CloneKeys<'_>,
) -> Result<Value, String> {
    let data: DuplicationBaselineData = decode(value)?;
    if data.has_unparsed_collision_keys() {
        return Err("Clone locations and raw hashes cannot identify normalized clones. Run fallow dupes --save-baseline <path> with v3 on the original revision first.".into());
    }
    let fingerprints = clones.baseline(&data, settings)?;
    let config = &settings.duplicates;
    let normalization = ResolvedNormalization::resolve(config.mode, &config.normalization);
    // V3 has no tests.ignore option or mode that normalizes only local names.
    let mut tests = json!(config.tests);
    tests["ignore"] = false.into();
    Ok(json!({
        "settings": {
            "mode":mode, "production":data.saved_mode().production, "typeAware":false,
            "thresholds": {
                "minTokens":config.min_tokens, "minLines":config.min_lines, "minOccurrences":config.min_occurrences,
                "threshold": (config.threshold > 0.0).then_some(config.threshold), "tests":tests,
                "normalization": {
                    "ignoreIdentifiers":normalization.ignore_identifiers, "localsOnly":false,
                    "ignoreStringValues":normalization.ignore_string_values,
                    "ignoreNumericValues":normalization.ignore_numeric_values,
                    "consistentIdentifiers":normalization.consistent_identifiers
                },
                "ignoreImports":config.ignore_imports, "crossLanguage":config.cross_language, "skipLocal":config.skip_local,
                "ignoreSymlinks":config.ignore_symlinks, "ignoreDefaults":config.ignore_defaults,
                "ignore":config.ignore, "ignoredClones":config.ignored_clones
            }
        },
        "normalized_clone_fingerprints":fingerprints
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn convert(value: &Value, kind: BaselineKind) -> Result<Option<String>, String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        upgrade_baseline(
            &value.to_string(),
            kind,
            &FallowConfig::default(),
            "exact",
            &mut CloneKeys::new(dir.path()),
        )
    }

    #[test]
    fn legacy_paths_get_canonical_keys_once() {
        let legacy = json!({
            "unused_files":["a%20.ts"], "unused_exports":["a.ts:run"], "unused_types":[],
            "unused_dependencies":["package.json:pkg"],"unused_dev_dependencies":[],
            "unused_class_members":["a.ts:Service.read"],"private_type_leaks":["a.ts:run->Options"],
            "unlisted_dependencies":["lib"], "boundary_violations":["a.ts->b.ts"]
        });
        let result = convert(&legacy, BaselineKind::DeadCode).unwrap().unwrap();
        let file: Value = serde_json::from_str(&result).unwrap();
        assert_eq!(file["version"], 4);
        let section = &file["deadCode"];
        assert_eq!(section["identity"], "dc1");
        assert_eq!(section["unused_files"], json!(["unused-file:a%2520.ts"]));
        assert_eq!(section["unused_exports"], json!(["unused-export:a.ts:run"]));
        assert_eq!(
            section["unused_dependencies"],
            json!(["unused-dependency:package.json:pkg"])
        );
        assert_eq!(
            section["unused_class_members"][0],
            "unused-class-member:a.ts:Service:read"
        );
        assert_eq!(
            section["private_type_leaks"][0],
            "private-type-leak:a.ts:run:Options"
        );
        assert_eq!(
            section["unlisted_dependencies"][0],
            "unlisted-dependency:lib"
        );
        assert_eq!(
            section["boundary_violations"][0],
            "boundary-violation:a.ts:b.ts"
        );
        assert!(convert(&file, BaselineKind::DeadCode).unwrap().is_none());
    }

    #[test]
    fn ambiguous_baselines_cannot_create_empty_allowances() {
        for (kind, value) in [
            (
                BaselineKind::Health,
                json!({"finding_counts":{"a.ts":{"complexity_high":{"count":2}}}}),
            ),
            (BaselineKind::Health, json!({"findings":["a.ts:run:1"]})),
            (
                BaselineKind::Health,
                json!({"identity_finding_counts":{"a.ts":{}}}),
            ),
            (
                BaselineKind::Health,
                json!({"identity_finding_counts":{"a.ts\0run":{"complexity_high":{"count":1}}}}),
            ),
            (
                BaselineKind::DeadCode,
                json!({"unused_files":[],"unused_exports":["a:b:c"],"unused_types":[],"unused_dependencies":[],"unused_dev_dependencies":[]}),
            ),
            (BaselineKind::Dupes, json!({"clone_groups":["a.ts:1-10"]})),
            (BaselineKind::Dupes, json!({"clone_fingerprints":["raw"]})),
            (
                BaselineKind::Dupes,
                json!({"normalized_clone_fingerprints":["dup:c77b3abb6f87acd9-r3:2"]}),
            ),
        ] {
            assert!(
                convert(&value, kind)
                    .unwrap_err()
                    .contains("--save-baseline"),
                "{value}"
            );
        }
        for other in [
            json!({"kind":"health","findings":[]}),
            json!({"kind":"dupes","summary":{}}),
            json!({"version":5,"dupes":{}}),
        ] {
            assert!(convert(&other, BaselineKind::Dupes).is_err());
        }
    }
}
