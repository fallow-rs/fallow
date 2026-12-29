//! Attribution of a preloaded head and base for the hidden review-brief
//! benchmark.

use super::*;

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
            unscoped_changed_files: None,
            shared_diff: shared_diff(),
            finding_diff: shared_diff().map(|diff| diff.index),
        },
    );
    AuditRun {
        analyses: head,
        changed_files,
        outcome,
    }
}
