//! Branch-specific APIs used by the migration shared with the v3.59 bridge.

use std::path::{Path, PathBuf};

use super::v4::bridge_baseline::{self, Adoption};
use super::v4::files::{Edit, Plan};
pub(super) use fallow_config::{
    CONFIG_FILE_NAMES, ConfigFormat, DuplicationConfig, FallowConfig, OutputFormat,
    PlannedAnalysis, RegressionBaseline, RunCommand, RunRequest,
    closest_known_rule_name as closest_rule_name, discover_workspaces_with_patterns,
    is_code_config_path, jsonc, render_config_edits, replacement_rule_code, toml_input, yaml,
};
use fallow_config::{ConfigOverride, DetectionMode, ProductionAnalysis, ResolvedNormalization};
use fallow_engine::baseline::BaselineFile;
pub(super) use fallow_engine::{
    baseline::{
        BaselineConfigKeys, BaselineKind, BaselineSettings, CloneKeys, clone_keys_need_files,
        configured_baseline, matching_clone_keys, v3_names_that_changed,
    },
    discover,
    project_config::{find_config_file, try_find_config_file},
    source,
};
pub(super) use fallow_output::{MigrateV4Change as Change, text_diff::unified_diff};
use fallow_types::MIGRATE_V4_HINT;
use fallow_types::rules::{Rule, RuleSurface, rule_group};
pub(super) use fallow_types::suppress::{
    closest_known_kind_name, parse_policy_rule_suppression_token,
};
use rustc_hash::FxHashMap;
use serde::Deserialize;
use serde_json::{Map, Value, json};

pub(super) use crate::agent_install::is_managed_file as is_managed_agent_file;
pub(super) use crate::ci_template::input_rules as ci_input_rules;
#[cfg(test)]
pub(super) use crate::cli_startup::parse_host_args;
pub(super) use crate::removed_options;
pub(super) use crate::report::sink::stdoutln;

#[cfg(test)]
pub(super) const HAS_V4_COMMAND_PATHS: bool = true;

// Check the v3.59 parser contract without running the bridge on v4.
type BridgeLookup = for<'a> fn(&[&'a str]) -> Option<(usize, Vec<&'a str>)>;
const _: BridgeLookup = super::v4::paths::reverse;

/// The `migrate-v4` report before the CLI adds its common report header.
pub(super) fn report_json(
    dry_run: bool,
    changes: Vec<Change>,
    notes: Vec<String>,
) -> Result<Value, serde_json::Error> {
    let output = fallow_output::MigrateV4Output {
        dry_run,
        changes,
        notes,
    };
    fallow_output::render_model(output, "migrate-v4")
}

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
    ConfigOverride::deserialize(&json!({"files":["**"],"rules":all}))
        .map(|item| json!(item.rules))
        .map_err(|e| e.to_string())
}

pub(super) fn group_member_codes(target: &str) -> impl Iterator<Item = &'static str> {
    rule_group(target)
        .unwrap_or_default()
        .iter()
        .map(|rule| rule.descriptor().code)
}

/// The arrays of the v3 dead-code report, each with the v4 code of its rule.
pub(super) fn result_rules() -> impl Iterator<Item = (&'static str, &'static str)> {
    fallow_types::finding_meta::result_finding_metas().map(|meta| (meta.result_key, meta.code))
}

pub(super) fn is_architecture_rule(code: &str) -> bool {
    has_surface(code, RuleSurface::Architecture)
}

pub(super) fn is_security_rule(code: &str) -> bool {
    has_surface(code, RuleSurface::Security)
}

fn has_surface(code: &str, surface: RuleSurface) -> bool {
    Rule::from_code(code).is_some_and(|rule| rule.descriptor().surface() == Some(surface))
}

pub(super) fn security_rule_code(finding: &Value) -> Option<&'static str> {
    fallow_output::wire::security_rule(finding).map(|rule| rule.descriptor().code)
}

pub(super) fn is_test_file(root: &Path, relative: &str) -> bool {
    fallow_engine::test_paths::is_test_code_path_str(root, relative)
}

/// Require the original read names before the verifier attributes a missing leak to the default filter.
pub(super) fn omitted_by_default(code: &str, row: &Value) -> bool {
    if row["source_backed"] == true || fallow_security::DEFAULT_SECURITY_CATEGORIES.contains(&code)
    {
        return false;
    }
    if code != "client-server-leak" {
        return true;
    }
    let Some(source) = row["trace"].as_array().and_then(|trace| trace.last()) else {
        return false;
    };
    source["secret_reads"].as_array().is_some_and(|reads| {
        !reads.is_empty()
            && reads.iter().all(|read| {
                read["name"]
                    .as_str()
                    .is_some_and(|name| !fallow_security::is_sensitive_name(name))
            })
    })
}

pub(super) fn is_v4_suppression_code(code: &str) -> bool {
    Rule::from_code(code).is_some()
}

pub(super) fn is_v4_suppression_group(code: &str) -> bool {
    fallow_types::suppress::RuleGroup::parse(code).is_some()
}

pub(super) use fallow_types::rules::legacy_rule_name;

#[cfg(test)]
pub(super) fn validate_selection(names: &[&str], architecture: bool) -> Result<(), String> {
    use fallow_types::rules::resolve_rule_names;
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

pub(super) fn effective_migration_input_with_overrides(
    root: &Path,
    path: &Path,
    overrides: &FxHashMap<PathBuf, Value>,
    check_inherited: impl FnMut(&Value, &Value, &Path) -> Result<(), String>,
) -> Result<(Value, Vec<PathBuf>), String> {
    FallowConfig::migration_input_with_overrides(root, path, overrides, check_inherited)
        .map_err(|e| e.to_string())
}

pub(super) fn migration_extends_order(
    root: &Path,
    path: &Path,
) -> Result<(Vec<PathBuf>, FxHashMap<PathBuf, Value>), String> {
    FallowConfig::migration_extends_order(root, path).map_err(|e| e.to_string())
}

pub(super) fn config_needs_v4_upgrade(value: &Value) -> bool {
    FallowConfig::value_needs_v4_upgrade(value)
}

pub(super) fn config_has_known_v3_signal(value: &Value) -> bool {
    FallowConfig::value_has_known_v3_signal(value)
}

pub(super) fn shell_path_arg(display_path: &str) -> Option<String> {
    let guarded = if display_path.starts_with('-') {
        format!("./{display_path}")
    } else {
        display_path.to_owned()
    };
    fallow_types::display_text::shell_word(&guarded).map(std::borrow::Cow::into_owned)
}

pub(super) fn load_upgraded_settings(merged: &Value) -> Result<FallowConfig, String> {
    Deserialize::deserialize(merged).map_err(|e| format!("Invalid Fallow config: {e}"))
}

pub(super) fn load_package_settings(
    mut merged: Value,
    base: &Path,
    root: &Path,
) -> Result<FallowConfig, String> {
    let paths = FallowConfig::project_migration_paths(&mut merged, base, root);
    let mut settings = load_upgraded_settings(&merged)?;
    settings.paths = paths;
    Ok(settings)
}

pub(super) struct DuplicationSettings {
    pub mode: &'static str,
    pub consistent_identifiers: bool,
    pub resolved: ResolvedNormalization,
}

pub(super) fn duplication_settings(
    value: Option<&Value>,
    v3_defaults: bool,
) -> Result<DuplicationSettings, String> {
    let mut owned = value.cloned();
    let v3_mode = owned
        .as_mut()
        .and_then(Value::as_object_mut)
        .and_then(|section| {
            let mode = section.get("mode")?.as_str()?.to_ascii_lowercase();
            let (replacement, raw_kind) = match mode.as_str() {
                "strict" | "mild" => ("exact", "exact"),
                "weak" => ("exact", "weak"),
                "semantic" => ("loose", "semantic"),
                _ => return None,
            };
            section.insert("mode".into(), replacement.into());
            Some(raw_kind)
        });
    let config: DuplicationConfig = owned
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    let is_weak = v3_mode == Some("weak");
    let mut overrides = config.normalization;
    if is_weak && overrides.ignore_string_values.is_none() {
        overrides.ignore_string_values = Some(true);
    }
    // In v3.59.1, consistentIdentifiers defaulted to false for all modes.
    if v3_defaults && overrides.consistent_identifiers.is_none() {
        overrides.consistent_identifiers = Some(false);
    }
    Ok(DuplicationSettings {
        mode: if is_weak {
            "weak"
        } else if config.mode == DetectionMode::Loose {
            "loose"
        } else {
            "exact"
        },
        consistent_identifiers: overrides.consistent_identifiers.unwrap_or(false),
        resolved: ResolvedNormalization::resolve(config.mode, &overrides),
    })
}

/// The v3 `ignoredClones` keys after the upgrade of one config.
#[derive(Default)]
pub(super) struct RecoveredClones {
    /// The keys that the upgraded config keeps, in their original order.
    pub kept: Vec<String>,
    /// Each short key with its full v4 key.
    pub renamed: FxHashMap<String, String>,
    /// The keys that name no single clone group.
    pub omitted: Vec<String>,
}

impl RecoveredClones {
    /// Add the keys that a search with other settings found. `keys` gives the
    /// original order.
    pub fn add_found(&mut self, keys: &[String], found: Self) {
        self.renamed.extend(found.renamed);
        self.omitted = found.omitted;
        self.kept = keys
            .iter()
            .filter(|key| !self.omitted.contains(key))
            .map(|key| self.renamed.get(key).unwrap_or(key).clone())
            .collect();
    }

    /// The notes for the config at `display_path`.
    pub fn notes(&self, display_path: &str) -> Vec<String> {
        let mut notes = Vec::new();
        if !self.renamed.is_empty() {
            notes.push("Check the recovered clone keys against the original revision.".into());
        }
        if !self.omitted.is_empty() {
            let noun = if self.omitted.len() == 1 {
                "key"
            } else {
                "keys"
            };
            notes.push(format!(
                "{display_path}: omits {} {noun} from duplication.ignoredClones ({}). No single clone group in the current sources has such a key. After the migration, run `fallow duplication --format json --quiet` and review the reported clones. To hide a clone, add `<fingerprint>:<instance count>` to duplication.ignoredClones.",
                self.omitted.len(),
                self.omitted.join(", ")
            ));
        }
        notes
    }
}

pub(super) fn recover_ignored(
    clones: &mut CloneKeys<'_>,
    settings: &mut FallowConfig,
    keys: &[String],
) -> Result<RecoveredClones, String> {
    let mut recovered = RecoveredClones::default();
    for (old, full) in clones.ignored(keys, settings)? {
        let Some(full) = full else {
            recovered.omitted.push(old);
            continue;
        };
        if full != old {
            recovered.renamed.insert(old, full.clone());
        }
        recovered.kept.push(full);
    }
    settings
        .duplication
        .ignored_clones
        .clone_from(&recovered.kept);
    Ok(recovered)
}

/// The file set that a v4 duplication baseline records.
#[derive(Default)]
pub(super) struct SavedDuplication {
    pub ignore_symlinks: Option<bool>,
    pub ignore: Option<Vec<String>>,
    pub tests_ignore: Option<bool>,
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
        let display_path = path
            .strip_prefix(&plan.root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        plan.config_baselines
            .push((kind, PathBuf::from(display_path.as_str())));
        add_baseline(plan, config, clones, kind, &path, &mut saved)
            .map_err(|error| baseline_error(kind, &display_path, &error))?;
    }
    Ok(saved)
}

/// Convert the baseline at `path`, which only a command names.
pub(super) fn add_named_baseline(
    plan: &mut Plan,
    config: &FallowConfig,
    clones: &mut CloneKeys<'_>,
    path: &Path,
) -> Result<(), String> {
    let edit = Edit::read(&plan.root, path)?;
    if plan.has(&edit.path) || plan.is_noted_baseline(&edit.path) {
        return Ok(());
    }
    let display_path = edit.path.to_string_lossy().replace('\\', "/");
    let kind = serde_json::from_str::<Value>(edit.before())
        .ok()
        .and_then(|source| baseline_kind(&source))
        .ok_or_else(|| format!("--baseline {display_path}: Expected a Fallow baseline"))?;
    add_baseline(
        plan,
        config,
        clones,
        kind,
        path,
        &mut SavedDuplication::default(),
    )
    .map_err(|error| baseline_error(kind, &display_path, &error))
}

/// The analysis of a saved v3 or v4 baseline.
fn baseline_kind(source: &Value) -> Option<BaselineKind> {
    BaselineFile::legacy_kind(source).or_else(|| {
        source.get("version")?;
        [
            ("dead_code", BaselineKind::DeadCode),
            ("deadCode", BaselineKind::DeadCode),
            ("health", BaselineKind::Health),
            ("duplication", BaselineKind::Duplication),
            ("dupes", BaselineKind::Duplication),
        ]
        .into_iter()
        .find_map(|(section, kind)| {
            source
                .get(section)
                .filter(|data| !data.is_null())
                .map(|_| kind)
        })
    })
}

/// True for a baseline in the v3 format.
pub(super) fn is_v3_baseline(source: &str) -> bool {
    serde_json::from_str(source)
        .is_ok_and(|value: Value| BaselineFile::legacy_kind(&value).is_some())
}

/// A v3 baseline that only a command names.
pub(super) enum CommandBaseline {
    /// `fallow migrate v4 --baseline` converts the file.
    Convertible,
    /// No command converts the file. The text tells how to save it again.
    SaveAgain(String),
}

/// Classify `source`. `None` for a file that is not a v3 baseline.
pub(super) fn command_baseline(source: &str, display_path: &str) -> Option<CommandBaseline> {
    let source: Value = serde_json::from_str(source).ok()?;
    BaselineFile::legacy_kind(&source)?;
    let config = FallowConfig::default();
    let step = super::baseline::convert_for_migration(source, &config, Some(display_path))
        .err()
        .and_then(|error| unconvertible(&error))
        .map(|(kind, what)| command_save_step(kind, display_path, &what));
    Some(step.map_or(CommandBaseline::Convertible, CommandBaseline::SaveAgain))
}

/// The analysis and the description of a v3 baseline that no command
/// converts.
fn unconvertible(error: &super::baseline::ConvertError) -> Option<(BaselineKind, String)> {
    use super::baseline::ConvertError;
    match error {
        ConvertError::HealthMissingIdentities => Some((
            BaselineKind::Health,
            "without function identities".to_owned(),
        )),
        ConvertError::HealthAmbiguousCategories => Some((
            BaselineKind::Health,
            "with ambiguous health categories".to_owned(),
        )),
        ConvertError::DeadCodeMissingSource(categories) => {
            let counts: Vec<String> = categories
                .iter()
                .map(|(category, count)| format!("{count} in {category}"))
                .collect();
            Some((
                BaselineKind::DeadCode,
                format!(
                    "with entries that do not contain all data of a v4 key, for example the source file ({})",
                    counts.join(", ")
                ),
            ))
        }
        ConvertError::Message(_) => None,
    }
}

/// The step for a baseline that a command names. The entries and the settings
/// of a baseline depend on the directory and the options of its command, so
/// the step refers to that command and prints no complete command.
fn command_save_step(kind: BaselineKind, display_path: &str, what: &str) -> String {
    let command = match kind {
        BaselineKind::DeadCode => "fallow dead-code",
        BaselineKind::Health => "fallow health",
        BaselineKind::Duplication => "fallow duplication",
    };
    let remove = if matches!(kind, BaselineKind::DeadCode) {
        " Move the file out of the project first."
    } else {
        ""
    };
    format!(
        "{display_path} is a v3 {} baseline {what}. The migration cannot convert it. Save it again after upgrading.{remove} Run `{command}` in the same directory as the command on that line, with `--save-baseline` and the same baseline path. Also use the same options for the config, the production mode and the files. The new baseline accepts all current findings, so review them first.",
        kind.as_str()
    )
}

fn add_baseline(
    plan: &mut Plan,
    config: &FallowConfig,
    clones: &mut CloneKeys<'_>,
    kind: BaselineKind,
    path: &Path,
    saved: &mut SavedDuplication,
) -> Result<(), String> {
    let mut edit = Edit::read(&plan.root, path)?;
    let source: Value = serde_json::from_str(edit.before())
        .map_err(|error| format!("The file is not valid JSON ({error}). {MIGRATE_V4_HINT}"))?;
    let upgrade = if source.get("version").is_some() {
        let mut source = source;
        // Several analyses can use one file, so each of them makes the same edit.
        let adoption = bridge_baseline::adopt_settings(
            &plan.root,
            &mut source,
            config,
            &plan.baseline_owners,
            plan.v3_test_patterns,
        )?;
        let display_path = edit.path.to_string_lossy().replace('\\', "/");
        match adoption {
            Adoption::LosesClones => plan.require(save_duplication_note(plan, &display_path)),
            Adoption::Uncertain => plan.require(align_duplication_note(plan, &display_path)),
            Adoption::NotNeeded | Adoption::Recorded => {}
        }
        if adoption != Adoption::LosesClones {
            record_v4_duplication_scope(kind, &source, saved);
        }
        let text = (adoption == Adoption::Recorded)
            .then(|| serde_json::to_string_pretty(&source))
            .transpose()
            .map_err(|e| e.to_string())?;
        BaselineFile::migrate_keys(source)?.or(text)
    } else {
        let Some(converted) =
            upgrade_legacy_baseline(plan, config, clones, kind, &edit.path, source)?
        else {
            return Ok(());
        };
        Some(converted)
    };
    let text = upgrade.as_deref().unwrap_or_else(|| edit.before());
    let file = BaselineFile::parse(text)?;
    let present = match kind {
        BaselineKind::DeadCode => file.dead_code.is_some(),
        BaselineKind::Health => file.health.is_some(),
        BaselineKind::Duplication => file.duplication.is_some(),
    };
    if !present {
        return Err(format!("Expected a {} baseline", kind.as_str()));
    }
    if matches!(kind, BaselineKind::Health) {
        let display_path = edit.path.to_string_lossy().replace('\\', "/");
        let from_v3 = is_v3_baseline(edit.before());
        let note = renamed_functions_note(&plan.root, &display_path, text, from_v3);
        // The config and `--baseline` can name the same file.
        if let Some(note) = note.filter(|note| !plan.notes.contains(note)) {
            plan.notes.push(note);
        }
    }
    if let Some(content) = upgrade {
        edit.after = content;
        plan.add(edit)?;
    }
    Ok(())
}

/// Name the config key and the file of a baseline error. The user is already
/// in the migration, so the advice is to restore or save the file.
fn baseline_error(kind: BaselineKind, display_path: &str, error: &str) -> String {
    let key = match kind {
        BaselineKind::DeadCode => "baselines.deadCode",
        BaselineKind::Health => "baselines.health",
        BaselineKind::Duplication => "baselines.duplication",
    };
    let mut message = replace_path_placeholder(error.to_owned(), display_path);
    if message.contains(MIGRATE_V4_HINT) {
        let command = baseline_save_command(kind);
        let advice = match super::baseline::shell_baseline_arg(display_path) {
            Some(arg) => {
                format!("Restore the file, or delete it and save it again with `{command} {arg}`.")
            }
            None => "Restore the file, or delete it and save it again.".to_owned(),
        };
        message = message.replace(MIGRATE_V4_HINT, &advice);
    }
    if message.contains(display_path) {
        format!("{key}: {message}")
    } else {
        format!("{key} ({display_path}): {message}")
    }
}

fn record_v4_duplication_scope(kind: BaselineKind, source: &Value, saved: &mut SavedDuplication) {
    if !matches!(kind, BaselineKind::Duplication) {
        return;
    }
    let thresholds = &bridge_baseline::duplication_section(source)["settings"]["thresholds"];
    saved.ignore_symlinks = thresholds
        .get("ignore_symlinks")
        .or_else(|| thresholds.get("ignoreSymlinks"))
        .and_then(Value::as_bool);
    saved.ignore = Deserialize::deserialize(&thresholds["ignore"]).ok();
    saved.tests_ignore = thresholds.pointer("/tests/ignore").and_then(Value::as_bool);
}

/// The file set of a duplication baseline that already has the v4 format. The
/// run for `root` reports a file that this function cannot read.
pub(super) fn recorded_duplication_scope(
    root: &Path,
    config: &FallowConfig,
    owners: &[bridge_baseline::OwnerSettings],
    live: super::v4::config::V3TestPatterns,
) -> Result<SavedDuplication, String> {
    let mut saved = SavedDuplication::default();
    if let Some(mut source) = bridge_baseline::read_v4_duplication(root, config) {
        let adoption = bridge_baseline::adopt_settings(root, &mut source, config, owners, live)?;
        if adoption != Adoption::LosesClones {
            record_v4_duplication_scope(BaselineKind::Duplication, &source, &mut saved);
        }
    }
    Ok(saved)
}

/// Return one flag per glob in `patterns` that matches at least one project
/// file under `root`, using the same matcher and walk as
/// `duplication-ignore-unmatched`.
pub(super) fn matching_glob_flags(root: &Path, patterns: &[&str]) -> Vec<bool> {
    let resolved = FallowConfig::default().resolve(
        root.to_path_buf(),
        OutputFormat::Json,
        1,
        true,
        true,
        None,
    );
    let owned: Vec<String> = patterns
        .iter()
        .map(|pattern| (*pattern).to_owned())
        .collect();
    resolved
        .path_glob_effect(&[owned.as_slice()], std::iter::empty())
        .into_iter()
        .next()
        .unwrap_or_else(|| vec![false; patterns.len()])
}

/// The step for a baseline whose settings the migration cannot change.
pub(super) fn save_duplication_note(plan: &Plan, display_path: &str) -> String {
    let config = &plan.config_option;
    let save = match super::baseline::shell_baseline_arg(display_path) {
        Some(arg) => format!("run `fallow duplication {config}--save-baseline {arg}`"),
        None => "save a new duplication baseline".to_owned(),
    };
    format!(
        "{display_path} has other duplication settings than the config. {KEEP_OPTIONS} If not, review the findings of `fallow duplication {config}--no-baseline`. Then, from the project root, {save}. The new baseline accepts all current findings."
    )
}

const KEEP_OPTIONS: &str = "If your command passes the saved settings as options, keep the file.";

/// The step for a baseline with the settings of a parent config.
pub(super) fn align_duplication_note(plan: &Plan, display_path: &str) -> String {
    let config = &plan.config_option;
    let align = match super::baseline::shell_baseline_arg(display_path) {
        Some(arg) => format!("run `fallow migrate v4 {config}--write --baseline {arg}`"),
        None => "save a new duplication baseline".to_owned(),
    };
    format!(
        "{display_path} has the duplication settings of an extended config, and the project config changes them. {KEEP_OPTIONS} If not, {align}."
    )
}

pub(super) fn same_settings_note(display_path: &str) -> String {
    format!(
        "{display_path} already has the duplication settings of the config. If a command reports incompatible settings, its options differ from the saved options."
    )
}

fn upgrade_legacy_baseline(
    plan: &mut Plan,
    config: &FallowConfig,
    clones: &mut CloneKeys<'_>,
    kind: BaselineKind,
    relative_path: &Path,
    mut source: Value,
) -> Result<Option<String>, String> {
    let display_path = relative_path.to_string_lossy().replace('\\', "/");
    check_legacy_production_scope(&source, config, kind, &display_path)?;
    let mut dropped_clones = Vec::new();
    if matches!(kind, BaselineKind::Duplication)
        && BaselineFile::is_legacy_single_analysis_baseline(&source, BaselineKind::Duplication)
    {
        let clone_upgrade = clones.baseline(&source, config)?;
        dropped_clones = clone_upgrade.dropped;
        if let Some(fields) = source.as_object_mut() {
            fields.remove("clone_groups");
            fields.remove("clone_fingerprints");
            fields.insert(
                "normalized_clone_fingerprints".into(),
                json!(clone_upgrade.upgraded),
            );
        }
    }
    match super::baseline::convert_for_migration(source, config, Some(&display_path)) {
        Ok(converted) => {
            if !dropped_clones.is_empty() {
                plan.notes
                    .push(dropped_clones_note(&display_path, &dropped_clones));
            }
            Ok(Some(converted))
        }
        Err(error) => {
            let step = match unconvertible(&error) {
                Some((BaselineKind::Health, what)) if matches!(kind, BaselineKind::Health) => {
                    unupgradable_health_note(&display_path, &what)
                }
                Some((BaselineKind::DeadCode, what)) if matches!(kind, BaselineKind::DeadCode) => {
                    unupgradable_dead_code_note(&display_path, &what)
                }
                _ => return Err(error.into_message(Some(&display_path))),
            };
            plan.note_baseline(relative_path.to_path_buf());
            plan.required.push(step);
            Ok(None)
        }
    }
}

fn check_legacy_production_scope(
    source: &Value,
    config: &FallowConfig,
    kind: BaselineKind,
    display_path: &str,
) -> Result<(), String> {
    if !super::baseline::is_legacy_baseline_payload(source) {
        return Ok(());
    }
    let saved_mode = super::baseline::saved_baseline_mode(source)?;
    let analysis = match kind {
        BaselineKind::DeadCode => ProductionAnalysis::DeadCode,
        BaselineKind::Health => ProductionAnalysis::Health,
        BaselineKind::Duplication => ProductionAnalysis::Duplication,
    };
    if !config.production.for_analysis(analysis) || saved_mode.production {
        return Ok(());
    }
    let save_command = baseline_save_command(kind);
    let guidance = match super::baseline::shell_baseline_arg(display_path) {
        Some(arg) => format!(
            "Align the config production setting with the saved baseline, or move or remove {display_path}, run `fallow migrate v4 --write`, and then run `{save_command} {arg}`."
        ),
        None => format!(
            "Align the config production setting with the saved baseline, or move or remove {display_path}, run `fallow migrate v4 --write`, and then save a fresh {} baseline from the project root.",
            kind.as_str()
        ),
    };
    Err(format!(
        "{display_path}: saved non-production {} baseline does not match configured production mode. {guidance}",
        kind.as_str()
    ))
}

const fn baseline_save_command(kind: BaselineKind) -> &'static str {
    match kind {
        BaselineKind::DeadCode => "fallow dead-code --save-baseline",
        BaselineKind::Health => "fallow health --save-baseline",
        BaselineKind::Duplication => "fallow duplication --save-baseline",
    }
}

/// The step for a health baseline with function names that version 4 gives to
/// another function. These entries can match no finding.
///
/// A file in the version 4 format can come from the migration of 3.59 or from
/// a save with version 4. Only the first has old names, so `from_v3` is false
/// and the note reads only the placeholder names.
fn renamed_functions_note(
    root: &Path,
    display_path: &str,
    baseline: &str,
    from_v3: bool,
) -> Option<String> {
    let file: Value = serde_json::from_str(baseline).ok()?;
    let mut saved: std::collections::BTreeMap<&str, Vec<&str>> = std::collections::BTreeMap::new();
    for key in file["health"]["identity_finding_counts"]
        .as_object()?
        .keys()
    {
        if let Some((path, name)) = key.split_once('\0')
            && (from_v3 || fallow_types::extract::is_anonymous_function_name(name))
        {
            saved.entry(path).or_default().push(name);
        }
    }
    let files: Vec<&str> = saved
        .into_iter()
        .filter(|(path, names)| {
            let changed =
                fallow_io::read_guard::read_to_string_inside(root, &root.join(path), 1024 * 1024)
                    .map_or_default(|source| v3_names_that_changed(Path::new(path), &source));
            names.iter().any(|name| changed.contains(*name))
        })
        .map(|(path, _)| path)
        .collect();
    let first = files.first()?;
    let count = match files.len() {
        1 => "1 file".to_owned(),
        count => format!("{count} files"),
    };
    let save = match super::baseline::shell_baseline_arg(display_path) {
        Some(arg) => format!("run `fallow health --save-baseline {arg}`"),
        None => "save a new health baseline".to_owned(),
    };
    Some(format!(
        "{display_path} can have old function names in {count} with class decorators or accessors (for example {first}). Version 3 lost the name of a method or class field when its decorator had a function or an object. Version 4 keeps that name, so `fallow health` can report such a function as a new finding. Review these findings. Then, from the project root, {save} after upgrading."
    ))
}

fn unupgradable_health_note(display_path: &str, reason: &str) -> String {
    match super::baseline::shell_baseline_arg(display_path) {
        Some(arg) => format!(
            "{display_path} is a v3 health baseline {reason}. The migration left it unchanged. From the project root, run `fallow health --save-baseline {arg}` after upgrading, or pass `--no-baseline` until you save it."
        ),
        None => format!(
            "{display_path} is a v3 health baseline {reason}. The migration left it unchanged. After upgrading, save a new health baseline from the project root, or pass `--no-baseline` until you save it."
        ),
    }
}

fn unupgradable_dead_code_note(display_path: &str, what: &str) -> String {
    let save = match super::baseline::shell_baseline_arg(display_path) {
        Some(arg) => format!("run `fallow dead-code --save-baseline {arg}`"),
        None => "save a new dead-code baseline".to_owned(),
    };
    format!(
        "{display_path} is a v3 dead-code baseline {what}. The migration left the complete file unchanged. Move the file out of the project. Then, from the project root, {save} after upgrading. The new baseline accepts all current findings, so review them first."
    )
}

fn replace_path_placeholder(error: String, display_path: &str) -> String {
    if !error.contains("<path>") {
        return error;
    }
    match super::baseline::shell_baseline_arg(display_path) {
        Some(arg) => error.replace("<path>", &arg),
        None => error.replace(
            " To create a new baseline, run `fallow duplication --save-baseline <path>`.",
            "",
        ),
    }
}

fn dropped_clones_note(display_path: &str, dropped: &[String]) -> String {
    const SAMPLE_LIMIT: usize = 5;
    let sample = if dropped.len() <= SAMPLE_LIMIT {
        dropped.join(", ")
    } else {
        format!(
            "{}, and {} more",
            dropped[..SAMPLE_LIMIT].join(", "),
            dropped.len() - SAMPLE_LIMIT
        )
    };
    let noun = if dropped.len() == 1 {
        "clone key"
    } else {
        "clone keys"
    };
    match super::baseline::shell_baseline_arg(display_path) {
        Some(arg) => format!(
            "{display_path}: omits {} {noun} without a unique match during v4 upgrade ({sample}). Review the file, or from the project root run `fallow duplication --save-baseline {arg}` to refresh it.",
            dropped.len()
        ),
        None => format!(
            "{display_path}: omits {} {noun} without a unique match during v4 upgrade ({sample}). Review the file or refresh the duplication baseline from the project root.",
            dropped.len()
        ),
    }
}
