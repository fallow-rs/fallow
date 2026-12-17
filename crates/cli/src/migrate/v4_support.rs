//! Branch-specific APIs used by the migration shared with the v3.59 bridge.

use std::path::{Path, PathBuf};

use super::v4::files::{Edit, Plan};
pub(super) use fallow_config::{
    ConfigFormat, FallowConfig, OutputFormat, jsonc, render_config_edits, toml_input, yaml,
};
use fallow_config::{DetectionMode, DuplicatesConfig, ResolvedNormalization};
use fallow_engine::baseline::{
    BaselineConfigKeys, BaselineKind, configured_baseline,
    upgrade::{duplication_mode, upgrade_baseline},
};
pub(super) use fallow_engine::{
    baseline::upgrade::CloneKeys, discover, project_config::find_config_file, source,
};
use similar::TextDiff;

const _: fn(&str) -> super::v4::invocations::Rewrite = super::v4::invocations::rewrite_command;

/// Render a unified diff with the supplied file labels and three lines of context.
pub fn unified_diff(before: &str, after: &str, old_label: &str, new_label: &str) -> String {
    TextDiff::from_lines(before, after)
        .unified_diff()
        .context_radius(3)
        .header(old_label, new_label)
        .to_string()
}

pub(super) use fallow_types::suppress::{
    closest_known_kind_name, parse_policy_rule_suppression_token,
};
use serde_json::{Map, Value, json};

#[cfg(test)]
pub(super) const HAS_V4_COMMAND_PATHS: bool = false;

/// The shared migration renames the embedded total before it validates the
/// count keys. The v3 external baseline writer still reads total_issues.
pub(super) struct RegressionBaseline(fallow_config::RegressionBaseline);

impl std::ops::Deref for RegressionBaseline {
    type Target = fallow_config::RegressionBaseline;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<'de> serde::Deserialize<'de> for RegressionBaseline {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut fields = Map::deserialize(deserializer)?;
        if let Some(total) = fields.remove("totalFindings") {
            fields.insert("totalIssues".into(), total);
        }
        serde_json::from_value(Value::Object(fields))
            .map(Self)
            .map_err(serde::de::Error::custom)
    }
}

impl serde::Serialize for RegressionBaseline {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut counts = serde_json::to_value(&self.0).map_err(serde::ser::Error::custom)?;
        if let Some(fields) = counts.as_object_mut()
            && let Some(total) = fields.remove("totalIssues")
        {
            fields.insert("totalFindings".into(), total);
        }
        counts.serialize(serializer)
    }
}

const RETIRED_RULE_KEYS: &[(&str, &str)] = &[
    ("complexity-cyclomatic", "high-cyclomatic-complexity"),
    ("complexity-cognitive", "high-cognitive-complexity"),
    ("complexity-crap", "high-crap-score"),
    ("complexity-file-lines", "long-file"),
    ("coverage-gap", "coverage-gaps"),
    ("security-sink", "security-sinks"),
    ("security-client-server-leak", "server-leaks"),
    ("weakened-tests", "weakened-test"),
    ("absent-component-props", "absent-component-prop"),
    ("added-dependencies", "added-dependency"),
    ("added-suppressions", "added-suppression"),
    ("boundary-violations", "boundary-violation"),
    ("circular-dependencies", "circular-dependency"),
    ("constant-parameters", "constant-parameter"),
    ("deprecated-exports-in-use", "deprecated-export-in-use"),
    (
        "dev-dependencies-in-production",
        "dev-dependency-in-production",
    ),
    ("diverged-clone-siblings", "diverged-clone-sibling"),
    ("duplicate-export-aliases", "duplicate-export-alias"),
    ("duplicate-exports", "duplicate-export"),
    ("duplicate-prop-shapes", "duplicate-prop-shape"),
    (
        "dynamic-segment-name-conflicts",
        "dynamic-segment-name-conflict",
    ),
    ("empty-catalog-groups", "empty-catalog-group"),
    ("feature-flags", "feature-flag"),
    ("introduced-clone-groups", "introduced-clone-group"),
    ("invalid-client-exports", "invalid-client-export"),
    ("low-signal-tests", "low-signal-test"),
    (
        "misconfigured-dependency-overrides",
        "misconfigured-dependency-override",
    ),
    ("misplaced-directives", "misplaced-directive"),
    ("mixed-client-server-barrels", "mixed-client-server-barrel"),
    ("namespace-escapes", "namespace-escape"),
    ("package-cycles", "package-cycle"),
    ("policy-violations", "policy-violation"),
    ("private-type-leaks", "private-type-leak"),
    ("re-export-cycles", "re-export-cycle"),
    ("reexport-cycle", "re-export-cycle"),
    ("reexport-cycles", "re-export-cycle"),
    ("require-suppression-reason", "missing-suppression-reason"),
    ("route-collisions", "route-collision"),
    ("stale-suppressions", "stale-suppression"),
    ("suppression-reason", "missing-suppression-reason"),
    ("test-only-branches", "test-only-branch"),
    ("test-only-dependencies", "test-only-dependency"),
    ("test-only-exports", "test-only-export"),
    ("thin-wrappers", "thin-wrapper"),
    ("type-only-dependencies", "type-only-dependency"),
    ("unlisted-binaries", "unlisted-binary"),
    ("unlisted-dependencies", "unlisted-dependency"),
    ("unproduced-catch-tags", "unproduced-catch-tag"),
    ("unprovided-injects", "unprovided-inject"),
    ("unrendered-components", "unrendered-component"),
    (
        "unresolved-catalog-references",
        "unresolved-catalog-reference",
    ),
    ("unresolved-imports", "unresolved-import"),
    ("unused-catalog-entries", "unused-catalog-entry"),
    ("unused-class-members", "unused-class-member"),
    ("unused-component-emits", "unused-component-emit"),
    ("unused-component-inputs", "unused-component-input"),
    ("unused-component-outputs", "unused-component-output"),
    ("unused-component-props", "unused-component-prop"),
    ("unused-dependencies", "unused-dependency"),
    ("unused-dependency-overrides", "unused-dependency-override"),
    ("unused-dev-dependencies", "unused-dev-dependency"),
    ("unused-effect-layers", "unused-effect-layer"),
    ("unused-enum-members", "unused-enum-member"),
    ("unused-exports", "unused-export"),
    ("unused-files", "unused-file"),
    ("unused-load-data-keys", "unused-load-data-key"),
    ("unused-namespace-members", "unused-namespace-member"),
    ("unused-optional-dependencies", "unused-optional-dependency"),
    (
        "unused-protected-class-members",
        "unused-protected-class-member",
    ),
    ("unused-server-actions", "unused-server-action"),
    ("unused-store-members", "unused-store-member"),
    ("unused-svelte-events", "unused-svelte-event"),
    ("unused-tagged-errors", "unused-tagged-error"),
    ("unused-types", "unused-type"),
];

/// Return the exact replacement for a retired severity key.
pub(super) fn replacement_rule_code(input: &str) -> Option<&'static str> {
    RETIRED_RULE_KEYS
        .iter()
        .find_map(|&(old, code)| (input == old).then_some(code))
}

#[cfg_attr(
    not(test),
    expect(
        clippy::expect_used,
        reason = "The embedded rule defaults are validated by the shared migration suite."
    )
)]
fn codes() -> &'static Map<String, Value> {
    static CODES: std::sync::OnceLock<Map<String, Value>> = std::sync::OnceLock::new();
    CODES.get_or_init(|| {
        serde_json::from_str(include_str!("v4/v4-defaults.json")).expect("v4 defaults")
    })
}
pub(super) fn closest_rule_name(key: &str) -> Option<&'static str> {
    fallow_config::levenshtein::closest_match(key, codes().keys().map(String::as_str))
}
pub(super) fn is_v4_rule_name(key: &str) -> bool {
    codes().contains_key(key) || is_v4_suppression_group(key)
}
pub(super) fn explicit_v4_rules(
    rules: &Map<String, Value>,
    effective: &Value,
) -> Result<Value, String> {
    let mut all = Map::new();
    for (key, value) in effective.as_object().into_iter().flatten().chain(rules) {
        let key = replacement_rule_code(key).unwrap_or(key);
        if is_v4_rule_name(key) {
            serde_json::from_value::<fallow_config::Severity>(value.clone())
                .map_err(|e| e.to_string())?;
            all.insert(key.to_owned(), value.clone());
        }
    }
    for (name, level) in all.clone() {
        for code in group_member_codes(&name) {
            all.entry(code).or_insert_with(|| level.clone());
        }
    }
    Ok(Value::Object(all))
}
pub(super) fn group_member_codes(target: &str) -> impl Iterator<Item = &'static str> {
    let members: &[&str] = match target {
        "complexity" => &[
            "high-cyclomatic-complexity",
            "high-cognitive-complexity",
            "high-crap-score",
            "long-file",
        ],
        "coverage-gaps" => &["untested-file", "untested-export"],
        "security-sinks" => fallow_types::security_rules::SECURITY_SINK_CODES,
        "server-leaks" => fallow_types::security_rules::SERVER_LEAK_CODES,
        "suppressions" => &[
            "stale-suppression",
            "missing-suppression-reason",
            "invalid-suppression-marker",
            "invalid-threshold-override",
        ],
        _ => crate::rule_selection::GROUPS
            .iter()
            .find(|(name, _)| *name == target)
            .map_or(&[][..], |(_, codes)| *codes),
    };
    members.iter().copied()
}
pub(super) fn is_v4_suppression_code(code: &str) -> bool {
    codes().contains_key(code)
}
pub(super) fn is_v4_suppression_group(code: &str) -> bool {
    group_member_codes(code).next().is_some()
}
#[cfg(test)]
pub(super) fn legacy_rule_name(flag: &str) -> Option<&'static str> {
    match flag {
        "--cycles" => Some("cycles"),
        "--boundaries" | "--boundary-violations" => Some("boundaries"),
        "--policy" => Some("policy-violation"),
        "--unused-deps" => Some("unused-deps"),
        "--stale-suppressions" => Some("suppressions"),
        _ => fallow_types::issue_meta::ISSUE_KIND_META
            .iter()
            .find(|row| row.filter_flag == Some(flag))
            .map(|row| row.code),
    }
}
#[cfg(test)]
pub(super) fn validate_selection(names: &[&str], architecture: bool) -> Result<(), String> {
    use crate::rule_selection::RuleCommand;
    let command = if architecture {
        RuleCommand::Architecture
    } else {
        RuleCommand::DeadCode
    };
    let valid = command.names();
    names
        .iter()
        .find(|name| !valid.contains(name))
        .map_or(Ok(()), |name| Err(name.to_string()))
}
pub(super) use fallow_config::unlisted_package_plugins;

pub(super) fn root_sensitive_paths(value: &Value) -> Vec<String> {
    FallowConfig::root_sensitive_paths(value)
}

pub(super) fn effective_migration_input(
    root: &Path,
    path: &Path,
    check_inherited: impl FnMut(&Value, &Value, &Path) -> Result<(), String>,
) -> Result<(Value, Vec<PathBuf>), String> {
    let needs_upgrade = |v: &Value| {
        fallow_config::V4_KEY_NAMES.iter().any(|name| {
            name.parent
                .iter()
                .try_fold(v, |obj, key| obj.get(*key))
                .is_some_and(|obj| obj.get(name.v3).is_some())
        }) || v.pointer("/workspaces/packages").is_some()
            || !v["security"]["categories"].is_null()
            || std::iter::once(v)
                .chain(v["overrides"].as_array().into_iter().flatten())
                .any(|item| {
                    item["rules"]
                        .as_object()
                        .is_some_and(|r| r.keys().any(|key| !is_v4_rule_name(key)))
                })
    };
    let (mut merged, packages) =
        FallowConfig::checked_migration_input(root, path, &needs_upgrade, check_inherited)
            .map_err(|e| e.to_string())?;
    for name in fallow_config::V4_KEY_NAMES {
        if let Some(obj) = name
            .parent
            .iter()
            .try_fold(&mut merged, |obj, key| obj.get_mut(*key))
            .and_then(Value::as_object_mut)
            && let Some(value) = obj.remove(name.v3)
        {
            obj.insert(name.v4.into(), value);
        }
    }
    Ok((merged, packages))
}

pub(super) fn load_upgraded_settings(mut merged: Value) -> Result<FallowConfig, String> {
    fallow_config::accept_v4_key_names(&mut merged, "migration")?;
    fallow_config::ignore_v4_settings(&mut merged, false);
    fallow_config::accept_v4_duplication_mode(&mut merged);
    fallow_config::canonicalize_rule_keys(&mut merged)?;
    serde_json::from_value(merged).map_err(|e| format!("Invalid Fallow config: {e}"))
}

pub(super) fn load_package_settings(
    mut merged: Value,
    base: &Path,
    root: &Path,
) -> Result<FallowConfig, String> {
    FallowConfig::project_migration_paths(&mut merged, base, root);
    load_upgraded_settings(merged)
}

pub(super) struct DuplicationSettings {
    pub mode: &'static str,
    pub pin: bool,
    pub identifiers: bool,
    pub consistent_identifiers: bool,
    pub resolved: ResolvedNormalization,
}

pub(super) fn duplication_settings(value: Option<&Value>) -> Result<DuplicationSettings, String> {
    let mut document = json!({"duplicates":value});
    fallow_config::accept_v4_duplication_mode(&mut document);
    let config: DuplicatesConfig = document
        .get("duplicates")
        .filter(|v| !v.is_null())
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    if config.ignored_clones.iter().any(|key| {
        key.strip_prefix("dup:").is_none_or(|id| {
            id.split(['-', ':'])
                .next()
                .is_none_or(|hash| hash.len() != 16)
        }) || key
            .split_once('-')
            .is_some_and(|(_, suffix)| !suffix.starts_with('r'))
    }) {
        return Err(
            "Recover the full clone fingerprint before upgrading duplication.ignoredClones".into(),
        );
    }
    Ok(DuplicationSettings {
        mode: match config.mode {
            DetectionMode::Semantic => "loose",
            DetectionMode::Weak => "weak",
            _ => "exact",
        },
        pin: !config.ignored_clones.is_empty() || config.threshold > 0.0,
        identifiers: config.normalization.ignore_identifiers.unwrap_or(false),
        consistent_identifiers: config.normalization.consistent_identifiers.unwrap_or(false),
        resolved: ResolvedNormalization::resolve(config.mode, &config.normalization),
    })
}

pub(super) fn recover_ignored(
    clones: &mut CloneKeys<'_>,
    settings: &mut FallowConfig,
    keys: &[String],
) -> Result<Vec<String>, String> {
    settings.duplicates.ignored_clones = keys.to_vec();
    let full = clones.ignored(settings)?;
    settings.duplicates.ignored_clones.clone_from(&full);
    Ok(full)
}

pub(super) fn add_baselines(
    plan: &mut Plan,
    config: &FallowConfig,
    clones: &mut CloneKeys<'_>,
) -> Result<Option<bool>, String> {
    let mut saved_symlinks = None;

    let keys = BaselineConfigKeys {
        baselines: &config.baselines,
        audit: Some(&config.audit),
    };
    for kind in [
        BaselineKind::DeadCode,
        BaselineKind::Health,
        BaselineKind::Dupes,
    ] {
        let Some(path) = configured_baseline(&plan.root, kind, keys) else {
            continue;
        };
        let mut edit = Edit::read(&plan.root, &path)?;
        let source: Value = serde_json::from_str(&edit.before).map_err(|e| e.to_string())?;
        if kind == BaselineKind::Dupes {
            let section = source
                .get("duplication")
                .unwrap_or_else(|| &source["dupes"]);
            saved_symlinks = section
                .pointer("/settings/thresholds/ignore_symlinks")
                .or_else(|| section.pointer("/settings/thresholds/ignoreSymlinks"))
                .and_then(Value::as_bool);
        }
        if let Some(content) = upgrade_baseline(
            &edit.before,
            kind,
            config,
            duplication_mode(config.duplicates.mode),
            clones,
        )? {
            // All readers of a shared container must propose the same edit.
            edit.after = if source.get("version").is_some() {
                content.trim_end().to_owned()
            } else if kind == BaselineKind::DeadCode {
                let mut document: Value =
                    serde_json::from_str(&content).map_err(|e| e.to_string())?;
                let section = &mut document["dead_code"];
                let data: fallow_engine::baseline::BaselineData =
                    serde_json::from_value(section.clone()).map_err(|e| e.to_string())?;
                let mut canonical = json!({"settings":section["settings"]});
                if let (Some(target), Value::Object(fields)) =
                    (canonical.as_object_mut(), json!(data))
                {
                    target.extend(fields);
                }
                *section = canonical;
                serde_json::to_string_pretty(&document).map_err(|e| e.to_string())?
            } else if kind == BaselineKind::Health {
                let mut document: Value =
                    serde_json::from_str(&content).map_err(|e| e.to_string())?;
                if let Some(fields) = document
                    .pointer_mut("/health/settings/thresholds")
                    .and_then(Value::as_object_mut)
                {
                    for key in ["ignore", "crap_coverage", "inline_threshold_overrides"] {
                        if let Some(value) = fields.shift_remove(key) {
                            fields.insert(key.into(), value);
                        }
                    }
                }
                serde_json::to_string_pretty(&document).map_err(|e| e.to_string())?
            } else {
                content.trim_end().to_owned()
            };
            plan.add(edit)?;
        }
    }
    Ok(saved_symlinks)
}
