//! The test sets of a mutant job: the covering tests in fastest-first
//! order, the whole-file widening, and the retry set of a survivor with its
//! weight for the time reserve.

use crate::mutation::scheduler::AttemptFlags;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use fallow_output::MutantStatus;
use rustc_hash::FxHashSet;

use super::window::timeout_ms;
use super::{Attempt, DryRunFacts, Job};

/// Widens `tests` to each passing test of their files. Without
/// `test_filter` the runner runs whole test files (`protocol.md` section 5).
pub(super) fn whole_files(facts: &DryRunFacts, tests: &BTreeSet<String>) -> BTreeSet<String> {
    let files: FxHashSet<&String> = tests
        .iter()
        .filter_map(|test| facts.passing.get(test).map(|(file, _)| file))
        .collect();
    facts
        .passing
        .iter()
        .filter(|(_, (file, _))| files.contains(file))
        .map(|(test, _)| test.clone())
        .collect()
}

/// `tests` in measured fastest-first order, with their total dry-run
/// duration.
pub(super) fn fastest_first(facts: &DryRunFacts, tests: BTreeSet<String>) -> (Vec<String>, f64) {
    let mut timed: Vec<(f64, String)> = tests
        .into_iter()
        .map(|test| (facts.passing.get(&test).map_or(0.0, |entry| entry.1), test))
        .collect();
    timed.sort_by(|left, right| {
        left.0
            .total_cmp(&right.0)
            .then_with(|| left.1.cmp(&right.1))
    });
    let total = timed.iter().map(|(duration, _)| duration).sum();
    (timed.into_iter().map(|(_, test)| test).collect(), total)
}

/// The tests and the timeout of the retry of a survivor: each passing test
/// of the files of `tests`. A test can read a value that an earlier test of
/// its file cached, so the dry run attributes no hit to it (issue #3670).
/// `None` when the files have no other test. The last value is the dry-run
/// time of the retry tests.
pub(super) fn confirmation_tests(
    facts: &DryRunFacts,
    tests: &BTreeSet<String>,
) -> Option<((Vec<String>, u64), f64)> {
    let widened = whole_files(facts, tests);
    (widened.len() > tests.len()).then(|| {
        let (widened, total) = fastest_first(facts, widened);
        ((widened, timeout_ms(total)), total)
    })
}

/// The result cache key of a job whose survivor retry runs only the tests of
/// its first run although its files hold more tests. A survivor of that
/// narrow retry is weaker evidence than a survivor of the wide retry, so it
/// must never answer a run with the wide retry. A job whose files hold no
/// other test runs the same retry in each scope and keeps its key.
pub(super) fn narrow_key(key: String, narrowed: bool) -> String {
    if narrowed {
        format!("retry-covering:{key}")
    } else {
        key
    }
}

/// The dry-run time that the retry tests add to the first-run tests, in
/// whole milliseconds, rounded up. The fixed cost of a run is in the
/// measured first run already, so only the difference counts.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a reserve estimate in milliseconds; the value is clamped first"
)]
pub(super) fn retry_extra_ms(retry_total: f64, first_total: f64) -> u64 {
    let extra = (retry_total - first_total).max(0.0).ceil();
    if extra.is_finite() { extra as u64 } else { 0 }
}

/// Gives the retry queue its preferred order. Under a time budget the
/// cheapest retries come first, so a wide retry of a survivor does not keep
/// the cheap retries of other suspects from their place before the
/// deadline. A worker still takes a job of the test files that its
/// companion holds first. A retry of a timeout costs its doubled timeout,
/// which `timed_out` marks. Each survivor keeps its own wide retry: the
/// clean wide retry of one mutant proves nothing about another mutant of
/// the same function (issue #5488).
pub(super) fn retry_order(suspects: &mut [Job], budgeted: bool, timed_out: impl Fn(&Job) -> bool) {
    if budgeted {
        suspects.sort_by_cached_key(|job| {
            if timed_out(job) {
                job.estimate_ms.max(job.timeout_ms)
            } else {
                job.estimate_ms
            }
        });
    }
}

/// The summed run time of the retries that ran more tests than their first
/// run: the survivor retries with each test of their files. A retry that
/// ran as parts on more workers counts its wall time.
#[derive(Debug, Default)]
pub(super) struct WideTime(AtomicU64);

impl WideTime {
    pub(super) fn add(&self, job: &Job, attempt: &Attempt) {
        if !job.first_tests.is_empty() {
            self.0
                .fetch_add(attempt.duration_ms.unwrap_or(0), Ordering::Relaxed);
        }
    }

    pub(super) fn total(&self) -> Duration {
        Duration::from_millis(self.0.load(Ordering::Relaxed))
    }
}

/// Gives the final status from the first and the retry status. A retry that
/// changes whether the tests detect the mutant gives `flaky`. A timeout or a
/// kill with a killed retry stays detected and is `killed`. A survivor with a timed-out
/// retry stays `survived`: the first run finished all tests with the mutant
/// active, and host load alone can make the retry time out.
pub(super) const fn retried_status(first: MutantStatus, retry: MutantStatus) -> MutantStatus {
    match (first, retry) {
        (_, MutantStatus::RuntimeError) => MutantStatus::RuntimeError,
        (_, MutantStatus::NoCoverage) => MutantStatus::NoCoverage,
        (MutantStatus::Survived, MutantStatus::Survived | MutantStatus::Timeout) => {
            MutantStatus::Survived
        }
        (MutantStatus::Timeout, MutantStatus::Timeout) => MutantStatus::Timeout,
        (MutantStatus::Timeout | MutantStatus::Killed, MutantStatus::Killed) => {
            MutantStatus::Killed
        }
        _ => MutantStatus::Flaky,
    }
}

/// The final status of a retried job from its first status and the retry.
/// A kill by a test that the first run did not execute is no disagreement
/// with the first run. The worker already confirmed it with a control run.
/// A kill in a run of each test file alone after a process of more files
/// passed is no disagreement either. The first run had the global state of
/// the earlier files of its process, and the dry run had none (issue #6280).
pub(super) fn retry_status(first: MutantStatus, job: &Job, retry: &Attempt) -> MutantStatus {
    if job
        .flags
        .contains(crate::mutation::scheduler::JobFlags::WATCHDOG_RETRY)
        && retry.flags.contains(AttemptFlags::NO_RESULT)
        && !retry.flags.contains(AttemptFlags::SETTLED)
    {
        return MutantStatus::Pending;
    }
    // A pass in a shared process alone never proves a survivor, so the
    // timeout of the runs of each file alone stands.
    if first == MutantStatus::Survived
        && retry.status == MutantStatus::Timeout
        && job
            .flags
            .contains(crate::mutation::scheduler::JobFlags::CONFIRMS_SHARED_PASS)
    {
        return MutantStatus::Timeout;
    }
    if first == MutantStatus::Survived
        && retry.status == MutantStatus::Killed
        && (job.is_new_killer(retry.killed_by.as_ref())
            || retry.flags.contains(AttemptFlags::ISOLATED_AFTER_PASS))
    {
        MutantStatus::Killed
    } else {
        retried_status(first, retry.status)
    }
}

/// The final status of a confirmation pass after an unsettled first-pass
/// `timeout` whose doubled-timeout retry returned `survived`. A second clean
/// survival confirms `survived`. A kill by a test that the covering retry did
/// not execute is `killed` after its control check. A timeout or a kill by a
/// covering test that passed in the retry is `flaky`.
pub(super) fn timeout_confirmation_status(job: &Job, confirm: &Attempt) -> MutantStatus {
    match confirm.status {
        MutantStatus::RuntimeError => MutantStatus::RuntimeError,
        MutantStatus::NoCoverage => MutantStatus::NoCoverage,
        MutantStatus::Survived if !confirm.flags.contains(AttemptFlags::SYNTHETIC_SURVIVOR) => {
            MutantStatus::Survived
        }
        MutantStatus::Killed
            if job.is_new_killer(confirm.killed_by.as_ref())
                || confirm.flags.contains(AttemptFlags::ISOLATED_AFTER_PASS) =>
        {
            MutantStatus::Killed
        }
        _ => MutantStatus::Flaky,
    }
}
