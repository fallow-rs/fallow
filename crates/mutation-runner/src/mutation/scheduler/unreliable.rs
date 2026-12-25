//! Detects a run whose baseline is not reliable (issue #7302).
//!
//! The dry run shows that a test passes after the earlier tests of its file. A
//! control run repeats these tests with no active mutant. When the test fails
//! there, the control run contradicts the dry run. A test that depends on the
//! test order does not: it fails only without an earlier test. Many
//! contradictions show that the tests lost a resource during the run, for
//! example the free network ports of the host.
//!
//! A test that never passes a second time does not show this. An example is a
//! test that creates a file and fails when the file exists. Each run of the
//! project gives the same result for it, so it stays a baseline failure. Only a
//! test that also passed in a companion that already ran it counts.
//!
//! Only a failed control run shows this. A run with no failed control run can
//! have the same problem.

use std::collections::BTreeMap;
use std::sync::{MutexGuard, PoisonError};
use std::time::Instant;

use fallow_output::{MutantStatus, UNRELIABLE_BASELINE_CODE};
use rustc_hash::{FxHashMap, FxHashSet};

use super::super::protocol::{RunResult, TestStatus};
use super::clock::Clock;
use super::control::{ControlMemo, FailedTest, TestFailure, first_line};
use super::error_proof::settle_error_kills;
use super::kill::UnprovenKill;
use super::overlay::static_test_files_for;
use super::retry_set::whole_files;
use super::{
    Attempt, BaselineFailure, DryRunFacts, Job, JobContext, JobFlags, MutantOutcome, MutantVerdict,
    ScheduleConfig, ScheduleFinding, ScheduleOutcome, SchedulePlan, Worker, covering_tests,
};

/// The number of contradicted tests that makes a run not reliable. One flaky
/// test can contradict the dry run, and the other tests then still give a
/// result.
const UNRELIABLE_TESTS: usize = 5;

/// The tests that contradict the dry run, each with its failure.
pub(super) type ContradictedTests = BTreeMap<String, TestFailure>;

/// The contradictions of the dry run. The journal reads the clock and the times
/// under the lock of this value, and so does the writer. So a contradiction
/// that the journal does not see gets a later time than the read.
#[derive(Debug, Default, Clone)]
pub(super) struct Contradictions {
    pub(super) tests: ContradictedTests,
    /// The time of each run that contradicts the dry run.
    pub(super) times: Vec<Instant>,
}

/// The covering tests of each mutant that ran without one of them, from the
/// dry run. The lost test can be the test that detects the mutant.
#[derive(Debug, Clone, Default)]
pub struct LostCoverage {
    /// The mutants that lost a test in the self-check. Each later run leaves
    /// the test out.
    self_check: FxHashMap<String, Vec<String>>,
    /// The mutants with a run that left out a covering test.
    runs: FxHashMap<String, Vec<String>>,
    /// The mutants with a run in which each covering test passed.
    survived: FxHashSet<String>,
    /// The overlay edits that lost a test in the self-check, by their key.
    overlays: FxHashMap<String, Vec<String>>,
}

impl LostCoverage {
    /// Notes one run of `job`. Call it with the attempt of the run, before a
    /// retry rule changes its status: a retry that times out keeps the status
    /// `survived` and does not prove it.
    pub(super) fn note_run(&mut self, job: &Job, attempt: &Attempt) {
        let hits = if job.first_tests.is_empty() {
            &job.tests
        } else {
            &job.first_tests
        };
        if attempt.dropped_tests.iter().any(|test| hits.contains(test)) {
            self.runs.insert(job.id.clone(), hits.clone());
        } else if matches!(
            attempt.status,
            MutantStatus::Survived | MutantStatus::NotKilledByTarget
        ) && !attempt.is_unproven_survivor()
            && !job.flags.contains(JobFlags::PARTIAL_STAGES)
        {
            self.survived.insert(job.id.clone());
        }
    }

    /// The covering tests of the mutant `id` when `status` has no proof from a
    /// run with each of them.
    fn of(&self, id: &str, status: MutantStatus) -> Option<&Vec<String>> {
        self.self_check.get(id).or_else(|| {
            self.runs
                .get(id)
                .filter(|_| status == MutantStatus::NoCoverage || !self.survived.contains(id))
        })
    }
}

impl DryRunFacts {
    /// True when `test` runs after the tests `ran`, and these hold each test
    /// that passed before it in the dry run of its file. A test of
    /// `contradicted` can be absent: the run lost it. False when the dry run
    /// gives no order for the test, or when more than one test has its id.
    fn runs_in_dry_run_order(
        &self,
        ran: &FxHashSet<&str>,
        test: &str,
        contradicted: &ContradictedTests,
    ) -> bool {
        !self.duplicates.contains(test)
            && self
                .passing
                .get(test)
                .and_then(|(file, _)| self.file_order.get(file))
                .is_some_and(|order| order.iter().any(|known| known == test))
            && self
                .left_out_before(ran, test, |earlier| contradicted.contains_key(earlier))
                .is_empty()
    }
}

impl ControlMemo {
    /// Each test that contradicts the dry run.
    pub(super) fn contradicted_tests(&self) -> Vec<String> {
        self.contradictions().tests.keys().cloned().collect()
    }

    /// Adds the contradicted and the repeated tests of `other`, the memo of a
    /// later phase of the same run.
    pub(super) fn add_baseline_evidence(&self, other: &Self) {
        let from = other.contradictions().clone();
        if let Ok(mut to) = self.contradictions.lock() {
            for (test, failure) in from.tests {
                to.tests.entry(test).or_insert(failure);
            }
            to.times.extend(from.times);
        }
        if let Ok(mut to) = self.repeated.lock()
            && let Ok(from) = other.repeated.lock()
        {
            to.extend(from.iter().cloned());
        }
    }

    /// The tests that contradict the dry run and that can pass more than one
    /// time.
    fn unreliable_tests(&self) -> ContradictedTests {
        let contradictions = self.contradictions();
        let Ok(repeated) = self.repeated.lock() else {
            return ContradictedTests::new();
        };
        contradictions
            .tests
            .iter()
            .filter(|(test, _)| repeated.contains(*test))
            .map(|(test, failure)| (test.clone(), failure.clone()))
            .collect()
    }

    /// The contradictions so far. The lock stays until the guard ends.
    pub(super) fn contradictions(&self) -> MutexGuard<'_, Contradictions> {
        self.contradictions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes each failed test of a run with no active mutant that contradicts
    /// the dry run of `facts`. `tests` has each test of the report of the run,
    /// in the order of that report, which is the order of the dry-run report.
    /// The cause of a contradiction can also give an `error` under a mutant, so
    /// the next `error` kills need a control run, as under host load.
    pub(super) fn note_contradictions<'t>(
        &self,
        (facts, clock): (&DryRunFacts, &dyn Clock),
        reason: &'static str,
        tests: impl IntoIterator<Item = (&'t str, TestStatus, Option<&'t str>)>,
    ) {
        let mut contradictions = self.contradictions();
        let mut contradicts = false;
        let mut ran = FxHashSet::default();
        for (test, status, error) in tests {
            if status == TestStatus::Fail
                && facts.runs_in_dry_run_order(&ran, test, &contradictions.tests)
            {
                contradictions
                    .tests
                    .entry(test.to_owned())
                    .or_insert_with(|| (reason, error.map(str::to_owned)));
                contradicts = true;
            }
            if matches!(status, TestStatus::Pass | TestStatus::Fail) {
                ran.insert(test);
            }
        }
        if contradicts {
            let now = clock.now();
            contradictions.times.push(now);
            drop(contradictions);
            self.load.note(now);
        }
    }
}

impl Worker<'_> {
    /// [`ControlMemo::note_contradictions`] with the facts of this worker.
    pub(super) fn note_contradictions<'t>(
        &self,
        reason: &'static str,
        tests: impl IntoIterator<Item = (&'t str, TestStatus, Option<&'t str>)>,
    ) {
        if let Some(facts) = self.facts {
            let clock = self.config.clock.as_ref();
            self.memo.note_contradictions((facts, clock), reason, tests);
        }
    }

    /// Notes each test of `result` that passed although this companion ran it
    /// before. A test that the companion took from the index of another
    /// companion has no earlier run here.
    pub(super) fn note_repeated(&self, result: &RunResult) {
        let Ok(mut repeated) = self.memo.repeated.lock() else {
            return;
        };
        for test in &result.tests {
            if test.status == TestStatus::Pass
                && !self.unproven.contains_key(&test.test_id)
                && !repeated.contains(&test.test_id)
            {
                repeated.insert(test.test_id.clone());
            }
        }
    }

    /// [`Self::note_contradictions`] for a control run.
    pub(super) fn note_control_contradictions(&self, reason: &'static str, result: &RunResult) {
        self.note_contradictions(
            reason,
            result
                .tests
                .iter()
                .map(|test| (test.test_id.as_str(), test.status, test.message.as_deref())),
        );
    }
}

/// Notes each mutant that loses a covering test, because a test of `failed`
/// failed in the self-check. Call it before the facts drop these tests.
pub(super) fn note_self_check(
    (plan, facts, context): (&SchedulePlan, &DryRunFacts, &JobContext<'_>),
    failed: &[FailedTest],
    lost: &mut LostCoverage,
) {
    if failed.is_empty() {
        return;
    }
    let caps = context.ready.capabilities;
    let failed: FxHashSet<&str> = failed.iter().map(|test| test.test_id.as_str()).collect();
    let mutants = plan
        .mutants
        .iter()
        .chain(&plan.pending)
        .chain(&plan.sampled_out)
        .map(|mutant| (mutant, false))
        .chain(plan.unreached.iter().map(|mutant| (mutant, true)));
    for (mutant, map_miss) in mutants {
        let static_mutant = facts.static_ids.contains(&mutant.id);
        let mut hits = covering_tests(
            plan,
            facts,
            context.dry_files,
            mutant,
            static_mutant,
            map_miss,
        );
        if !caps.test_filter {
            hits = whole_files(facts, &hits);
        }
        // In the target-first mode, only a target test decides the result. In
        // each target mode, a mutant that no target covers is `pruned`.
        let is_target = |test: &String| context.targets.is_none_or(|ids| ids.contains(test));
        if hits.iter().any(is_target)
            && hits.iter().any(|test| {
                failed.contains(test.as_str()) && (context.target_full || is_target(test))
            })
        {
            lost.self_check
                .insert(mutant.id.clone(), hits.into_iter().collect());
        }
    }
    for overlay in &plan.overlays {
        let files = static_test_files_for(plan, &overlay.file);
        let hits: Vec<String> = facts
            .passing
            .iter()
            .filter(|(_, (file, _))| files.contains(file))
            .map(|(test, _)| test.clone())
            .collect();
        if hits.iter().any(|test| failed.contains(test.as_str())) {
            lost.overlays.insert(overlay.key.clone(), hits);
        }
    }
}

/// True when `result` says that no test detects the mutant, or that the mutant
/// did not run. A run without a covering test does not prove that.
fn is_undetected(result: &MutantOutcome) -> bool {
    result.verdict == MutantVerdict::NoTest
        || matches!(
            result.status(),
            MutantStatus::NoCoverage | MutantStatus::Survived | MutantStatus::NotKilledByTarget
        )
        || (result.status() == MutantStatus::Pruned
            && result.prune_reason == Some(crate::mutation::report::NO_TARGET_COVERAGE))
}

/// Gives a run with a baseline that is not reliable its finding, and marks
/// each mutant without a detection that lost a covering test as
/// `runtime_error`. A mutant that only an unproven kill detects has the same
/// status, see [`settle_error_kills`]. A mutant that the plan did not run gets
/// no result, so it stays `pending`. Each contradicted test is a baseline
/// failure, so the report of the run is `partial` and `--compare` does not
/// accept it.
pub(super) fn mark_unreliable_run(
    (plan, config): (&SchedulePlan, &ScheduleConfig),
    facts: &DryRunFacts,
    outcome: &mut ScheduleOutcome,
    memo: &ControlMemo,
) {
    let lost = std::mem::take(&mut outcome.lost_coverage);
    let contradicted = memo.unreliable_tests();
    if contradicted.len() < UNRELIABLE_TESTS {
        settle_error_kills((plan, config), outcome, memo, None);
        return;
    }
    let times = memo.contradictions().times.clone();
    let unproven_kills = settle_error_kills((plan, config), outcome, memo, Some(&times));
    note_contradicted_failures(outcome, facts, &contradicted);
    let mut unproven = 0;
    for mutant in plan
        .pending
        .iter()
        .filter(|mutant| !outcome.promoted.contains(&mutant.id))
        .chain(&plan.sampled_out)
    {
        if outcome.results.get(&mutant.id).is_some_and(|result| {
            is_undetected(result) && lost.of(&mutant.id, result.status()).is_some()
        }) {
            outcome.results.remove(&mutant.id);
        }
    }
    // The dry run reached these mutants although the static map did not. After
    // the loss of their tests they have no job, and so no result.
    for mutant in &plan.unreached {
        if lost.self_check.contains_key(&mutant.id) {
            outcome
                .results
                .entry(mutant.id.clone())
                .or_insert_with(MutantOutcome::no_coverage);
        }
    }
    for (id, result) in &mut outcome.results {
        let Some(hits) = lost.of(id, result.status()) else {
            continue;
        };
        if result.verdict == MutantVerdict::Unproven(UnprovenKill::Refuted) {
            add_hits(&mut result.covering_tests, hits);
        }
        if !is_undetected(result) {
            continue;
        }
        unproven += 1;
        result.verdict = MutantVerdict::without_killer(MutantStatus::RuntimeError);
        result.prune_reason = None;
        add_hits(&mut result.covering_tests, hits);
        outcome.cache_keys.remove(id);
        outcome.unretried.retain(|unretried| unretried != id);
    }
    for overlay in &plan.overlays {
        let Some(hits) = lost.overlays.get(&overlay.key) else {
            continue;
        };
        // A file that the runner did not load has no covering test at all.
        if outcome.unloaded_paths.contains(&overlay.file) {
            continue;
        }
        if let Some(result) = outcome.overlay_results.get_mut(&overlay.key)
            && matches!(
                result.status(),
                MutantStatus::NoCoverage | MutantStatus::Survived
            )
        {
            unproven += 1;
            result.verdict = MutantVerdict::without_killer(MutantStatus::RuntimeError);
            result.cache_key = None;
            add_hits(&mut result.covering_tests, hits);
        }
    }
    outcome
        .findings
        .push(unreliable_finding(&contradicted, unproven, unproven_kills));
}

/// Adds each test of `contradicted` that is not a baseline failure yet, for
/// example a test of a timeout check, or a test that covers no mutant.
fn note_contradicted_failures(
    outcome: &mut ScheduleOutcome,
    facts: &DryRunFacts,
    contradicted: &ContradictedTests,
) {
    let known: FxHashSet<String> = outcome
        .baseline_failures
        .iter()
        .filter_map(|failure| failure.test_id.clone())
        .collect();
    for (test_id, (reason, error)) in contradicted {
        if known.contains(test_id) {
            continue;
        }
        let test = FailedTest {
            test_id: test_id.clone(),
            error: error.clone(),
        };
        outcome.baseline_failures.push(BaselineFailure {
            file: facts.passing.get(test_id).map(|(file, _)| file.clone()),
            message: Some(test.message(reason)),
            test_id: Some(test.test_id),
            mutant_ids: Vec::new(),
        });
    }
}

fn add_hits(covering_tests: &mut Vec<String>, hits: &[String]) {
    covering_tests.extend_from_slice(hits);
    covering_tests.sort_unstable();
    covering_tests.dedup();
}

fn unreliable_finding(
    contradicted: &ContradictedTests,
    unproven: usize,
    unproven_kills: usize,
) -> ScheduleFinding {
    let example = contradicted
        .iter()
        .next()
        .map(|(test, (_, error))| {
            let error = error
                .as_deref()
                .map_or_else(String::new, |error| format!(": {}", first_line(error)));
            format!(" For example: {test}{error}")
        })
        .unwrap_or_default();
    let lost = match unproven {
        0 => String::new(),
        1 => " 1 mutant lost a covering test and has the status `runtime_error`.".to_owned(),
        count => {
            format!(" {count} mutants lost a covering test and have the status `runtime_error`.")
        }
    };
    let kills = match unproven_kills {
        0 => String::new(),
        1 => " 1 mutant has only a kill that no control run proves, and has the status `runtime_error`.".to_owned(),
        count => format!(
            " {count} mutants have only a kill that no control run proves, and have the status `runtime_error`."
        ),
    };
    ScheduleFinding {
        code: UNRELIABLE_BASELINE_CODE,
        message: format!(
            "this run is not reliable: {} tests passed in the dry run and in a later run, and also failed in the same order with no active mutant. The host can have no free network ports, or another resource can be used up.{lost}{kills} Fallow does not check a kill by an assertion failure, and such a kill can also come from this cause. Run again, for example with a lower --concurrency. Fallow gives this error only when control runs fail, so a run without it can have the same problem.{example}",
            contradicted.len()
        ),
        mutant_id: None,
        stderr_tail: None,
    }
}
