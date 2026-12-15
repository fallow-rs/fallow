//! The runtime coverage step of `fallow security --runtime-coverage`.
//!
//! The step runs the health analysis over the files and modules of the
//! dead-code analysis of the security run, and returns the runtime coverage
//! report that ranks the security candidates.

use fallow_engine::health::HealthExecutionFlags;
use std::path::Path;
use std::process::ExitCode;

use fallow_output::RuntimeCoverageReport;
use fallow_types::discover::DiscoveredFile;
use fallow_types::extract::ModuleInfo;

use super::SecurityOptions;
use crate::health::HealthOptions;

/// The runtime coverage report of the capture at `path`, over the files and
/// modules of the dead-code analysis of the run.
pub(super) fn analyze_security_runtime(
    opts: &SecurityOptions<'_>,
    path: &Path,
    modules: Vec<ModuleInfo>,
    files: Vec<DiscoveredFile>,
    analysis_output: fallow_engine::dead_code::DeadCodeAnalysisArtifacts,
) -> Result<Option<RuntimeCoverageReport>, ExitCode> {
    let runtime_coverage = fallow_engine::health::RuntimeCoverageOptions {
        path: path.to_owned(),
        min_invocations_hot: opts.min_invocations_hot,
        min_observation_volume: None,
        low_traffic_threshold: None,
    };
    let health_opts = security_runtime_health_options(opts, runtime_coverage);
    let (config, config_ms) = security_runtime_health_config(opts, &health_opts)?;
    let result = crate::health::execute_health_with_shared_parse_and_config(
        &health_opts,
        fallow_engine::health::HealthSharedParseData {
            files,
            modules: modules.into(),
            dead_code_results: None,
            workspaces: Vec::new(),
            analysis_output: Some(analysis_output),
        },
        None,
        config,
        config_ms,
    )?;
    Ok(result.analysis.report.runtime_coverage)
}

/// The config of the runtime coverage step of `fallow security`: the config
/// of the dead-code analysis of the run. The step reuses the files and
/// modules of that analysis, so it uses the same production mode. The config
/// also keeps the environment of the run, for example `FALLOW_CACHE_DIR`.
fn security_runtime_health_config(
    opts: &SecurityOptions<'_>,
    health_opts: &HealthOptions<'_>,
) -> Result<(fallow_config::ResolvedConfig, f64), ExitCode> {
    let runnable = crate::cli_production::dead_code_runnable(opts.run, opts.output)?;
    crate::health::load_health_config_in(health_opts, runnable)
}

/// Build the `HealthOptions` used to compute runtime coverage context for
/// security findings (complexity/hotspot/ownership all disabled), in the
/// production mode of the dead-code analysis of the run.
fn security_runtime_health_options<'a>(
    opts: &SecurityOptions<'a>,
    runtime_coverage: fallow_engine::health::RuntimeCoverageOptions,
) -> HealthOptions<'a> {
    let production = *opts
        .run
        .production(fallow_config::PlannedAnalysis::DeadCode)
        .value();
    HealthOptions {
        root: opts.root,
        config_path: opts.run.config_file().value(),
        output: opts.output,
        flags: HealthExecutionFlags::empty()
            .with_value(HealthExecutionFlags::NO_CACHE, opts.no_cache)
            .with_value(HealthExecutionFlags::QUIET, opts.quiet)
            .with_value(HealthExecutionFlags::PRODUCTION, production)
            .with_value(
                HealthExecutionFlags::ALLOW_REMOTE_EXTENDS,
                opts.allow_remote_extends,
            )
            .with_value(
                HealthExecutionFlags::USE_SHARED_DIFF_INDEX,
                opts.use_shared_diff_index,
            ),
        threads: opts.threads,
        thresholds: fallow_engine::health::HealthThresholdOverrides::default(),
        top: None,
        sort: fallow_engine::health::HealthSort::Cyclomatic,
        production_override: Some(production),
        changed_since: opts.changed_since,
        changed_files: None,
        diff_index: None,
        workspace: opts.workspace,
        changed_workspaces: opts.changed_workspaces,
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
        scope: opts.scope.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_config::OutputFormat;

    /// A security run of `root` with `env` as the environment of the run.
    fn run_with_env(
        root: &Path,
        env: &[(&str, &str)],
    ) -> &'static fallow_engine::resolved_run::ResolvedRun {
        use clap::Parser as _;
        let root_arg = root.display().to_string();
        let cli = crate::cli_args::Cli::try_parse_from(["fallow", "security", "--root", &root_arg])
            .expect("argv parses");
        let env = fallow_config::EnvSnapshot::from_pairs(env, None);
        let inputs =
            crate::run_inputs::command_run_inputs(&cli, env).expect("security resolves a run");
        let run = fallow_engine::resolved_run::resolve_run(&inputs).expect("fixture run");
        Box::leak(Box::new(run))
    }

    #[test]
    fn runtime_health_step_reads_the_cache_dir_of_the_run() {
        let root = super::super::tests::leak_fixture_root();
        let cache = tempfile::tempdir().expect("tempdir");
        let cache_dir = cache.path().join("run-cache");
        let cache_arg = cache_dir.display().to_string();
        let mut opts = super::super::tests::run_opts(&root, OutputFormat::Json, false);
        opts.run = run_with_env(&root, &[("FALLOW_CACHE_DIR", &cache_arg)]);
        let runtime_coverage = fallow_engine::health::RuntimeCoverageOptions {
            path: root.join("coverage.json"),
            min_invocations_hot: opts.min_invocations_hot,
            min_observation_volume: None,
            low_traffic_threshold: None,
        };
        let health_opts = security_runtime_health_options(&opts, runtime_coverage);

        let (config, _) =
            security_runtime_health_config(&opts, &health_opts).expect("health config loads");

        assert_eq!(config.cache_dir, cache_dir);
    }
}
