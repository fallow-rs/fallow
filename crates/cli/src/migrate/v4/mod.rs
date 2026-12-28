mod action_outputs;
mod analysis_selection;
mod baseline_files;
mod baseline_options;
pub(super) mod bridge_baseline;
pub(super) mod config;
mod config_hints;
mod config_names;
mod config_paths;
mod extends_upgrade;
pub(super) mod files;
mod gate_configs;
mod gates;
mod gitlab_includes;
mod health_gates;
mod invocation_files;
pub mod invocations;
#[cfg(test)]
mod parity_cases;
#[cfg(test)]
mod parity_tests;
#[cfg(test)]
mod path_tests;
pub mod paths;
mod promoted;
mod rule_codes;
mod security;
mod suppression_tokens;
mod suppressions;
pub mod unread;
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "no command option runs the comparison yet")
)]
mod verify;
mod verify_changes;
mod verify_report;
#[cfg(test)]
mod verify_tests;
mod yaml_commands;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use super::v4_support as support;
use serde_json::{Value, json};
use support::{ConfigFormat, FallowConfig, OutputFormat, render_config_edits};

use crate::DispatchContext;
use files::{Edit, Plan};

#[derive(Clone, Copy, clap::Subcommand)]
pub enum Upgrade {
    /// Preview the v4 upgrade of project files and baselines.
    ///
    /// Check the diff before you use --write. Use --regression-baseline
    /// to select a count baseline outside the default location. Use
    /// --baseline to also convert a saved baseline that the config does
    /// not name. Repeat the command for each such file.
    /// Use --config to select a config in the project.
    V4 {
        /// Apply the changes in the preview.
        #[arg(long, conflicts_with = "dry_run")]
        write: bool,

        /// Show changes without writing files (default).
        #[arg(long)]
        dry_run: bool,

        /// Keep v3 rule severities, security detection scope, duplication file set and audit warning behavior.
        #[arg(long)]
        preserve_v3_defaults: bool,
    },
}

pub fn run(dispatch: &DispatchContext<'_>, command: Upgrade) -> ExitCode {
    let Upgrade::V4 {
        write,
        preserve_v3_defaults,
        ..
    } = command;
    let result = plan(
        dispatch.root,
        dispatch.cli.config.as_deref(),
        &NamedFiles {
            regression: dispatch.cli.regression_baseline.as_deref(),
            baseline: dispatch.cli.baseline.as_deref(),
        },
        preserve_v3_defaults,
    )
    .and_then(|plan| {
        if write {
            plan.apply()?;
        }
        report(dispatch, &plan, write)
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => crate::error::emit_input_error(&message, dispatch.output),
    }
}

/// The saved results that the command line names.
#[derive(Clone, Copy, Default)]
struct NamedFiles<'a> {
    regression: Option<&'a Path>,
    baseline: Option<&'a Path>,
}

impl NamedFiles<'_> {
    fn add_baseline(
        &self,
        plan: &mut Plan,
        settings: &FallowConfig,
        clones: &mut support::CloneKeys<'_>,
    ) -> Result<(), String> {
        let Some(path) = self.baseline else {
            return Ok(());
        };
        let path = below_root(&plan.root, path);
        support::add_named_baseline(plan, settings, clones, &path)
    }

    /// `settings` are the settings that v4 loads after the migration.
    fn align_baseline(&self, plan: &mut Plan, settings: &FallowConfig) -> Result<(), String> {
        let Some(path) = self.baseline else {
            return Ok(());
        };
        let path = below_root(&plan.root, path);
        bridge_baseline::align_named(plan, &path, settings)
    }
}

/// A script that reads an array of a v3 report finds nothing in a v4 report,
/// so a check in this script can pass. The migration cannot find such scripts.
const REPORT_READERS_NOTE: &str = "Scripts that read the JSON report or a baseline file must use the v4 fields. A script that reads the v3 fields can find nothing and pass without a check. See https://github.com/fallow-rs/fallow/blob/main/docs/backwards-compatibility.md#json-output-schema";

/// The JSON report has one list of notes. The required steps come last.
fn json_plan(plan: &Plan, write: bool) -> Result<Value, serde_json::Error> {
    let notes = plan
        .notes
        .iter()
        .map(String::as_str)
        .chain([REPORT_READERS_NOTE])
        .chain(plan.required.iter().map(String::as_str))
        .map(str::to_owned)
        .collect();
    support::report_json(!write, plan.changes(), notes)
}

/// The human report. The required steps have their own heading at the end.
fn human_report(plan: &Plan, write: bool) -> String {
    let mut out = String::new();
    for note in &plan.notes {
        out.extend(["Note: ", note, "\n"]);
    }
    let changes = plan.changes();
    for change in &changes {
        out.push_str(&change.diff);
    }
    let manual = plan
        .notes
        .iter()
        .any(|note| note.contains(": left unchanged."));
    out.push_str(match (changes.is_empty(), write) {
        (true, _) if manual || !plan.required.is_empty() => {
            "No automatic changes. Complete the manual steps in the notes.\n"
        }
        (true, _) => "No v4 migration changes required.\n",
        (false, true) => "Applied the v4 migration.\n",
        (false, false) => {
            "Preview only. Review the changes, then repeat the command with --write.\n"
        }
    });
    out.extend(["Note: ", REPORT_READERS_NOTE, "\n"]);
    if !plan.required.is_empty() {
        out.push_str("\nRequired steps after the migration:\n");
        for step in &plan.required {
            out.extend(["- ", step, "\n"]);
        }
    }
    out
}

fn report(dispatch: &DispatchContext<'_>, plan: &Plan, write: bool) -> Result<(), String> {
    if matches!(dispatch.output, OutputFormat::Json) {
        let report = json_plan(plan, write)
            .and_then(|value| dispatch.json_style.serialize_report(value))
            .map_err(|e| e.to_string())?;
        support::stdoutln!("{report}");
    } else {
        support::stdoutln!("{}", human_report(plan, write).trim_end());
    }
    Ok(())
}

fn config_format(path: &Path) -> ConfigFormat {
    match path.extension().and_then(|ext| ext.to_str()) {
        Some("json" | "jsonc") => ConfigFormat::Json,
        _ => ConfigFormat::Toml,
    }
}

fn parse(source: &str, format: ConfigFormat) -> Result<Value, String> {
    let source = source.trim_start_matches('\u{feff}');
    match format {
        ConfigFormat::Json => support::jsonc::parse_to_value(source).map_err(|e| e.to_string()),
        ConfigFormat::Toml => {
            let value: toml::Value =
                support::toml_input::from_str(source).map_err(|e| e.to_string())?;
            serde_json::to_value(value).map_err(|e| e.to_string())
        }
    }
}

/// A config with the values of its upgraded parents.
struct EffectiveConfig {
    values: Value,
    coverage_parent: Option<String>,
    /// A parent in an npm package has v3 names. The migration does not edit
    /// it, and `values` can have the v4 names of its sections.
    has_v3_package: bool,
}

fn effective_config(
    plan: &mut Plan,
    path: &Path,
    before: &Value,
    overrides: &rustc_hash::FxHashMap<PathBuf, Value>,
) -> Result<EffectiveConfig, String> {
    if before.get("extends").is_none() {
        return Ok(EffectiveConfig {
            values: before.clone(),
            coverage_parent: None,
            has_v3_package: false,
        });
    }
    let mut disabled_in = Vec::new();
    let check_inherited = plan.check_inherited();
    let (merged, packages) = support::effective_migration_input_with_overrides(
        &plan.root,
        path,
        overrides,
        |local, parent, source| {
            check_inherited(local, parent)?;
            if parent["rules"]["coverage-gaps"] == "off" {
                disabled_in.push(
                    source
                        .strip_prefix(&plan.root)
                        .unwrap_or(source)
                        .to_string_lossy()
                        .replace('\\', "/"),
                );
            }
            Ok(())
        },
    )?;
    let coverage_parent = (!disabled_in.is_empty()
        && merged["rules"]["coverage-gaps"] == "off"
        && before["rules"]["coverage-gaps"].is_null())
    .then(|| disabled_in.join(", "));
    if let Some(parent) = &coverage_parent {
        plan.notes.push(format!("Inherited rules.coverage-gaps is off in {parent}. In v4 this also disables --coverage-gaps. Remove the setting in the extended config to keep the v3 flag behavior."));
    }
    for package in &packages {
        let shown = package
            .strip_prefix(&plan.root)
            .unwrap_or(package)
            .to_string_lossy()
            .replace('\\', "/");
        plan.notes.push(format!(
            "The extended package config {shown} uses v3 names. V4 refuses it until the package publishes a v4 config."
        ));
    }
    Ok(EffectiveConfig {
        values: merged,
        coverage_parent,
        has_v3_package: !packages.is_empty(),
    })
}

fn plan_without_config(
    mut plan: Plan,
    named: &NamedFiles<'_>,
    preserve: bool,
) -> Result<Plan, String> {
    let mut defaults = json!({});
    security::upgrade_security(&mut defaults, &Value::Null, preserve, &mut plan.notes)?;
    if preserve {
        rule_codes::pin_severities(&mut defaults, &Value::Null)?;
        plan.notes.push(promoted::DEPRECATED_NOTE.into());
        plan.notes.push(promoted::LOW_SIGNAL_NOTE.into());
        let pinned = config::upgrade_duplication(
            &mut defaults,
            &Value::Null,
            preserve,
            false,
            plan.v3_test_patterns,
        )?;
        plan.notes.extend(config::test_patterns_note(&pinned));
        if defaults.pointer("/duplication/tests/ignore").is_some() {
            plan.note_v4_only_key("duplication.tests.ignore");
        }
        let content = serde_json::to_string_pretty(&defaults).map_err(|e| e.to_string())?;
        plan.create(PathBuf::from(".fallowrc.json"), format!("{content}\n"))?;
    } else {
        rule_codes::note_lower_defaults(&Value::Null, &mut plan.notes)?;
    }
    add_regressions(&mut plan, named.regression)?;
    let root = plan.root.clone();
    let settings = support::load_upgraded_settings(&defaults)?;
    named.add_baseline(&mut plan, &settings, &mut support::CloneKeys::new(&root))?;
    named.align_baseline(&mut plan, &settings)?;
    let live = plan.v3_test_patterns;
    invocation_files::add(
        &mut plan,
        &[],
        &invocation_files::Disabled::default(),
        health_gates::HealthGateOptions::from_config(preserve, &defaults, live),
        &gates::GateSettings::new(&defaults, None, ConfigFormat::Json)?,
    )?;
    config_hints::add(&mut plan, &rustc_hash::FxHashSet::default());
    suppressions::add_edits(&mut plan, &FallowConfig::default())?;
    Ok(plan)
}

fn ancestor_config_dir(root: &Path, path: &Path) -> Option<PathBuf> {
    let dir = dunce::canonicalize(path.parent()?).ok()?;
    (dir != root && root.starts_with(&dir)).then_some(dir)
}

/// The package owns its saved results even when a parent owns the config.
/// Its baselines record the settings that v4 loads after the migration of the
/// shared config, so derive these settings in memory.
fn add_package_baselines(
    plan: &mut Plan,
    path: &Path,
    shared: ConfigUpgrade,
    named: &NamedFiles<'_>,
) -> Result<(), String> {
    let dir = path.parent().ok_or("Missing config directory")?;
    plan.baseline_owners = shared.local_extends.chain.baseline_owners(dir)?;
    let mut merged = settled_config(dir, &plan.root, path, shared)?;
    // A shared key can name a baseline that only some packages have saved.
    config_paths::retain_saved(&plan.root, &mut merged);
    let root = plan.root.clone();
    let settings = support::load_package_settings(merged, dir, &root)?;
    let mut clones = support::CloneKeys::new(&root);
    support::add_baselines(plan, &settings, &mut clones)?;
    named.add_baseline(plan, &settings, &mut clones)?;
    named.align_baseline(plan, &settings)
}

/// The merged values of a shared config after the migration in its own `dir`.
/// That migration also reports the clone keys that it omits.
fn settled_config(
    dir: &Path,
    package: &Path,
    path: &Path,
    shared: ConfigUpgrade,
) -> Result<Value, String> {
    let ConfigUpgrade {
        before,
        mut after,
        mut merged,
        ignored,
        mut pinned,
        local_extends,
        ..
    } = shared;
    let owners = local_extends.chain.baseline_owners(dir)?;
    let live = config::V3TestPatterns::matching_in(dir);
    let pin_scope = bridge_baseline::PinScope::new(dir, Some(package), &owners, live);
    bridge_baseline::pin_test_files(pin_scope, &mut after, &mut merged, &mut pinned)?;
    let mut own = merged.clone();
    config_paths::retain_saved(dir, &mut own);
    let mut settings = support::load_upgraded_settings(&own)?;
    if let Some(keys) = ignored {
        let mut clones = support::CloneKeys::new(dir);
        let kept = local_extends
            .chain
            .recover_ignored(&mut clones, &mut settings, dir, &keys)?
            .kept;
        after["duplication"]["ignoredClones"] = json!(kept);
    }
    let saved = support::recorded_duplication_scope(dir, &settings, &owners, live)?;
    config::keep_recorded_files(&before, &mut after, &merged, &saved, &mut pinned);
    loaded_config(dir, path, &before, &after, merged, local_extends.overrides)
}

/// The merged values that v4 loads after the migration. `after` is the new
/// content of the config at `path`, and `overrides` has its upgraded parents.
fn loaded_config(
    dir: &Path,
    path: &Path,
    before: &Value,
    after: &Value,
    mut merged: Value,
    mut overrides: rustc_hash::FxHashMap<PathBuf, Value>,
) -> Result<Value, String> {
    if before.get("extends").is_none() {
        return Ok(after.clone());
    }
    let canonical = dunce::canonicalize(path).map_err(|e| e.to_string())?;
    overrides.insert(canonical, after.clone());
    let (resolved, packages) =
        support::effective_migration_input_with_overrides(dir, path, &overrides, |_, _, _| Ok(()))?;
    if packages.is_empty() {
        merged = resolved;
    } else {
        // V4 cannot load the v3 names of an installed package.
        config::apply_upgraded_duplication(after, &mut merged);
    }
    if let Some(fields) = merged.as_object_mut() {
        fields.remove("extends");
    }
    Ok(merged)
}

fn plan_below_config(
    mut plan: Plan,
    dir: &Path,
    path: &Path,
    named: &NamedFiles<'_>,
    preserve: bool,
) -> Result<Plan, String> {
    // A package run must neither edit its ancestor nor create a local
    // config that shadows the shared file under --preserve-v3-defaults.
    let name = path.file_name().ok_or("Missing config file name")?;
    let path = dir.join(name);
    let file = Edit::read(dir, &path)?;
    let before = parse(file.before(), config_format(&path))?;
    let mut dropped = Plan::dropped(dir);
    let shared = resolve_config(&mut dropped, &path, before)?;
    let settings = config_paths::root_sensitive(&shared.effective.values)?;
    plan.notes
        .push(config_paths::owner_note(&plan.root, &path, &settings));
    plan.shared.remember(path.clone(), settings);
    add_regressions(&mut plan, named.regression)?;
    let health_gates = health_gates::HealthGateOptions::from_config(
        preserve,
        &shared.effective.values,
        dropped.v3_test_patterns,
    );
    let settings = shared_gates(&shared.effective.values, &plan.root, &path)?;
    if !preserve {
        rule_codes::note_lower_defaults(&shared.effective.values["rules"], &mut plan.notes)?;
    }
    if named.baseline.is_some()
        || config_paths::has_saved_baseline(&plan.root, &shared.effective.values)?
    {
        let shared = upgrade_config(&mut dropped, &path, shared, preserve)?;
        add_package_baselines(&mut plan, &path, shared, named)?;
    }
    invocation_files::add(
        &mut plan,
        &[],
        &invocation_files::Disabled::default(),
        health_gates,
        &settings,
    )?;
    Ok(plan)
}

/// The gates that v4 has after the migration of a shared config. The run in the
/// directory of that config writes its settings.
fn shared_gates(config: &Value, root: &Path, path: &Path) -> Result<gates::GateSettings, String> {
    let mut config = config.clone();
    config_names::to_v4(&mut config)?;
    let effective = config.clone();
    rule_codes::pin_worsened_gate(&mut config, &effective, &mut Vec::new())?;
    gates::GateSettings::new(
        &config,
        Some(config_paths::owner_path(root, path)),
        config_format(path),
    )
}

/// The path of a command-line file below the canonical root. An absolute
/// path can reach the root through a directory link, so the function
/// resolves its directory. The path guard still checks the file name.
fn below_root(root: &Path, path: &Path) -> PathBuf {
    let path = root.join(path);
    if path.starts_with(root) {
        return path;
    }
    path.parent()
        .zip(path.file_name())
        .and_then(|(dir, name)| dunce::canonicalize(dir).ok().map(|dir| dir.join(name)))
        .unwrap_or(path)
}

/// A v3 config after the upgrade of its parents. The parents are in the plan.
struct ResolvedConfig {
    before: Value,
    effective: EffectiveConfig,
    local_extends: extends_upgrade::LocalExtendsState,
}

fn resolve_config(plan: &mut Plan, path: &Path, before: Value) -> Result<ResolvedConfig, String> {
    let local_extends = extends_upgrade::upgrade_local_extends(plan, path, &before)?;
    let effective = effective_config(plan, path, &before, &local_extends.overrides)?;
    Ok(ResolvedConfig {
        before,
        effective,
        local_extends,
    })
}

/// A config after its upgrade in memory.
struct ConfigUpgrade {
    before: Value,
    after: Value,
    /// The upgraded config with the values of its parents.
    merged: Value,
    /// The v3 clone keys that the config itself has.
    ignored: Option<Vec<String>>,
    pinned: config::PinnedTestFiles,
    coverage_parent: Option<String>,
    unsettled_files: Option<config::UnsettledFiles>,
    local_extends: extends_upgrade::LocalExtendsState,
}

fn upgrade_config(
    plan: &mut Plan,
    path: &Path,
    config: ResolvedConfig,
    preserve: bool,
) -> Result<ConfigUpgrade, String> {
    let ResolvedConfig {
        before,
        effective,
        local_extends,
    } = config;
    let EffectiveConfig {
        values: effective,
        coverage_parent,
        has_v3_package,
    } = effective;
    let unsettled_files = config::unsettled_files(
        &before,
        &effective,
        config_format(path),
        plan.v3_test_patterns,
    )?;
    let mut after = before.clone();
    // Strict v4 deserialization accepts only full keys. Keep the array in
    // place so the migration pins the mode even when the key list is empty.
    let ignored = take_ignored_clones(&mut after)?;
    let restore = Restore::for_chain(
        &effective,
        preserve,
        local_extends.overrides.is_empty()
            && !has_v3_package
            && !support::config_needs_v4_upgrade(&before),
    );
    let section = after.get("duplication").cloned();
    let mut pinned = config::upgrade(
        &mut after,
        &effective,
        preserve,
        plan.v3_test_patterns,
        &mut plan.notes,
    )?;
    restore.apply(&mut after, section);
    match restore {
        Restore::Nothing => {}
        Restore::Ignore => pinned.added.clear(),
        Restore::Section => pinned = config::PinnedTestFiles::default(),
    }
    keep_normalization(
        &plan.root,
        &mut after,
        &before,
        &effective,
        path,
        &local_extends,
    )?;
    let mut merged = effective.clone();
    if merged == before {
        merged = after.clone();
    } else {
        if ignored.is_some() {
            take_ignored_clones(&mut merged)?;
        }
        let original = merged.clone();
        config::upgrade(
            &mut merged,
            &original,
            preserve,
            plan.v3_test_patterns,
            &mut Vec::new(),
        )?;
        config::apply_upgraded_duplication(&after, &mut merged);
        config::drop_disabled_gate(&before, &after, &mut merged);
        restore.apply(&mut merged, original.get("duplication").cloned());
    }
    // The resolver has already applied the parent configs.
    merged
        .as_object_mut()
        .ok_or("Expected a config object")?
        .remove("extends");
    Ok(ConfigUpgrade {
        before,
        after,
        merged,
        ignored,
        pinned,
        coverage_parent,
        unsettled_files,
        local_extends,
    })
}

/// The part of the duplication section that the migration does not change. V3
/// settings can break a config that a user wrote for v4.
#[derive(Clone, Copy)]
enum Restore {
    Nothing,
    /// The list of ignored files.
    Ignore,
    Section,
}

impl Restore {
    /// `is_v4` is true when no config of the chain needs an upgrade. In such a
    /// chain, `tests.ignore` is a choice of the user, because v3 refuses this key.
    fn for_chain(effective: &Value, preserve: bool, is_v4: bool) -> Self {
        let states_files = effective.pointer("/duplication/tests/ignore").is_some();
        // A baseline can still have the v3 file set.
        let has_baseline = effective.pointer("/baselines/duplication").is_some();
        match (is_v4, preserve) {
            (true, true) if states_files => Self::Ignore,
            (true, false) if gates::has_undated_gate(effective) => Self::Nothing,
            (true, false) if states_files || !has_baseline => Self::Section,
            _ => Self::Nothing,
        }
    }

    fn apply(self, config: &mut Value, section: Option<Value>) {
        let (parent, key, value) = match self {
            Self::Nothing => return,
            Self::Ignore => {
                let list = section.and_then(|section| section.get("ignore").cloned());
                (config.get_mut("duplication"), "ignore", list)
            }
            Self::Section => (Some(config), "duplication", section),
        };
        let Some(fields) = parent.and_then(Value::as_object_mut) else {
            return;
        };
        match value {
            Some(value) => fields.insert(key.into(), value),
            None => fields.remove(key),
        };
    }
}

fn select_static_config(
    plan: &mut Plan,
    explicit: Option<&Path>,
) -> Result<Option<PathBuf>, String> {
    let Some(path) = plan.select_config(explicit)? else {
        return Ok(None);
    };
    if support::is_code_config_path(&path) {
        return Err(format!(
            "cannot migrate code config '{}': edit JavaScript or TypeScript configs manually",
            path.display()
        ));
    }
    Ok(Some(path))
}

fn plan(
    root: &Path,
    explicit: Option<&Path>,
    named: &NamedFiles<'_>,
    preserve: bool,
) -> Result<Plan, String> {
    let root = dunce::canonicalize(root).map_err(|e| e.to_string())?;
    let mut plan = Plan::new(&root);
    let Some(path) = select_static_config(&mut plan, explicit)? else {
        return plan_without_config(plan, named, preserve);
    };
    if let Some(dir) = ancestor_config_dir(&root, &path) {
        return plan_below_config(plan, &dir, &path, named, preserve);
    }
    let mut file = Edit::read(&root, &path)?;
    let format = config_format(&path);
    let config = parse(file.before(), format)?;
    let config = resolve_config(&mut plan, &path, config)?;
    let ConfigUpgrade {
        before,
        mut after,
        mut merged,
        ignored,
        mut pinned,
        coverage_parent,
        unsettled_files,
        local_extends,
    } = upgrade_config(&mut plan, &path, config, preserve)?;
    extract_embedded_regression(&mut plan, &path, &before)?;
    add_regressions(&mut plan, named.regression)?;
    if !preserve {
        rule_codes::note_lower_defaults(&merged["rules"], &mut plan.notes)?;
    }
    plan.baseline_owners = local_extends.chain.baseline_owners(&root)?;
    let pin_scope =
        bridge_baseline::PinScope::new(&root, None, &plan.baseline_owners, plan.v3_test_patterns);
    bridge_baseline::pin_test_files(pin_scope, &mut after, &mut merged, &mut pinned)?;
    let private_leak_off = promoted::private_leak_off(&merged);
    let inherited_tests_ignore = merged.pointer("/duplication/tests/ignore").is_some();
    let mut health_gates =
        health_gates::HealthGateOptions::from_config(preserve, &merged, plan.v3_test_patterns);
    let gates = gates::GateSettings::new(&merged, Some(shown_path(&root, &path)), format)?;
    config_paths::retain_saved(&root, &mut merged);
    let mut settings = support::load_upgraded_settings(&merged)?;
    let mut clones = support::CloneKeys::new(&root);
    let clone_names = if let Some(keys) = ignored {
        let recovered =
            local_extends
                .chain
                .recover_ignored(&mut clones, &mut settings, &root, &keys)?;
        plan.notes
            .extend(recovered.notes(&shown_path(&root, &path)));
        after["duplication"]["ignoredClones"] = json!(recovered.kept);
        recovered.renamed
    } else {
        rustc_hash::FxHashMap::default()
    };
    let saved = support::add_baselines(&mut plan, &settings, &mut clones)?;
    named.add_baseline(&mut plan, &settings, &mut clones)?;
    config::keep_recorded_files(&before, &mut after, &merged, &saved, &mut pinned);
    if after.pointer("/duplication/tests/ignore").is_none() {
        plan.report_unsettled(unsettled_files, &saved, &shown_path(&root, &path));
    }
    if named.baseline.is_some() {
        let overrides = local_extends.overrides.clone();
        let mut loaded = loaded_config(&root, &path, &before, &after, merged.clone(), overrides)?;
        config_paths::retain_saved(&root, &mut loaded);
        named.align_baseline(&mut plan, &support::load_upgraded_settings(&loaded)?)?;
    }
    // A change of the recorded file set makes the saved baseline incompatible.
    health_gates.duplication.settled |= saved.ignore.is_some();
    plan.notes.extend(config::test_patterns_note(&pinned));
    if inherited_tests_ignore || after.pointer("/duplication/tests/ignore").is_some() {
        plan.note_v4_only_key("duplication.tests.ignore");
    }
    if before != after {
        file.after = render_config_edits(
            file.before(),
            format,
            before.as_object().ok_or("Expected a config object")?,
            after.as_object().ok_or("Expected a config object")?,
            &|key| v4_spelling(key, &clone_names),
        )
        .map_err(|e| e.to_string())?;
        if parse(&file.after, format)? != after {
            return Err("Cannot represent the migration in this config. No files written.".into());
        }
        plan.add(file)?;
    }
    let patterns = settings
        .workspaces
        .as_ref()
        .map_or(&[][..], |ws| ws.patterns.as_slice());
    let disabled = invocation_files::Disabled {
        private_leak_off,
        coverage_parent,
    };
    invocation_files::add(&mut plan, patterns, &disabled, health_gates, &gates)?;
    config_hints::add(&mut plan, &local_extends.handled);
    suppressions::add_edits(&mut plan, &settings)?;
    Ok(plan)
}

fn shown_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// The v4 spelling of a config member or of an ignored clone key.
fn v4_spelling(name: &str, clone_names: &rustc_hash::FxHashMap<String, String>) -> Option<String> {
    clone_names.get(name).cloned().or_else(|| {
        config_names::v4_name(name)
            .or_else(|| support::replacement_rule_code(name))
            .or_else(|| support::closest_rule_name(name))
            .map(str::to_owned)
    })
}

/// Keep the v3 normalization of a config that inherits duplication settings.
fn keep_normalization(
    root: &Path,
    after: &mut Value,
    before: &Value,
    effective: &Value,
    path: &Path,
    local_extends: &extends_upgrade::LocalExtendsState,
) -> Result<(), String> {
    if !local_extends.overrides.is_empty()
        && let Ok(canonical) = dunce::canonicalize(path)
        && let Some(pre_upgrade) = local_extends.pre_upgrade_merged.get(&canonical)
    {
        return config::reconcile_inherited_normalization(after, effective, pre_upgrade);
    }
    let parent_mode =
        extends_upgrade::ancestor_duplication_mode(root, path, &local_extends.pre_upgrade_merged);
    config::keep_own_v3_mode(after, before, effective, parent_mode.as_deref())
}

fn extract_embedded_regression(plan: &mut Plan, path: &Path, before: &Value) -> Result<(), String> {
    if plan.dropped {
        return Ok(());
    }
    let Some(value) = before
        .pointer("/regression/baseline")
        .filter(|v| !v.is_null())
    else {
        return Ok(());
    };
    let baseline = config::embedded_baseline(value.clone())?;
    // The embedded format has no timestamp. Use the config modification
    // time so a preview and a write produce the same file.
    let modified = path
        .metadata()
        .and_then(|m| m.modified())
        .map_err(|e| e.to_string())?;
    let content = crate::regression::external_baseline(&baseline, modified)?;
    plan.claim_regression_source(path)?;
    plan.create(PathBuf::from(REGRESSION_FILE), content)
}

fn add_regressions(plan: &mut Plan, named: Option<&Path>) -> Result<(), String> {
    let default = plan.root.join(REGRESSION_FILE);
    if default.try_exists().map_err(|e| e.to_string())? {
        add_regression(plan, &default)?;
    }
    if let Some(path) = named {
        let path = below_root(&plan.root, path);
        add_regression(plan, &path)?;
    }
    Ok(())
}

/// The regression file that the migration writes for embedded counts.
const REGRESSION_FILE: &str = "fallow-regression.json";

/// Upgrade a regression file of schema 1 or 2 to the schema that v4 reads.
fn add_regression(plan: &mut Plan, path: &Path) -> Result<(), String> {
    // The file of embedded counts is new, so a read would fail.
    if path
        .strip_prefix(&plan.root)
        .is_ok_and(|relative| plan.has(relative))
    {
        return Ok(());
    }
    let mut edit = Edit::read(&plan.root, path)?;
    if plan.has(&edit.path) {
        return Ok(());
    }
    if let Some(content) = crate::regression::upgrade_external_baseline(edit.before())
        .map_err(|error| format!("{}: {error}", edit.path.display()))?
    {
        edit.after = content;
        plan.add(edit)?;
    }
    Ok(())
}

fn take_ignored_clones(value: &mut Value) -> Result<Option<Vec<String>>, String> {
    let pointer = if value.get("duplicates").is_some() {
        "/duplicates/ignoredClones"
    } else {
        "/duplication/ignoredClones"
    };
    let Some(keys) = value.pointer_mut(pointer) else {
        return Ok(None);
    };
    serde_json::from_value(std::mem::replace(keys, json!([])))
        .map(Some)
        .map_err(|e| format!("Invalid duplication.ignoredClones: {e}"))
}
