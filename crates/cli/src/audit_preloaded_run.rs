//! Attribution of a preloaded head and base for the hidden review-brief
//! benchmark.

use super::*;

/// Scope the dependency findings of one side to `files`, under the root that
/// the dead-code analysis reports, as the production audit does.
pub(super) fn scope_benchmark_dependency_findings(
    analyses: &mut HeadAnalyses,
    files: &FxHashSet<PathBuf>,
) {
    let Some(root) = analyses
        .view()
        .dead_code
        .map(|dead_code| dead_code.root.to_path_buf())
    else {
        return;
    };
    if let Some(results) = analyses.dead_code_results_mut() {
        fallow_engine::audit::audit_run::scope_dependency_findings(results, &root, files);
    }
}

/// Attribute preloaded head analyses against a preloaded base snapshot, with
/// no renames, through the production attribution.
pub(super) fn attribute_preloaded_run(
    opts: &AuditOptions<'_>,
    mut head: HeadAnalyses,
    base_snapshot: AuditKeySnapshot,
    changed_files: FxHashSet<PathBuf>,
) -> AuditRun<HeadAnalyses> {
    let outcome = fallow_engine::audit::audit_run::attribute(
        &mut head,
        fallow_engine::audit::audit_run::AuditAttributionInput {
            root: opts.root,
            gate: opts.gate,
            worsened: opts.worsened,
            fail_on_findings: opts.fail_on_findings.is_on(),
            gate_test_files: opts
                .flags
                .contains(crate::audit::AuditFlags::GATE_TEST_FILES),
            base_ref: "benchmark-base",
            base: fallow_engine::audit::audit_run::AuditBase {
                snapshot: Some(base_snapshot),
                skipped: false,
                inherited: Vec::new(),
            },
            renames: &[],
            changed_files: &changed_files,
            shared_diff: shared_diff(),
        },
    );
    AuditRun {
        analyses: head,
        changed_files,
        outcome,
    }
}
