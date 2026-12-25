//! The results of earlier runs: the result cache lookup, the outcome
//! journal of an interrupted run, and the journal writes of a running
//! schedule.

use crate::mutation::scheduler::ScheduleConfigFlags;
use fallow_output::{MutantStatus, MutantTimeoutCause};

use super::super::protocol::Ready;
use super::control::ControlMemo;
use super::first_pass::retry_of;
use super::kill::{KillState, Killers, MutantVerdict, SettledVerdict, verdict_accessors};
use super::reserve::Retry;
use super::verdict::Verdict;
use super::{
    Attempt, DryRunFacts, Job, JobContext, MutantOutcome, ScheduleConfig, ScheduleOutcome,
    ScheduledMutant,
};

/// A result of an earlier run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedResult {
    pub verdict: SettledVerdict,
    pub duration_ms: Option<u64>,
    /// True when the stored status came from a first run and a retry.
    pub retried: bool,
    /// What stopped a cached `timeout` run. `None` for each other status.
    pub timeout_cause: Option<MutantTimeoutCause>,
}

verdict_accessors!(CachedResult);

/// The cache and journal entry id of one overlay edit, keyed by its patch
/// digest so renaming a document entry reuses its stored result.
#[must_use]
pub fn overlay_entry_id(patch_sha256: &str) -> String {
    format!("overlay:{patch_sha256}")
}

/// Looks up the result of a mutant from an earlier run.
pub trait ResultLookup: std::fmt::Debug + Send + Sync {
    /// The cache key of `mutant` with these covering tests and their test
    /// files, for the runner that `ready` describes.
    fn key(
        &self,
        ready: &Ready,
        mutant: &ScheduledMutant,
        tests: &[String],
        test_files: &[String],
    ) -> String;

    /// The cache key of one whole-file overlay edit for `file` and
    /// `patch_sha256` with these covering tests and their test files.
    fn overlay_key(
        &self,
        ready: &Ready,
        file: &str,
        patch_sha256: &str,
        tests: &[String],
        test_files: &[String],
    ) -> String {
        let _ = (ready, tests, test_files);
        format!("overlay:{file}:{patch_sha256}")
    }

    /// The stored result of `mutant_id` under `key`.
    fn get(&self, mutant_id: &str, key: &str) -> Option<CachedResult>;
}

/// Keeps the final results of a run on disk while the run continues, so an
/// interrupted run does not lose them. Only a `killed` result and a
/// `survived` result that a retry confirmed are final.
pub trait OutcomeJournal: std::fmt::Debug + Send + Sync {
    /// The key of `mutant`: the same key as [`ResultLookup::key`].
    fn key(
        &self,
        ready: &Ready,
        mutant: &ScheduledMutant,
        tests: &[String],
        test_files: &[String],
    ) -> String;

    /// The key of one whole-file overlay edit: the same key as
    /// [`ResultLookup::overlay_key`].
    fn overlay_key(
        &self,
        ready: &Ready,
        file: &str,
        patch_sha256: &str,
        tests: &[String],
        test_files: &[String],
    ) -> String {
        let _ = (ready, tests, test_files);
        format!("overlay:{file}:{patch_sha256}")
    }

    /// The result of `mutant_id` from the journal of an interrupted run, when
    /// its key is `key`. `None` when the run does not resume.
    fn resumed(&self, mutant_id: &str, key: &str) -> Option<CachedResult>;

    /// Adds one final result. The scheduler calls it from worker threads.
    fn append(&self, mutant_id: &str, key: &str, result: &CachedResult);

    /// Removes the result of `mutant_id`, when the journal has one. A resumed
    /// run then runs the mutant again.
    fn retract(&self, mutant_id: &str, key: &str);
}

/// Where a result of an earlier run comes from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum StoredSource {
    Cache,
    Journal,
}

/// The result of an earlier run for `mutant` under `key`: first the journal
/// of an interrupted run, then the result cache.
fn stored_result(
    context: &JobContext<'_>,
    key: Option<&String>,
    mutant: &ScheduledMutant,
) -> Option<(CachedResult, StoredSource)> {
    let key = key?;
    let resumed = context
        .journal
        .and_then(|journal| journal.resumed(&mutant.id, key))
        .map(|hit| (hit, StoredSource::Journal));
    resumed
        .or_else(|| {
            context
                .cache
                .and_then(|cache| cache.get(&mutant.id, key))
                .map(|hit| (hit, StoredSource::Cache))
        })
        .filter(|(hit, _)| !context.collects_evidence() || hit.is_matrix_complete())
}

/// The outcome of a result of an earlier run, with its covering `tests`.
fn stored_outcome(
    (hit, source): (CachedResult, StoredSource),
    tests: &[String],
    static_mutant: bool,
) -> MutantOutcome {
    let mut covering_tests = tests.to_vec();
    covering_tests.sort_unstable();
    MutantOutcome {
        flags: fallow_types::flag_set!(crate::mutation::scheduler::MutantOutcomeFlags {
            STATIC_MUTANT: static_mutant,
            // The cache records whether the stored result was retried. The journal
            // has no `retried` field yet and stores a survivor only after its retry.
            RETRIED: match source {
                StoredSource::Cache => hit.retried,
                StoredSource::Journal => hit.retried || hit.status() == MutantStatus::Survived,
            },
            CACHED: source == StoredSource::Cache,
            RESUMED: source == StoredSource::Journal,
        }),
        prune_reason: None,
        covering_tests,
        duration_ms: hit.duration_ms,
        attempts: Vec::new(),
        timeout_cause: hit
            .timeout_cause
            .filter(|_| hit.status() == MutantStatus::Timeout),
        failure_kind: None,
        verdict: MutantVerdict::Settled(hit.verdict),
    }
}

/// The key of `mutant` with these tests. The cache and the journal compute
/// the same key. `None` without a cache and without a journal.
/// A target-mode key also covers the target tests of the mutant, so a result
/// with other targets never gives target evidence. The target-first mode and
/// the full mode have their own keys, because a `not_killed_by_target` result
/// has no status for the full mode.
pub(super) fn job_key(
    context: &JobContext<'_>,
    mutant: &ScheduledMutant,
    (tests, targets): (&[String], &[String]),
    test_files: &[String],
) -> Option<String> {
    match (context.cache, context.journal) {
        (Some(cache), _) => Some(cache.key(context.ready, mutant, tests, test_files)),
        (None, Some(journal)) => Some(journal.key(context.ready, mutant, tests, test_files)),
        (None, None) => None,
    }
    .map(|key| {
        if context.targets.is_some() && context.target_full {
            format!("targets:{}:{key}", targets_digest(targets))
        } else if context.targets.is_some() {
            format!("targets-first:{}:{key}", targets_digest(targets))
        } else if context.kill_matrix {
            format!("matrix:{key}")
        } else {
            key
        }
    })
}

/// The SHA-256 hex digest of the sorted target tests.
fn targets_digest(targets: &[String]) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write as _;
    let mut sorted: Vec<&str> = targets.iter().map(String::as_str).collect();
    sorted.sort_unstable();
    let mut hasher = Sha256::new();
    for target in sorted {
        hasher.update((target.len() as u64).to_le_bytes());
        hasher.update(target.as_bytes());
    }
    hasher
        .finalize()
        .iter()
        .fold(String::new(), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        })
}

/// Records the result of an earlier run for `mutant`, and returns true when
/// one exists. The mutant then needs no job.
pub(super) fn record_stored(
    (context, facts): (&JobContext<'_>, &DryRunFacts),
    key: Option<&String>,
    mutant: &ScheduledMutant,
    tests: &[String],
    static_mutant: bool,
    outcome: &mut ScheduleOutcome,
) -> bool {
    // The key covers the first-run tests and their files, not each test of
    // a wider retry. A stored kill by a test that no longer passes, for
    // example a test that a control run or the second dry run dropped, is no
    // evidence, so the mutant runs again.
    let Some(stored) = stored_result(context, key, mutant).filter(|(hit, _)| {
        hit.killed_by()
            .into_iter()
            .chain(hit.killing_tests())
            .all(|test| facts.passing.contains_key(test))
    }) else {
        return false;
    };
    let stored = stored_outcome(stored, tests, static_mutant);
    // The result cache stores a resumed result, because the interrupted run
    // never saved its cache.
    if let (true, Some(key)) = (
        stored
            .flags
            .contains(crate::mutation::scheduler::MutantOutcomeFlags::RESUMED),
        key,
    ) {
        outcome.cache_keys.insert(mutant.id.clone(), key.clone());
    }
    outcome.results.insert(mutant.id.clone(), stored);
    true
}

/// Adds a final result of `job` to the journal of `config`. A job without a
/// key has no journal. A kill by an error waits for its proof, see
/// [`super::error_proof`].
fn journal_result(
    (config, memo): (&ScheduleConfig, &ControlMemo),
    job: &Job,
    (status, killers, kill): (MutantStatus, Killers, KillState),
    run: FinalRun,
) {
    if (config.flags.contains(ScheduleConfigFlags::KILL_MATRIX) || !config.targets.is_empty())
        && !killers.is_matrix_complete
    {
        return;
    }
    if let (Some(journal), Some(key)) = (&config.journal, &job.cache_key) {
        let verdict = MutantVerdict::observed(status, killers, kill);
        memo.error_kills
            .journal(journal.as_ref(), (&job.id, key), verdict, run);
    }
}

/// The facts of a final result that do not depend on its killers.
#[derive(Debug, Clone, Copy)]
pub(super) struct FinalRun {
    pub(super) duration_ms: Option<u64>,
    pub(super) retried: bool,
}

impl FinalRun {
    pub(super) const fn stored(self, verdict: SettledVerdict) -> CachedResult {
        CachedResult {
            verdict,
            duration_ms: self.duration_ms,
            retried: self.retried,
            timeout_cause: None,
        }
    }
}

/// Journals the first run of a job when its status is final: a kill, a
/// mutant that no target kills, or a survivor with no retry. Each job that
/// gets a retry, and each other status, runs again in a later run.
pub(super) fn journal_first_run(
    (config, memo): (&ScheduleConfig, &ControlMemo),
    job: &Job,
    attempt: &Attempt,
) {
    let final_status = matches!(
        attempt.status,
        MutantStatus::Killed | MutantStatus::Survived | MutantStatus::NotKilledByTarget
    ) && retry_of(
        config.flags.contains(ScheduleConfigFlags::TARGET_FULL),
        job,
        attempt,
    ) == Retry::None;
    if !final_status || !attempt.can_store(job) {
        return;
    }
    journal_result(
        (config, memo),
        job,
        (attempt.status, attempt.killers(), attempt.kill.clone()),
        FinalRun {
            duration_ms: attempt.duration_ms,
            retried: attempt.host_retry.is_some(),
        },
    );
}

/// Only final kills and survivors with all covering tests can be resumed.
/// Timeout confirmation uses the same decision as the report.
pub(super) fn journal_verdict(
    context: (&ScheduleConfig, &ControlMemo),
    job: &Job,
    attempt: &Attempt,
    verdict: Verdict,
) {
    if !attempt.can_store(job)
        || !(verdict.status == MutantStatus::Killed
            || (verdict.status == MutantStatus::Survived && attempt.dropped_tests.is_empty()))
    {
        return;
    }
    let killers = Killers {
        is_matrix_complete: verdict.kill_matrix_complete,
        ..attempt.killers()
    };
    journal_result(
        context,
        job,
        (verdict.status, killers, attempt.kill.clone()),
        FinalRun {
            duration_ms: verdict.duration_ms,
            retried: true,
        },
    );
}

/// Journals a kill that its serial repeat confirmed.
pub(super) fn journal_repeat(
    context: (&ScheduleConfig, &ControlMemo),
    job: &Job,
    attempt: &Attempt,
) {
    journal_result(
        context,
        job,
        (attempt.status, attempt.killers(), attempt.kill.clone()),
        FinalRun {
            duration_ms: attempt.duration_ms,
            retried: true,
        },
    );
}

/// Removes the journaled kill of the mutant `id`, because the kill needs a
/// serial repeat.
pub(super) fn retract_journaled(config: &ScheduleConfig, id: &str, key: Option<&String>) {
    if let (Some(journal), Some(key)) = (&config.journal, key) {
        journal.retract(id, key);
    }
}
