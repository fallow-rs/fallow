//! The engine options that `fallow health` builds from its parsed arguments.

use std::process::ExitCode;

use crate::error::emit_input_error;

pub(super) fn health_threshold_overrides(
    args: &super::HealthDispatchArgs<'_>,
) -> fallow_engine::health::HealthThresholdOverrides {
    fallow_engine::health::HealthThresholdOverrides {
        max_cyclomatic: args.max_cyclomatic,
        max_cognitive: args.max_cognitive,
        max_crap: args.max_crap,
        max_file_lines: args.max_file_lines,
    }
}

pub(super) fn health_gate_options(
    args: &super::HealthDispatchArgs<'_>,
) -> fallow_engine::health::HealthGateOptions {
    fallow_engine::health::HealthGateOptions {
        min_score: args.min_score,
        min_severity: args.min_severity,
        report_only: args.report_only,
        fail_on_stale_baseline: args.fail_on_stale_baseline,
        fail_on_parse_error: args.fail_on_parse_error,
        stale_threshold_override: args.stale_threshold_override,
        fail_on_issues: false,
        fail_on_unmatched_coverage: args.fail_on_unmatched_coverage,
    }
}

/// The choice of the stale-threshold-override flags: a level, off, or `None`
/// to leave the choice to the config key.
pub(super) fn stale_threshold_override_choice(
    level: Option<crate::cli_args::StaleThresholdOverrideLevelArg>,
    off: bool,
) -> Option<fallow_config::FailOnStaleThresholdOverride> {
    if off {
        return Some(fallow_config::FailOnStaleThresholdOverride::Enabled(false));
    }
    level.map(|level| fallow_config::FailOnStaleThresholdOverride::Level(level.to_config()))
}

pub(super) fn health_coverage_inputs<'a>(
    args: &super::HealthDispatchArgs<'_>,
    coverage_inputs: &'a super::ResolvedHealthCoverageInputs,
) -> fallow_engine::health::HealthCoverageInputs<'a> {
    fallow_engine::health::HealthCoverageInputs {
        coverage: coverage_inputs.coverage.as_deref(),
        coverage_root: coverage_inputs.coverage_root.as_deref(),
        coverage_relocated: false,
        crap_coverage: args.crap_coverage,
    }
}

pub(super) fn validate_health_report_only_gate(
    report_only: bool,
    min_score: Option<f64>,
    min_severity: Option<fallow_output::FindingSeverity>,
    output: fallow_config::OutputFormat,
) -> Result<(), ExitCode> {
    if report_only && (min_score.is_some() || min_severity.is_some()) {
        return Err(emit_input_error(
            "--report-only cannot be combined with --min-score or --min-severity. \
             --report-only always exits 0; drop it to gate on score/severity, or \
             drop the gate flags to stay advisory.",
            output,
        ));
    }

    Ok(())
}
