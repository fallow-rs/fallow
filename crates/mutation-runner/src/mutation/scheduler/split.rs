//! The split of a wide mutant over idle workers (issue #5422).
//!
//! A job whose covering tests are in many test files can outlast the rest of
//! the queue, and the other workers then stay idle while it runs. When the
//! runner can take the test index, the scheduler gives the job to more than
//! one worker: each part holds whole test files, and any companion can run
//! it. The parts together give one attempt with the rules of one run:
//!
//! - a kill in a part decides `killed`; `killed_by` is the first killer by
//!   test id, so the result depends neither on the part that ends first nor
//!   on the measured test durations;
//! - the mutant is `survived` only when each part ends with no failure;
//! - `duration_ms` is the wall time from the split to the end of the last
//!   part.
//!
//! When the kills of the run moved tests to the front of the job (issue
//! #5500), those tests run first as a small probe part. The other parts
//! start only when the probe does not kill the mutant. After a kill they do
//! not run, so `killed_by` is the killer of the probe.
//!
//! The report and the cache key read the whole job, never a part.

use crate::mutation::scheduler::AttemptFlags;
use crate::mutation::scheduler::JobFlags;
use std::sync::atomic::AtomicUsize;

use super::*;

/// The smallest estimated time of one part, in milliseconds, on the scale of
/// [`Job::estimate_ms`]. Each part pays
/// one request and the setup of its test files in its companion, so a
/// shorter part gains less than it costs.
const MIN_PART_MS: u64 = 1000;

/// The longest wait of an idle worker before it checks the queue again
/// while a probe part is open. A probe end wakes the workers before that.
const PROBE_WAIT: Duration = Duration::from_millis(200);

/// The probe parts that still hold back the other parts of their job. An
/// idle worker waits for them instead of ending, so the held parts still
/// run on more than one worker.
#[derive(Debug, Default)]
pub(super) struct ProbeWait {
    open: AtomicUsize,
    ended: std::sync::Condvar,
}

/// One part of a split job.
#[derive(Debug, Clone)]
pub(super) struct Part {
    group: Arc<Split>,
    /// The smallest test id of this part.
    first: String,
}

impl Part {
    /// The sorted test files of the whole job before the split.
    pub(super) fn whole_files(&self) -> &[String] {
        &self.group.job.test_files
    }

    /// True on the first part of this split job that claims its worker mode,
    /// so all parts of one job count as one job in its file set.
    pub(super) fn claim_once(&self) -> bool {
        !self.group.claimed.swap(true, Ordering::Relaxed)
    }
}

/// The shared state of the parts of one job.
#[derive(Debug)]
struct Split {
    job: Job,
    parts: usize,
    started: Instant,
    state: Mutex<SplitState>,
    /// The smallest test id of the probe part. `None` without a probe.
    probe: Option<String>,
    /// The test sets of the parts that wait for the end of the probe.
    held: Mutex<Vec<Vec<String>>>,
    /// True after a part of this job has claimed its worker mode.
    claimed: AtomicBool,
}

#[derive(Debug, Default)]
struct SplitState {
    /// The attempt of each part that ran, with the `first` of the part.
    attempts: Vec<(String, Attempt)>,
    /// The count of the parts that ran or that a kill made unnecessary.
    ended: usize,
    /// The smallest killer id so far.
    kill_at: Option<String>,
}

impl Split {
    /// True when a part whose smallest test id is `first` cannot change the
    /// result: a test with a smaller id killed the mutant. A run that
    /// collects the kill matrix needs each killing test, so it runs each
    /// part.
    fn skips(&self, first: &str, collects_evidence: bool) -> bool {
        !collects_evidence
            && self.state.lock().is_ok_and(|state| {
                state
                    .kill_at
                    .as_deref()
                    .is_some_and(|kill_at| kill_at < first)
            })
    }

    /// The held parts after the end of the part `first`: empty unless that
    /// part is the probe. The second value is true when the probe killed
    /// the mutant, so the held parts do not run.
    fn take_held(&self, first: &str, attempt: Option<&Attempt>) -> (Vec<Vec<String>>, bool) {
        if self.probe.as_deref() != Some(first) {
            return (Vec::new(), false);
        }
        let held = self
            .held
            .lock()
            .map(|mut held| std::mem::take(&mut *held))
            .unwrap_or_default();
        let killed = attempt.is_some_and(|attempt| attempt.status == MutantStatus::Killed);
        (held, killed)
    }

    /// Ends one part. `attempt` is `None` for a part that did not run. Gives
    /// the whole job, its merged attempt and the wall time after the last
    /// part.
    fn end(&self, first: &str, attempt: Option<Attempt>, now: Instant) -> Option<Ended> {
        let mut state = self.state.lock().ok()?;
        state.ended += 1;
        if let Some(attempt) = attempt {
            if attempt.status == MutantStatus::Killed {
                let at = kill_key(first, &attempt).to_owned();
                if state.kill_at.as_ref().is_none_or(|known| at < *known) {
                    state.kill_at = Some(at);
                }
            }
            state.attempts.push((first.to_owned(), attempt));
        }
        if state.ended < self.parts {
            return None;
        }
        let attempts = std::mem::take(&mut state.attempts);
        drop(state);
        let wall = now.saturating_duration_since(self.started);
        let incomplete_parts = attempts.len() < self.parts
            || attempts.iter().any(|(_, attempt)| {
                matches!(
                    attempt.status,
                    MutantStatus::Pending | MutantStatus::RuntimeError | MutantStatus::Flaky
                )
            });
        let merged = self.merge(attempts, wall);
        let mut whole = self.job.clone();
        if merged.status == MutantStatus::Timeout && incomplete_parts {
            whole.cache_key = None;
        }
        Some((whole, merged, wall))
    }

    /// The attempt of the whole job from the attempts of its parts.
    fn merge(&self, mut attempts: Vec<(String, Attempt)>, wall: Duration) -> Attempt {
        attempts.sort_by(|left, right| left.0.cmp(&right.0));
        let every_part_ran = attempts.len() == self.parts;
        let decisive = attempts
            .iter()
            .filter(|(_, attempt)| attempt.status == MutantStatus::Killed)
            .min_by_key(|(first, attempt)| kill_key(first, attempt))
            .or_else(|| {
                attempts
                    .iter()
                    .min_by_key(|(_, attempt)| status_rank(attempt))
            })
            .map(|(_, attempt)| attempt.clone());
        let Some(decisive) = decisive else {
            return Attempt::decided(MutantStatus::Pending, None, None);
        };
        let same_status = |attempt: &Attempt| attempt.status == decisive.status;
        let mut killing_tests: Vec<String> = attempts
            .iter()
            .flat_map(|(_, attempt)| attempt.killing_tests.iter().cloned())
            .collect();
        killing_tests.sort();
        killing_tests.dedup();
        let mut dropped_tests: Vec<String> = attempts
            .iter()
            .flat_map(|(_, attempt)| attempt.dropped_tests.iter().cloned())
            .collect();
        dropped_tests.sort();
        dropped_tests.dedup();
        let killed = attempts
            .iter()
            .filter(|(_, attempt)| attempt.status == MutantStatus::Killed)
            .map(|(_, attempt)| &attempt.kill);
        let kill = decisive.kill.clone().with_parts(decisive.status, killed);
        let error_kill_unconfirmed = decisive.status == MutantStatus::Killed
            && (decisive
                .flags
                .contains(AttemptFlags::ERROR_KILL_UNCONFIRMED)
                || (!killing_tests.is_empty()
                    && attempts.iter().any(|(_, attempt)| {
                        attempt.status == MutantStatus::Killed
                            && attempt.flags.contains(AttemptFlags::ERROR_KILL_UNCONFIRMED)
                    })));
        let synthetic_survivor = decisive.status == MutantStatus::Survived
            && attempts.iter().any(|(_, attempt)| {
                attempt.status == MutantStatus::Survived
                    && attempt.flags.contains(AttemptFlags::SYNTHETIC_SURVIVOR)
            });
        Attempt {
            killing_tests,
            kill,
            flags: decisive
                .flags
                .with_value(
                    AttemptFlags::KILL_MATRIX_COMPLETE,
                    every_part_ran
                        && !self.job.flags.contains(JobFlags::PARTIAL_STAGES)
                        && attempts.iter().all(|(_, attempt)| {
                            attempt.flags.contains(AttemptFlags::KILL_MATRIX_COMPLETE)
                        }),
                )
                .with_value(
                    AttemptFlags::SETTLED,
                    attempts.iter().any(|(_, attempt)| {
                        same_status(attempt) && attempt.flags.contains(AttemptFlags::SETTLED)
                    }),
                )
                .with_value(
                    // A part that the watchdog stopped gave no result, so a timeout
                    // of the whole job keeps the doubled retry and the marker.
                    AttemptFlags::NO_RESULT,
                    decisive.status == MutantStatus::Timeout
                        && attempts.iter().any(|(_, attempt)| {
                            same_status(attempt) && attempt.flags.contains(AttemptFlags::NO_RESULT)
                        }),
                )
                .with_value(AttemptFlags::ERROR_KILL_UNCONFIRMED, error_kill_unconfirmed)
                .with_value(AttemptFlags::SYNTHETIC_SURVIVOR, synthetic_survivor)
                .with_value(
                    AttemptFlags::SHARED_PASS,
                    decisive.status == MutantStatus::Survived
                        && attempts
                            .iter()
                            .any(|(_, attempt)| attempt.flags.contains(AttemptFlags::SHARED_PASS)),
                )
                .with_value(
                    AttemptFlags::UNCHECKED_TESTS,
                    attempts
                        .iter()
                        .any(|(_, attempt)| attempt.flags.contains(AttemptFlags::UNCHECKED_TESTS)),
                ),
            duration_ms: Some(u64::try_from(wall.as_millis()).unwrap_or(u64::MAX)),
            dropped_tests,
            // A loop check of one part detects the mutant on the CPU clock,
            // whatever stopped the other parts.
            timeout_cause: if attempts.iter().any(|(_, attempt)| {
                same_status(attempt) && attempt.timeout_cause == Some(MutantTimeoutCause::LoopCheck)
            }) {
                Some(MutantTimeoutCause::LoopCheck)
            } else {
                decisive.timeout_cause
            },
            ..decisive
        }
    }
}

/// The id that orders the kill of `attempt`: its killer, or for a kill with
/// no named test, the smallest test id of its part.
fn kill_key<'a>(first: &'a str, attempt: &'a Attempt) -> &'a str {
    attempt.killed_by.as_deref().unwrap_or(first)
}

/// The whole job, its merged attempt, and its wall time.
type Ended = (Job, Attempt, Duration);

/// The order in which the status of a part decides the job when no part
/// killed the mutant. A part that timed out or gave no result leaves the
/// mutant undecided, so it wins over a survivor. A part whose tests do not pass
/// any more is a run without these tests, so the other parts decide.
/// `no_coverage` needs each part to agree.
const fn status_rank(attempt: &Attempt) -> u8 {
    match (attempt.status, &attempt.kill) {
        (MutantStatus::Killed, _) => 0,
        (MutantStatus::Timeout, _) => 1,
        (_, KillState::Refuted) => 2,
        (MutantStatus::Pending, KillState::NoTest) => 7,
        (MutantStatus::Pending, KillState::Unchecked) => 4,
        (MutantStatus::Pending, _) => 5,
        (MutantStatus::Survived, _) => 6,
        (MutantStatus::NoCoverage, _) => 8,
        _ => 3,
    }
}

/// The part count of a job: one part for each `share` of work, at least
/// [`MIN_PART_MS`] each, and at most one for each file and each worker. One
/// means no split. `share` is the work of each worker when the job and the
/// queue spread evenly.
fn part_count(estimate_ms: u64, share_ms: u64, files: usize, workers: usize) -> usize {
    if estimate_ms <= share_ms || estimate_ms < 2 * MIN_PART_MS {
        return 1;
    }
    let per_part = share_ms.max(MIN_PART_MS);
    let count = usize::try_from(estimate_ms.div_ceil(per_part)).unwrap_or(usize::MAX);
    count.min(files).min(workers)
}

/// Divides `tests` into `count` sets of whole test files with
/// about equal dry-run time: the largest file first, each to the set with
/// the least time. Each set keeps the test order of the job. The sets are
/// in the order of their smallest test id.
fn partition(facts: &DryRunFacts, tests: &[String], count: usize) -> Vec<Vec<String>> {
    let mut cost: BTreeMap<&str, f64> = BTreeMap::new();
    for test in tests {
        let (file, duration) = facts
            .passing
            .get(test)
            .map_or(("", 0.0), |(file, duration)| (file.as_str(), *duration));
        let entry = cost
            .entry(file)
            .or_insert_with(|| facts.file_setup.get(file).copied().unwrap_or(0.0));
        *entry += duration;
    }
    let mut files: Vec<(&str, f64)> = cost.into_iter().collect();
    files.sort_by(|left, right| right.1.total_cmp(&left.1).then(left.0.cmp(right.0)));
    let mut loads = vec![0.0_f64; count];
    let mut set_of: FxHashMap<&str, usize> = FxHashMap::default();
    for (file, file_cost) in files {
        let set = (0..count)
            .min_by(|left, right| loads[*left].total_cmp(&loads[*right]))
            .unwrap_or(0);
        loads[set] += file_cost;
        set_of.insert(file, set);
    }
    let mut sets = vec![Vec::new(); count];
    for test in tests {
        let file = facts
            .passing
            .get(test)
            .map_or("", |(file, _)| file.as_str());
        sets[set_of.get(file).copied().unwrap_or(0)].push(test.clone());
    }
    sets.retain(|set| !set.is_empty());
    sets.sort_by_cached_key(|set| set.iter().min().cloned());
    sets
}

/// The sorted test files of `tests`.
pub(super) fn files_of(facts: &DryRunFacts, tests: &[String]) -> Vec<String> {
    let mut files: Vec<String> = tests
        .iter()
        .filter_map(|test| facts.passing.get(test).map(|(file, _)| file.clone()))
        .collect();
    files.sort_unstable();
    files.dedup();
    files
}

/// The [`Job::estimate_ms`] of a run of `tests`.
pub(super) fn estimate_ms_of(facts: &DryRunFacts, tests: &[String]) -> u64 {
    let duration_ms = tests
        .iter()
        .filter_map(|test| facts.passing.get(test).map(|(_, duration)| *duration))
        .sum::<f64>()
        + facts.setup_of(tests);
    scaled_ms(duration_ms)
}

/// The job of one part. The part keeps the timeouts of the whole job: a
/// part never runs longer than the whole job, and a doubled timeout of a
/// timeout retry stays doubled.
fn part_job(facts: &DryRunFacts, job: &Job, tests: Vec<String>, part: Part) -> Job {
    let estimate_ms = estimate_ms_of(facts, &tests);
    Job {
        id: job.id.clone(),
        test_files: files_of(facts, &tests),
        tests,
        targets: Vec::new(),
        timeout_ms: job.timeout_ms,
        loop_budget_ms: job.loop_budget_ms,
        setup_ms: job.setup_ms,
        flags: fallow_types::flag_set!(JobFlags {
            STATIC_MUTANT: job.flags.contains(JobFlags::STATIC_MUTANT),
            LOOP_SETTLES: job.flags.contains(JobFlags::LOOP_SETTLES),
            ERROR_KILL_RETRY: job.flags.contains(JobFlags::ERROR_KILL_RETRY),
            CONTROLS_ERROR_KILL: job.flags.contains(JobFlags::CONTROLS_ERROR_KILL),
            PARTIAL_STAGES: job.flags.contains(JobFlags::PARTIAL_STAGES),
            ISOLATE_PASSING_BATCHES: job.flags.contains(JobFlags::ISOLATE_PASSING_BATCHES),
            SHARE_PROCESS: job.flags.contains(JobFlags::SHARE_PROCESS),
            CONFIRMS_SHARED_PASS: job.flags.contains(JobFlags::CONFIRMS_SHARED_PASS),
        }),
        cache_key: None,
        confirmation: None,
        first_tests: job.first_tests.clone(),
        retry_extra_ms: 0,
        estimate_ms,
        part: Some(part),
        load_widened_from: None,
    }
}

/// True when `job` can run as parts. A static mutant splits only when the
/// runner loads fresh modules for each run: otherwise its companion reloads
/// around the run. A `--kill-matrix-for` job runs its target tests first, so
/// it does not split. The retry of a watchdog timeout does not split: its
/// control run measures the host for the window of the whole job.
fn splittable(job: &Job, caps: Capabilities) -> bool {
    job.part.is_none()
        && !job.flags.contains(JobFlags::WATCHDOG_RETRY)
        && (!job.flags.contains(JobFlags::STATIC_MUTANT) || caps.fresh_modules_per_run)
        && job.targets.is_empty()
        && job.test_files.len() > 1
}

/// The most workers that `jobs` can use: one for each job, or one for each
/// test file of a job that is long enough to split when the runner can take
/// the test index.
pub(super) fn capacity(jobs: &[Job], takes_index: bool, caps: Capabilities) -> usize {
    jobs.iter()
        .map(|job| {
            if takes_index && splittable(job, caps) && job.estimate_ms >= 2 * MIN_PART_MS {
                job.test_files.len()
            } else {
                1
            }
        })
        .fold(0, usize::saturating_add)
}

impl Phase<'_> {
    /// The next job of the worker in `slot`, see [`Self::pick`]. The split
    /// of a wide job happens under the same lock, so no other worker sees an
    /// empty queue and ends before the parts are queued. While a probe part
    /// holds back parts of its job, an idle worker waits.
    pub(super) fn next_job(&self, slot: usize, worker: &Worker<'_>) -> Option<Job> {
        let mut jobs = self.jobs.lock().ok()?;
        loop {
            if let Some(job) = self.pick(slot, worker, &mut jobs) {
                let job = self.lead(&mut jobs, job);
                drop(jobs);
                return Some(job);
            }
            if self.probes.open.load(Ordering::SeqCst) == 0 || self.stop.load(Ordering::SeqCst) {
                return None;
            }
            jobs = self.probes.ended.wait_timeout(jobs, PROBE_WAIT).ok()?.0;
        }
    }

    /// Gives `job`, or the first part of `job` when the job would outlast
    /// the work of the other workers. The other parts go to the front of
    /// `jobs`, the locked queue, so the next idle workers take them.
    pub(super) fn spread(&self, jobs: &mut VecDeque<Job>, job: Job, promoted: usize) -> Job {
        let facts = self.facts;
        if self.index.is_none() || self.workers < 2 || !splittable(&job, self.caps) {
            return job;
        }
        let queued = jobs
            .iter()
            .map(|queued| queued.estimate_ms)
            .fold(job.estimate_ms, u64::saturating_add);
        let workers = u64::try_from(self.workers).unwrap_or(u64::MAX);
        let count = part_count(
            job.estimate_ms,
            queued / workers,
            job.test_files.len(),
            self.workers,
        );
        if count < 2 {
            return job;
        }
        let (probe, rest) = job.tests.split_at(promoted);
        let mut sets = partition(facts, rest, count);
        sets.retain(|set| !set.is_empty());
        if !probe.is_empty() && !sets.is_empty() {
            sets.insert(0, probe.to_vec());
        }
        if sets.len() < 2 {
            return job;
        }
        let firsts: Vec<String> = sets
            .iter()
            .map(|set| set.iter().min().cloned().unwrap_or_default())
            .collect();
        let probe = (!probe.is_empty()).then(|| firsts[0].clone());
        let held = if probe.is_some() {
            sets.split_off(1)
        } else {
            Vec::new()
        };
        if probe.is_some() {
            self.probes.open.fetch_add(1, Ordering::SeqCst);
        }
        let group = Arc::new(Split {
            parts: sets.len() + held.len(),
            started: self.config.clock.now(),
            state: Mutex::new(SplitState::default()),
            probe,
            held: Mutex::new(held),
            claimed: AtomicBool::new(false),
            job,
        });
        let mut parts = sets.into_iter().zip(firsts).map(|(tests, first)| {
            let part = Part {
                group: Arc::clone(&group),
                first,
            };
            part_job(facts, &group.job, tests, part)
        });
        let Some(own) = parts.next() else {
            return group.job.clone();
        };
        let rest: Vec<Job> = parts.collect();
        for part in rest.into_iter().rev() {
            jobs.push_front(part);
        }
        own
    }

    /// Ends the probe of `group`: puts its `held` parts at the front of the
    /// queue and wakes the waiting workers. The same lock guards the queue
    /// and the count of open probes, so no worker misses the end.
    fn queue_held(&self, group: &Arc<Split>, held: Vec<Vec<String>>) {
        let Ok(mut jobs) = self.jobs.lock() else {
            return;
        };
        for tests in held.into_iter().rev() {
            let first = tests.iter().min().cloned().unwrap_or_default();
            let part = Part {
                group: Arc::clone(group),
                first,
            };
            jobs.push_front(part_job(self.facts, &group.job, tests, part));
        }
        self.probes.open.fetch_sub(1, Ordering::SeqCst);
        drop(jobs);
        self.probes.ended.notify_all();
    }

    /// Runs one part of a split job. After the last part, the phase records
    /// the whole job one time, and the time reserve counts it as one job.
    pub(super) fn run_part(
        &self,
        worker: &mut Worker<'_>,
        job: &Job,
        part: &Part,
    ) -> Result<(), ScheduleError> {
        let group = &part.group;
        let attempt = if group.skips(
            &part.first,
            self.config
                .flags
                .contains(crate::mutation::scheduler::ScheduleConfigFlags::KILL_MATRIX),
        ) {
            None
        } else if self.halted() {
            Some(Attempt::decided(MutantStatus::Pending, None, None))
        } else {
            Some(self.run_job(worker, job)?.1)
        };
        if let Some(attempt) = &attempt {
            self.note_kill(job, attempt);
        }
        let (held, probe_killed) = group.take_held(&part.first, attempt.as_ref());
        let held_firsts: Vec<String> = held
            .iter()
            .map(|set| set.iter().min().cloned().unwrap_or_default())
            .collect();
        if group.probe.as_deref() == Some(part.first.as_str()) {
            self.queue_held(group, if probe_killed { Vec::new() } else { held });
        }
        let now = self.config.clock.now();
        let mut ended = group.end(&part.first, attempt, now);
        if probe_killed {
            for first in held_firsts {
                ended = group.end(&first, None, now);
            }
        }
        if let Some((whole, merged, wall)) = ended {
            // A pending job did not run, the same as a pending whole job.
            if let Some(deadline) = self
                .deadline
                .as_ref()
                .filter(|_| merged.status != MutantStatus::Pending)
            {
                deadline.note(&whole, &merged, wall);
            }
            self.push(whole, merged);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mutation::scheduler::AttemptFlags;
    use crate::mutation::scheduler::JobFlags;

    const TESTS: [&str; 4] = ["a::t", "b::t", "c::t", "d::t"];

    fn whole_job() -> Job {
        Job {
            id: "m1".to_owned(),
            tests: TESTS.map(str::to_owned).to_vec(),
            targets: Vec::new(),
            timeout_ms: 20_000,
            loop_budget_ms: 15_500,
            setup_ms: 0,
            flags: JobFlags::LOOP_SETTLES,
            test_files: vec!["a".to_owned(), "b".to_owned()],
            cache_key: Some("key".to_owned()),
            confirmation: None,
            first_tests: Vec::new(),
            retry_extra_ms: 0,
            estimate_ms: 10_000,
            part: None,
            load_widened_from: None,
        }
    }

    fn split_of(parts: usize) -> (Split, Instant) {
        let started = Instant::now();
        let split = Split {
            job: whole_job(),
            parts,
            started,
            state: Mutex::new(SplitState::default()),
            probe: None,
            held: Mutex::default(),
            claimed: AtomicBool::new(false),
        };
        (split, started)
    }

    fn killed(test: &str) -> Attempt {
        {
            let base = Attempt::decided(MutantStatus::Killed, Some(test.to_owned()), Some(5));
            Attempt {
                killing_tests: vec![test.to_owned()],
                flags: base.flags.with(AttemptFlags::KILL_MATRIX_COMPLETE),
                ..base
            }
        }
    }

    fn of(status: MutantStatus) -> Attempt {
        Attempt::decided(status, None, Some(5))
    }

    #[test]
    fn the_job_ends_one_time_after_its_last_part() {
        let (split, started) = split_of(2);
        let later = started + Duration::from_millis(750);
        assert!(
            split
                .end("a::t", Some(of(MutantStatus::Survived)), later)
                .is_none()
        );
        let (job, merged, wall) = split
            .end("c::t", Some(of(MutantStatus::Survived)), later)
            .expect("the last part ends the job");
        assert_eq!(job.tests, TESTS.map(str::to_owned).to_vec());
        assert_eq!(job.cache_key.as_deref(), Some("key"));
        assert_eq!(merged.status, MutantStatus::Survived);
        assert_eq!(merged.duration_ms, Some(750), "the wall time of the job");
        assert_eq!(wall, Duration::from_millis(750));
    }

    #[test]
    fn the_first_killer_in_the_test_order_decides_whatever_part_ends_first() {
        let (split, started) = split_of(3);
        assert!(split.end("d::t", Some(killed("d::t")), started).is_none());
        let passed = {
            let base = of(MutantStatus::Survived);
            Attempt {
                flags: base.flags.with(AttemptFlags::KILL_MATRIX_COMPLETE),
                ..base
            }
        };
        assert!(split.end("a::t", Some(passed), started).is_none());
        let (_, merged, _) = split
            .end("b::t", Some(killed("b::t")), started)
            .expect("ended");
        assert_eq!(merged.status, MutantStatus::Killed);
        assert_eq!(merged.killed_by.as_deref(), Some("b::t"));
        assert_eq!(
            merged.killing_tests,
            vec!["b::t".to_owned(), "d::t".to_owned()]
        );
        assert!(merged.flags.contains(AttemptFlags::KILL_MATRIX_COMPLETE));
    }

    #[test]
    fn a_part_after_a_known_kill_is_skipped_unless_the_run_collects_evidence() {
        let (split, started) = split_of(2);
        assert!(split.end("b::t", Some(killed("c::t")), started).is_none());
        assert!(
            !split.skips("a::t", false),
            "an earlier part can name an earlier killer"
        );
        assert!(split.skips("d::t", false));
        assert!(
            !split.skips("d::t", true),
            "the kill matrix needs each part"
        );
        let (_, merged, _) = split.end("d::t", None, started).expect("ended");
        assert_eq!(merged.killed_by.as_deref(), Some("c::t"));
        assert!(
            !merged.flags.contains(AttemptFlags::KILL_MATRIX_COMPLETE),
            "a skipped part leaves the evidence incomplete"
        );
    }

    #[test]
    fn a_survivor_needs_each_part_to_pass() {
        for (other, expected) in [
            (MutantStatus::Timeout, MutantStatus::Timeout),
            (MutantStatus::RuntimeError, MutantStatus::RuntimeError),
            (MutantStatus::Pending, MutantStatus::Pending),
            (MutantStatus::NoCoverage, MutantStatus::Survived),
            (MutantStatus::Survived, MutantStatus::Survived),
        ] {
            let (split, started) = split_of(2);
            assert!(
                split
                    .end("a::t", Some(of(MutantStatus::Survived)), started)
                    .is_none()
            );
            let (_, merged, _) = split.end("c::t", Some(of(other)), started).expect("ended");
            assert_eq!(merged.status, expected, "survived and {other:?}");
        }
        let (split, started) = split_of(2);
        assert!(
            split
                .end("a::t", Some(of(MutantStatus::NoCoverage)), started)
                .is_none()
        );
        let (_, merged, _) = split
            .end("c::t", Some(of(MutantStatus::NoCoverage)), started)
            .expect("ended");
        assert_eq!(merged.status, MutantStatus::NoCoverage);
    }

    #[test]
    fn a_timeout_keeps_the_watchdog_stop_of_any_part() {
        let watchdog = {
            let base = of(MutantStatus::Timeout);
            Attempt {
                flags: base.flags.with(AttemptFlags::NO_RESULT),
                ..base
            }
        };
        let (split, started) = split_of(2);
        assert!(split.end("c::t", Some(watchdog), started).is_none());
        let (_, merged, _) = split
            .end("a::t", Some(of(MutantStatus::Timeout)), started)
            .expect("ended");
        assert_eq!(merged.status, MutantStatus::Timeout);
        assert!(
            merged.flags.contains(AttemptFlags::NO_RESULT),
            "the part that the watchdog stopped gave no result"
        );
    }

    #[test]
    fn a_timeout_has_the_loop_check_cause_when_any_part_has_it() {
        for (loop_part, clock_part) in [("c::t", "a::t"), ("a::t", "c::t")] {
            let loop_check = {
                let base = of(MutantStatus::Timeout);
                Attempt {
                    flags: base.flags.with(AttemptFlags::SETTLED),
                    timeout_cause: Some(MutantTimeoutCause::LoopCheck),
                    ..base
                }
            };
            let (split, started) = split_of(2);
            assert!(split.end(loop_part, Some(loop_check), started).is_none());
            let (_, merged, _) = split
                .end(clock_part, Some(of(MutantStatus::Timeout)), started)
                .expect("ended");
            assert!(merged.flags.contains(AttemptFlags::SETTLED));
            assert_eq!(
                merged.timeout_cause,
                Some(MutantTimeoutCause::LoopCheck),
                "the loop check of {loop_part} detects the mutant on its own"
            );
        }
    }

    #[test]
    fn a_settled_timeout_with_a_pending_sibling_clears_the_cache_key() {
        let settled_timeout = {
            let base = of(MutantStatus::Timeout);
            Attempt {
                flags: base.flags.with(AttemptFlags::SETTLED),
                timeout_cause: Some(MutantTimeoutCause::LoopCheck),
                ..base
            }
        };
        let (split, started) = split_of(2);
        assert!(split.end("a::t", Some(settled_timeout), started).is_none());
        let (whole, merged, _) = split
            .end("c::t", Some(of(MutantStatus::Pending)), started)
            .expect("ended");
        assert_eq!(merged.status, MutantStatus::Timeout);
        assert!(merged.flags.contains(AttemptFlags::SETTLED));
        assert_eq!(
            whole.cache_key, None,
            "a split timeout with a halted pending sibling must not cache under the full key"
        );
    }

    #[test]
    fn a_job_that_outlasts_its_share_splits_up_to_the_file_and_worker_count() {
        assert_eq!(part_count(40_000, 8_000, 40, 5), 5);
        assert_eq!(part_count(40_000, 8_000, 3, 5), 3);
        assert_eq!(part_count(70_000, 20_000, 204, 5), 4);
    }

    #[test]
    fn a_short_job_or_a_job_inside_its_share_does_not_split() {
        assert_eq!(part_count(1_500, 300, 4, 4), 1);
        assert_eq!(part_count(5_000, 5_000, 4, 4), 1);
        assert_eq!(part_count(5_000, 100, 4, 4), 4);
        assert_eq!(part_count(2_500, 100, 8, 8), 3);
    }

    #[test]
    fn matrix_merge_preserves_error_kill_unconfirmed_from_non_decisive_part() {
        let (split, started) = split_of(2);
        let assertion = killed("a::t");
        let mut error_part = killed("c::t");
        error_part.flags = error_part.flags.with(AttemptFlags::ERROR_KILL_UNCONFIRMED);
        assert!(split.end("a::t", Some(assertion), started).is_none());
        let (_, merged, _) = split.end("c::t", Some(error_part), started).expect("ended");
        assert_eq!(merged.status, MutantStatus::Killed);
        assert_eq!(merged.killed_by.as_deref(), Some("a::t"));
        assert!(
            merged.flags.contains(AttemptFlags::ERROR_KILL_UNCONFIRMED),
            "matrix merge must retain confirmation obligation from every killing part"
        );
    }

    #[test]
    fn partial_stages_stays_on_split_parts_and_keeps_matrix_incomplete() {
        let mut job = whole_job();
        job.flags = job.flags.with(JobFlags::PARTIAL_STAGES);
        let started = Instant::now();
        let group = Arc::new(Split {
            job: job.clone(),
            parts: 2,
            started,
            state: Mutex::new(SplitState::default()),
            probe: None,
            held: Mutex::default(),
            claimed: AtomicBool::new(false),
        });
        let facts = DryRunFacts {
            passing: BTreeMap::new(),
            covering: FxHashMap::default(),
            static_ids: FxHashSet::default(),
            baseline: Vec::new(),
            file_setup: BTreeMap::new(),
            foreign_durations: FxHashSet::default(),
            file_order: FxHashMap::default(),
            duplicates: FxHashSet::default(),
        };
        let part = part_job(
            &facts,
            &job,
            vec!["a::t".to_owned()],
            Part {
                group: Arc::clone(&group),
                first: "a::t".to_owned(),
            },
        );
        assert!(
            part.flags.contains(JobFlags::PARTIAL_STAGES),
            "a split part of a narrowed staged job must keep partial_stages"
        );
        assert!(group.end("a::t", Some(killed("a::t")), started).is_none());
        let (_, merged, _) = group
            .end("c::t", Some(killed("c::t")), started)
            .expect("ended");
        assert!(
            !merged.flags.contains(AttemptFlags::KILL_MATRIX_COMPLETE),
            "merging parts of a partial-stages job must not mark kill_matrix_complete true"
        );
    }
}
