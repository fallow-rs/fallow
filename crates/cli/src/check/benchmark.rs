//! The dead-code JSON report that the CLI benchmarks render.

use super::*;
use crate::check::CheckFlags;

pub fn benchmark_dead_code_json(
    root: &std::path::Path,
    threads: usize,
) -> Result<(usize, usize), ExitCode> {
    let config_path = None;
    let run =
        crate::cli_production::benchmark_run(root, fallow_config::CommandKind::DeadCode, threads)?;
    let dead_code = crate::cli_production::dead_code_runnable(&run, OutputFormat::Json)?;
    let filters = FindingFilters {
        architecture_selection: ArchitectureSelection::Exclude,
        ..FindingFilters::default()
    };
    let trace_opts = TraceOptions {
        trace_export: None,
        trace_file: None,
        trace_dependency: None,
        impact_closure: None,
        symbol_impact: None,
        performance: false,
    };
    let result = execute_check(&CheckOptions {
        root,
        config_path: &config_path,
        output: OutputFormat::Json,
        json_style: crate::json_style::JsonStyle::Compact,
        flags: CheckFlags::QUIET.with(CheckFlags::USE_SHARED_DIFF_INDEX),
        filters: &filters,
        changed_since: None,
        changed_files: None,
        change_scope_owner: fallow_engine::change_scope::ChangeScopeOwner::Run,
        diff_index: None,
        baseline: None,
        save_baseline: None,
        sarif_file: None,
        run: dead_code,
        workspace: None,
        changed_workspaces: None,
        group_by: None,
        type_aware: None,
        type_aware_config_override: None,
        type_aware_projects: &[],
        type_aware_require: None,
        trace_opts: &trace_opts,
        top: None,
        file: &[],
        scope: None,
        finding_ids: None,
        regression_opts: RegressionOpts {
            fail_on_regression: false,
            tolerance: crate::regression::Tolerance::Absolute(0),
            args: crate::regression::RegressionArgs::default(),
            regression_baseline_file: None,
            save_target: crate::regression::SaveRegressionTarget::None,
            scoped: false,
            quiet: true,
            output: OutputFormat::Json,
        },
        handover: crate::check::RunHandover::default(),
        analysis_snapshot: fallow_config::AnalysisSnapshot::Current,
        surface: CheckSurface::DeadCode,
    })?;
    let rendered = report::render_check_json(&report::CheckJsonRenderInput {
        package_baselines: &result.package_baselines,
        results: &result.results,
        root: &result.config.root,
        elapsed: result.elapsed,
        type_aware: result.type_aware_meta.as_ref(),
        regression: result.regression.as_ref(),
        baseline_matched: result.baseline_matched,
        baseline_staleness: envelope_baseline_staleness(&result),
        gate_outcomes: None,
        config_fixable: result
            .flags
            .contains(crate::check::CheckResultFlags::CONFIG_FIXABLE),
        production: result.config.production(),
        workspace_diagnostics: &result.workspace_diagnostics,
        json_style: crate::json_style::JsonStyle::Compact,
    })
    .map_err(|_| exit_invalid_input())?;
    Ok((result.results.total_findings(), rendered.len()))
}
