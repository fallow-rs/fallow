//! The `AuditOptions` of the hidden review-brief benchmark.

use super::*;
use crate::audit::AuditFlags;

#[expect(
    clippy::ref_option,
    reason = "the hidden benchmark options mirror the production AuditOptions contract"
)]
pub(super) fn audit_review_benchmark_options<'a>(
    root: &'a Path,
    config_path: &'a Option<PathBuf>,
    cache_dir: &'a Path,
    threads: usize,
) -> AuditOptions<'a> {
    AuditOptions {
        root,
        config_path,
        cache_dir,
        output: OutputFormat::Json,
        json_style: crate::json_style::JsonStyle::Compact,
        flags: fallow_types::flag_set!(AuditFlags {
            NO_CACHE: true,
            QUIET: true,
            BRIEF: true,
        }),
        threads,
        changed_since: None,
        production_dead_code: Some(false),
        production_health: Some(false),
        production_duplication: Some(false),
        workspace: None,
        changed_workspaces: None,
        group_by: None,
        dead_code_baseline: None,
        health_baseline: None,
        duplication_baseline: None,
        health_baseline_mode: fallow_engine::baseline::HealthBaselineMode::default(),
        max_crap: None,
        coverage: None,
        coverage_root: None,
        gate: AuditGate::NewOnly,
        worsened: fallow_config::AuditWorsened::Warn,
        fail_on_findings: super::FailOnFindings::Off,
        fail_on_weakening: super::WeakeningGate::default(),
        analyses: AuditAnalysisSelection::ALL,
        runtime_coverage: None,
        min_invocations_hot: 0,
        mutation_report: None,
        max_decisions: 4,
        mark_viewed: &[],
        walkthrough_file: None,
        critical_entries: &[],
        config_approvals: &[],
        scope: None,
    }
}
