//! The steps after the mutant runs that add facts to the results: the type
//! check of the survivors, the survivor causes, the stored recorded inputs
//! and the witness search.

use super::mutation::{Execution, Planned};
use super::mutation_observe::apply_causes;
use super::mutation_record::settle_recording;
use super::mutation_witness::search_witnesses;
use crate::mutation::MutationRunOptions;
use crate::mutation::typecheck::{TypecheckStep, typecheck_survivors};

/// The steps after the mutant runs that add facts to the results.
pub(super) struct AfterRun {
    pub(super) typecheck: TypecheckStep,
    pub(super) recording: Option<fallow_output::MutationRecordingOutput>,
    pub(super) survivor_causes: Option<fallow_output::MutationSurvivorCausesOutput>,
}

/// Type-checks the survivors, gives them their causes, stores the recorded
/// inputs, then searches the witnesses of the open tasks, because the
/// search reads the stored inputs. The end snapshot of the worktree comes
/// after this step, because the witness replays run project code too.
pub(super) fn after_run_passes(
    options: &MutationRunOptions,
    planned: &Planned,
    execution: &Execution,
    results: &mut [fallow_output::MutantResult],
) -> AfterRun {
    let typecheck = typecheck_survivors(
        options.typecheck,
        planned.resolved.root(),
        &planned.plan,
        results,
    );
    let survivor_causes = apply_causes(execution.observe.as_ref(), results);
    let recording = settle_recording(options, &planned.cache_dir, execution.record.as_ref());
    if let Some(search) = &execution.witness {
        search_witnesses(
            search,
            &planned.plan,
            planned.resolved.root(),
            &planned.cache_dir,
            results,
        );
    }
    AfterRun {
        typecheck,
        recording,
        survivor_causes,
    }
}
