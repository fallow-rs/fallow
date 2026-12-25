//! The steps after the mutant runs that add facts to the results: the type
//! check of the survivors, the survivor causes, the stored recorded inputs,
//! the witness search and the divergence replay.

use super::mutation::{Execution, Planned};
use super::mutation_divergence::replay_divergences;
use super::mutation_observe::apply_causes;
use super::mutation_record::settle_recording;
use super::mutation_witness::search_witnesses;
use crate::mutation::MutationRunOptions;
use crate::mutation::typecheck::{OverlayTypecheckStep, TypecheckStep, typecheck_overlays};
use crate::mutation::typecheck_precheck::typecheck_after_tests;

/// The steps after the mutant runs that add facts to the results.
pub(super) struct AfterRun {
    pub(super) typecheck: TypecheckStep,
    /// The finding of a failed type check before the tests.
    pub(super) precheck_finding: Option<fallow_output::MutationRunFinding>,
    pub(super) overlay_typecheck: OverlayTypecheckStep,
    pub(super) recording: Option<fallow_output::MutationRecordingOutput>,
    pub(super) survivor_causes: Option<fallow_output::MutationSurvivorCausesOutput>,
    /// The base and head replay of each `reverted-change` mutant, by mutant
    /// id. Empty without `divergences`.
    pub(super) divergences: std::collections::BTreeMap<String, fallow_output::MutationRevertReplay>,
}

/// Type-checks the survivors, gives them their causes, stores the recorded
/// inputs, then searches the witnesses of the open tasks and replays the
/// divergences, because both read the stored inputs. The end snapshot of
/// the worktree comes after this step, because the replays run project code
/// too.
fn after_run_passes(
    options: &MutationRunOptions,
    planned: &Planned,
    execution: &Execution,
    checker: &dyn crate::type_aware::Typechecker,
    results: &mut [fallow_output::MutantResult],
) -> AfterRun {
    let (typecheck, precheck_finding) = typecheck_after_tests(
        options.typecheck,
        execution.precheck.as_deref(),
        (checker, planned.resolved.root(), &planned.plan),
        results,
    );
    let overlay_typecheck = typecheck_overlays(
        options.typecheck.is_on().then_some(checker),
        planned.resolved.root(),
        &planned.plan,
        &options.mutant_ids,
        !options.kill_matrix_targets.is_empty(),
    );
    let survivor_causes = apply_causes(execution.observe.as_ref(), results);
    let recording = settle_recording(options, &planned.cache_dir, execution.record.as_ref());
    // The replays read the stored inputs. When this run could not store its
    // own, the cache holds the inputs of an earlier run, which describe other
    // code.
    let saved = recording.as_ref().is_some_and(|recording| recording.saved);
    let search = execution.witness.as_ref().filter(|_| saved);
    if let Some(search) = search {
        search_witnesses(
            search,
            &planned.plan,
            planned.resolved.root(),
            &planned.cache_dir,
            results,
        );
    }
    let divergences = match search {
        Some(search) if options.divergences => replay_divergences(
            search,
            &planned.plan,
            planned.resolved.root(),
            &planned.cache_dir,
            results,
        ),
        _ => std::collections::BTreeMap::new(),
    };
    AfterRun {
        typecheck,
        precheck_finding,
        overlay_typecheck,
        recording,
        survivor_causes,
        divergences,
    }
}

/// The results of a run after [`after_run_passes`], split into the plan and
/// the results that count in the score, and the authored section. The
/// survivor causes count only the scored results: an authored survivor has
/// no observer and its own section.
pub(super) fn scored_results<'p>(
    options: &MutationRunOptions,
    planned: &'p Planned,
    execution: &Execution,
    checker: &dyn crate::type_aware::Typechecker,
) -> (
    std::borrow::Cow<'p, fallow_engine::mutation::MutationPlan>,
    Vec<fallow_output::MutantResult>,
    AfterRun,
    Option<fallow_output::MutationAuthoredOutput>,
) {
    let mut results =
        crate::mutation::report::mutant_results(&planned.plan, execution.outcome.as_ref());
    let mut after = after_run_passes(options, planned, execution, checker, &mut results);
    let overlays = crate::mutation::authored::OverlaySplit {
        results: execution
            .outcome
            .as_ref()
            .map(|outcome| &outcome.overlay_results),
        compile_errors: &after.overlay_typecheck.compile_errors,
        selected_ids: &options.mutant_ids,
        kill_matrix_targets: !options.kill_matrix_targets.is_empty(),
    };
    let (plan, results, authored) =
        crate::mutation::authored::split(&planned.plan, &options.authored, results, &overlays);
    if authored.is_some() {
        after.survivor_causes = after.survivor_causes.map(|causes| {
            fallow_output::MutationSurvivorCausesOutput::count(&results, causes.error)
        });
    }
    (plan, results, after, authored)
}

/// The `reverted_changes` section of the run, with the divergence replay of
/// each change that has one.
pub(super) fn reverted_section(
    planned: &Planned,
    plan: &fallow_engine::mutation::MutationPlan,
    results: &[fallow_output::MutantResult],
    divergences: std::collections::BTreeMap<String, fallow_output::MutationRevertReplay>,
) -> Option<fallow_output::MutationRevertedChanges> {
    crate::mutation::report::reverted_changes(
        plan,
        results,
        planned.operators.as_deref(),
        planned.base_ref.as_deref(),
    )
    .map(|section| section.with_replays(divergences))
}
