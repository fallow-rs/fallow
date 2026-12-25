//! The serial repeat of the kills that a parallel companion can cause (issue
//! #7464).
//!
//! Parallel companions can share files, a database or a port of the host. One
//! companion can then fail a test of another companion, and the mutant of that
//! run becomes `killed`. The control run does not show the cause, because the
//! collision is over when the control run starts.
//!
//! After the retries, one worker runs the doubtful kills again while no other
//! companion works. A kill stays only when a test detects the mutant again. A
//! kill is doubtful in these cases:
//!
//! - An earlier run of the mutant passed.
//! - A test that does not cover the mutant gives the kill.
//! - Its killing test failed with no active mutant in this run.
//! - A test of the same file gave another kill that did not repeat. The tests of
//!   one file often share the files or the database that caused that kill.
//! - It names no killing test, and the run has one of the two cases above.
//!
//! The repeat can remove a kill. It never adds one.

use std::collections::{BTreeSet, VecDeque};
use std::sync::atomic::Ordering;

use fallow_output::{MutantAttempt, MutantFailureKind, MutantStatus};
use rustc_hash::FxHashSet;

use super::control::{ControlMemo, note_control_failures, note_restarted_baseline_failure};
use super::jobs::build_job;
use super::retry_set::{fastest_first, retried_status, whole_files};
use super::stored::{journal_repeat, retract_journaled};
use super::{
    Attempt, AttemptFlags, Capabilities, DryRunFacts, Job, JobFlags, MutantOutcome,
    MutantOutcomeFlags, MutationProgress, PhaseRunner, ScheduleError, ScheduleOutcome, Worker,
    reserve, split,
};

/// One kill that needs a serial repeat.
struct Doubt {
    id: String,
    reason: Reason,
}

/// Why a kill is doubtful, in the order of the repeats.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Reason {
    /// An earlier run of the mutant passed.
    AfterPass,
    /// The killing test does not cover the mutant.
    NewKiller,
    /// A suspect test gives the kill, see [`Suspects`].
    SuspectTest,
}

/// The tests whose kills are doubtful.
#[derive(Default)]
struct Suspects {
    /// The tests that failed with no active mutant.
    tests: FxHashSet<String>,
    /// The test files of the kills that did not repeat.
    files: FxHashSet<String>,
}

impl Suspects {
    /// True when a suspect test gives the kill of `result`. A kill with no
    /// named test can come from each test of the run.
    fn gave_kill(&self, facts: &DryRunFacts, result: &MutantOutcome) -> bool {
        let killers = result.verdict.observed_run().1;
        let mut killers = killers
            .killed_by
            .iter()
            .chain(&killers.killing_tests)
            .peekable();
        if killers.peek().is_none() {
            return !self.tests.is_empty() || !self.files.is_empty();
        }
        killers.any(|killer| {
            self.tests.contains(killer)
                || facts
                    .passing
                    .get(killer)
                    .is_some_and(|(file, _)| self.files.contains(file))
        })
    }

    /// The suspects of the runs before the repeat.
    fn of_run(runner: PhaseRunner<'_>, facts: &DryRunFacts, outcome: &ScheduleOutcome) -> Self {
        let mut suspects = Self {
            tests: outcome
                .baseline_failures
                .iter()
                .filter_map(|failure| failure.test_id.clone())
                .filter(|test| facts.passing.contains_key(test))
                .collect(),
            ..Self::default()
        };
        suspects.tests.extend(runner.memo.contradicted_tests());
        for result in outcome.results.values() {
            let mut attempts = result
                .attempts
                .iter()
                .skip_while(|attempt| attempt.status != MutantStatus::Killed);
            if let Some(kill) = attempts.next()
                && result.verdict.observed_run().0 != MutantStatus::Killed
                && attempts.any(|attempt| attempt.status == MutantStatus::Survived)
            {
                suspects.note_files(facts, kill.killed_by.iter().chain(&kill.killing_tests));
            }
        }
        suspects
    }

    /// Adds the test files of the `killers` of a kill that did not repeat.
    fn note_files<'a>(&mut self, facts: &DryRunFacts, killers: impl Iterator<Item = &'a String>) {
        self.files.extend(
            killers
                .filter_map(|killer| facts.passing.get(killer))
                .map(|(file, _)| file.clone()),
        );
    }

    /// Adds the evidence of the repeat `attempt` of the kill of `result`: the
    /// files of its killing tests when the kill does not repeat, and each test
    /// that failed with no active mutant in the repeat.
    fn note(
        &mut self,
        facts: &DryRunFacts,
        memo: &ControlMemo,
        result: &MutantOutcome,
        attempt: &Attempt,
    ) {
        self.tests.extend(attempt.dropped_tests.iter().cloned());
        self.tests.extend(memo.contradicted_tests());
        if attempt.status != MutantStatus::Killed {
            let killers = result.verdict.observed_run().1;
            self.note_files(
                facts,
                killers.killed_by.iter().chain(&killers.killing_tests),
            );
        }
    }
}

impl MutantOutcome {
    /// The reason to doubt a kill from the runs of this mutant only. A kill of
    /// the journal already had its repeat.
    fn own_doubt(&self) -> Option<Reason> {
        if self.flags.contains(MutantOutcomeFlags::RESUMED) {
            return None;
        }
        if self
            .attempts
            .iter()
            .any(|attempt| attempt.status == MutantStatus::Survived)
        {
            return Some(Reason::AfterPass);
        }
        self.verdict
            .observed_run()
            .1
            .killed_by
            .as_ref()
            .is_some_and(|killer| !self.covering_tests.contains(killer))
            .then_some(Reason::NewKiller)
    }

    /// The record of the only run of a mutant with no retry.
    fn first_attempt(&self) -> MutantAttempt {
        let (status, killers) = self.verdict.observed_run();
        MutantAttempt {
            status,
            duration_ms: self.duration_ms,
            killed_by: killers.killed_by.clone(),
            killing_tests: killers.killing_tests.clone(),
            kill_matrix_complete: killers.is_matrix_complete,
            failure_kind: self.failure_kind,
            detail: None,
            watchdog: false,
        }
    }
}

impl PhaseRunner<'_> {
    /// True when the run repeats its doubtful kills: companions ran in
    /// parallel. A `--kill-matrix-for` run has its own rules for its kills.
    fn repeats_kills(&self) -> bool {
        self.memo.parallel.load(Ordering::Relaxed) && self.config.targets.is_empty()
    }

    /// True when the kill of `attempt` waits for its serial repeat, so the
    /// journal must not keep it yet. `passed` is true when an earlier run of the
    /// mutant passed.
    pub(super) fn holds_kill(&self, passed: bool, job: &Job, attempt: &Attempt) -> bool {
        attempt.status == MutantStatus::Killed
            && self.repeats_kills()
            && (passed || job.is_new_killer(attempt.killed_by.as_ref()))
    }
}

/// The doubtful kills that are not in `seen`, sorted by their reason. The journal
/// and the results that wait for a proof lose each of them, so a run that ends
/// before the repeat keeps none.
fn doubts(
    runner: PhaseRunner<'_>,
    outcome: &ScheduleOutcome,
    facts: &DryRunFacts,
    suspects: &Suspects,
    seen: &mut FxHashSet<String>,
) -> Vec<Doubt> {
    let mut found: Vec<Doubt> = outcome
        .results
        .iter()
        .filter(|(id, result)| {
            result.verdict.observed_run().0 == MutantStatus::Killed
                && !result.flags.contains(MutantOutcomeFlags::CACHED)
                && result.failure_kind != Some(MutantFailureKind::Crash)
                && !seen.contains(*id)
        })
        .filter_map(|(id, result)| {
            let reason = result.own_doubt().or_else(|| {
                suspects
                    .gave_kill(facts, result)
                    .then_some(Reason::SuspectTest)
            })?;
            Some(Doubt {
                id: id.clone(),
                reason,
            })
        })
        .collect();
    found.sort_by(|left, right| (left.reason, &left.id).cmp(&(right.reason, &right.id)));
    for doubt in &found {
        seen.insert(doubt.id.clone());
        runner.memo.error_kills.release(&doubt.id);
        retract_journaled(runner.config, &doubt.id, outcome.cache_keys.get(&doubt.id));
    }
    found
}

/// The job of a repeat: the covering tests of the mutant. The repeat of a
/// kill after a pass or by a new killer runs each test of their files, as the
/// retry of a survivor does.
fn repeat_job(
    facts: &DryRunFacts,
    caps: Capabilities,
    doubt: &Doubt,
    result: &MutantOutcome,
    cache_key: Option<String>,
) -> Job {
    let covering: BTreeSet<String> = result.covering_tests.iter().cloned().collect();
    let wide = if doubt.reason != Reason::SuspectTest && caps.test_filter {
        whole_files(facts, &covering)
    } else {
        covering.clone()
    };
    let widened = wide.len() > covering.len();
    let (tests, total) = fastest_first(facts, wide);
    let setup = facts.setup_of(&tests);
    let test_files = split::files_of(facts, &tests);
    let job = build_job(
        doubt.id.clone(),
        facts,
        tests,
        Vec::new(),
        total,
        setup,
        result.flags.contains(MutantOutcomeFlags::STATIC_MUTANT),
        test_files,
        cache_key,
        None,
        0,
    )
    .with_doubled_timeout();
    Job {
        flags: job
            .flags
            .with(JobFlags::ISOLATE_PASSING_BATCHES)
            .with(JobFlags::ERROR_KILL_RETRY),
        first_tests: if widened {
            covering.into_iter().collect()
        } else {
            Vec::new()
        },
        ..job
    }
}

/// Runs each doubtful kill again on one worker, see the module text. A kill that
/// does not repeat makes the other kills of its test file doubtful, so the repeat
/// continues until no kill is left. Each round starts a new companion.
pub(super) fn repeat_doubtful_kills(
    runner: PhaseRunner<'_>,
    facts: &DryRunFacts,
    outcome: &mut ScheduleOutcome,
) -> Result<(), ScheduleError> {
    if !runner.repeats_kills() {
        return Ok(());
    }
    let mut suspects = Suspects::of_run(runner, facts, outcome);
    let mut seen = FxHashSet::default();
    // The first runs left out each test that failed in a control run. Another
    // companion can be the cause of that failure too, so the repeat has its own
    // control results.
    let memo = runner.memo.repeat();
    let mut round = doubts(runner, outcome, facts, &suspects, &mut seen);
    while !round.is_empty() {
        let evidence = (&mut suspects, &mut seen, &mut *outcome);
        round = repeat_round(runner, facts, &memo, &round, evidence)?;
    }
    note_control_failures(outcome, facts, &memo);
    runner.memo.modes.add(&memo.modes);
    runner.memo.add_baseline_evidence(&memo);
    Ok(())
}

/// Repeats the kills of `round`, and gives the kills that this evidence makes
/// doubtful. A repeat can give a kill by an error, so the round ends with the
/// control runs of these kills. The end of the run settles them, see
/// [`super::error_proof::settle_error_kills`].
fn repeat_round(
    runner: PhaseRunner<'_>,
    facts: &DryRunFacts,
    memo: &ControlMemo,
    round: &[Doubt],
    (suspects, seen, outcome): (&mut Suspects, &mut FxHashSet<String>, &mut ScheduleOutcome),
) -> Result<Vec<Doubt>, ScheduleError> {
    let mut next = Vec::new();
    let jobs: VecDeque<Job> = round
        .iter()
        .map(|doubt| {
            let key = outcome.cache_keys.get(&doubt.id).cloned();
            repeat_job(facts, runner.caps, doubt, &outcome.results[&doubt.id], key)
        })
        .collect();
    memo.checks.count_jobs(&jobs, facts);
    let files: BTreeSet<&String> = jobs.iter().flat_map(|job| &job.test_files).collect();
    let files: Vec<String> = files.into_iter().cloned().collect();
    let mut worker = Worker::new(runner.spawner, runner.config, &files, memo);
    worker.index = runner.index;
    worker.facts = Some(facts);
    let total = jobs.len();
    (runner.progress)(MutationProgress::Retries { done: 0, total });
    for (index, (doubt, job)) in round.iter().zip(jobs).enumerate() {
        let stopped = || reserve::expired(runner.config) || fallow_process::stop_requested();
        let attempt = if stopped() {
            None
        } else {
            let attempt = worker
                .run_with_retry(&job, runner.caps)
                .inspect_err(|_| worker.reset())?;
            // A signal also stops the companion, so the result of that run is
            // no evidence.
            (attempt.status != MutantStatus::Pending && !fallow_process::stop_requested())
                .then_some(attempt)
        };
        match attempt {
            Some(attempt) => {
                suspects.note(facts, memo, &outcome.results[&doubt.id], &attempt);
                note_dropped_tests(facts, memo, outcome, &attempt, &doubt.id);
                record_repeat(runner, outcome, doubt, &job, attempt);
                next.extend(doubts(runner, outcome, facts, suspects, seen));
            }
            None => record_no_repeat(outcome, doubt),
        }
        (runner.progress)(MutationProgress::Retries {
            done: index + 1,
            total,
        });
    }
    worker
        .check_open_kills((facts, runner.caps), |_| false)
        .inspect_err(|_| worker.reset())?;
    worker.reset();
    suspects.tests.extend(memo.failed().into_keys());
    next.extend(doubts(runner, outcome, facts, suspects, seen));
    Ok(next)
}

/// Lists each test that the repeat of `id` left out as a baseline failure.
fn note_dropped_tests(
    facts: &DryRunFacts,
    memo: &ControlMemo,
    outcome: &mut ScheduleOutcome,
    attempt: &Attempt,
    id: &str,
) {
    if attempt.dropped_tests.is_empty() {
        return;
    }
    note_control_failures(outcome, facts, memo);
    for test in &attempt.dropped_tests {
        note_restarted_baseline_failure(1, outcome, facts, memo, test.clone(), id);
    }
}

/// Records the result of a repeat. A kill after a pass that does not repeat has a
/// pass before it and no kill after it, so the mutant is `survived`. Each other kill
/// that does not repeat is `flaky`.
fn record_repeat(
    runner: PhaseRunner<'_>,
    outcome: &mut ScheduleOutcome,
    doubt: &Doubt,
    job: &Job,
    mut attempt: Attempt,
) {
    outcome.lost_coverage.note_run(job, &attempt);
    if let Some(finding) = attempt.finding.take() {
        outcome.findings.push(*finding);
    }
    let Some(result) = outcome.results.get_mut(&doubt.id) else {
        return;
    };
    if result.attempts.is_empty() {
        let first = result.first_attempt();
        result.attempts.push(first);
    }
    // The first run can have stopped at a time cap. The repeat runs the same
    // tests, so it does not complete the matrix.
    if !result.verdict.observed_run().1.is_matrix_complete {
        attempt.flags = attempt.flags.without(AttemptFlags::KILL_MATRIX_COMPLETE);
    }
    let kept = attempt.status == MutantStatus::Killed;
    let before = if doubt.reason == Reason::AfterPass {
        MutantStatus::Survived
    } else {
        MutantStatus::Killed
    };
    let status = if kept {
        MutantStatus::Killed
    } else {
        retried_status(before, attempt.status)
    };
    result.verdict =
        super::MutantVerdict::observed(status, attempt.killers(), attempt.kill.clone());
    result.attempts.extend(attempt.records());
    result.duration_ms = if kept {
        attempt.duration_ms
    } else {
        result.attempts[0].duration_ms
    };
    result.failure_kind = attempt.failure_kind.filter(|_| kept);
    result.flags = result
        .flags
        .with(MutantOutcomeFlags::RETRIED)
        .without(MutantOutcomeFlags::RESUMED);
    if kept && attempt.can_store(job) {
        journal_repeat((runner.config, runner.memo), job, &attempt);
    } else {
        outcome.cache_keys.remove(&doubt.id);
    }
}

/// Records a doubtful kill that got no repeat, because the time budget or a
/// signal ended the run. A kill after a pass has two runs that disagree, so the
/// mutant is `flaky`. Each other kill keeps its status and has `unretried` in place of
/// `retried`. The run is `partial`, and the result cache keeps neither.
fn record_no_repeat(outcome: &mut ScheduleOutcome, doubt: &Doubt) {
    outcome.unretried.push(doubt.id.clone());
    outcome.cache_keys.remove(&doubt.id);
    let Some(result) = outcome.results.get_mut(&doubt.id) else {
        return;
    };
    if doubt.reason == Reason::AfterPass {
        result.verdict = super::MutantVerdict::without_killer(MutantStatus::Flaky);
        result.failure_kind = None;
    } else {
        result.flags = result.flags.without(MutantOutcomeFlags::RETRIED);
    }
}
