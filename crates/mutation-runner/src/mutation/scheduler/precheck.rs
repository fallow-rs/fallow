//! The check of the mutants before their tests (`--typecheck=all`).
//!
//! The scheduler asks a [`MutantPrecheck`] which jobs cannot compile. Such a
//! mutant is `compile_error` and runs no test. Each other job runs its tests
//! as in a run without the check, so a check that fails or that ends early
//! costs time and never a result.

use fallow_output::MutantStatus;
use rustc_hash::FxHashSet;

use super::dry_phase::phase_files;
use super::{
    Job, JobFlags, MutantOutcome, MutantOutcomeFlags, PhaseRunner, ScheduleConfig,
    ScheduleConfigFlags, ScheduleOutcome, reserve,
};
use crate::mutation::MutationProgress;

/// One mutant that has a job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrecheckCandidate {
    pub id: String,
    /// The estimated time of its first test run, from the dry run.
    pub test_ms: u64,
}

/// A check that can settle mutants before their tests run.
pub trait MutantPrecheck: std::fmt::Debug + Send + Sync {
    /// The ids of the `candidates` that cannot compile. The check starts no
    /// new work after `halted` gives true: the time budget ended, or a
    /// signal stopped the run.
    fn uncompilable(
        &self,
        candidates: &[PrecheckCandidate],
        halted: &dyn Fn() -> bool,
    ) -> FxHashSet<String>;
}

/// The result of a mutant that does not compile. The result cache does not
/// store it, because no part of its key covers the types that the mutant
/// reads from files outside the reach of its tests.
fn compile_error(config: &ScheduleConfig, job: Job) -> MutantOutcome {
    let mut covering_tests = job.tests;
    covering_tests.sort_unstable();
    let collects_evidence =
        config.flags.contains(ScheduleConfigFlags::KILL_MATRIX) || !config.targets.is_empty();
    MutantOutcome {
        flags: fallow_types::flag_set!(MutantOutcomeFlags {
            STATIC_MUTANT: job.flags.contains(JobFlags::STATIC_MUTANT),
            // The run requests no test of the mutant, so no result is missing
            // from the kill evidence.
            KILL_MATRIX_COMPLETE: collects_evidence,
        }),
        status: MutantStatus::CompileError,
        covering_tests,
        ..MutantOutcome::no_coverage()
    }
}

/// Settles each of `jobs` that cannot compile, and gives the other jobs with
/// their test files. Without a check in the config, nothing changes.
pub(super) fn settle_uncompilable(
    runner: PhaseRunner<'_>,
    (jobs, files): (Vec<Job>, Vec<String>),
    outcome: &mut ScheduleOutcome,
) -> (Vec<Job>, Vec<String>) {
    let config = runner.config;
    let Some(precheck) = config.precheck.as_ref().filter(|_| !jobs.is_empty()) else {
        return (jobs, files);
    };
    (runner.progress)(MutationProgress::Precheck {
        mutants: jobs.len(),
    });
    let candidates: Vec<PrecheckCandidate> = jobs
        .iter()
        .map(|job| PrecheckCandidate {
            id: job.id.clone(),
            test_ms: job.estimate_ms,
        })
        .collect();
    let halted = || reserve::expired(config) || fallow_process::stop_requested();
    let uncompilable = precheck.uncompilable(&candidates, &halted);
    if uncompilable.is_empty() {
        return (jobs, files);
    }
    let (settled, jobs): (Vec<Job>, Vec<Job>) = jobs
        .into_iter()
        .partition(|job| uncompilable.contains(&job.id));
    for job in settled {
        outcome
            .results
            .insert(job.id.clone(), compile_error(config, job));
    }
    let files = phase_files(&jobs);
    (jobs, files)
}
