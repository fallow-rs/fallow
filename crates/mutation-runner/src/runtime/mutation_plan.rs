//! The static half of mutation testing: `fallow mutation --plan`.

use std::time::Instant;

use fallow_engine::mutation::{EquivalentReason, MutationPlan};
use fallow_output::{
    MutantChange, MutationPlanOutput, MutationPlanSchemaVersion, MutationPlanSkipped,
    MutationSkipReason, MutationSkippedByReason, MutationSkippedLocation,
};
use fallow_types::envelope::ElapsedMs;

use super::mutation::{
    ProgrammaticResult, millis, mutation_error, plan_for, scope_output, unmatched_path_reasons,
};
use crate::mutation::MutationRunOptions;
use crate::mutation::report::{
    plan_counts, plan_files, plan_mutants, skipped_files, tool_version, unmatched_paths,
};
use crate::mutation::runner_version::plan_runner;

/// Builds the static mutation plan. It runs no user code.
///
/// # Errors
///
/// Returns an error for invalid options, a base ref that does not resolve,
/// or a failed analysis.
pub fn plan_mutation(options: &MutationRunOptions) -> ProgrammaticResult<MutationPlanOutput> {
    if !options.authored.is_empty() {
        return Err(crate::mutation::authored::authored_error(
            "authored mutants need a run; a plan runs no mutant",
        ));
    }
    super::mutation_divergence::refuse_in_plan(options)?;
    let started = Instant::now();
    let planned = plan_for(options, |_, _| Ok(()))?;
    let plan = &planned.plan;
    let skipped = options.skipped.then(|| skipped_mutants(plan));
    let mut counts = plan_counts(plan);
    counts.skipped_by_reason = skipped.as_deref().map(MutationSkippedByReason::of);
    Ok(MutationPlanOutput {
        id_epoch: plan.id_epoch,
        schema_version: MutationPlanSchemaVersion::V1,
        version: tool_version(),
        elapsed_ms: ElapsedMs(millis(started.elapsed())),
        scope: scope_output(options, planned.base_ref.clone()),
        counts,
        mutants: plan_mutants(plan),
        skipped,
        files: plan_files(plan),
        test_files: plan.test_files.clone(),
        no_test_files: plan.no_test_files,
        framework_config_checked: plan.framework_config_checked,
        skipped_files: skipped_files(plan),
        unmatched_paths: unmatched_paths(plan),
        unmatched_path_reasons: unmatched_path_reasons(plan, planned.resolved.root()),
        runner: plan_runner(planned.runner, planned.resolved.root())
            .map_err(|message| mutation_error("FALLOW_MUTATION_PROTOCOL_INVALID", message))?,
    })
}

/// The records of `--skipped`, by file and position.
fn skipped_mutants(plan: &MutationPlan) -> Vec<MutationPlanSkipped> {
    plan.equivalents
        .iter()
        .map(|entry| {
            let mutant = &entry.mutant;
            MutationPlanSkipped {
                mutant_id: mutant.id.as_str().to_owned(),
                operator: mutant.operator.as_str().to_owned(),
                reason: match entry.reason {
                    EquivalentReason::IdentityOperand => MutationSkipReason::IdentityOperand,
                    EquivalentReason::LiteralTruth => MutationSkipReason::LiteralTruth,
                    EquivalentReason::VoidOperand => MutationSkipReason::VoidOperand,
                    EquivalentReason::BareString => MutationSkipReason::BareString,
                    EquivalentReason::ProvenComparison => MutationSkipReason::ProvenComparison,
                    EquivalentReason::NeverNullish => MutationSkipReason::NeverNullish,
                },
                location: MutationSkippedLocation {
                    file: entry.file.clone(),
                    line: mutant.line,
                    column: mutant.column + 1,
                    span: mutant.span,
                },
                change: MutantChange {
                    from: mutant.change.from.to_owned(),
                    to: mutant.change.to.to_owned(),
                },
            }
        })
        .collect()
}
