//! The `AuditOptions` of the decision-surface path of `fallow audit`.

use super::*;
use crate::audit::AuditFlags;
use crate::dispatch::AuditDispatchArgsFlags;

pub(super) fn decision_surface_audit_options<'a>(
    dispatch: &'a DispatchContext<'a>,
    inputs: &'a ResolvedAuditInputs,
    max_decisions: usize,
) -> audit::AuditOptions<'a> {
    let cli = dispatch.cli;
    audit::AuditOptions {
        root: dispatch.root,
        config_path: &cli.config,
        cache_dir: &inputs.cache_dir,
        output: dispatch.output,
        json_style: dispatch.json_style,
        flags: fallow_types::flag_set!(AuditFlags {
            NO_CACHE: cli.no_cache,
            QUIET: dispatch.quiet,
            ALLOW_REMOTE_EXTENDS: cli.allow_remote_extends,
            PRODUCTION: cli.production,
            EXPLAIN: cli.explain,
            EXPLAIN_SKIPPED: cli.explain_skipped,
            PERFORMANCE: cli.performance,
            FILE_LINES_CHECK: inputs.file_lines_check,
            GATE_TEST_FILES: inputs.audit_cfg.gate_test_files.unwrap_or(false),
            INCLUDE_ENTRY_EXPORTS: cli.include_entry_exports,
            SHOW_CASCADE: cli.show_cascade,
            BRIEF: true,
        }),
        threads: dispatch.threads,
        changed_since: cli.changed_since.as_deref(),
        production_dead_code: Some(inputs.production.dead_code),
        production_health: Some(inputs.production.health),
        production_dupes: Some(inputs.production.dupes),
        workspace: cli.workspace.as_deref(),
        changed_workspaces: cli.changed_workspaces.as_deref(),
        group_by: cli.group_by,
        dead_code_baseline: inputs.dead_code_baseline.as_deref(),
        health_baseline: inputs.health_baseline.as_deref(),
        dupes_baseline: inputs.dupes_baseline.as_deref(),
        health_baseline_mode: cli.baseline_mode.unwrap_or_default().into(),
        // The decision surface renders the apex brief through
        // `run_decision_surface`, which owns no baseline gates and prints no
        // gate lines, so the flag has nothing to say on this path.
        max_crap: None,
        coverage: None,
        coverage_root: None,
        gate: inputs.audit_cfg.gate,
        worsened: inputs.audit_cfg.worsened,
        // The brief path always exits 0, so the verdict policy does not
        // reach an exit code here.
        fail_on_warnings: audit::FailOnWarnings::Off,
        fail_on_weakening: audit::WeakeningGate::default(),
        analyses: audit::AuditAnalysisSelection::ALL,
        // Decision-surface (brief apex) does not render styling; keep it lean.
        runtime_coverage: None,
        min_invocations_hot: 0,
        mutation_report: None,
        max_decisions,
        mark_viewed: &[],
        walkthrough_file: None,
        critical_entries: &[],
        scope: None,
    }
}

/// The audit arguments of the decision-surface path: brief mode with every
/// gate, coverage and baseline input left at its default.
pub(super) fn decision_surface_audit_args(max_decisions: usize) -> AuditDispatchArgs {
    AuditDispatchArgs {
        dead_code_baseline: None,
        health_baseline: None,
        dupes_baseline: None,
        max_crap: None,
        coverage: None,
        coverage_root: None,
        only: Vec::new(),
        skip: Vec::new(),
        flags: AuditDispatchArgsFlags::NO_CSS.with(AuditDispatchArgsFlags::BRIEF),
        css_deep: super::FlagOverride::Inherit,
        gate: None,
        worsened: None,
        fail_on_warnings: super::FlagOverride::Inherit,
        fail_on_weakening: None,
        gate_test_files: None,
        runtime_coverage: None,
        min_invocations_hot: 0,
        mutation_report: None,
        gate_marker: None,
        staged_host: None,
        max_decisions,
        walkthrough_file: None,
        mark_viewed: Vec::new(),
        critical_entries: Vec::new(),
        scope: None,
    }
}
