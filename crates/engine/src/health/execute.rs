//! Command-neutral health analysis execution.
//!
//! This module owns the health pipeline (scoring, hotspots, targets, grouping,
//! coverage gaps, vital signs, report assembly) so that the CLI and the
//! programmatic API can both run health analysis without the CLI orchestration
//! layer. CLI-only concerns (config loading, telemetry sinks, the runtime
//! coverage sidecar, ownership-resolver construction, and error rendering) are
//! threaded in through the [`HealthSeams`] carrier and the typed result.

use crate::health::core_pipeline::HealthPreparedCoreFlags;
use std::time::Instant;

use super::{HealthError, HealthExecutionOptions, HealthSeams};

use super::core_pipeline::{
    HealthCoreSectionsInput, HealthPreparedCore, prepare_health_core_sections,
};
use super::css_analytics::HealthDeltaMode;
use super::output_build::{
    HealthOutputContext, HealthOutputContextInput, build_health_output_parts,
    prepare_health_output_context,
};
use super::pipeline::{
    HealthPipelineInputs, HealthPipelineRunInputs, HealthPipelineTimings, HealthScopeInputs,
};
use super::result::{HealthFinalizeInput, finalize_health_result};
use super::scope::prepare_health_scope;

pub type HealthOptions<'a> = HealthExecutionOptions<'a>;

/// Typed health analysis result generic over the CLI-owned grouping resolver.
pub type HealthResultGeneric<R> = super::HealthAnalysisResult<R>;

/// Run the command-neutral health pipeline with an optional in-memory delta
/// capture or replay mode for `fallow audit`.
///
/// # Errors
///
/// Returns a [`HealthError`] if the input is invalid or analysis fails.
pub fn execute_health_inner_with_delta<'a, R: super::HealthGroupResolver>(
    opts: &HealthOptions<'a>,
    input: HealthPipelineInputs,
    scope_inputs: HealthScopeInputs<'a, R>,
    seams: &HealthSeams<'_>,
    delta_mode: Option<HealthDeltaMode<'a>>,
) -> Result<(HealthResultGeneric<R>, fallow_output::BaselineMode), HealthError> {
    execute_health_inner_impl(opts, input.into(), scope_inputs, seams, delta_mode)
}

pub(super) fn execute_health_inner_shared<'a, R, M>(
    opts: &HealthOptions<'a>,
    input: HealthPipelineRunInputs<M>,
    scope_inputs: HealthScopeInputs<'a, R>,
    seams: &HealthSeams<'_>,
) -> Result<HealthResultGeneric<R>, HealthError>
where
    R: super::HealthGroupResolver,
    M: AsRef<[fallow_types::extract::ModuleInfo]>,
{
    execute_health_inner_impl(opts, input, scope_inputs, seams, None).map(|(analysis, _)| analysis)
}

fn execute_health_inner_impl<'a, R, M>(
    opts: &HealthOptions<'a>,
    input: HealthPipelineRunInputs<M>,
    scope_inputs: HealthScopeInputs<'a, R>,
    seams: &HealthSeams<'_>,
    delta_mode: Option<HealthDeltaMode<'a>>,
) -> Result<(HealthResultGeneric<R>, fallow_output::BaselineMode), HealthError>
where
    R: super::HealthGroupResolver,
    M: AsRef<[fallow_types::extract::ModuleInfo]>,
{
    let start = Instant::now();
    let HealthPipelineRunInputs {
        mut config,
        files,
        modules,
        config_ms,
        discover_ms,
        parse_ms,
        parse_cpu_ms,
        shared_parse,
        pre_computed_analysis,
        dead_code_results,
        styling_artifacts,
        pre_computed_duplication,
        workspaces,
        mut workspace_diagnostics,
    } = input;
    workspace_diagnostics.extend(crate::requested_rule_off::health_run_diagnostics(
        &config,
        opts,
        &files,
        modules.as_ref(),
    ));
    apply_selection(opts, &mut config);
    let modules = modules.as_ref();
    let timings = HealthPipelineTimings {
        config: config_ms,
        discover: discover_ms,
        parse: parse_ms,
        parse_cpu: parse_cpu_ms,
        shared_parse,
    };

    // Drop health-stage diagnostics from a previous run over this root (a
    // watch-mode rerun, a long-lived engine session, the base pass of `fallow
    // audit`) BEFORE the pipeline re-records this run's, so a fixed CODEOWNERS
    // or an unshallowed clone does not leave a stale entry (issue #2689).
    // Skip clearing in replay mode because the base audit pass runs against
    // `config.root` after HEAD and must not wipe HEAD's diagnostics.
    if !delta_mode.as_ref().is_some_and(HealthDeltaMode::is_replay) {
        fallow_config::clear_health_stage_diagnostics(&config);
    }

    let scope = prepare_health_scope(opts, &config, &files, scope_inputs);

    let HealthPreparedCore {
        measured,
        mut findings_data,
        analysis_data,
        derived_sections,
        vital_data,
        flags,
    } = prepare_health_core_sections(HealthCoreSectionsInput {
        opts,
        config: &config,
        workspaces: &workspaces,
        files: &files,
        modules,
        scope: &scope,
        pre_computed_analysis,
        pre_computed_duplication,
        seams,
        source_overrides: delta_mode.as_ref().and_then(HealthDeltaMode::base_sources),
    })?;
    let report_coverage_gaps = flags.contains(HealthPreparedCoreFlags::REPORT_COVERAGE_GAPS);
    let enforce_coverage_gaps = flags.contains(HealthPreparedCoreFlags::ENFORCE_COVERAGE_GAPS);
    let has_istanbul_coverage = flags.contains(HealthPreparedCoreFlags::HAS_ISTANBUL_COVERAGE);
    let needs_file_scores = flags.contains(HealthPreparedCoreFlags::NEEDS_FILE_SCORES);

    let saved_baseline_mode = findings_data.loaded_baseline.as_ref().map_or_else(
        fallow_output::BaselineMode::default,
        crate::baseline::HealthBaselineData::saved_mode,
    );
    let baseline = findings_data.loaded_baseline.take();
    let HealthOutputContext { build, sections } =
        prepare_health_output_context(HealthOutputContextInput {
            config: &config,
            modules,
            scope: &scope,
            needs_file_scores,
            report_coverage_gaps,
            has_istanbul_coverage,
            findings_data,
            analysis_data,
            derived_sections,
            vital_data,
            timings,
            workspaces: &workspaces,
            start: &start,
        });

    let mut output = build_health_output_parts(opts, &build, sections)?;
    let rows = &mut output.report.findings;
    measured.annotate(rows, baseline.as_ref(), &config, opts.flags);

    let analysis = finalize_health_result(HealthFinalizeInput {
        opts,
        config,
        files: &files,
        modules,
        scope,
        output,
        elapsed: start.elapsed(),
        should_fail_on_coverage_gaps: enforce_coverage_gaps,
        dead_code_results: dead_code_results.as_ref(),
        styling_artifacts: styling_artifacts.as_deref(),
        workspaces: &workspaces,
        workspace_diagnostics,
        delta_mode,
    });
    Ok((analysis, saved_baseline_mode))
}

#[cfg(test)]
#[path = "execute_tests.rs"]
mod execute_tests;

fn apply_selection(options: &HealthOptions<'_>, config: &mut fallow_config::ResolvedConfig) {
    use fallow_config::Severity;
    use fallow_types::rules::Rule;
    let selected = options.selection.selected();
    let flag = options
        .flags
        .contains(super::HealthExecutionFlags::COVERAGE_GAPS);
    for (rule, level) in [
        (Rule::UntestedFile, config.rules.untested_file),
        (Rule::UntestedExport, config.rules.untested_export),
    ] {
        let requested = flag || options.selection.explicit().contains(rule);
        config.rules.explicitly_disabled.insert_if(
            rule,
            !selected.contains(rule) || (level == Severity::Off && !requested),
        );
    }
    macro_rules! select {
        ($($rule:ident => $field:ident,)*) => {$(
            if !selected.contains(Rule::$rule) {
                config.rules.$field=Severity::Off;
                for entry in &mut config.overrides {entry.rules.$field=Some(Severity::Off);}
            }
        )*};
    }
    select! {
        HighCyclomaticComplexity=>complexity_cyclomatic,
        HighCognitiveComplexity=>complexity_cognitive,
        HighCrapScore=>complexity_crap,
        LongFile=>complexity_file_lines,
        InvalidThresholdOverride=>invalid_threshold_override,
        UntestedFile=>untested_file,
        UntestedExport=>untested_export,
        CssTokenDrift=>css_token_drift,
        CssSelectorComplexity=>css_selector_complexity,
        CssDuplicateBlock=>css_duplicate_block,
        CssBrokenReference=>css_broken_reference,
        CssDeadSurface=>css_dead_surface,
    }
}
