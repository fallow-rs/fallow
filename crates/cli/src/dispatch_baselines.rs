//! Dispatch of the baselines command.

use super::*;

pub(super) fn dispatch_baselines_command(
    dispatch: &DispatchContext<'_>,
    subcommand: &BaselinesCli,
) -> ExitCode {
    let BaselinesCli::Prune {
        check,
        only,
        dead_code_baseline,
        health_baseline,
        dupes_baseline,
        coverage,
        coverage_root,
    } = subcommand;
    let cli = dispatch.cli;
    let root = dispatch.root;
    let output = dispatch.output;
    if let Some(flag) = baselines::narrowing_flag(cli) {
        return emit_input_error(
            &format!(
                "`fallow baselines prune` runs one analysis over the whole project, in production mode with --production or config, so it does not accept `{flag}`. A narrowed run would remove valid entries."
            ),
            output,
        );
    }
    let only_kinds = normalize_only_kinds(only);
    if let Some(conflict) = conflicting_baseline_flag(
        &only_kinds,
        [dead_code_baseline, health_baseline, dupes_baseline],
    ) {
        return emit_input_error(&conflict, output);
    }
    // The analyses of the prune run quietly, as the analyses of a baseline
    // save do. The `loaded config` line still follows `--quiet`.
    let quiet_inputs = dispatch.run_inputs.map(|inputs| {
        let mut inputs = inputs.clone();
        inputs.quiet = true;
        inputs
    });
    let quiet_dispatch = DispatchContext {
        run_inputs: quiet_inputs.as_ref(),
        ..*dispatch
    };
    let run = match quiet_dispatch.resolve_run() {
        Ok(run) => run,
        Err(code) => return code,
    };
    let config = run.config();
    if !dispatch.quiet {
        for warning in
            crate::config_baselines::conflicting_audit_keys(&config.baselines, &config.audit)
        {
            eprintln!("warning: {warning}");
        }
    }
    let baseline_flags = [dead_code_baseline, health_baseline, dupes_baseline];
    let targets = baselines::prune_targets(
        root,
        crate::config_baselines::BaselineConfigKeys {
            baselines: &config.baselines,
            audit: Some(&config.audit),
        },
        baseline_flags,
        &only_kinds,
    );
    if targets.dead_code.is_none() && targets.health.is_none() && targets.dupes.is_none() {
        return emit_input_error(&missing_targets_message(&only_kinds), output);
    }
    let replay = build_replay_flags(dispatch, subcommand, &targets);
    let coverage_inputs = match resolve_coverage_inputs(
        coverage.as_deref(),
        coverage_root.as_deref(),
        output,
        || Ok(config.health.clone()),
    ) {
        Ok(inputs) => inputs,
        Err(code) => return code,
    };
    baselines::run_baselines_prune(&baselines::BaselinesPruneOptions {
        root,
        config_path: &cli.config,
        output,
        json_style: dispatch.json_style,
        no_cache: cli.no_cache,
        threads: dispatch.threads,
        quiet: dispatch.quiet,
        allow_remote_extends: cli.allow_remote_extends,
        check: *check,
        only: only_kinds,
        targets,
        replay,
        type_aware_require: cli.type_aware_require.map(Into::into),
        production: run.production_modes(),
        run: &run,
        mode_flags: fallow_output::BaselineMode {
            production: cli.production,
            include_entry_exports: cli.include_entry_exports,
        },
        coverage: coverage_inputs.coverage.as_deref(),
        coverage_root: coverage_inputs.coverage_root.as_deref(),
        regression_opts: dispatch.regression_opts(true),
    })
}

fn build_replay_flags<'a>(
    dispatch: &DispatchContext<'a>,
    subcommand: &'a BaselinesCli,
    targets: &baselines::BaselineTargets,
) -> baselines::PruneReplayFlags<'a> {
    let cli = dispatch.cli;
    let BaselinesCli::Prune {
        dead_code_baseline,
        health_baseline,
        dupes_baseline,
        coverage,
        coverage_root,
        ..
    } = subcommand;
    let mut replay = baselines::PruneReplayFlags {
        root: cli.root.as_deref(),
        config: cli.config.as_deref(),
        allow_remote_extends: cli.allow_remote_extends,
        no_production: cli.no_production,
        type_aware: cli.type_aware_override(),
        type_aware_projects: &cli.type_aware_project,
        type_aware_require: cli
            .type_aware_require
            .and_then(|value| clap::ValueEnum::to_possible_value(&value))
            .map(|value| value.get_name().to_owned()),
        dead_code_baseline: dead_code_baseline.as_deref(),
        health_baseline: health_baseline.as_deref(),
        dupes_baseline: dupes_baseline.as_deref(),
        coverage: coverage.as_deref(),
        coverage_root: coverage_root.as_deref(),
    };
    if targets.dead_code.is_none() && targets.health.is_none() {
        if !dispatch.quiet {
            crate::cli_startup::warn_duplication_prune(cli);
        }
        // Keep the suggested command usable after an upgrade, even in quiet mode.
        replay.type_aware = None;
        replay.type_aware_projects = &[];
        replay.type_aware_require = None;
    }
    replay
}

/// Deduplicate `--only` kinds in canonical `dead-code`, `health`, `dupes` order.
fn normalize_only_kinds(
    only: &[crate::cli_args::BaselineKindArg],
) -> Vec<fallow_engine::baseline::BaselineKind> {
    use fallow_engine::baseline::BaselineKind;
    [
        BaselineKind::DeadCode,
        BaselineKind::Health,
        BaselineKind::Dupes,
    ]
    .into_iter()
    .filter(|kind| only.iter().any(|arg| BaselineKind::from(*arg) == *kind))
    .collect()
}

fn missing_targets_message(only: &[fallow_engine::baseline::BaselineKind]) -> String {
    use fallow_engine::baseline::BaselineKind;

    if only.is_empty() {
        return "no baseline to prune. Set `baselines.deadCode`, `baselines.health` or `baselines.dupes` in the config, or pass --dead-code-baseline, --health-baseline or --dupes-baseline".to_owned();
    }
    let selected = only
        .iter()
        .map(|kind| kind.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let config_keys: Vec<&str> = only
        .iter()
        .map(|kind| match kind {
            BaselineKind::DeadCode => "`baselines.deadCode`",
            BaselineKind::Health => "`baselines.health`",
            BaselineKind::Dupes => "`baselines.dupes`",
        })
        .collect();
    let flags: Vec<&str> = only
        .iter()
        .map(|kind| match kind {
            BaselineKind::DeadCode => "--dead-code-baseline",
            BaselineKind::Health => "--health-baseline",
            BaselineKind::Dupes => "--dupes-baseline",
        })
        .collect();
    format!(
        "no baseline to prune for --only {selected}. Set {} in the config, or pass {}",
        join_with_or(&config_keys),
        join_with_or(&flags),
    )
}

fn join_with_or(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [only] => (*only).to_owned(),
        [first, second] => format!("{first} or {second}"),
        [head @ .., last] => format!("{} or {last}", head.join(", ")),
    }
}

/// Reject an explicit `--<kind>-baseline` flag whose kind `--only` excludes.
fn conflicting_baseline_flag(
    only: &[fallow_engine::baseline::BaselineKind],
    [dead_code, health, dupes]: [&Option<PathBuf>; 3],
) -> Option<String> {
    use fallow_engine::baseline::BaselineKind;
    if only.is_empty() {
        return None;
    }
    [
        (BaselineKind::DeadCode, dead_code),
        (BaselineKind::Health, health),
        (BaselineKind::Dupes, dupes),
    ]
    .into_iter()
    .find_map(|(kind, flag)| {
        (flag.is_some() && !only.contains(&kind)).then(|| {
            format!(
                "--{}-baseline cannot be used when --only excludes `{}`",
                kind.as_str(),
                kind.as_str()
            )
        })
    })
}
