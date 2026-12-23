//! Convert a saved Fallow analysis to the current container on stdout.
//! Never infer a function identity from a file total or a clone from a line range.

use std::path::Path;

use fallow_engine::baseline::{BASELINE_KEY_SCHEME, BaselineFile, BaselineKind, BaselineSettings};
use fallow_types::identity::{IdentityPaths, dead_code_canonical_key};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ConvertError {
    /// Legacy v3 health baseline lacks per-function identities.
    HealthMissingIdentities,
    /// Legacy v3 health baseline has ambiguous file-lines categories.
    HealthAmbiguousCategories,
    /// Legacy v3 dead-code entries do not name their source file. Each
    /// category has the number of such entries.
    DeadCodeMissingSource(Vec<(String, usize)>),
    /// Other conversion error.
    Message(String),
}

pub(super) fn shell_baseline_arg(display_path: &str) -> Option<String> {
    let guarded = if display_path.starts_with('-') {
        format!("./{display_path}")
    } else {
        display_path.to_string()
    };
    fallow_types::display_text::shell_word(&guarded).map(std::borrow::Cow::into_owned)
}

impl ConvertError {
    pub(super) fn into_message(self, display_path: Option<&str>) -> String {
        let save_cmd = |command: &str| match display_path {
            Some(path) => match shell_baseline_arg(path) {
                Some(arg) => format!("From the project root, run `{command} {arg}`"),
                None => format!("From the project root, save a new baseline for {path}"),
            },
            None => format!("Run `{command} <path>`"),
        };
        match self {
            Self::HealthMissingIdentities => {
                format!(
                    "missing function identities. {}",
                    save_cmd("fallow health --save-baseline")
                )
            }
            Self::HealthAmbiguousCategories => {
                format!(
                    "ambiguous health categories. {}",
                    save_cmd("fallow health --save-baseline")
                )
            }
            Self::DeadCodeMissingSource(categories) => {
                let guidance = match display_path {
                    Some(path) => match shell_baseline_arg(path) {
                        Some(arg) => format!(
                            "Remove or move {path} first, then from the project root run `fallow dead-code --save-baseline {arg}`, or save to a new path."
                        ),
                        None => format!(
                            "Remove or move {path} first, then save a new dead-code baseline from the project root."
                        ),
                    },
                    None => "Remove or move the legacy file first, or save to a new path with `fallow dead-code --save-baseline <path>`.".into(),
                };
                let names: Vec<_> = categories.into_iter().map(|(name, _)| name).collect();
                format!(
                    "cannot convert {} without source information. {guidance}",
                    names.join(", ")
                )
            }
            Self::Message(message) => message,
        }
    }
}

pub(super) fn is_legacy_baseline_payload(data: &Value) -> bool {
    let known = [
        "unused_files",
        "identity_finding_counts",
        "finding_counts",
        "findings",
        "clone_groups",
        "normalized_clone_fingerprints",
        "clone_fingerprints",
    ];
    known.iter().any(|field| data.get(*field).is_some())
        || matches!(
            data["kind"].as_str(),
            Some("health" | "dupes" | "duplication" | "dead-code")
        )
        || BaselineFile::legacy_kind(data).is_some()
}

pub(super) fn from_file(root: &Path, path: &Path) -> Option<Result<String, String>> {
    let source = fallow_engine::saved_file::read_saved_file(root, path).ok()?;
    let data: Value = serde_json::from_str(&source).ok()?;
    if !is_legacy_baseline_payload(&data) {
        return None;
    }
    let shown = path
        .strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/");
    Some(
        convert_for_migration(data, &fallow_config::FallowConfig::default(), Some(&shown))
            .map_err(|error| error.into_message(Some(&shown))),
    )
}

#[cfg(test)]
pub(super) fn convert(data: Value, config: &fallow_config::FallowConfig) -> Result<String, String> {
    convert_for_migration(data, config, None).map_err(|error| error.into_message(None))
}

pub(super) fn saved_baseline_mode(data: &Value) -> Result<fallow_output::BaselineMode, String> {
    let reasons: Vec<String> = serde_json::from_value(
        data.get("scope_reasons")
            .cloned()
            .unwrap_or_else(|| json!([])),
    )
    .map_err(|_| "invalid baseline scope".to_owned())?;
    Ok(fallow_output::BaselineMode::from_saved_names(&reasons))
}

pub(super) fn convert_for_migration(
    mut data: Value,
    config: &fallow_config::FallowConfig,
    display_path: Option<&str>,
) -> Result<String, ConvertError> {
    let mode = saved_baseline_mode(&data).map_err(ConvertError::Message)?;
    let kind = data["kind"].as_str();
    let file = if data.get("unused_files").is_some() || kind == Some("dead-code") {
        convert_dead_code(&mut data, mode)?;
        BaselineFile::migrate_suppression_targets(&mut data);
        json!({"version":4,"dead_code":data})
    } else if matches!(kind, Some("dupes" | "duplication"))
        || data.get("clone_groups").is_some()
        || data.get("normalized_clone_fingerprints").is_some()
        || data.get("clone_fingerprints").is_some()
    {
        convert_duplication(&data, config, mode, display_path)?
    } else {
        let is_health_kind = kind == Some("health");
        convert_health(data, config, mode, is_health_kind)?
    };
    let checked = BaselineFile::parse(&file.to_string()).map_err(ConvertError::Message)?;
    serde_json::to_string_pretty(&checked).map_err(|error| ConvertError::Message(error.to_string()))
}

/// Convert a v3 dead-code baseline to the v4 text, without a project.
///
/// # Errors
///
/// Returns the reason if an entry does not contain all data of its v4 key.
pub fn convert_dead_code_baseline(data: Value) -> Result<String, String> {
    convert_for_migration(data, &fallow_config::FallowConfig::default(), None).map_err(|error| {
        match error {
            ConvertError::DeadCodeMissingSource(categories) => {
                let names: Vec<_> = categories.into_iter().map(|(name, _)| name).collect();
                format!("no source file in {}", names.join(", "))
            }
            ConvertError::HealthMissingIdentities
            | ConvertError::HealthAmbiguousCategories
            | ConvertError::Message(_) => "its entries do not fit the v4 format".to_owned(),
        }
    })
}

fn convert_duplication(
    data: &Value,
    config: &fallow_config::FallowConfig,
    mode: fallow_output::BaselineMode,
    display_path: Option<&str>,
) -> Result<Value, ConvertError> {
    let keys = data
        .get("normalized_clone_fingerprints")
        .and_then(Value::as_array);
    if keys.is_none_or(Vec::is_empty)
        && ["clone_groups", "clone_fingerprints"].iter().any(|key| {
            data[*key]
                .as_array()
                .is_some_and(|entries| !entries.is_empty())
        })
    {
        let guidance = match display_path {
            Some(path) => match shell_baseline_arg(path) {
                Some(arg) => {
                    format!("From the project root, run `fallow duplication --save-baseline {arg}`")
                }
                None => {
                    format!("From the project root, save a new duplication baseline for {path}")
                }
            },
            None => "Run `fallow duplication --save-baseline <path>`".into(),
        };
        return Err(ConvertError::Message(format!(
            "missing normalized clone identities. {guidance}"
        )));
    }
    let settings = BaselineSettings::duplication(&config.duplication, mode.production);
    Ok(json!({
        "version": 4,
        "duplication": {
            "settings": settings,
            "normalized_clone_fingerprints": keys.map_or(&[][..], Vec::as_slice)
        }
    }))
}

fn convert_health(
    mut data: Value,
    config: &fallow_config::FallowConfig,
    mode: fallow_output::BaselineMode,
    is_health_kind: bool,
) -> Result<Value, ConvertError> {
    if !is_health_kind
        && !["identity_finding_counts", "finding_counts", "findings"]
            .iter()
            .any(|key| data.get(*key).is_some())
        && !BaselineFile::is_legacy_single_analysis_baseline(&data, BaselineKind::Health)
    {
        return Err(ConvertError::Message("Expected a Fallow baseline".into()));
    }
    let fields = data
        .as_object_mut()
        .ok_or_else(|| ConvertError::Message("invalid health baseline".into()))?;
    let missing = fields
        .get("identity_finding_counts")
        .and_then(Value::as_object)
        .is_none_or(serde_json::Map::is_empty);
    if missing
        && (fields
            .get("finding_counts")
            .is_some_and(|v| v != &json!({}))
            || fields.get("findings").is_some_and(|v| v != &json!([])))
    {
        return Err(ConvertError::HealthMissingIdentities);
    }
    if !missing && fields.get("file_lines_categories") != Some(&Value::Bool(true)) {
        return Err(ConvertError::HealthAmbiguousCategories);
    }
    for field in [
        "kind",
        "scope_reasons",
        "findings",
        "finding_counts",
        "file_lines_categories",
    ] {
        fields.remove(field);
    }
    fields
        .entry("identity_finding_counts")
        .or_insert_with(|| json!({}));
    let mut identity = fallow_types::semantic::SemanticAnalysisIdentity::syntactic();
    if config.type_aware.enabled {
        identity.mode = fallow_types::semantic::SemanticAnalysisMode::TypeAware;
    }
    data["settings"] = json!(BaselineSettings::health(
        &config.health,
        fallow_engine::health::HealthThresholdOverrides::default(),
        mode.production,
        &identity
    ));
    Ok(json!({"version":4,"health":data}))
}

fn convert_dead_code(
    data: &mut Value,
    mode: fallow_output::BaselineMode,
) -> Result<(), ConvertError> {
    let invalid = |message: &str| ConvertError::Message(message.to_owned());
    let fields = data
        .as_object_mut()
        .ok_or_else(|| invalid("invalid dead-code baseline"))?;
    fields.remove("kind");
    // V3 also reads a null identity as no identity.
    if fields.get("identity").is_none_or(Value::is_null) {
        fields.remove("identity");
        let mut missing_source = Vec::new();
        for (category, entries) in fields.iter_mut() {
            if category == "scope_reasons" || category == "analysis_identity" {
                continue;
            }
            let mut unconverted = 0;
            for entry in entries
                .as_array_mut()
                .ok_or_else(|| invalid("expected an array of baseline keys"))?
            {
                match entry
                    .as_str()
                    .and_then(|key| canonical_from_legacy(category, key))
                {
                    Some(key) => *entry = Value::String(key),
                    None => unconverted += 1,
                }
            }
            if unconverted > 0 {
                missing_source.push((category.clone(), unconverted));
            }
        }
        if !missing_source.is_empty() {
            return Err(ConvertError::DeadCodeMissingSource(missing_source));
        }
        fields.insert("identity".into(), json!(BASELINE_KEY_SCHEME));
    }
    let identity = fields
        .entry("analysis_identity")
        .or_insert_with(|| json!(fallow_types::semantic::SemanticAnalysisIdentity::syntactic()));
    let semantic = Deserialize::deserialize(&*identity)
        .map_err(|_| invalid("invalid baseline analysis identity"))?;
    data["settings"] = json!(BaselineSettings::dead_code(&semantic, mode));
    Ok(())
}

const PATH_NAMES: &[(&str, &str)] = &[
    ("unused_exports", "unused-export"),
    ("unused_types", "unused-type"),
    ("deprecated_exports_in_use", "deprecated-export-in-use"),
    ("invalid_client_exports", "invalid-client-export"),
    ("unresolved_imports", "unresolved-import"),
    ("unprovided_injects", "unprovided-inject"),
    ("unrendered_components", "unrendered-component"),
    ("unused_server_actions", "unused-server-action"),
    ("unused_load_data_keys", "unused-load-data-key"),
    ("route_collisions", "route-collision"),
    (
        "dynamic_segment_name_conflicts",
        "dynamic-segment-name-conflict",
    ),
    ("boundary_call_violations", "boundary-call-violation"),
];

const PACKAGES: &[(&str, &str)] = &[
    ("unused_dependencies", "unused-dependency"),
    ("unused_dev_dependencies", "unused-dev-dependency"),
    ("unused_optional_dependencies", "unused-optional-dependency"),
    ("type_only_dependencies", "type-only-dependency"),
    ("test_only_dependencies", "test-only-dependency"),
    (
        "dev_dependencies_in_production",
        "dev-dependency-in-production",
    ),
];

const MEMBERS: &[(&str, &str)] = &[
    ("unused_enum_members", "unused-enum-member"),
    ("unused_class_members", "unused-class-member"),
    ("unused_namespace_members", "unused-namespace-member"),
    (
        "unused_protected_class_members",
        "unused-protected-class-member",
    ),
    ("unused_store_members", "unused-store-member"),
];

fn rule_token<'a>(rules: &[(&str, &'a str)], category: &str) -> Option<&'a str> {
    rules
        .iter()
        .find_map(|&(field, rule)| (field == category).then_some(rule))
}

/// The canonical key of a legacy dead-code baseline key, when the legacy form
/// holds every part of the canonical key and no line.
fn canonical_from_legacy(category: &str, key: &str) -> Option<String> {
    let paths = IdentityPaths::new(Path::new(""));
    let path = |value: &str| paths.key(Path::new(value));
    let set = |values: &[&str]| paths.set(values.iter().map(Path::new));
    let canonical = |rule: &str, parts: &[String]| {
        let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
        Some(dead_code_canonical_key(rule, &parts))
    };
    if let Some(rule) = rule_token(PATH_NAMES, category) {
        let (file, name) = key.split_once(':')?;
        return canonical(rule, &[path(file), name.to_owned()]);
    }
    if let Some(rule) = rule_token(PACKAGES, category) {
        let (manifest, package) = key.rsplit_once(':')?;
        if !manifest.ends_with("package.json") {
            return None;
        }
        return canonical(rule, &[path(manifest), package.to_owned()]);
    }
    if let Some(rule) = rule_token(MEMBERS, category) {
        let (file, member) = key.split_once(':')?;
        let (parent, name) = member.split_once('.')?;
        return canonical(rule, &[path(file), parent.to_owned(), name.to_owned()]);
    }
    match category {
        "unused_files" => canonical("unused-file", &[path(key)]),
        "boundary_coverage_violations" => canonical("boundary-coverage", &[path(key)]),
        "unlisted_dependencies" => canonical("unlisted-dependency", &[key.to_owned()]),
        "private_type_leaks" => {
            let (file, rest) = key.split_once(':')?;
            let (export, leaked) = rest.split_once("->")?;
            canonical(
                "private-type-leak",
                &[path(file), export.to_owned(), leaked.to_owned()],
            )
        }
        "duplicate_exports" => {
            let mut parts = key.split('|');
            let name = parts.next()?.to_owned();
            let files: Vec<&str> = parts.collect();
            if files.is_empty() {
                return None;
            }
            canonical("duplicate-export", &[name, set(&files)])
        }
        "circular_dependencies" => {
            let files: Vec<&str> = key.split("->").collect();
            canonical("circular-dependency", &[set(&files)])
        }
        "re_export_cycles" => {
            let (kind, rest) = key.split_once(':')?;
            let files: Vec<&str> = rest.split("<->").collect();
            canonical("re-export-cycle", &[kind.to_owned(), set(&files)])
        }
        "boundary_violations" => {
            let (from, to) = key.split_once("->")?;
            canonical("boundary-violation", &[path(from), path(to)])
        }
        "unused_dependency_overrides" => {
            let (source, raw_key) = key.split_once(':')?;
            canonical(
                "unused-dependency-override",
                &[source.to_owned(), raw_key.to_owned()],
            )
        }
        "misconfigured_dependency_overrides" => {
            let (source, raw_key) = key.split_once(':')?;
            canonical(
                "misconfigured-dependency-override",
                &[source.to_owned(), raw_key.to_owned()],
            )
        }
        // Keys with a line (stale suppressions, misplaced directives, catalog
        // references), keys without the path or component name of the
        // canonical key (catalog entries and groups, component contracts),
        // keys whose parts cannot be split safely (policy violations) and
        // keys whose canonical key has fewer parts (client and server barrels)
        // have no translation.
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upgrade_preserves_dc1_and_translates_path_keys_once() -> Result<(), String> {
        for canonical in [true, false] {
            let mut old = json!({"unused_files":[],"unused_exports":["src/a.ts:x"],"unused_types":[],"unused_dependencies":[],"unused_dev_dependencies":[]});
            if canonical {
                old["identity"] = json!("dc1");
                old["unused_exports"] = json!(["unused-export:src/a.ts:x"]);
            }
            let file: Value =
                serde_json::from_str(&convert(old, &fallow_config::FallowConfig::default())?)
                    .map_err(|error| error.to_string())?;
            assert_eq!(file["dead_code"]["identity"], "dc1");
            assert_eq!(
                file["dead_code"]["unused_exports"],
                json!(["unused-export:src/a.ts:x"])
            );
        }
        Ok(())
    }

    #[test]
    fn migrate_only_the_target_of_a_suppression_key() -> Result<(), String> {
        let old = json!({
            "identity":"dc1", "unused_files":[], "unused_exports":[], "unused_types":[],
            "unused_dependencies":[], "unused_dev_dependencies":[],
            "stale_suppressions":[
                "stale-suppression:C%3A/coverage-gaps:comment:coverage-gaps:file",
                "missing-suppression-reason:test.ts:comment:weakened-tests:line",
                "missing-suppression-reason:test.ts:comment:weakened-tests:line",
                "stale-suppression:a.ts:jsdoc_tag:*:weakened-tests",
                "stale-suppression:b.ts:comment:policy-violation%3Apack/coverage-gaps:line"
            ]
        });
        let expected = json!([
            "stale-suppression:C%3A/coverage-gaps:comment:coverage-gaps:file",
            "missing-suppression-reason:test.ts:comment:weakened-test:line",
            "missing-suppression-reason:test.ts:comment:weakened-test:line",
            "stale-suppression:a.ts:jsdoc_tag:*:weakened-tests",
            "stale-suppression:b.ts:comment:policy-violation%3Apack/coverage-gaps:line"
        ]);
        let converted = convert(old.clone(), &fallow_config::FallowConfig::default())?;
        for source in [
            converted,
            BaselineFile::migrate_keys(json!({"version":4,"dead_code":old}))?
                .ok_or("missing migration")?,
        ] {
            let file: Value = serde_json::from_str(&source).map_err(|e| e.to_string())?;
            assert_eq!(file["dead_code"]["stale_suppressions"], expected);
            assert!(BaselineFile::migrate_keys(file)?.is_none());
        }
        Ok(())
    }

    #[test]
    fn health_needs_identities_and_keeps_each_severity() -> Result<(), String> {
        let mut old = json!({"kind":"health","file_lines_categories":true,"finding_counts":{"a.ts":{"complexity_high":{"count":1}}}});
        assert!(convert(old.clone(), &fallow_config::FallowConfig::default()).is_err());
        let keys = json!({"a.ts\0parse":{"complexity_high":{"count":1}}});
        old["identity_finding_counts"] = keys.clone();
        let file: Value =
            serde_json::from_str(&convert(old, &fallow_config::FallowConfig::default())?)
                .map_err(|error| error.to_string())?;
        assert_eq!(file["health"]["identity_finding_counts"], keys);
        assert!(file["health"].get("finding_counts").is_none());
        Ok(())
    }

    #[test]
    fn from_file_errors_name_actual_relative_path() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let sub = root.join(".fallow-baselines");
        std::fs::create_dir_all(&sub).unwrap();
        let health = sub.join("health.json");
        std::fs::write(
            &health,
            r#"{"kind":"health","finding_counts":{"a.ts":{"complexity_high":{"count":1}}}}"#,
        )
        .unwrap();
        let err = from_file(root, &health).unwrap().unwrap_err();
        assert!(
            err.contains("fallow health --save-baseline .fallow-baselines/health.json"),
            "{err}"
        );
        assert!(!err.contains("<path>"), "{err}");

        let spaced_dir = root.join("my baselines");
        std::fs::create_dir_all(&spaced_dir).unwrap();
        let spaced = spaced_dir.join("health.json");
        std::fs::write(
            &spaced,
            r#"{"kind":"health","finding_counts":{"a.ts":{"complexity_high":{"count":1}}}}"#,
        )
        .unwrap();
        let spaced_err = from_file(root, &spaced).unwrap().unwrap_err();
        assert!(
            spaced_err.contains("fallow health --save-baseline 'my baselines/health.json'"),
            "{spaced_err}"
        );

        assert_eq!(
            shell_baseline_arg("-dash.json").as_deref(),
            Some("./-dash.json")
        );

        let dead = sub.join("dead-code.json");
        std::fs::write(
            &dead,
            r#"{"kind":"dead-code","stale_suppressions":["old"]}"#,
        )
        .unwrap();
        let dead_err = from_file(root, &dead).unwrap().unwrap_err();
        assert!(
            dead_err.contains("Remove or move .fallow-baselines/dead-code.json first"),
            "{dead_err}"
        );
        assert!(!dead_err.contains("<path>"), "{dead_err}");
    }
}
