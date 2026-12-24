//! The engine options that `fallow health` builds from its parsed arguments.

use crate::dispatch::HealthDispatchArgsFlags;
use fallow_engine::health::HealthGateFlags;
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
        flags: fallow_types::flag_set!(HealthGateFlags {
            REPORT_ONLY: args.flags.contains(HealthDispatchArgsFlags::REPORT_ONLY),
            FAIL_ON_STALE_BASELINE: args
                .flags
                .contains(HealthDispatchArgsFlags::FAIL_ON_STALE_BASELINE),
            FAIL_ON_PARSE_ERROR: args
                .flags
                .contains(HealthDispatchArgsFlags::FAIL_ON_PARSE_ERROR),
            FAIL_ON_UNMATCHED_COVERAGE: args
                .flags
                .contains(HealthDispatchArgsFlags::FAIL_ON_UNMATCHED_COVERAGE),
        }),
        stale_threshold_override: args.stale_threshold_override,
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
        crap_coverage: args.crap_coverage.map_or(
            fallow_engine::health::CrapCoverageChoice::Config,
            fallow_engine::health::CrapCoverageChoice::Option,
        ),
    }
}
