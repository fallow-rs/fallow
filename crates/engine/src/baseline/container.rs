//! A save replaces one analysis and preserves the other analyses in the file.

use std::path::{Path, PathBuf};

use fallow_types::MIGRATE_V4_HINT as MIGRATE;
use fallow_types::semantic::{SemanticAnalysisIdentity, SemanticAnalysisMode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    BASELINE_KEY_SCHEME, BaselineData, BaselineKind, DuplicationBaselineData, HealthBaselineData,
};

const VERSION: u32 = 4;

/// The advice for a baseline that no migration can read. A save does not
/// replace such a file, so the user deletes it first.
const RESTORE: &str =
    "Restore the file, or delete it and save a new baseline with `--save-baseline <path>`.";

/// Effective options that determine which identities a run can compare.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BaselineSettings {
    mode: String,
    production: bool,
    type_aware: bool,
    thresholds: Value,
}

// Nested settings use the config spelling when serialized on their own.
fn baseline_keys(value: Value) -> Value {
    match value {
        Value::Array(values) => Value::Array(values.into_iter().map(baseline_keys).collect()),
        Value::Object(fields) => Value::Object(
            fields
                .into_iter()
                .map(|(key, value)| {
                    let mut name = String::new();
                    for c in key.chars() {
                        if c.is_ascii_uppercase() {
                            name.push('_');
                        }
                        name.push(c.to_ascii_lowercase());
                    }
                    (name, baseline_keys(value))
                })
                .collect(),
        ),
        other => other,
    }
}

impl BaselineSettings {
    /// Record the mode of the shared dead-code and architecture pass.
    #[must_use]
    pub fn dead_code(
        identity: &SemanticAnalysisIdentity,
        mode: fallow_output::BaselineMode,
    ) -> Self {
        Self {
            mode: "dead-code".into(),
            production: mode.production,
            type_aware: identity.mode == SemanticAnalysisMode::TypeAware,
            thresholds: json!({"include_entry_exports":mode.include_entry_exports}),
        }
    }

    /// Use the detector options after command line overrides.
    #[must_use]
    pub fn duplication(config: &fallow_config::DuplicationConfig, production: bool) -> Self {
        Self {
            mode: config.mode.to_string(),
            production,
            type_aware: false,
            thresholds: baseline_keys(json!({
                "min_tokens":config.min_tokens, "min_lines":config.min_lines,
                "min_occurrences":config.min_occurrences, "threshold":config.threshold,
                "tests":config.tests,
                "normalization":fallow_config::ResolvedNormalization::resolve(
                    config.mode, &config.normalization
                ),
                "ignore_imports":config.ignore_imports, "cross_language":config.cross_language,
                "skip_local":config.skip_local, "ignore_symlinks":config.ignore_symlinks,
                "ignore_defaults":config.ignore_defaults, "ignore":config.ignore,
                "ignored_clones":config.ignored_clones,
            })),
        }
    }

    /// Use the effective ceilings, including per-file overrides.
    #[must_use]
    pub fn health(
        config: &fallow_config::HealthConfig,
        thresholds: crate::health::HealthThresholdOverrides,
        production: bool,
        identity: &SemanticAnalysisIdentity,
    ) -> Self {
        let mut overrides = config.threshold_overrides.clone();
        for entry in &mut overrides {
            entry.reason = None;
        }
        Self {
            mode: "identity".into(),
            production,
            type_aware: identity.mode == SemanticAnalysisMode::TypeAware,
            thresholds: baseline_keys(json!({
                "max_cyclomatic":thresholds.max_cyclomatic.unwrap_or(config.max_cyclomatic),
                "max_cognitive":thresholds.max_cognitive.unwrap_or(config.max_cognitive),
                "max_crap":thresholds.max_crap.unwrap_or(config.max_crap),
                "max_file_lines":thresholds.max_file_lines.unwrap_or(config.max_file_lines),
                "max_unit_size":config.max_unit_size, "cyclomatic_policy":config.cyclomatic_policy,
                "threshold_overrides":overrides, "ignore":config.ignore,
                "crap_coverage":config.crap_coverage,
                "inline_threshold_overrides": config.inline_threshold_overrides,
            })),
        }
    }

    /// Settings of a run that applies a baseline with each `crap_coverage`.
    pub(crate) fn with_any_crap_coverage(mut self) -> Self {
        if let Some(thresholds) = self.thresholds.as_object_mut() {
            thresholds.remove("crap_coverage");
        }
        self
    }

    /// These settings, with the saved `crap_coverage` when the run accepts each
    /// value.
    fn aligned_with(&self, saved_thresholds: &Value) -> Self {
        let mut run = self.clone();
        if let (Some(thresholds), Some(coverage)) = (
            run.thresholds.as_object_mut(),
            saved_thresholds.get("crap_coverage"),
        ) {
            thresholds
                .entry("crap_coverage")
                .or_insert_with(|| coverage.clone());
        }
        run
    }

    pub(crate) fn check(&self, run: &Self) -> Result<(), String> {
        let saved_thresholds = self.detection_thresholds_with_defaults();
        let run = &run.aligned_with(&saved_thresholds);
        let mut fields = Vec::new();
        if self.mode != run.mode {
            fields.push("mode");
        }
        if self.production != run.production {
            fields.push("production");
        }
        // Type-aware analysis changes no complexity finding, so a health baseline
        // applies with and without it.
        if self.type_aware != run.type_aware && self.mode != "identity" {
            fields.push("type_aware");
        }
        if saved_thresholds != run.detection_thresholds() {
            fields.push("thresholds");
        }
        if fields.is_empty() {
            return Ok(());
        }
        let command = match self.mode.as_str() {
            "dead-code" => "dead-code",
            "identity" => "health",
            _ => "duplication",
        };
        let migration = if fields.contains(&"production") || !self.migration_can_align() {
            String::new()
        } else {
            format!(
                " If Fallow 3 migrated this project, migrate it again before you save. {MIGRATE}"
            )
        };
        Err(format!(
            "incompatible baseline settings ({}). Use the saved options, or save the baseline again from the project root with the options of this run: `fallow {command} --save-baseline <path>`.{migration}",
            fields.join(", ")
        ))
    }

    /// The settings that change the findings. `threshold` is the gate limit of
    /// the duplication percentage. A baseline contains it, but it selects no
    /// clones, so a run with another limit can use the same baseline.
    fn detection_thresholds(&self) -> Value {
        let mut thresholds = self.thresholds.clone();
        if let Some(fields) = thresholds.as_object_mut() {
            fields.remove("threshold");
        }
        thresholds
    }

    /// Saved detection thresholds with any key omitted by an older 4.x release
    /// filled from the default value for this analysis mode.
    fn detection_thresholds_with_defaults(&self) -> Value {
        let mut thresholds = self.detection_thresholds();
        let defaults = Self::default_thresholds_for_mode(&self.mode);
        fill_missing_defaults(&mut thresholds, &defaults);
        if let Some(fields) = thresholds.as_object_mut() {
            fields.remove("threshold");
        }
        thresholds
    }

    fn default_thresholds_for_mode(mode: &str) -> Value {
        let identity = SemanticAnalysisIdentity::syntactic();
        match mode {
            "dead-code" => {
                Self::dead_code(&identity, fallow_output::BaselineMode::default()).thresholds
            }
            "identity" => {
                Self::health(
                    &fallow_config::HealthConfig::default(),
                    crate::health::HealthThresholdOverrides::default(),
                    false,
                    &identity,
                )
                .thresholds
            }
            other => {
                let mut config = fallow_config::DuplicationConfig::default();
                if let Ok(parsed) = other.parse() {
                    config.mode = parsed;
                }
                Self::duplication(&config, false).thresholds
            }
        }
    }

    /// True for settings that `migrate v4` can align with the config: the old
    /// spelling of the keys, or the file set that a migration of a v3
    /// duplication baseline records.
    fn migration_can_align(&self) -> bool {
        self.thresholds != baseline_keys(self.thresholds.clone())
            || (self.thresholds["ignore_symlinks"] == false
                && self.thresholds["tests"]["ignore"] == false)
    }

    pub(crate) fn production(&self) -> bool {
        self.production
    }
}

fn fill_missing_defaults(target: &mut Value, defaults: &Value) {
    let (Some(target), Some(defaults)) = (target.as_object_mut(), defaults.as_object()) else {
        return;
    };
    for (key, default_value) in defaults {
        match target.get_mut(key) {
            Some(existing) => fill_missing_defaults(existing, default_value),
            None => {
                target.insert(key.clone(), default_value.clone());
            }
        }
    }
}

/// The versioned baseline. Architecture uses the same dc1 rule keys as dead code.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BaselineFile {
    version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    /// Dead-code and architecture identities.
    pub dead_code: Option<BaselineData>,
    #[serde(skip_serializing_if = "Option::is_none")]
    /// Clone fingerprints and instance counts.
    pub duplication: Option<DuplicationBaselineData>,
    #[serde(skip_serializing_if = "Option::is_none")]
    /// Function identities and severity counts.
    pub health: Option<HealthBaselineData>,
}

impl Default for BaselineFile {
    fn default() -> Self {
        Self {
            version: VERSION,
            dead_code: None,
            duplication: None,
            health: None,
        }
    }
}

impl BaselineFile {
    /// Upgrade the target of a dc1 suppression key in a dead-code section.
    /// Match from the end so a colon in a path cannot change the target.
    pub fn migrate_suppression_targets(section: &mut Value) -> bool {
        let Some(keys) = section
            .get_mut("stale_suppressions")
            .and_then(Value::as_array_mut)
        else {
            return false;
        };
        let mut changed = false;
        for entry in keys {
            let Some(key) = entry.as_str() else { continue };
            if !key.starts_with("stale-suppression:")
                && !key.starts_with("missing-suppression-reason:")
            {
                continue;
            }
            let Some((origin, tail)) = key.rsplit_once(":comment:") else {
                continue;
            };
            let Some((target, scope @ ("file" | "line"))) = tail.split_once(':') else {
                continue;
            };
            let code = match target {
                "coverage-gap" => "coverage-gaps",
                "security-sink" => "security-sinks",
                "security-client-server-leak" => "server-leaks",
                "weakened-tests" => "weakened-test",
                _ => continue,
            };
            *entry = Value::String(format!("{origin}:comment:{code}:{scope}"));
            changed = true;
        }
        changed
    }

    /// Upgrade section names, settings and suppression targets in a v4 container.
    pub fn migrate_keys(mut source: Value) -> Result<Option<String>, String> {
        let root = source.as_object_mut().ok_or("Expected a baseline object")?;
        let mut changed = false;
        for (old, new) in [("deadCode", "dead_code"), ("dupes", "duplication")] {
            if let Some(section) = root.remove(old) {
                if root.insert(new.into(), section).is_some() {
                    return Err(format!("Conflicting {old} and {new} sections"));
                }
                changed = true;
            }
        }
        if let Some(section) = root.get_mut("dead_code") {
            changed |= Self::migrate_suppression_targets(section);
        }
        for name in ["dead_code", "duplication", "health"] {
            if let Some(settings) = root
                .get_mut(name)
                .and_then(|section| section.get_mut("settings"))
            {
                let normalized = baseline_keys(settings.clone());
                if *settings != normalized {
                    *settings = normalized;
                    changed = true;
                }
            }
        }
        // Early v4 containers omitted the identity for syntactic analysis.
        // A type-aware identity needs the original analysis metadata.
        if let Some(section) = root.get_mut("dead_code")
            && section.get("analysis_identity").is_none()
            && section.pointer("/settings/type_aware") == Some(&Value::Bool(false))
        {
            section["analysis_identity"] = json!(SemanticAnalysisIdentity::syntactic());
            changed = true;
        }
        if changed {
            serde_json::to_string_pretty(&source)
                .map(Some)
                .map_err(|error| error.to_string())
        } else {
            Ok(None)
        }
    }

    /// Validate every section before a comparison or a rewrite.
    pub fn parse(content: &str) -> Result<Self, String> {
        let file: Self = serde_json::from_str(content).map_err(|error| {
            // A cut-off file can fail on a field name before its end, so the
            // class of `error` does not show that the text is incomplete.
            if let Err(syntax) = serde_json::from_str::<serde::de::IgnoredAny>(content) {
                return format!(
                    "the baseline is not valid JSON ({}). {RESTORE}",
                    crate::saved_file::json_error_position(&syntax)
                );
            }
            if error.to_string().starts_with("unknown field `dupes`") {
                return format!("The baseline section `dupes` is now `duplication`. {MIGRATE}");
            }
            format!(
                "invalid v4 baseline at {}. {MIGRATE}",
                crate::saved_file::json_error_position(&error)
            )
        })?;
        if file.version != VERSION
            || (file.dead_code.is_none() && file.health.is_none() && file.duplication.is_none())
        {
            return Err(format!(
                "expected a version {VERSION} baseline with at least one analysis. {MIGRATE}"
            ));
        }
        if let Some(data) = &file.dead_code {
            if data.identity != BASELINE_KEY_SCHEME {
                return Err(format!(
                    "unknown baseline identity. Expected {BASELINE_KEY_SCHEME}. {MIGRATE}"
                ));
            }
            data.settings.check(&BaselineSettings::dead_code(
                data.analysis_identity(),
                fallow_output::BaselineMode::from_saved_names(&data.scope_reasons),
            ))?;
        }
        if let Some(data) = &file.health {
            if data.settings.mode != "identity"
                || data
                    .identity_finding_counts
                    .keys()
                    .any(|key| !key.contains('\0'))
            {
                return Err(format!(
                    "health baseline requires function identities. {MIGRATE}"
                ));
            }
            for (key, anchor) in &data.anchors {
                if !data.identity_finding_counts.contains_key(key) {
                    return Err(format!(
                        "health anchor {key:?} has no matching function identity"
                    ));
                }
                if anchor.crap.is_some() != anchor.coverage.is_some()
                    || anchor
                        .coverage
                        .is_some_and(|pct| !(0.0..=100.0).contains(&pct))
                {
                    return Err(format!(
                        "health anchor {key:?} needs both a measured CRAP score and coverage from 0 to 100, or neither"
                    ));
                }
            }
        }
        if let Some(data) = &file.duplication {
            if data.has_unparsed_collision_keys() {
                return Err(format!("unsupported shared clone keys. {MIGRATE}"));
            }
            if data
                .normalized_clone_fingerprints
                .iter()
                .any(|key| !fallow_config::is_valid_ignored_clone_key(key))
            {
                return Err("clone keys need 16 hex digits and an instance count. For shortened keys, run `npx fallow@3 migrate v4 --write` on the original revision. To create a new baseline, run `fallow duplication --save-baseline <path>`.".into());
            }
        }
        Ok(file)
    }

    /// Read the destination before a save. Missing files and output streams start empty.
    /// A legacy v3 health or duplication baseline of the matching kind starts empty so
    /// `--save-baseline` can replace an un-upgradable file after migration.
    pub fn for_update(root: &Path, path: &Path, kind: BaselineKind) -> Result<Self, String> {
        // A pipe or device has no saved sections. A read can block the writer.
        if crate::write_guard::is_null_device(path) || crate::write_guard::is_stream_target(path) {
            return Ok(Self::default());
        }
        match std::fs::symlink_metadata(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(format!("cannot read baseline {}: {error}", path.display())),
            Ok(_) => {
                let content = crate::saved_file::read_saved_file(root, path)
                    .map_err(|error| format!("cannot read baseline {}: {error}", path.display()))?;
                Self::parse(&content).or_else(|error| {
                    if serde_json::from_str::<Value>(&content)
                        .is_ok_and(|value| Self::is_legacy_single_analysis_baseline(&value, kind))
                    {
                        Ok(Self::default())
                    } else {
                        Err(Self::with_migration_path(&error, path, root, None))
                    }
                })
            }
        }
    }

    pub(crate) fn missing(kind: BaselineKind) -> String {
        format!(
            "no {} section in the baseline. Save it with `fallow {} --save-baseline <path>`.",
            kind.as_str(),
            kind.as_str()
        )
    }

    pub(crate) fn section(&self, kind: BaselineKind) -> Result<Value, String> {
        let value = match kind {
            BaselineKind::DeadCode => serde_json::to_value(&self.dead_code),
            BaselineKind::Duplication => serde_json::to_value(&self.duplication),
            BaselineKind::Health => serde_json::to_value(&self.health),
        }
        .map_err(|error| error.to_string())?;
        if value.is_null() {
            return Err(Self::missing(kind));
        }
        Ok(value)
    }

    /// Name the baseline file in the advice of a load error.
    ///
    /// `fallow migrate v4` reads the baselines that the config names. Only a
    /// command can name this file, so the advice passes its path. `config` is
    /// the config that the command names. The converted file must record the
    /// settings of this config.
    #[must_use]
    pub fn with_migration_path(
        error: &str,
        path: &Path,
        root: &Path,
        config: Option<&Path>,
    ) -> String {
        let mut error = error.to_owned();
        if error.contains(MIGRATE)
            && let Some(advice) = migration_advice(path, root, config)
        {
            error = error.replace(MIGRATE, &advice);
        }
        if error.contains("<path>")
            && let Ok(real_root) = dunce::canonicalize(root)
            && let Some(file) = root_relative_arg(path, &real_root)
        {
            let option = selected_config(config, root)
                .and_then(|config| root_relative_arg(&config, &real_root))
                .map_or_else(String::new, |config| format!("--config {config} "));
            error = error
                .replace(
                    "--save-baseline <path>",
                    &format!("{option}--save-baseline {file}"),
                )
                .replace("<path>", &file);
        }
        error
    }

    /// The analysis of a v3 single-analysis baseline, or `None` when `value`
    /// is not one. Early v3 files have no `kind`, so their fields decide.
    #[must_use]
    pub fn legacy_kind(value: &Value) -> Option<BaselineKind> {
        if value.get("version").is_some() {
            return None;
        }
        let is_dead_code = match value.get("kind").and_then(Value::as_str) {
            Some(kind) => kind == "dead-code",
            None => ["unused_files", "unused_exports"]
                .iter()
                .all(|field| value.get(*field).is_some_and(Value::is_array)),
        };
        if is_dead_code {
            return Some(BaselineKind::DeadCode);
        }
        [BaselineKind::Health, BaselineKind::Duplication]
            .into_iter()
            .find(|kind| Self::is_legacy_single_analysis_baseline(value, *kind))
    }

    /// True when `value` matches the strict v3 single-analysis baseline schema for `kind`.
    /// Legacy v3 files contain only one analysis, so replacing them on save cannot drop
    /// another analysis section. Unrelated JSON and cross-kind or mixed payloads return `false`.
    #[must_use]
    pub fn is_legacy_single_analysis_baseline(value: &Value, kind: BaselineKind) -> bool {
        if !value.is_object() || value.get("version").is_some() {
            return false;
        }
        match kind {
            BaselineKind::Duplication => {
                let Ok(parsed) = LegacyDuplicationBaseline::deserialize(value) else {
                    return false;
                };
                if parsed
                    .kind
                    .as_deref()
                    .is_some_and(|k| !matches!(k, "dupes" | "duplication"))
                {
                    return false;
                }
                parsed.kind.is_some()
                    || parsed.clone_groups.is_some()
                    || parsed.clone_fingerprints.is_some()
                    || parsed.normalized_clone_fingerprints.is_some()
            }
            BaselineKind::Health => {
                let Ok(parsed) = LegacyHealthBaseline::deserialize(value) else {
                    return false;
                };
                if parsed.kind.as_deref().is_some_and(|k| k != "health") {
                    return false;
                }
                parsed.kind.is_some()
                    || parsed.findings.is_some()
                    || parsed.finding_counts.is_some()
                    || parsed.identity_finding_counts.is_some()
                    || parsed.runtime_coverage_findings.is_some()
                    || parsed.runtime_coverage_source_hashes.is_some()
                    || parsed.target_keys.is_some()
                    || parsed.file_lines_categories.is_some()
            }
            BaselineKind::DeadCode => false,
        }
    }
}

/// The config when a command does not find it without `--config`.
fn selected_config(config: Option<&Path>, root: &Path) -> Option<PathBuf> {
    let canonical = |path: &Path| dunce::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let config = canonical(config?);
    let default = crate::project_config::find_config_file(root).map(|path| canonical(&path));
    (default.as_ref() != Some(&config)).then_some(config)
}

/// The steps that convert the baseline at `path`. `None` when a shell cannot
/// quote one of the paths.
fn migration_advice(path: &Path, root: &Path, config: Option<&Path>) -> Option<String> {
    let canonical = |path: &Path| dunce::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let real_root = canonical(root);
    // `audit --staged` analyzes a temporary copy of the project.
    let staged = fallow_io::audit_snapshot::snapshot_root(root).is_some();
    let mut command = "fallow migrate v4".to_owned();
    let mut option = |name: &str, value: &str| {
        command.push_str(name);
        command.push_str(value);
    };
    let cwd = std::env::current_dir().map_or_else(|_| real_root.clone(), |cwd| canonical(&cwd));
    if cwd != real_root && !staged {
        option(" --root ", &root_relative_arg(&real_root, &cwd)?);
    }
    // The migration reads a config in the project or in a parent directory of
    // the project.
    let readable = config.map(canonical).filter(|config| {
        config.starts_with(&real_root)
            || config
                .parent()
                .is_some_and(|dir| real_root.starts_with(dir))
    });
    if let Some(config) = selected_config(readable.as_deref(), root) {
        option(" --config ", &root_relative_arg(&config, &real_root)?);
    }
    // The migration refuses a path with a `..` step.
    let file = canonical(path);
    let inside = file.starts_with(&real_root);
    let named = if inside {
        file.as_path()
    } else {
        Path::new(path.file_name()?)
    };
    option(" --baseline ", &root_relative_arg(named, &real_root)?);
    Some(if !inside {
        format!(
            "The migration reads only files in the project root. Move the file to the project root and run `{command} --write`. Then move the file back."
        )
    } else if staged {
        format!(
            "From the project root, run `{command}` to preview, then `{command} --write`. Then stage the file."
        )
    } else {
        format!("Run `{command}` to preview, then `{command} --write`.")
    })
}

/// The path of a file as a shell argument from the project root. An outside
/// path stays as it is. `None` when a shell cannot quote the path.
pub fn root_relative_arg(path: &Path, root: &Path) -> Option<String> {
    let canonical = dunce::canonicalize(path).ok();
    let shown = path
        .strip_prefix(root)
        .ok()
        .or_else(|| canonical.as_deref()?.strip_prefix(root).ok())
        .unwrap_or(path)
        .to_string_lossy();
    crate::shell_quote::shell_path_arg(&shown)
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyDuplicationBaseline {
    kind: Option<String>,
    #[expect(dead_code, reason = "Validates the field type in legacy v3 baselines")]
    scope_reasons: Option<Vec<String>>,
    clone_groups: Option<Vec<String>>,
    clone_fingerprints: Option<Vec<String>>,
    normalized_clone_fingerprints: Option<Vec<String>>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyHealthCount {
    #[expect(
        dead_code,
        reason = "Validates the count field type in legacy v3 baselines"
    )]
    count: usize,
}

type LegacyHealthCountMap =
    std::collections::BTreeMap<String, std::collections::BTreeMap<String, LegacyHealthCount>>;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyHealthBaseline {
    kind: Option<String>,
    #[expect(dead_code, reason = "Validates the field type in legacy v3 baselines")]
    scope_reasons: Option<Vec<String>>,
    findings: Option<Vec<String>>,
    finding_counts: Option<LegacyHealthCountMap>,
    identity_finding_counts: Option<LegacyHealthCountMap>,
    // The name in the baselines of early v2 releases.
    #[serde(alias = "production_coverage_findings")]
    runtime_coverage_findings: Option<Vec<String>>,
    runtime_coverage_source_hashes: Option<Vec<String>>,
    target_keys: Option<Vec<String>>,
    file_lines_categories: Option<bool>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_file_with_valid_json_gets_the_migration_advice() {
        for text in [
            "",
            "{",
            r#"{"kind":"fallow-baseline","sche"#,
            r#"{"dupes":{}"#,
        ] {
            let error = BaselineFile::parse(text).err().unwrap();
            assert!(error.contains("not valid JSON"), "{text}: {error}");
            assert!(error.contains("Restore the file"), "{text}: {error}");
            assert!(!error.contains("migrate"), "{text}: {error}");
        }
        for text in ["{}", r#"{"dupes":{}}"#, r#"{"unused_files":["a.ts"]}"#] {
            let error = BaselineFile::parse(text).err().unwrap();
            assert!(error.contains(MIGRATE), "{text}: {error}");
        }
    }

    #[test]
    fn for_update_allows_overwriting_matching_legacy_health_and_duplication_baselines() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let health = root.join("health.json");
        std::fs::write(
            &health,
            r#"{"finding_counts":{"a.ts":{"complexity_high":{"count":1}}},"target_keys":[]}"#,
        )
        .unwrap();
        assert!(BaselineFile::for_update(root, &health, BaselineKind::Health).is_ok());
        assert!(BaselineFile::for_update(root, &health, BaselineKind::Duplication).is_err());

        let dupes = root.join("dupes.json");
        std::fs::write(&dupes, r#"{"clone_groups":["a.ts:1-9|b.ts:1-9"]}"#).unwrap();
        assert!(BaselineFile::for_update(root, &dupes, BaselineKind::Duplication).is_ok());
        assert!(BaselineFile::for_update(root, &dupes, BaselineKind::Health).is_err());

        let dead = root.join("dead.json");
        std::fs::write(&dead, r#"{"unused_files":["a.ts"]}"#).unwrap();
        assert!(BaselineFile::for_update(root, &dead, BaselineKind::DeadCode).is_err());

        for (name, payload) in [
            ("package.json", r#"{"name":"app","findings":[]}"#),
            ("report.json", r#"{"kind":"report","clone_groups":false}"#),
            (
                "mixed.json",
                r#"{"kind":"health","finding_counts":{},"clone_groups":["stale"]}"#,
            ),
            ("empty.json", r"{}"),
            (
                "bad-count.json",
                r#"{"finding_counts":{"a.ts":{"k":{"count":1,"extra":true}}}}"#,
            ),
        ] {
            let file = root.join(name);
            std::fs::write(&file, payload).unwrap();
            assert!(
                BaselineFile::for_update(root, &file, BaselineKind::Health).is_err(),
                "{name} must not pass Health for_update"
            );
            assert!(
                BaselineFile::for_update(root, &file, BaselineKind::Duplication).is_err(),
                "{name} must not pass Duplication for_update"
            );
            assert_eq!(std::fs::read_to_string(&file).unwrap(), payload);
        }
    }

    #[test]
    fn missing_threshold_key_uses_default_and_rejects_non_default_run() {
        let identity = SemanticAnalysisIdentity::syntactic();
        let default_health = BaselineSettings::health(
            &fallow_config::HealthConfig::default(),
            crate::health::HealthThresholdOverrides::default(),
            false,
            &identity,
        );
        let mut saved_health = default_health.clone();
        saved_health
            .thresholds
            .as_object_mut()
            .unwrap()
            .remove("max_file_lines");
        assert!(
            saved_health.check(&default_health).is_ok(),
            "missing max_file_lines must match default run"
        );

        let custom_health = BaselineSettings::health(
            &fallow_config::HealthConfig::default(),
            crate::health::HealthThresholdOverrides {
                max_file_lines: Some(300),
                ..Default::default()
            },
            false,
            &identity,
        );
        let err = saved_health.check(&custom_health).unwrap_err();
        assert!(err.contains("thresholds"), "unexpected error: {err}");

        let default_dupes =
            BaselineSettings::duplication(&fallow_config::DuplicationConfig::default(), false);
        let mut saved_dupes = default_dupes.clone();
        saved_dupes
            .thresholds
            .as_object_mut()
            .unwrap()
            .remove("min_lines");
        assert!(
            saved_dupes.check(&default_dupes).is_ok(),
            "missing min_lines must match default run"
        );

        let custom_dupes = BaselineSettings::duplication(
            &fallow_config::DuplicationConfig {
                min_lines: 12,
                ..Default::default()
            },
            false,
        );
        let err = saved_dupes.check(&custom_dupes).unwrap_err();
        assert!(err.contains("thresholds"), "unexpected error: {err}");
    }
}
