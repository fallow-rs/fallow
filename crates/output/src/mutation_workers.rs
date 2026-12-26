//! The worker modes of the mutant runs of `fallow mutation` and the checks
//! that decided them, in `runner.worker_modes`.

use serde::Serialize;

/// The mutant runs and their time in each worker mode. The values depend on
/// the host and on the schedule, so a gate must not compare them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationWorkerModes {
    /// Runs that gave each covering test file a new worker process.
    pub isolated: MutationWorkerModeUse,
    /// Runs whose test files shared one new worker process.
    pub shared: MutationWorkerModeUse,
    /// Runs whose test files shared the kept worker process of the companion.
    pub reused: MutationWorkerModeUse,
    /// The checks that decided the mode of a set of test files.
    pub checks: MutationWorkerChecks,
}

/// The `check_workers` requests of a run. A check runs the tests of a set of
/// test files with no mutant to decide the mode of later runs of the set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationWorkerChecks {
    /// The number of checks.
    pub requests: usize,
    /// The sum of the check times that the scheduler measured, in
    /// milliseconds.
    pub duration_ms: u64,
    /// The checks that gave no answer before their wait or the time budget
    /// ended. Such a check counts as a failed check.
    pub timeouts: usize,
}

/// The runner executions of one worker mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationWorkerModeUse {
    /// The number of runner executions in this mode.
    pub runs: usize,
    /// The sum of the run times that the runner reported, in milliseconds.
    pub duration_ms: u64,
}
