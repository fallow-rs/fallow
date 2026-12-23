//! The result of an audit whose change set has no file.

use super::*;
use crate::audit::AuditAnalysisSelectionFlags;
use crate::audit::AuditFlags;

/// Build an empty pass result when no files have changed.
pub(super) fn empty_audit_result(
    base: fallow_engine::repo_refs::ResolvedAuditBase,
    opts: &AuditOptions<'_>,
    skipped: Vec<fallow_output::SkippedAnalysis>,
    elapsed: Duration,
) -> AuditResult {
    crate::run_facts::observe(|facts| facts.note_final_result_count(0));

    let shallow_clone_without_base = base.is_head_of_shallow_clone(opts.root);
    let base_ref = base.git_ref;
    let base_sha = fallow_engine::repo_refs::short_merge_base(opts.root, &base_ref);
    let head_sha = short_head_sha(opts.root);
    // An empty changeset is a valid graph state: pin a hash on the brief path so
    // the walkthrough guide still carries a stable snapshot pin (no findings, so
    // the hash folds only the base ref + head sha).
    let graph_snapshot_hash = if opts.flags.contains(AuditFlags::BRIEF) {
        // An empty changeset has no changed regions, so no change anchors.
        Some(compute_graph_snapshot_hash(
            None,
            None,
            None,
            &base_ref,
            head_sha.as_deref(),
            &[],
        ))
    } else {
        None
    };

    AuditResult {
        verdict: AuditVerdict::Pass,
        failed_on_warnings: None,
        // No changed file gives no weakening signal.
        weakening_gate: opts.fail_on_weakening.is_on().then(|| WeakeningGateResult {
            gate: opts.fail_on_weakening,
            signals: Vec::new(),
            incomplete: Vec::new(),
        }),
        summary: AuditSummary {
            dead_code_findings: 0,
            dead_code_has_errors: false,
            dead_code_skipped: !opts
                .analyses
                .flags
                .contains(AuditAnalysisSelectionFlags::DEAD_CODE),
            complexity_skipped: !opts
                .analyses
                .flags
                .contains(AuditAnalysisSelectionFlags::HEALTH),
            duplication_skipped: !opts
                .analyses
                .flags
                .contains(AuditAnalysisSelectionFlags::DUPLICATION),
            complexity_findings: 0,
            max_cyclomatic: None,
            duplication_clone_groups: 0,
            invalid_suppression_marker_findings: 0,
            invalid_threshold_override_findings: 0,
        },
        attribution: AuditAttribution {
            gate: opts.gate,
            worsened: opts.worsened,
            ..AuditAttribution::default()
        },
        dupe_demotion_diff_source: None,
        base_snapshot: None,
        comparison: None,
        base_snapshot_skipped: false,
        changed_files_count: 0,
        changed_files: Vec::new(),
        shallow_clone_without_base,
        base_ref,
        base_description: base.description,
        base_sha,
        head_sha,
        output: opts.output,
        performance: opts.flags.contains(AuditFlags::PERFORMANCE),
        check: None,
        duplication: None,
        health: None,
        elapsed,
        review_deltas: opts.flags.contains(AuditFlags::BRIEF).then(|| {
            crate::audit_brief::ReviewDeltas {
                contract_deltas: Some(fallow_output::ContractDeltas::default()),
                ..crate::audit_brief::ReviewDeltas::default()
            }
        }),
        weakening_signals: Vec::new(),
        diff_risk: fallow_output::DiffRiskReport::default(),
        workspace_changes: fallow_output::WorkspaceChangesReport::default(),
        routing: None,
        ownership: None,
        decision_surface: None,
        graph_snapshot_hash,
        change_anchors: Vec::new(),
        diff_index: None,
        critical_entries: critical_entries::report(opts, None, None, &FxHashSet::default()),
        skipped,
    }
}
