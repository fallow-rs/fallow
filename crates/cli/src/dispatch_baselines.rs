//! Dispatch of the baselines command.

use super::*;
use crate::baselines::BaselinesPruneFlags;

pub(super) fn dispatch_baselines_command(
    dispatch: &DispatchContext<'_>,
    subcommand: &BaselinesCli,
) -> ExitCode {
    let BaselinesCli::Prune {
        check,
        only,
        dead_code_baseline,
        health_baseline,
        duplication_baseline,
        coverage,
        coverage_root,
    } = subcommand;
    let cli = dispatch.cli;
    let root = dispatch.root;
    let output = dispatch.output;
    if let Some(flag) = baselines::narrowing_flag(cli) {
        return emit_input_error(
            &format!(
                "`fallow config baselines prune` runs one analysis over the whole project, in production mode with --production or config, so it does not accept `{flag}`. A narrowed run would remove valid entries."
            ),
            output,
        );
    }
    let only_kinds = normalize_only_kinds(only);
    if let Some(conflict) = conflicting_baseline_flag(
        &only_kinds,
        [dead_code_baseline, health_baseline, duplication_baseline],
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
    let baseline_flags = [dead_code_baseline, health_baseline, duplication_baseline];
    let targets = baselines::prune_targets(
        root,
        crate::config_baselines::BaselineConfigKeys {
            baselines: &config.baselines,
        },
        baseline_flags,
        &only_kinds,
    );
    if targets.dead_code.is_none() && targets.health.is_none() && targets.duplication.is_none() {
        return emit_input_error(&missing_targets_message(&only_kinds), output);
    }
    let replay = build_replay_flags(cli, subcommand);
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
        flags: fallow_types::flag_set!(BaselinesPruneFlags {
            NO_CACHE: cli.no_cache,
            QUIET: dispatch.quiet,
            ALLOW_REMOTE_EXTENDS: cli.allow_remote_extends,
            CHECK: *check,
        }),
        threads: dispatch.threads,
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
    cli: &'a Cli,
    subcommand: &'a BaselinesCli,
) -> baselines::PruneReplayFlags<'a> {
    let BaselinesCli::Prune {
        dead_code_baseline,
        health_baseline,
        duplication_baseline,
        coverage,
        coverage_root,
        ..
    } = subcommand;
    baselines::PruneReplayFlags {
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
        duplication_baseline: duplication_baseline.as_deref(),
        coverage: coverage.as_deref(),
        coverage_root: coverage_root.as_deref(),
    }
}

/// Deduplicate `--only-analyses` kinds in canonical `dead-code`, `health`, `duplication` order.
fn normalize_only_kinds(
    only: &[crate::cli_args::BaselineKindArg],
) -> Vec<fallow_engine::baseline::BaselineKind> {
    use fallow_engine::baseline::BaselineKind;
    [
        BaselineKind::DeadCode,
        BaselineKind::Health,
        BaselineKind::Duplication,
    ]
    .into_iter()
    .filter(|kind| only.iter().any(|arg| BaselineKind::from(*arg) == *kind))
    .collect()
}

fn missing_targets_message(only: &[fallow_engine::baseline::BaselineKind]) -> String {
    use fallow_engine::baseline::BaselineKind;

    if only.is_empty() {
        return "no baseline to prune. Set `baselines.dead_code`, `baselines.health` or `baselines.duplication` in the config, or pass --dead-code-baseline, --health-baseline or --duplication-baseline".to_owned();
    }
    let selected = only
        .iter()
        .map(|kind| kind.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let config_keys: Vec<&str> = only
        .iter()
        .map(|kind| match kind {
            BaselineKind::DeadCode => "`baselines.dead_code`",
            BaselineKind::Health => "`baselines.health`",
            BaselineKind::Duplication => "`baselines.duplication`",
        })
        .collect();
    let flags: Vec<&str> = only
        .iter()
        .map(|kind| match kind {
            BaselineKind::DeadCode => "--dead-code-baseline",
            BaselineKind::Health => "--health-baseline",
            BaselineKind::Duplication => "--duplication-baseline",
        })
        .collect();
    format!(
        "no baseline to prune for --only-analyses {selected}. Set {} in the config, or pass {}",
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

/// Reject an explicit `--<kind>-baseline` flag whose kind `--only-analyses` excludes.
fn conflicting_baseline_flag(
    only: &[fallow_engine::baseline::BaselineKind],
    [dead_code, health, duplication]: [&Option<PathBuf>; 3],
) -> Option<String> {
    use fallow_engine::baseline::BaselineKind;
    if only.is_empty() {
        return None;
    }
    [
        (BaselineKind::DeadCode, dead_code),
        (BaselineKind::Health, health),
        (BaselineKind::Duplication, duplication),
    ]
    .into_iter()
    .find_map(|(kind, flag)| {
        (flag.is_some() && !only.contains(&kind)).then(|| {
            format!(
                "--{}-baseline cannot be used when --only-analyses excludes `{}`",
                kind.as_str(),
                kind.as_str()
            )
        })
    })
}
