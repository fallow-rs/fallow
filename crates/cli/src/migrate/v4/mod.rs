mod config;
mod config_names;
mod files;
mod invocation_files;
pub mod invocations;
#[allow(dead_code, reason = "The v4 parser uses the forward side of the table")]
pub(crate) mod paths;
mod rule_codes;
mod security;
mod suppression_tokens;
mod suppressions;
mod yaml_commands;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use fallow_config::{ConfigFormat, FallowConfig, OutputFormat, render_config_edits};
use fallow_engine::baseline::{
    BaselineConfigKeys, BaselineKind, configured_baseline,
    upgrade::{CloneKeys, upgrade_baseline},
};
use serde_json::{Value, json};

use crate::DispatchContext;
use files::{Edit, Plan};

#[derive(Clone, Copy, clap::Subcommand)]
pub enum Upgrade {
    /// Preview the v4 upgrade of the Fallow config and its baseline files.
    ///
    /// Check the diff before you use --write. The new files work on v3.59 and v4.
    /// Use --config to select a config in the project.
    V4 {
        /// Apply the changes to the config and baseline files.
        #[arg(long, conflicts_with = "dry_run")]
        write: bool,

        /// Show changes without writing files (default).
        #[arg(long)]
        dry_run: bool,

        /// Pin implicit rule severities and security candidates to v3 defaults.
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

fn settings(mut copy: Value) -> Result<FallowConfig, String> {
    // A repeat run can read v4 names without changing v3 config parsing.
    if let Some(mode) = copy.get_mut("duplicates").and_then(|v| v.get_mut("mode")) {
        match mode.as_str() {
            Some("exact" | "structural") => *mode = "strict".into(),
            Some("loose") => *mode = "semantic".into(),
            _ => {}
        }
    }
    let top_security_codes = fallow_config::extract_security_codes(copy.get("rules"))?;
    let override_security_codes: Vec<_> = copy
        .get("overrides")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| fallow_config::extract_security_codes(item.get("rules")))
                .collect::<Result<Vec<_>, _>>()
        })
        .transpose()?
        .unwrap_or_default();
    let mut config: FallowConfig =
        serde_json::from_value(copy).map_err(|e| format!("Invalid Fallow config: {e}"))?;
    config.rules.security_codes = top_security_codes;
    for (entry, codes) in config.overrides.iter_mut().zip(override_security_codes) {
        entry.rules.security_codes = codes;
    }
    config.rules.security_v4 = config.security.candidates.is_some()
        || !config.rules.security_codes.is_empty()
        || config
            .overrides
            .iter()
            .any(|entry| !entry.rules.security_codes.is_empty());
    let invalid_candidates = config.security.invalid_candidates();
    if !invalid_candidates.is_empty() {
        return Err(format!(
            "security.candidates contains unknown security rule names: {}",
            invalid_candidates.join(", ")
        ));
    }
    Ok(config)
}

fn plan(
    root: &Path,
    explicit: Option<&Path>,
    regression: Option<&Path>,
    preserve: bool,
) -> Result<Plan, String> {
    let root = dunce::canonicalize(root).map_err(|e| e.to_string())?;
    let Some(path) = explicit
        .map(|path| root.join(path))
        .or_else(|| fallow_engine::project_config::find_config_file(&root))
    else {
        return no_config_plan(&root, regression, preserve);
    };
    let mut plan = Plan::new(&root);
    let mut file = Edit::read(&root, &path)?;
    let format = if path.extension().is_some_and(|ext| ext == "toml") {
        ConfigFormat::Toml
    } else {
        ConfigFormat::Json
    };
    let before = parse(&file.before, format)?;
    fallow_config::check_mixed_security_config(&before)?;
    let mut effective = if before.get("extends").is_some() {
        let (merged, packages) =
            FallowConfig::migration_input(&root, &path, &rule_codes::needs_upgrade)
                .map_err(|e| e.to_string())?;
        for package in packages {
            let shown = package.strip_prefix(&root).unwrap_or(&package);
            plan.notes.push(format!(
                "The extended package config {} uses v3 names. V4 refuses it until the package publishes a v4 config.",
                shown.display()
            ));
        }
        merged
    } else {
        before.clone()
    };
    // The migration works on the v3 names, so a repeat run can read a
    // migrated config. The v4 names replace them before the write.
    config_names::to_v3(&mut effective)?;
    rule_codes::to_v3(&mut effective)?;
    // The loader reads each accepted rule name as the key of its rule.
    fallow_config::canonicalize_rule_keys(&mut effective)?;
    let mut settings = settings(effective.clone())?;
    let mut after = before.clone();
    config_names::to_v3(&mut after)?;
    let extras = rule_codes::to_v3(&mut after)?;
    config::upgrade(&mut after, &effective, &settings, preserve, &mut plan.notes)?;
    if let Some(baseline) = settings
        .regression
        .as_ref()
        .and_then(|r| r.baseline.as_ref())
    {
        // The embedded format has no timestamp. Use the config modification
        // time so a preview and a write produce the same file.
        let modified = path
            .metadata()
            .and_then(|m| m.modified())
            .map_err(|e| e.to_string())?;
        let content = crate::regression::external_baseline(baseline, modified)?;
        plan.create(PathBuf::from(REGRESSION_FILE), content)?;
    } else {
        let path = root.join(REGRESSION_FILE);
        if path.try_exists().map_err(|e| e.to_string())? {
            add_regression(&mut plan, &path)?;
        }
    }
    if let Some(path) = regression {
        add_regression(&mut plan, &root.join(path))?;
    }
    if let Some(normalization) = after["duplicates"]["normalization"].as_object() {
        let mut merged = json!(settings.duplicates.normalization);
        if let Some(flags) = merged.as_object_mut() {
            flags.extend(normalization.clone());
        }
        settings.duplicates.normalization =
            serde_json::from_value(merged).map_err(|e| e.to_string())?;
    }
    let mut clones = CloneKeys::new(&root);
    let ignored = clones.ignored(&settings)?;
    if ignored != settings.duplicates.ignored_clones {
        after["duplicates"]["ignoredClones"] = json!(ignored);
        settings.duplicates.ignored_clones = ignored;
        plan.notes.push(
            "Check the full clone keys against the source revision used for migration.".into(),
        );
    }
    add_baselines(&mut plan, &settings, &after, &mut clones)?;
    invocation_files::add(&mut plan)?;
    rule_codes::to_v4(&mut after, extras)?;
    config_names::to_v4(&mut after)?;
    if before != after {
        file.after = render_config_edits(
            &file.before,
            format,
            before.as_object().ok_or("Expected a config object")?,
            after.as_object().ok_or("Expected a config object")?,
            &|key| {
                config_names::v4_name(key)
                    .or_else(|| rule_codes::v4_name(key))
                    .map(str::to_owned)
            },
        )
        .map_err(|e| e.to_string())?;
        if parse(&file.after, format)? != after {
            return Err("Cannot represent the migration in this config. No files written.".into());
        }
        plan.add(file)?;
    }
    suppressions::add_edits(&mut plan, &settings)?;
    Ok(plan)
}

/// Build the `.fallowrc.json` object created when no config file exists and
/// `--preserve-v3-defaults` is passed.
fn default_preserved_config() -> Result<Value, String> {
    let mut config = json!({
        "rules": {},
        "security": {
            "candidates": [
                fallow_types::security_rules::SECURITY_SINKS_GROUP,
                fallow_types::security_rules::SERVER_LEAKS_GROUP
            ]
        }
    });
    let effective = config.clone();
    config::pin_severities(&mut config, &effective)?;
    rule_codes::to_v4(&mut config, Vec::new())?;
    Ok(config)
}

/// A project without a Fallow config can still have regression files, or create
/// `.fallowrc.json` when `--preserve-v3-defaults` is passed.
fn no_config_plan(root: &Path, regression: Option<&Path>, preserve: bool) -> Result<Plan, String> {
    let mut plan = Plan::new(root);
    if preserve {
        let config = default_preserved_config()?;
        let content = format!(
            "{}\n",
            serde_json::to_string_pretty(&config).map_err(|e| e.to_string())?
        );
        plan.create(PathBuf::from(".fallowrc.json"), content)?;
    } else {
        plan.notes
            .push("No Fallow config found. Only the regression files are upgraded.".into());
    }
    let default = root.join(REGRESSION_FILE);
    if default.try_exists().map_err(|e| e.to_string())? {
        add_regression(&mut plan, &default)?;
    }
    if let Some(path) = regression {
        add_regression(&mut plan, &root.join(path))?;
    }
    if preserve {
        invocation_files::add(&mut plan)?;
        suppressions::add_edits(&mut plan, &FallowConfig::default())?;
    }
    Ok(plan)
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

fn add_baselines(
    plan: &mut Plan,
    config: &FallowConfig,
    after: &Value,
    clones: &mut CloneKeys<'_>,
) -> Result<(), String> {
    let keys = BaselineConfigKeys {
        baselines: &config.baselines,
        audit: Some(&config.audit),
    };
    let mode = after["duplicates"]["mode"].as_str().unwrap_or("exact");
    for kind in [
        BaselineKind::DeadCode,
        BaselineKind::Health,
        BaselineKind::Dupes,
    ] {
        let Some(path) = configured_baseline(&plan.root, kind, keys) else {
            continue;
        };
        let mut edit = Edit::read(&plan.root, &path)?;
        if let Some(content) = upgrade_baseline(&edit.before, kind, config, mode, clones)
            .map_err(|error| format!("{}: {error}", edit.path.display()))?
        {
            edit.after = content;
            if kind != BaselineKind::DeadCode {
                plan.notes.push(format!("Check the {} settings. The v3 baseline did not record thresholds or command line overrides.", kind.as_str()));
            }
            plan.add(edit)?;
        }
    }
    Ok(())
}
