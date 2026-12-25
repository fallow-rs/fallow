//! The first pass of the mutants, and the rule that selects the jobs of the
//! retry phase.

use fallow_output::{MutantAttempt, MutantStatus};
use rustc_hash::FxHashMap;

use super::control::ControlMemo;
use super::dry_facts::DryRunFacts;
use super::dry_phase::WarmLink;
use super::reserve::{CompanionStart, PhaseDeadline, Retry};
use super::stored::journal_first_run;
use super::targets::retries_unique_kill;
use super::time_cap::JobStart;
use super::{
    Attempt, AttemptFlags, Job, JobFlags, MutationProgress, PhaseRunner, ScheduleConfig,
    ScheduleConfigFlags, ScheduleError, ScheduleOutcome, record, run_phase,
};

/// Records the first run of each mutant. Gives the survivors and the
/// timeouts to run again, and the evidence of their first run. A survivor of
/// a shared process stays `pending` until its retry decides.
pub(super) fn record_first_runs(
    config: &ScheduleConfig,
    outcome: &mut ScheduleOutcome,
    facts: &DryRunFacts,
    memo: &ControlMemo,
    attempts: Vec<(Job, Attempt)>,
) -> (Vec<Job>, FxHashMap<String, Vec<MutantAttempt>>) {
    let mut suspects = Vec::new();
    let mut first_runs = FxHashMap::default();
    for (job, mut attempt) in attempts {
        outcome.lost_coverage.note_run(&job, &attempt);
        let first_kill = attempt.settle_first_kill(&job, memo);
        if !matches!(first_kill, super::error_proof::FirstKill::Kept) {
            attempt.flags = attempt.flags.with(AttemptFlags::ERROR_KILL_UNCONFIRMED);
        }
        let is_void = matches!(first_kill, super::error_proof::FirstKill::Void);
        let mut suspect = match retry_of(
            config.flags.contains(ScheduleConfigFlags::TARGET_FULL),
            &job,
            &attempt,
        ) {
            Retry::Confirmation if attempt.is_unproven_survivor() => {
                Some(job.clone().for_confirmation().confirming_shared_pass())
            }
            Retry::Confirmation => Some(job.clone().for_confirmation()),
            Retry::DoubledTimeout => Some({
                let base = job.clone().with_doubled_timeout();
                Job {
                    flags: base.flags.with_value(
                        JobFlags::WATCHDOG_RETRY,
                        attempt.flags.contains(AttemptFlags::NO_RESULT),
                    ),
                    ..base
                }
            }),
            Retry::Same => Some(Job {
                flags: job
                    .flags
                    .with_value(
                        JobFlags::ERROR_KILL_RETRY,
                        !is_void && attempt.flags.contains(AttemptFlags::ERROR_KILL_UNCONFIRMED),
                    )
                    .with_value(JobFlags::REPLACES_VOID_KILL, is_void),
                ..job.clone()
            }),
            Retry::None => None,
        };
        if let Some(suspect) = &mut suspect {
            suspect.flags = suspect.flags.without(JobFlags::SHARE_PROCESS);
            if is_void && job.flags.contains(JobFlags::PARTIAL_STAGES) {
                // The key covers the tests of the stages that did not run.
                suspect.cache_key = None;
            }
        }
        if let Some(suspect) = &mut suspect
            && matches!(
                attempt.status,
                MutantStatus::Timeout | MutantStatus::Survived
            )
            && (!attempt.dropped_tests.is_empty()
                || attempt.flags.contains(AttemptFlags::UNCHECKED_TESTS))
        {
            // The first pass ran without every covering test, so a timed-out
            // retry does not confirm the full test set for the cache or the
            // journal.
            suspect.cache_key = None;
        }
        if let Some(suspect) = suspect {
            first_runs.insert(job.id.clone(), attempt.records().collect());
            suspects.push(suspect);
        }
        if attempt.is_unproven_survivor() {
            attempt.status = MutantStatus::Pending;
        }
        record(outcome.workers, outcome, facts, memo, job, attempt);
    }
    (suspects, first_runs)
}

/// How the retry phase runs `job` again after its first `attempt`. The time
/// reserve of the first pass and the journal use the same rule.
///
/// A static survivor that ran each covering test gets no retry (issue
/// #5607). Its retry runs the same tests again in a new companion, because
/// a static job has no confirmation set, so the retry can only give `flaky`
/// and never a new killer. Of 135 such retries in saved reports, none
/// changed the status, and on a large project each one cost as much as the
/// first run. A dropped test keeps the retry: a new companion can run it.
pub(super) fn retry_of(target_full: bool, job: &Job, attempt: &Attempt) -> Retry {
    // Isolation resolves the worker failure. A timeout in that worker
    // still needs its own confirmation (#6597).
    match attempt.status {
        MutantStatus::Survived if attempt.is_unproven_survivor() => Retry::Confirmation,
        MutantStatus::Survived
            if attempt.host_retry.is_some()
                || (job.flags.contains(JobFlags::STATIC_MUTANT)
                    && attempt.dropped_tests.is_empty()) =>
        {
            Retry::None
        }
        MutantStatus::Survived => Retry::Confirmation,
        MutantStatus::Timeout if !attempt.flags.contains(AttemptFlags::SETTLED) => {
            Retry::DoubledTimeout
        }
        MutantStatus::Killed
            if retries_unique_kill(target_full, job, attempt)
                || attempt.flags.contains(AttemptFlags::ERROR_KILL_UNCONFIRMED) =>
        {
            Retry::Same
        }
        _ => Retry::None,
    }
}

/// Runs the first pass of `jobs` on the companions of the dry run, inside
/// the time budget less the time reserve of the retries.
pub(super) fn run_first_pass(
    runner: PhaseRunner<'_>,
    facts: &DryRunFacts,
    (jobs, phase_files, links, job_start): (Vec<Job>, &[String], Vec<WarmLink>, &JobStart),
    outcome: &mut ScheduleOutcome,
) -> Result<Vec<(Job, Attempt)>, ScheduleError> {
    let config = runner.config;
    let finished = |job: &Job, attempt: &Attempt| {
        journal_first_run((config, runner.memo), job, attempt);
    };
    let start = CompanionStart::new(
        outcome.timings.setup,
        runner.first_dry_run,
        facts,
        runner.index.is_some(),
    );
    let (attempts, workers) = run_phase(
        runner,
        phase_files,
        jobs.into_iter().map(Job::for_first_pass).collect(),
        PhaseDeadline::first_pass(config, start),
        (links, &finished, facts, Some(job_start)),
        |done, total| MutationProgress::Mutants { done, total },
    )?;
    outcome.workers = workers;
    Ok(attempts)
}
