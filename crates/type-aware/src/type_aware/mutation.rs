//! Connect the runner to the API's verified TypeScript companion.

use std::path::Path;
use std::sync::Arc;

use crate::ProgrammaticResult;
use fallow_mutation_runner::type_aware::{TypecheckFile, TypecheckOutcome, Typechecker};
use fallow_mutation_runner::{MutationProgressSink, MutationRunOptions};
use fallow_output::MutationReport;

struct SemanticCompanion;

impl Typechecker for SemanticCompanion {
    fn discover(&self, root: &Path) -> Result<(), String> {
        crate::type_aware::discover_companion(root)
    }

    fn check(
        &self,
        root: &Path,
        files: &[TypecheckFile],
    ) -> Result<Vec<(String, TypecheckOutcome)>, String> {
        crate::type_aware::typecheck_mutants(root, files).map_err(|error| error.to_string())
    }
}

/// Plans the mutants, runs the project tests against each planned mutant,
/// and reports the result.
///
/// The run refuses a dirty git worktree unless
/// [`MutationRunOptions::allow_dirty`] is set. After the run it compares the
/// worktree with the start state and reports each changed path.
///
/// # Errors
///
/// Returns an error for invalid options, a dirty worktree, a failed plan, a
/// missing runtime, a companion that does not start or load the runner, a
/// companion file that changed after install, or a test suite that fails
/// with no active mutant outside each test file.
pub fn run_mutation(options: &MutationRunOptions) -> ProgrammaticResult<MutationReport> {
    run_mutation_with_progress(options, &|_| {})
}

/// [`run_mutation`] that sends a [`fallow_mutation_runner::MutationProgress`] event at the start of
/// each run phase and after each finished mutant.
///
/// The events arrive on the calling thread and on the scheduler worker
/// threads. A sink must return quickly, because a worker waits for it.
///
/// # Errors
///
/// Returns the same errors as [`run_mutation`].
pub fn run_mutation_with_progress(
    options: &MutationRunOptions,
    progress: MutationProgressSink<'_>,
) -> ProgrammaticResult<MutationReport> {
    let checker: Arc<dyn fallow_mutation_runner::type_aware::Typechecker> =
        Arc::new(SemanticCompanion);
    fallow_mutation_runner::run_with_typechecker(options, progress, &checker)
}
