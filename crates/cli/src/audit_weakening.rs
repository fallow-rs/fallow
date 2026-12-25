use fallow_config::{PlannedAnalysis, ResolvedConfig};
pub use fallow_engine::programmatic::brief::weakening::*;
use fallow_engine::resolved_run::ResolvedRun;
/// The resolved config that holds the rule packs: the config of the first
/// head analysis that runs. Every analysis reads the same rule packs, so a
/// run with any analysis selection sees them.
pub fn rule_pack_config(run: &ResolvedRun) -> Option<&ResolvedConfig> {
    [
        PlannedAnalysis::DeadCode,
        PlannedAnalysis::Duplication,
        PlannedAnalysis::Health,
    ]
    .into_iter()
    .find_map(|analysis| crate::cli_production::runnable(run, analysis))
    .map(|runnable| runnable.config())
}

/// The `trusted-file-edited` signals of the review brief.
pub(super) fn trusted_file_signals_of(
    input: &super::AuditBriefDataInput<'_>,
) -> Vec<WeakeningSignal> {
    trusted_file_signals(TrustedScan {
        config: input.rule_packs,
        root: input.opts.root,
        base_ref: input.base_ref,
        changed_files: input.changed_files,
        lost_proof_rule: input.diff_risk.lost_proof_rule.as_ref(),
    })
}
