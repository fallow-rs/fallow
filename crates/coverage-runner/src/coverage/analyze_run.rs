//! The resolved runs of `fallow coverage analyze`.

use crate::coverage::RunContextFlags;
use crate::coverage::analyze::AnalyzeArgsFlags;
use fallow_engine::health::HealthExecutionFlags;
use fallow_engine::programmatic::{SessionDeadCode, run_dead_code};
use std::process::ExitCode;

use fallow_config::OutputFormat;
use fallow_engine::resolved_run::{ResolvedRun, Runnable};

use super::AnalyzeArgs;
use crate::coverage::RunContext;
use crate::error::emit_input_error;
use crate::health::HealthOptions;

/// One dead-code analysis run, kept together with the session so callers can
/// still read the resolved root and config after the artifacts are produced.
pub(super) struct StaticAnalysisRun {
    pub(super) session: fallow_engine::programmatic::AnalysisSession,
    pub(super) artifacts: fallow_engine::dead_code::DeadCodeAnalysisArtifacts,
}

/// The run of a static analysis. `production` is a given production mode;
/// `None` lets the `--production` flag and then the config decide.
pub(super) fn static_run(
    ctx: &RunContext<'_>,
    production: Option<bool>,
) -> Result<ResolvedRun, ExitCode> {
    ctx.resolve(|inputs| {
        if let Some(value) = production {
            inputs.production = Some(fallow_types::sourced::Given {
                value,
                origin: fallow_types::sourced::Origin::Flag("--production"),
            });
        }
    })
    .map_err(|message| emit_input_error(&message, ctx.output))
}

/// The run of the command line, with the side effects of the config load.
pub(super) fn command_run(ctx: &RunContext<'_>, production: bool) -> Result<ResolvedRun, ExitCode> {
    let run = static_run(ctx, production.then_some(true))?;
    crate::callbacks::resolved(
        &run,
        ctx.config_path.as_deref(),
        ctx.output,
        ctx.flags.contains(RunContextFlags::QUIET),
    );
    Ok(run)
}

/// Run dead-code analysis over the project in the production mode of `run`.
pub(super) fn run_static_analysis(
    run: &ResolvedRun,
    output: OutputFormat,
) -> Result<StaticAnalysisRun, ExitCode> {
    let session = crate::cli_production::dead_code_runnable(run, output)?.open_session();
    let artifacts = run_dead_code(SessionDeadCode::health(&session))
        .map(fallow_engine::dead_code::SharedDeadCodeAnalysisArtifacts::into_owned)
        .map_err(|err| emit_input_error(&format!("analysis failed: {err}"), output))?;
    Ok(StaticAnalysisRun { session, artifacts })
}

/// The health result of a local `coverage analyze` run, in the production
/// mode of the dead-code analysis of the run.
pub(super) fn local_health(
    args: &AnalyzeArgs,
    ctx: &RunContext<'_>,
    runtime_coverage: fallow_engine::health::RuntimeCoverageOptions,
) -> Result<crate::health::HealthResult, ExitCode> {
    let run = command_run(ctx, args.flags.contains(AnalyzeArgsFlags::PRODUCTION))?;
    let (options, dead_code) = local_health_inputs(args, ctx, runtime_coverage, &run)?;
    crate::health::execute_health_in(&options, dead_code)
}

/// The health options of a local `coverage analyze` run and the dead-code
/// analysis of `run`. The options use the production mode of that analysis.
pub(super) fn local_health_inputs<'a, 'run>(
    args: &AnalyzeArgs,
    ctx: &RunContext<'a>,
    runtime_coverage: fallow_engine::health::RuntimeCoverageOptions,
    run: &'run ResolvedRun,
) -> Result<(HealthOptions<'a>, Runnable<'run>), ExitCode> {
    let dead_code = crate::cli_production::dead_code_runnable(run, ctx.output)?;
    let mut options = local_health_options(args, ctx, runtime_coverage);
    options.flags = options.flags.with_value(
        HealthExecutionFlags::PRODUCTION,
        *dead_code.production().value(),
    );
    Ok((options, dead_code))
}

/// Build the `HealthOptions` for a local `coverage analyze` run. Complexity,
/// hotspots and gates are off, so the run reads only the runtime coverage.
fn local_health_options<'a>(
    args: &AnalyzeArgs,
    ctx: &RunContext<'a>,
    runtime_coverage: fallow_engine::health::RuntimeCoverageOptions,
) -> HealthOptions<'a> {
    HealthOptions {
        selection: fallow_types::finding_filter_set::Selection::default(),
        root: ctx.root,
        config_path: ctx.config_path,
        output: ctx.output,
        flags: fallow_types::flag_set!(HealthExecutionFlags {
            NO_CACHE: ctx.flags.contains(RunContextFlags::NO_CACHE),
            QUIET: ctx.flags.contains(RunContextFlags::QUIET),
            PRODUCTION: args.flags.contains(AnalyzeArgsFlags::PRODUCTION),
            ALLOW_REMOTE_EXTENDS: ctx.flags.contains(RunContextFlags::ALLOW_REMOTE_EXTENDS),
            USE_SHARED_DIFF_INDEX: true,
            EXPLAIN: ctx.flags.contains(RunContextFlags::EXPLAIN),
        }),
        threads: ctx.threads,
        thresholds: fallow_engine::health::HealthThresholdOverrides::default(),
        top: args.top,
        sort: fallow_engine::health::HealthSort::Cyclomatic,
        production_override: Some(args.flags.contains(AnalyzeArgsFlags::PRODUCTION)),
        changed_since: None,
        changed_files: None,
        diff_index: None,
        workspace: None,
        changed_workspaces: None,
        baseline: None,
        save_baseline: None,
        baseline_mode: fallow_engine::baseline::HealthBaselineMode::default(),
        ownership_emails: None,
        effort: None,
        gates: fallow_engine::health::HealthGateOptions::default(),
        since: None,
        min_commits: None,
        save_snapshot: None,
        coverage_inputs: fallow_engine::health::HealthCoverageInputs::default(),
        runtime_coverage: Some(runtime_coverage),
        churn_file: None,
        analysis_identity: fallow_types::semantic::SemanticAnalysisIdentity::default(),
        group_by: None,
        group_filter: None,
        trend_from: None,
        scope: None,
    }
}

#[cfg(test)]
mod tests {
    /// A build directory that links out of the project is not scanned for
    /// source maps.
    #[test]
    #[cfg(unix)]
    fn source_map_dir_scan_skips_a_build_dir_link_out_of_the_project() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("project");
        let outside = dir.path().join("elsewhere");
        std::fs::create_dir_all(&root).expect("mkdir");
        std::fs::create_dir_all(&outside).expect("mkdir");
        std::fs::write(outside.join("app.js.map"), "{}").expect("write");
        std::os::unix::fs::symlink(&outside, root.join("dist")).expect("link");

        assert_eq!(super::super::find_local_source_map_dir(&root), None);
    }
}
