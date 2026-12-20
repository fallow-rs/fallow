//! Branch-specific APIs used by the migration shared with the v3.59 bridge.

use std::path::{Path, PathBuf};

use super::v4::files::{Edit, Plan};
pub(super) use fallow_config::{
    ConfigFormat, FallowConfig, OutputFormat, PlannedAnalysis, RegressionBaseline, RunCommand,
    RunRequest, closest_known_rule_name as closest_rule_name, jsonc, render_config_edits,
    replacement_rule_code, toml_input, yaml,
};
use fallow_config::{ConfigOverride, DetectionMode, DuplicationConfig, ResolvedNormalization};
use fallow_engine::baseline::{
    BaselineConfigKeys, BaselineFile, BaselineKind, configured_baseline,
};
pub(super) use fallow_engine::{
    baseline::CloneKeys, discover, project_config::find_config_file, source,
};
pub(super) use fallow_output::text_diff::unified_diff;
use fallow_types::rules::{Rule, rule_group};
pub(super) use fallow_types::suppress::{
    closest_known_kind_name, parse_policy_rule_suppression_token,
};
use serde_json::{Map, Value, json};

#[cfg(test)]
pub(super) const HAS_V4_COMMAND_PATHS: bool = true;

// Check the v3.59 parser contract without running the bridge on v4.
type BridgeLookup = for<'a> fn(&[&'a str]) -> Option<(usize, Vec<&'a str>)>;
const _: BridgeLookup = super::v4::paths::reverse;

pub(super) fn is_v4_rule_name(key: &str) -> bool {
    fallow_config::KNOWN_RULE_NAMES.contains(&key)
}

pub(super) fn explicit_v4_rules(
    rules: &Map<String, Value>,
    effective: &Value,
) -> Result<Value, String> {
    // Merged input can still contain the original spelling of a corrected local key.
    let mut all = effective.as_object().cloned().unwrap_or_default();
    all.retain(|key, _| is_v4_rule_name(key));
    all.extend(rules.clone());
    serde_json::from_value::<ConfigOverride>(json!({"files":["**"],"rules":all}))
        .map(|item| json!(item.rules))
        .map_err(|e| e.to_string())
}

pub(super) fn group_member_codes(target: &str) -> impl Iterator<Item = &'static str> {
    rule_group(target)
        .unwrap_or_default()
        .iter()
        .map(|rule| rule.descriptor().code)
}

pub(super) fn is_v4_suppression_code(code: &str) -> bool {
    Rule::from_code(code).is_some()
}

pub(super) fn is_v4_suppression_group(code: &str) -> bool {
    fallow_types::suppress::RuleGroup::parse(code).is_some()
}

#[cfg(test)]
pub(super) use fallow_types::rules::legacy_rule_name;

#[cfg(test)]
pub(super) fn validate_selection(names: &[&str], architecture: bool) -> Result<(), String> {
    use fallow_types::rules::{RuleSurface, resolve_rule_names};
    let surface = if architecture {
        RuleSurface::Architecture
    } else {
        RuleSurface::DeadCode
    };
    resolve_rule_names(names.iter().copied(), surface).map(|_| ())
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
    FallowConfig::migration_input(root, path, check_inherited).map_err(|e| e.to_string())
}

pub(super) fn load_upgraded_settings(merged: Value) -> Result<FallowConfig, String> {
    serde_json::from_value(merged).map_err(|e| format!("Invalid Fallow config: {e}"))
}

pub(super) fn load_package_settings(
    mut merged: Value,
    base: &Path,
    root: &Path,
) -> Result<FallowConfig, String> {
    let paths = FallowConfig::project_migration_paths(&mut merged, base, root);
    let mut settings = load_upgraded_settings(merged)?;
    settings.paths = paths;
    Ok(settings)
}

pub(super) struct DuplicationSettings {
    pub mode: &'static str,
    pub consistent_identifiers: bool,
    pub resolved: ResolvedNormalization,
}

pub(super) fn duplication_settings(value: Option<&Value>) -> Result<DuplicationSettings, String> {
    let config: DuplicationConfig = value
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    Ok(DuplicationSettings {
        mode: match config.mode {
            DetectionMode::Loose => "loose",
            DetectionMode::Weak => "weak",
            _ => "exact",
        },
        consistent_identifiers: config.normalization.consistent_identifiers.unwrap_or(false),
        resolved: ResolvedNormalization::resolve(config.mode, &config.normalization),
    })
}

pub(super) fn recover_ignored(
    clones: &mut CloneKeys<'_>,
    settings: &mut FallowConfig,
    keys: &[String],
) -> Result<Vec<String>, String> {
    let full = clones.ignored(keys, settings)?;
    settings.duplication.ignored_clones.clone_from(&full);
    Ok(full)
}

/// The file set that a v4 duplication baseline records.
#[derive(Default)]
pub(super) struct SavedDuplication {
    pub ignore_symlinks: Option<bool>,
    pub ignore: Option<Vec<String>>,
}

pub(super) fn add_baselines(
    plan: &mut Plan,
    config: &FallowConfig,
    clones: &mut CloneKeys<'_>,
) -> Result<SavedDuplication, String> {
    let mut saved = SavedDuplication::default();
    let keys = BaselineConfigKeys {
        baselines: &config.baselines,
    };
    for kind in [
        BaselineKind::DeadCode,
        BaselineKind::Health,
        BaselineKind::Duplication,
    ] {
        let Some(path) = configured_baseline(&plan.root, kind, keys) else {
            continue;
        };
        let mut edit = Edit::read(&plan.root, &path)?;
        let mut source: Value = serde_json::from_str(&edit.before).map_err(|e| e.to_string())?;
        let upgrade = if source.get("version").is_some() {
            if matches!(kind, BaselineKind::Duplication) {
                let section = source
                    .get("duplication")
                    .unwrap_or_else(|| &source["dupes"]);
                let thresholds = &section["settings"]["thresholds"];
                saved.ignore_symlinks = thresholds
                    .get("ignore_symlinks")
                    .or_else(|| thresholds.get("ignoreSymlinks"))
                    .and_then(Value::as_bool);
                saved.ignore = serde_json::from_value(thresholds["ignore"].clone()).ok();
            }
            BaselineFile::migrate_keys(source)?
        } else {
            if matches!(kind, BaselineKind::Duplication) && source.is_object() {
                let keys = clones.baseline(&source, config)?;
                if !keys.is_empty() {
                    source["normalized_clone_fingerprints"] = json!(keys);
                }
            }
            Some(super::baseline::convert(source, config)?)
        };
        let file = BaselineFile::parse(upgrade.as_deref().unwrap_or(&edit.before))?;
        let present = match kind {
            BaselineKind::DeadCode => file.dead_code.is_some(),
            BaselineKind::Health => file.health.is_some(),
            BaselineKind::Duplication => file.duplication.is_some(),
        };
        if !present {
            return Err(format!(
                "Expected a {} baseline in {}",
                kind.as_str(),
                path.display()
            ));
        }
        if let Some(content) = upgrade {
            edit.after = content;
            plan.add(edit)?;
        }
    }
    Ok(saved)
}
