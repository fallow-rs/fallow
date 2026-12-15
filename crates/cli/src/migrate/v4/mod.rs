mod action_outputs;
mod config;
mod config_names;
mod coverage;
mod files;
mod gitlab_includes;
mod invocation_files;
mod invocations;
mod rule_codes;
mod security;
mod suppression_tokens;
mod suppressions;
mod yaml_commands;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use fallow_config::{ConfigFormat, FallowConfig, OutputFormat, render_config_edits};
use fallow_engine::baseline::{
    BaselineConfigKeys, BaselineFile, BaselineKind, CloneKeys, configured_baseline,
};
use serde_json::{Value, json};

use crate::DispatchContext;
use files::{Edit, Plan};

#[derive(Clone, Copy, clap::Subcommand)]
pub enum Upgrade {
    /// Preview the v4 upgrade of project files and baselines.
    ///
    /// Check the diff before you use --write. Use --regression-baseline
    /// to select a count baseline outside the default location.
    /// Use --config to select a config in the project.
    V4 {
        /// Apply the changes in the preview.
        #[arg(long, conflicts_with = "dry_run")]
        write: bool,

        /// Show changes without writing files (default).
        #[arg(long)]
        dry_run: bool,

        /// Keep v3 rule severities and security detection scope.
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
        dispatch.cli.regression_baseline.as_deref(),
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

fn report(dispatch: &DispatchContext<'_>, plan: &Plan, write: bool) -> Result<(), String> {
    let changes = plan.changes();
    if matches!(dispatch.output, OutputFormat::Json) {
        let output =
            json!({"kind":"migrate-v4","dry_run":!write,"changes":changes,"notes":plan.notes});
        println!(
            "{}",
            dispatch
                .json_style
                .serialize(&output)
                .map_err(|e| e.to_string())?
        );
    } else {
        for note in &plan.notes {
            println!("Note: {note}");
        }
        if changes.is_empty() {
            println!("No v4 migration changes required.");
            return Ok(());
        }
        for change in changes {
            print!("{}", change.diff);
        }
        if write {
            println!("Applied the v4 migration.");
        } else {
            println!("Preview only. Review the changes, then repeat the command with --write.");
        }
    }
    Ok(())
}

fn parse(source: &str, format: ConfigFormat) -> Result<Value, String> {
    let source = source.trim_start_matches('\u{feff}');
    match format {
        ConfigFormat::Json => {
            fallow_config::jsonc::parse_to_value(source).map_err(|e| e.to_string())
        }
        ConfigFormat::Toml => {
            let value: toml::Value =
                fallow_config::toml_input::from_str(source).map_err(|e| e.to_string())?;
            serde_json::to_value(value).map_err(|e| e.to_string())
        }
    }
}

fn effective_config(plan: &mut Plan, path: &Path, before: &Value) -> Result<Value, String> {
    if before.get("extends").is_none() {
        return Ok(before.clone());
    }
    let (merged, packages) =
        FallowConfig::migration_input(&plan.root, path).map_err(|e| e.to_string())?;
    for package in packages {
        let shown = package.strip_prefix(&plan.root).unwrap_or(&package);
        plan.notes.push(format!(
            "The extended package config {} uses v3 names. V4 refuses it until the package publishes a v4 config.",
            shown.display()
        ));
    }
    Ok(merged)
}

fn plan_without_config(
    mut plan: Plan,
    regression: Option<&Path>,
    preserve: bool,
) -> Result<Plan, String> {
    let mut defaults = json!({});
    security::upgrade_security(&mut defaults, &Value::Null, preserve, &mut plan.notes)?;
    if preserve {
        rule_codes::pin_severities(&mut defaults, &Value::Null)?;
        let content = serde_json::to_string_pretty(&defaults).map_err(|e| e.to_string())?;
        plan.create(PathBuf::from(".fallowrc.json"), format!("{content}\n"))?;
    }
    add_regressions(&mut plan, regression)?;
    invocation_files::add(&mut plan, &[])?;
    suppressions::add_edits(&mut plan, &FallowConfig::default())?;
    Ok(plan)
}

fn plan(
    root: &Path,
    explicit: Option<&Path>,
    regression: Option<&Path>,
    preserve: bool,
) -> Result<Plan, String> {
    let root = dunce::canonicalize(root).map_err(|e| e.to_string())?;
    let mut plan = Plan::new(&root);
    let Some(path) = explicit
        .map(|path| root.join(path))
        .or_else(|| fallow_engine::project_config::find_config_file(&root))
    else {
        return plan_without_config(plan, regression, preserve);
    };
    let mut file = Edit::read(&root, &path)?;
    let format = if path.extension().is_some_and(|ext| ext == "toml") {
        ConfigFormat::Toml
    } else {
        ConfigFormat::Json
    };
    let before = parse(&file.before, format)?;
    let effective = effective_config(&mut plan, &path, &before)?;
    let mut after = before.clone();
    // Strict v4 deserialization accepts only full keys. Keep the array in
    // place so the migration pins the mode even when the key list is empty.
    let ignored = take_ignored_clones(&mut after)?;
    config::upgrade(&mut after, &effective, preserve, &mut plan.notes)?;
    if let Some(value) = before
        .pointer("/regression/baseline")
        .filter(|v| !v.is_null())
    {
        let baseline = config::embedded_baseline(value.clone())?;
        // The embedded format has no timestamp. Use the config modification
        // time so a preview and a write produce the same file.
        let modified = path
            .metadata()
            .and_then(|m| m.modified())
            .map_err(|e| e.to_string())?;
        let content = crate::regression::external_baseline(&baseline, modified)?;
        plan.create(PathBuf::from(REGRESSION_FILE), content)?;
    }
    add_regressions(&mut plan, regression)?;
    let mut merged = effective;
    if merged == before {
        merged = after.clone();
    } else {
        if ignored.is_some() {
            take_ignored_clones(&mut merged)?;
        }
        let original = merged.clone();
        config::upgrade(&mut merged, &original, preserve, &mut Vec::new())?;
    }
    // The resolver has already applied the parent configs.
    merged
        .as_object_mut()
        .ok_or("Expected a config object")?
        .remove("extends");
    let mut settings: FallowConfig =
        serde_json::from_value(merged).map_err(|e| format!("Invalid Fallow config: {e}"))?;
    let mut clones = CloneKeys::new(&root);
    if let Some(keys) = ignored {
        let full = clones.ignored(&keys, &settings)?;
        if full != keys {
            plan.notes
                .push("Check the recovered clone keys against the original revision.".into());
        }
        after["duplication"]["ignoredClones"] = json!(full);
        settings.duplication.ignored_clones = full;
    }
    let saved_symlinks = add_baselines(&mut plan, &settings, &mut clones)?;
    // A v4 container records the symlink policy. Keep it when the config
    // leaves the policy implicit and the upgrade would pin the v3 default.
    if let Some(ignore) = saved_symlinks
        && before.pointer("/duplicates/ignoreSymlinks").is_none()
        && before.pointer("/duplication/ignoreSymlinks").is_none()
        && let Some(setting) = after.pointer_mut("/duplication/ignoreSymlinks")
    {
        *setting = ignore.into();
    }
    if before != after {
        file.after = render_config_edits(
            &file.before,
            format,
            before.as_object().ok_or("Expected a config object")?,
            after.as_object().ok_or("Expected a config object")?,
            &|key| {
                config_names::v4_name(key)
                    .or_else(|| fallow_config::replacement_rule_code(key))
                    .or_else(|| fallow_config::closest_known_rule_name(key))
                    .map(str::to_owned)
            },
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
    invocation_files::add(&mut plan, patterns)?;
    suppressions::add_edits(&mut plan, &settings)?;
    Ok(plan)
}

fn add_regressions(plan: &mut Plan, named: Option<&Path>) -> Result<(), String> {
    let default = plan.root.join(REGRESSION_FILE);
    if default.try_exists().map_err(|e| e.to_string())? {
        add_regression(plan, &default)?;
    }
    if let Some(path) = named {
        let path = plan.root.join(path);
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
    if let Some(content) = crate::regression::upgrade_external_baseline(&edit.before)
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

fn add_baselines(
    plan: &mut Plan,
    config: &FallowConfig,
    clones: &mut CloneKeys<'_>,
) -> Result<Option<bool>, String> {
    let mut saved_symlinks = None;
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
                saved_symlinks = section
                    .pointer("/settings/thresholds/ignore_symlinks")
                    .or_else(|| section.pointer("/settings/thresholds/ignoreSymlinks"))
                    .and_then(Value::as_bool);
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
    Ok(saved_symlinks)
}
