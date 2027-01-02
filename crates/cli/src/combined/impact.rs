use fallow_config::PlannedAnalysis;
use fallow_engine::resolved_run::AnalysisSlot;

use crate::audit::AuditAnalysisSelection;
use crate::audit::AuditAnalysisSelectionFlags;
use crate::check::CheckResult;
use crate::combined::CombinedFlags;
use crate::duplication::DuplicationResult;
use crate::health::HealthResult;

use super::CombinedOptions;

pub(super) fn record_combined_cache_state(
    opts: &CombinedOptions<'_>,
    check_result: Option<&CheckResult>,
) {
    if opts.flags.contains(CombinedFlags::NO_CACHE) {
        crate::run_facts::observe(|facts| facts.note_cache_state_unknown());
        return;
    }

    let Some(timings) = check_result.and_then(|check| check.timings.as_ref()) else {
        crate::run_facts::observe(|facts| facts.note_cache_state_unknown());
        return;
    };

    crate::run_facts::observe(|facts| {
        facts.note_cache_state(timings.cache_hits, timings.cache_misses);
    });
}

/// Whether this combined invocation is a true WHOLE-PROJECT run, the only shape
/// allowed to write the Impact project track. Every narrowing that would make
/// the counts not a stable whole-project denominator disqualifies it:
/// - the selection of analyses is not full by
///   [`AuditAnalysisSelection::records_impact`], the rule that `fallow audit`
///   also uses. `duplication_off_in_config` is true when
///   `duplication.enabled: false` is in the config, whatever `--only-analyses` and
///   `--skip-analyses` select;
/// - any scope narrowing (`--changed-since` / `--workspace` /
///   `--changed-workspaces` / a positional path / `workspaces.changedSince`):
///   a subset count;
/// - a process-wide diff filter is active (`--diff-file` / `--diff-stdin`,
///   read from the shared cache, NOT a `CombinedOptions` field): diff-scoped;
/// - production mode (global or per-analysis): a different finding denominator
///   that must not interleave with default-mode records.
pub(super) fn is_whole_project_run(
    opts: &CombinedOptions<'_>,
    duplication_off_in_config: bool,
) -> bool {
    let all_analyses = AuditAnalysisSelection {
        flags: fallow_types::flag_set!(AuditAnalysisSelectionFlags {
            DEAD_CODE: opts.flags.contains(CombinedFlags::RUN_CHECK),
            HEALTH: opts.flags.contains(CombinedFlags::RUN_HEALTH),
            DUPLICATION: opts.flags.contains(CombinedFlags::RUN_DUPLICATION),
            DUPLICATION_OFF_IN_CONFIG: duplication_off_in_config,
        }),
        architecture: opts.architecture,
    }
    .records_impact();
    let no_scope_narrowing = opts.changed_since.is_none()
        && opts.workspace.is_none()
        && opts.changed_workspaces.is_none()
        && opts.scope.is_none();
    let no_diff_filter = crate::report::ci::diff_filter::shared_diff_index().is_none();
    let no_production = !opts.flags.contains(CombinedFlags::PRODUCTION)
        && opts.production_dead_code != Some(true)
        && opts.production_health != Some(true)
        && opts.production_duplication != Some(true);
    all_analyses
        && no_scope_narrowing
        && no_diff_filter
        && no_production
        && !uses_package_baselines(opts)
}

/// Whether `workspaces.changedSince` limits the findings of a package to its
/// changed files.
fn uses_package_baselines(opts: &CombinedOptions<'_>) -> bool {
    let AnalysisSlot::Runs(dead_code) = opts.run.analysis(PlannedAnalysis::DeadCode) else {
        return false;
    };
    !opts.flags.contains(CombinedFlags::NO_PACKAGE_BASELINES)
        && !dead_code.config().workspace_changed_since.is_empty()
}

/// Whether a baseline hides findings of the run. The run still adds its counts
/// to the project track, but attribution would read a hidden finding as a
/// resolved one.
const fn hides_baselined_findings(opts: &CombinedOptions<'_>) -> bool {
    opts.baseline.is_some() || opts.health_baseline.is_some() || opts.duplication_baseline.is_some()
}

/// Best-effort whole-project Impact recording. No-op unless impact is enabled
/// AND this is a genuine whole-project run. Builds whole-project counts plus a
/// `Scope::WholeProject` attribution input (sharing the same `active_suppressions`
/// snapshot audit uses, so a suppressed-but-unchanged finding is credited
/// suppressed, never resolved). Incompatible identities skip the write so local
/// value tracking can never change analysis output or exit behavior.
pub(super) fn record_combined_impact(
    opts: &CombinedOptions<'_>,
    check_result: Option<&CheckResult>,
    duplication_result: Option<&DuplicationResult>,
    health_result: Option<&HealthResult>,
) -> Result<(), String> {
    let (Some(check), Some(health)) = (check_result, health_result) else {
        return Ok(());
    };
    let duplication_off_in_config = !check.config.duplication.runs_by_default();
    if !is_whole_project_run(opts, duplication_off_in_config) {
        return Ok(());
    }
    if duplication_result.is_none() && !duplication_off_in_config {
        return Ok(());
    }
    let duplication_report = duplication_result.map(|duplication| duplication.report.as_ref());

    let dead_code = check.results.total_findings();
    let complexity = health.report.findings.len();
    let duplication = duplication_report.map_or(0, |report| report.clone_groups.len());
    let counts = crate::impact::ImpactCounts::from_combined(dead_code, complexity, duplication);

    let attribution = (!hides_baselined_findings(opts))
        .then(|| attribution_input(opts.root, check, duplication_report, health));
    let analysis_identity = check
        .type_aware_meta
        .as_ref()
        .and_then(|meta| meta.identity.clone())
        .unwrap_or_default();
    crate::impact::record_combined_run(
        opts.root,
        counts,
        super::report_probes::short_head(opts.root).as_deref(),
        env!("CARGO_PKG_VERSION"),
        &crate::vital_signs::chrono_timestamp(),
        attribution.as_ref(),
        &analysis_identity,
    )
}

fn attribution_input<'a>(
    root: &'a std::path::Path,
    check: &'a CheckResult,
    duplication_report: Option<&fallow_engine::duplication::DuplicationReport>,
    health: &HealthResult,
) -> crate::impact::AttributionInput<'a> {
    let mut findings = crate::impact::collect_dead_code_findings(&check.results);
    findings.extend(crate::impact::collect_complexity_findings(&health.report));
    let clones = duplication_report.map(crate::impact::collect_clone_findings);
    crate::impact::AttributionInput {
        root,
        scope: crate::impact::Scope::WholeProject,
        findings,
        clones,
        suppressions: check.results.active_suppressions.as_slice(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combined::tests::test_combined_options;
    use std::path::{Path, PathBuf};

    #[test]
    fn a_path_scope_is_not_a_whole_project_run() {
        let mut opts = test_combined_options();
        assert!(is_whole_project_run(&opts, false));
        opts.scope = Some(PathBuf::from("src"));
        assert!(!is_whole_project_run(&opts, false));
    }

    #[test]
    fn each_baseline_turns_attribution_off() {
        let file = Some(Path::new("baseline.json"));
        assert!(!hides_baselined_findings(&test_combined_options()));
        for (dead_code, health, duplication) in
            [(file, None, None), (None, file, None), (None, None, file)]
        {
            let mut opts = test_combined_options();
            opts.baseline = dead_code;
            opts.health_baseline = health;
            opts.duplication_baseline = duplication;
            assert!(hides_baselined_findings(&opts));
        }
    }
}
