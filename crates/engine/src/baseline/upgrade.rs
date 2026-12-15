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
/// The output uses the snake_case member names that the v4 reader expects.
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
        BaselineKind::DeadCode => "dead_code",
        BaselineKind::Health => "health",
        BaselineKind::Dupes => "duplication",
    };
    if value.get("version").is_some() {
        return upgrade_container(value, name);
    }
    if !matches!(classify_baseline_value(&value, kind), BaselineFileKind::Own)
        || value.get("kind").is_some_and(|k| k != kind.as_str())
        || !value_declares_kind(&value, kind)
    {
        return Err(format!("Expected a {} baseline", kind.as_str()));
    }
    let mut section = match kind {
        BaselineKind::DeadCode => dead_code(value)?,
        BaselineKind::Health => health(value, config)?,
        BaselineKind::Dupes => dupes(value, config, mode, clones)?,
    };
    section["settings"] = snake_case_keys(section["settings"].take());
    render(&json!({"version": 4, (name): section})).map(Some)
}

fn render(file: &Value) -> Result<String, String> {
    serde_json::to_string_pretty(file)
        .map(|mut text| {
            text.push('\n');
            text
        })
        .map_err(|e| e.to_string())
}

/// Rename the members of a version 4 file from an earlier v3 build. Only the
/// section names and the settings change. The keys of finding maps are paths.
fn upgrade_container(mut value: Value, name: &str) -> Result<Option<String>, String> {
    let invalid = || format!("Expected a version 4 baseline with a {name} section");
    if value["version"] != 4 {
        return Err(invalid());
    }
    let root = value.as_object_mut().ok_or_else(invalid)?;
    let mut changed = false;
    for (old, new) in [("deadCode", "dead_code"), ("dupes", "duplication")] {
        if let Some(section) = root.remove(old) {
            if root.insert(new.into(), section).is_some() {
                return Err(format!("Conflicting {old} and {new} sections"));
            }
            changed = true;
        }
    }
    if !root
        .get(name)
        .is_some_and(|section| section["settings"].is_object())
    {
        return Err(invalid());
    }
    if let Some(section) = root.get_mut("dead_code") {
        changed |= rename_suppression_kinds(section);
    }
    for section in ["dead_code", "health", "duplication"] {
        if let Some(settings) = root
            .get_mut(section)
            .and_then(|section| section.get_mut("settings"))
        {
            let renamed = snake_case_keys(settings.clone());
            if *settings != renamed {
                *settings = renamed;
                changed = true;
            }
        }
    }
    for (section, data) in root.iter() {
        let mut data = data.clone();
        if let Some(fields) = data.as_object_mut() {
            fields.remove("settings");
        }
        let checked = match section.as_str() {
            "dead_code" => decode::<BaselineData>(data).and_then(|data| {
                (data.identity.as_deref() == Some(BASELINE_KEY_SCHEME))
                    .then_some(())
                    .ok_or_else(|| "Unknown dead-code identity scheme".to_owned())
            }),
            "health" => decode::<HealthBaselineData>(data).map(drop),
            "duplication" => decode::<DuplicationBaselineData>(data).map(drop),
            _ => Ok(()),
        };
        checked.map_err(|error| format!("Invalid {section} section: {error}"))?;
    }
    if changed {
        render(&value).map(Some)
    } else {
        Ok(None)
    }
}

/// Spell each object member in snake_case, as the v4 baseline settings do.
fn snake_case_keys(value: Value) -> Value {
    match value {
        Value::Array(values) => Value::Array(values.into_iter().map(snake_case_keys).collect()),
        Value::Object(fields) => Value::Object(
            fields
                .into_iter()
                .map(|(key, value)| {
                    let mut name = String::with_capacity(key.len() + 4);
                    for c in key.chars() {
                        if c.is_ascii_uppercase() {
                            name.push('_');
                        }
                        name.push(c.to_ascii_lowercase());
                    }
                    (name, snake_case_keys(value))
                })
                .collect(),
        ),
        other => other,
    }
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
    rename_suppression_kinds(&mut value);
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

/// The rule codes that v4 renames. A suppression key holds the code of the
/// suppressed issue kind.
const RENAMED_RULE_CODES: [(&str, &str); 2] = [
    ("coverage-gaps", "coverage-gap"),
    ("weakened-tests", "weakened-test"),
];

/// Rename the issue kind in the comment suppression keys of a dead-code
/// section. A key has the form `<rule>:<path>:comment:<kind>:<line|file>`.
/// The path can contain colons, so the match starts at the end of the key.
fn rename_suppression_kinds(section: &mut Value) -> bool {
    let Some(keys) = section
        .get_mut("stale_suppressions")
        .and_then(Value::as_array_mut)
    else {
        return false;
    };
    let mut changed = false;
    for key in keys {
        let Some(text) = key.as_str() else { continue };
        if !(text.starts_with("stale-suppression:")
            || text.starts_with("missing-suppression-reason:"))
        {
            continue;
        }
        let renamed = RENAMED_RULE_CODES.iter().find_map(|(old, new)| {
            ["line", "file"].iter().find_map(|scope| {
                text.strip_suffix(&format!(":comment:{old}:{scope}"))
                    .map(|head| format!("{head}:comment:{new}:{scope}"))
            })
        });
        if let Some(renamed) = renamed {
            *key = Value::String(renamed);
            changed = true;
        }
    }
    changed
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
    let mut section = json!({
        "settings": {
            "mode":"identity", "production":data.saved_mode().production, "typeAware":config.type_aware.enabled,
            "thresholds": health_thresholds(&config.health)
        },
        "identity_finding_counts":data.identity_finding_counts,
        "runtime_coverage_findings":data.runtime_coverage_findings,
        "runtime_coverage_source_hashes":data.runtime_coverage_source_hashes,
        "target_keys":data.target_keys
    });
    // V4 omits an empty list of source hashes.
    if data.runtime_coverage_source_hashes.is_empty()
        && let Some(fields) = section.as_object_mut()
    {
        fields.remove("runtime_coverage_source_hashes");
    }
    Ok(section)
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
    Ok(json!({
        "settings": {
            "mode":mode, "production":data.saved_mode().production, "typeAware":false,
            "thresholds": duplication_thresholds(&settings.duplicates)
        },
        "normalized_clone_fingerprints":fingerprints
    }))
}

/// The thresholds that a v4 health baseline records for `config`, with v4
/// member names.
#[must_use]
pub fn health_thresholds(config: &fallow_config::HealthConfig) -> Value {
    let mut overrides = config.threshold_overrides.clone();
    for entry in &mut overrides {
        entry.reason = None;
    }
    snake_case_keys(json!({
        "maxCyclomatic":config.max_cyclomatic, "maxCognitive":config.max_cognitive,
        "maxCrap":config.max_crap, "maxFileLines":config.max_file_lines,
        "maxUnitSize":config.max_unit_size, "cyclomaticPolicy":config.cyclomatic_policy,
        "ignore":config.ignore, "crapCoverage":config.crap_coverage,
        "thresholdOverrides":overrides, "inlineThresholdOverrides":config.inline_threshold_overrides
    }))
}

/// The v4 mode name of a v3 duplication mode.
#[must_use]
pub const fn duplication_mode(mode: fallow_config::DetectionMode) -> &'static str {
    match mode {
        fallow_config::DetectionMode::Semantic => "loose",
        _ => "exact",
    }
}

/// The thresholds that a v4 duplication baseline records for `config`, with
/// v4 member names.
#[must_use]
pub fn duplication_thresholds(config: &fallow_config::DuplicatesConfig) -> Value {
    let normalization = ResolvedNormalization::resolve(config.mode, &config.normalization);
    // V3 has no tests.ignore option or mode that normalizes only local names.
    let mut tests = json!(config.tests);
    tests["ignore"] = false.into();
    snake_case_keys(json!({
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
        let section = &file["dead_code"];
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

    /// The member names of an object tree. Arrays use their first element.
    fn shape(value: &Value) -> Value {
        match value {
            Value::Object(fields) => Value::Object(
                fields
                    .iter()
                    .map(|(key, value)| (key.clone(), shape(value)))
                    .collect(),
            ),
            Value::Array(values) => values.first().map_or(Value::Null, shape),
            _ => Value::Null,
        }
    }

    // The fixtures are files that the v4 binary saved with a default config.
    // The duplication fixture has the section name of the v4 duplication
    // rename.
    #[test]
    fn upgraded_files_use_the_v4_member_names() {
        for (kind, v3, v4) in [
            (
                BaselineKind::DeadCode,
                json!({"kind":"dead-code","identity":"dc1","unused_files":[],
                    "unused_exports":["unused-export:src/lib.js:unused"],"unused_types":[],
                    "unused_dependencies":[],"unused_dev_dependencies":[]}),
                include_str!("v4_fixtures/dead-code.json"),
            ),
            (
                BaselineKind::Health,
                json!({"kind":"health","file_lines_categories":true,"identity_finding_counts":{},
                    "target_keys":["src/lib.js:dead code"]}),
                include_str!("v4_fixtures/health.json"),
            ),
            (
                BaselineKind::Dupes,
                json!({"kind":"dupes","normalized_clone_fingerprints":[]}),
                include_str!("v4_fixtures/duplication.json"),
            ),
        ] {
            let upgraded: Value =
                serde_json::from_str(&convert(&v3, kind).unwrap().unwrap()).unwrap();
            let expected: Value = serde_json::from_str(v4).unwrap();
            let name = match kind {
                BaselineKind::DeadCode => "dead_code",
                BaselineKind::Health => "health",
                BaselineKind::Dupes => "duplication",
            };
            assert_eq!(
                shape(&upgraded)
                    .as_object()
                    .unwrap()
                    .keys()
                    .collect::<Vec<_>>(),
                ["version", name]
            );
            assert_eq!(
                shape(&upgraded[name]["settings"]),
                shape(&expected[name]["settings"]),
                "{name}"
            );
            for key in upgraded[name].as_object().unwrap().keys() {
                assert!(expected[name].get(key).is_some(), "{name}.{key}");
            }
        }
    }

    #[test]
    fn camel_case_v4_files_get_the_v4_member_names() {
        let old = json!({"version":4,"deadCode":{"settings":{"mode":"dead-code","production":false,
            "typeAware":false,"thresholds":{"includeEntryExports":false}},"identity":"dc1",
            "unused_files":[],"unused_exports":["unused-export:src/A.ts:x"],"unused_types":[],
            "unused_dependencies":[],"unused_dev_dependencies":[]}});
        let mut incomplete = old.clone();
        incomplete["deadCode"]
            .as_object_mut()
            .unwrap()
            .remove("unused_types");
        assert!(convert(&incomplete, BaselineKind::DeadCode).is_err());
        let file: Value =
            serde_json::from_str(&convert(&old, BaselineKind::DeadCode).unwrap().unwrap()).unwrap();
        let expected: Value =
            serde_json::from_str(include_str!("v4_fixtures/dead-code.json")).unwrap();
        assert_eq!(
            file["dead_code"]["settings"],
            expected["dead_code"]["settings"]
        );
        assert_eq!(
            file["dead_code"]["unused_exports"],
            json!(["unused-export:src/A.ts:x"])
        );
        assert!(convert(&file, BaselineKind::DeadCode).unwrap().is_none());
    }

    #[test]
    fn suppression_keys_use_the_v4_rule_codes() {
        let keys = json!([
            "stale-suppression:src/a:b.ts:comment:coverage-gaps:line",
            "missing-suppression-reason:src/a.ts:comment:weakened-tests:file",
            "stale-suppression:src/a.ts:comment:unused-export:line",
            "stale-suppression:src/coverage-gaps.ts:jsdoc_tag:*:coverage-gaps",
            "unused-export:src/a.ts:comment:coverage-gaps:line"
        ]);
        let expected = json!([
            "stale-suppression:src/a:b.ts:comment:coverage-gap:line",
            "missing-suppression-reason:src/a.ts:comment:weakened-test:file",
            "stale-suppression:src/a.ts:comment:unused-export:line",
            "stale-suppression:src/coverage-gaps.ts:jsdoc_tag:*:coverage-gaps",
            "unused-export:src/a.ts:comment:coverage-gaps:line"
        ]);
        let v3 = json!({"kind":"dead-code","identity":"dc1","unused_files":[],"unused_exports":[],
            "unused_types":[],"unused_dependencies":[],"unused_dev_dependencies":[],
            "stale_suppressions":keys});
        let file: Value =
            serde_json::from_str(&convert(&v3, BaselineKind::DeadCode).unwrap().unwrap()).unwrap();
        assert_eq!(file["dead_code"]["stale_suppressions"], expected);
        let mut old = file.clone();
        old["dead_code"]["stale_suppressions"] = keys;
        let container: Value =
            serde_json::from_str(&convert(&old, BaselineKind::DeadCode).unwrap().unwrap()).unwrap();
        assert_eq!(container, file);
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
