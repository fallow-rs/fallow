//! The runtime coverage step of `fallow security --runtime-coverage`.
//!
//! The step runs the health analysis over the files and modules of the
//! dead-code analysis of the security run, and returns the runtime coverage
//! report that ranks the security candidates.

use super::{
    PreparedSecurity, ProgrammaticError, ProgrammaticResult, SecurityRuntime, SecurityScope,
};
use crate::health::{
    HealthError, HealthExecutionFlags, HealthExecutionOptions, HealthPipelineInputs,
    HealthScopeInputs, HealthSeams, NoGroupResolver,
};
use fallow_output::RuntimeCoverageReport;
use fallow_types::{discover::DiscoveredFile, extract::ModuleInfo};

pub(super) fn analyze_security_runtime(
    opts: &PreparedSecurity<'_>,
    runtime: &SecurityRuntime<'_>,
    modules: Vec<ModuleInfo>,
    files: Vec<DiscoveredFile>,
    analysis_output: crate::dead_code::DeadCodeAnalysisArtifacts,
    scope: SecurityScope,
) -> ProgrammaticResult<Option<RuntimeCoverageReport>> {
    let runnable = super::run::runnable(opts.run, fallow_config::PlannedAnalysis::DeadCode)?;
    let config = runnable.config();
    let health_opts =
        security_runtime_health_options(opts, runtime.coverage.clone(), config, scope.path);
    let inputs = HealthPipelineInputs {
        config: config.clone(),
        files,
        modules: modules.into(),
        config_ms: 0.0,
        discover_ms: 0.0,
        parse_ms: 0.0,
        parse_cpu_ms: 0.0,
        shared_parse: true,
        pre_computed_analysis: Some(analysis_output),
        dead_code_results: None,
        styling_artifacts: None,
        pre_computed_duplication: None,
        workspaces: runnable.workspaces().to_vec(),
        workspace_diagnostics: fallow_config::workspace_diagnostics_for(config),
    };
    let scope = HealthScopeInputs::<NoGroupResolver> {
        changed_files: scope.changed,
        diff_index: opts.diff,
        ws_roots: scope.roots,
        group_resolver: None,
    };
    let seams = HealthSeams {
        runtime_coverage_provider: Some(runtime.provider),
        note_graph_structure: &|modules, edges| opts.host.note_graph_structure(modules, edges),
    };
    let (result, _) =
        crate::programmatic::execute_health_pipeline(&health_opts, inputs, scope, &seams, None)
            .map_err(|error| match error {
                HealthError::Message {
                    message,
                    exit_code,
                    code,
                } => {
                    let err = ProgrammaticError::new(message, exit_code);
                    match code {
                        Some(code) => err.with_code(code),
                        None => err,
                    }
                }
                HealthError::Printed(code) => {
                    ProgrammaticError::new("runtime coverage failed", code)
                        .with_code("FALLOW_ALREADY_REPORTED")
                }
            })?;
    opts.host
        .note_health(&result.report, result.coverage_gaps_has_findings);
    Ok(result.report.runtime_coverage)
}

fn security_runtime_health_options<'a>(
    opts: &'a PreparedSecurity<'_>,
    runtime_coverage: crate::health::RuntimeCoverageOptions,
    config: &fallow_config::ResolvedConfig,
    scope: Option<std::path::PathBuf>,
) -> HealthExecutionOptions<'a> {
    let production = *opts
        .run
        .production(fallow_config::PlannedAnalysis::DeadCode)
        .value();
    HealthExecutionOptions {
        selection: fallow_types::finding_filter_set::Selection::default(),
        root: opts.root(),
        config_path: opts.run.config_file().value(),
        output: config.output,
        flags: fallow_types::flag_set!(HealthExecutionFlags {
            NO_CACHE: config.no_cache(),
            QUIET: config.quiet(),
            PRODUCTION: production,
            ALLOW_REMOTE_EXTENDS: opts.options.analysis.allow_remote_extends,
        }),
        threads: opts.options.analysis.threads.unwrap_or(config.threads),
        thresholds: crate::health::HealthThresholdOverrides::default(),
        top: None,
        sort: crate::health::HealthSort::Cyclomatic,
        production_override: Some(production),
        changed_since: opts.changed_since,
        changed_files: None,
        diff_index: None,
        workspace: opts.options.analysis.workspace.as_deref(),
        changed_workspaces: opts.options.analysis.changed_workspaces.as_deref(),
        baseline: None,
        save_baseline: None,
        baseline_mode: crate::baseline::HealthBaselineMode::default(),
        ownership_emails: None,
        effort: None,
        gates: crate::health::HealthGateOptions::default(),
        since: None,
        min_commits: None,
        save_snapshot: None,
        coverage_inputs: crate::health::HealthCoverageInputs::default(),
        runtime_coverage: Some(runtime_coverage),
        churn_file: None,
        analysis_identity: fallow_types::semantic::SemanticAnalysisIdentity::default(),
        group_by: None,
        group_filter: None,
        trend_from: None,
        scope,
    }
}

#[cfg(test)]
fn runtime_config(
    run: &crate::resolved_run::ResolvedRun,
) -> ProgrammaticResult<&fallow_config::ResolvedConfig> {
    Ok(super::run::runnable(run, fallow_config::PlannedAnalysis::DeadCode)?.config())
}

#[cfg(test)]
mod tests {
    use fallow_config::{CommandKind, PlannedAnalysis, SelectionInput, Surface};

    #[test]
    fn runtime_health_step_reads_the_cache_dir_of_the_run() {
        let root = tempfile::tempdir().expect("project");
        let cache_dir = root.path().join("run-cache");
        let cache_arg = cache_dir.display().to_string();
        let run = crate::resolved_run::testing::ResolvedRunBuilder::new(root.path())
            .surface(Surface::Cli)
            .command(
                CommandKind::Security,
                SelectionInput::Single(PlannedAnalysis::DeadCode),
            )
            .env(&[("FALLOW_CACHE_DIR", &cache_arg)])
            .build();
        let config = super::runtime_config(&run).expect("health config loads");
        assert_eq!(config.cache_dir, cache_dir);
    }
}
