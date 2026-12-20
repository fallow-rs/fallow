//! The test order of a mutant run from the kills of the run (issue #5500).
//!
//! A run stops at its first failing test. A test that killed another mutant
//! of the same function, or else of the same file, is the most likely test to
//! kill the next one, so it runs first. The order changes only which test
//! runs first: a survivor still runs each covering test, so no verdict
//! changes. When more than one covering test kills a mutant, `killed_by` can
//! name another of them than the fastest-first order. The kills that a job
//! sees depend on which jobs ended before it starts, so with more than one
//! worker that name can differ between two runs.

use std::collections::VecDeque;
use std::sync::Mutex;

use fallow_output::MutantStatus;
use rustc_hash::{FxHashMap, FxHashSet};

use super::{Attempt, Job, Phase, ScheduleConfig, ScheduleOutcome, SchedulePlan};

/// The most tests that the kills move to the front of a run. A few keep a
/// slow killer from much delay of a fast test that also kills.
const PROMOTED_TESTS: usize = 3;

/// The kill count of each test in one source file, for the whole file and
/// for each function by its first line.
#[derive(Debug, Default)]
struct FileKills {
    tests: FxHashMap<String, u32>,
    functions: FxHashMap<u32, FxHashMap<String, u32>>,
}

/// The kills of the run and the source of each mutant.
#[derive(Debug, Default)]
pub(super) struct KillOrder {
    /// The source file and the enclosing function of each mutant.
    sources: FxHashMap<String, (String, Option<u32>)>,
    kills: Mutex<FxHashMap<String, FileKills>>,
}

impl KillOrder {
    /// The kill order of a run. A kill matrix runs each test of a mutant,
    /// so it keeps the fastest-first order and gets `None`. The stored kills
    /// of the result cache or of a resumed run give the first order.
    pub(super) fn for_run(
        plan: &SchedulePlan,
        config: &ScheduleConfig,
        outcome: &ScheduleOutcome,
    ) -> Option<Self> {
        if config
            .flags
            .contains(crate::mutation::scheduler::ScheduleConfigFlags::KILL_MATRIX)
        {
            return None;
        }
        let order = Self {
            sources: plan
                .mutants
                .iter()
                .chain(&plan.pending)
                .chain(&plan.unreached)
                .map(|mutant| (mutant.id.clone(), (mutant.file.clone(), mutant.function)))
                .collect(),
            kills: Mutex::default(),
        };
        let mut stored: Vec<(&String, &String)> = outcome
            .results
            .iter()
            .filter(|(_, result)| result.status == MutantStatus::Killed)
            .filter_map(|(id, result)| Some((id, result.killed_by.as_ref()?)))
            .collect();
        stored.sort_unstable();
        for (id, test) in stored {
            order.note(id, test);
        }
        Some(order)
    }

    /// Counts the kill of a finished first run.
    fn note_attempt(&self, job: &Job, attempt: &Attempt) {
        if attempt.status == MutantStatus::Killed
            && let Some(test) = &attempt.killed_by
        {
            self.note(&job.id, test);
        }
    }

    /// Counts a kill of `mutant` by `test`.
    pub(super) fn note(&self, mutant: &str, test: &str) {
        let Some((file, function)) = self.sources.get(mutant) else {
            return;
        };
        let Ok(mut kills) = self.kills.lock() else {
            return;
        };
        let file_kills = kills.entry(file.clone()).or_default();
        if let Some(function) = function {
            *file_kills
                .functions
                .entry(*function)
                .or_default()
                .entry(test.to_owned())
                .or_default() += 1;
        }
        *file_kills.tests.entry(test.to_owned()).or_default() += 1;
    }

    /// Moves up to [`PROMOTED_TESTS`] of the tests of `job` to the front:
    /// the killers of its function, then the killers of its file, each by
    /// kill count, then by name. The other tests keep their order. A job of
    /// `--kill-matrix-for` keeps its order, because its target tests run
    /// first.
    /// Gives the count of moved tests.
    pub(super) fn reorder(&self, job: &mut Job) -> usize {
        if !job.targets.is_empty() || job.part.is_some() {
            return 0;
        }
        let promoted = self.promoted(&job.id, &job.tests);
        if !promoted.is_empty() {
            let rest = job.tests.iter().filter(|test| !promoted.contains(test));
            job.tests = promoted.iter().chain(rest).cloned().collect();
        }
        promoted.len()
    }

    /// The killers of the function and the file of `mutant` that are in
    /// `tests`, at most [`PROMOTED_TESTS`]. A job runs under the lock of the
    /// queue, so a file with no kill costs one lookup.
    fn promoted(&self, mutant: &str, tests: &[String]) -> Vec<String> {
        let Some((file, function)) = self.sources.get(mutant) else {
            return Vec::new();
        };
        let Ok(kills) = self.kills.lock() else {
            return Vec::new();
        };
        let Some(file_kills) = kills.get(file) else {
            return Vec::new();
        };
        let function_kills = function.and_then(|function| file_kills.functions.get(&function));
        let covering: FxHashSet<&str> = tests.iter().map(String::as_str).collect();
        let mut promoted: Vec<String> = Vec::new();
        for counts in [function_kills, Some(&file_kills.tests)]
            .into_iter()
            .flatten()
        {
            let mut ranked: Vec<(&String, u32)> = counts
                .iter()
                .filter(|(test, _)| covering.contains(test.as_str()) && !promoted.contains(test))
                .map(|(test, count)| (test, *count))
                .collect();
            let order = |left: &(&String, u32), right: &(&String, u32)| {
                right.1.cmp(&left.1).then_with(|| left.0.cmp(right.0))
            };
            let room = PROMOTED_TESTS - promoted.len();
            if ranked.len() > room {
                ranked.select_nth_unstable_by(room, order);
                ranked.truncate(room);
            }
            ranked.sort_unstable_by(order);
            promoted.extend(ranked.into_iter().map(|(test, _)| test.clone()));
            if promoted.len() == PROMOTED_TESTS {
                break;
            }
        }
        promoted
    }
}

impl Phase<'_> {
    /// Counts the kill of a finished run of a whole job or of one part. A
    /// part counts its kill at once, while the other parts still run.
    pub(super) fn note_kill(&self, job: &Job, attempt: &Attempt) {
        if let Some(order) = self.start.and_then(|start| start.order.as_ref()) {
            order.note_attempt(job, attempt);
        }
    }

    /// Gives `job`, or its first part, with the killers of the run first.
    /// A split job runs the moved tests first as its probe part.
    pub(super) fn lead(&self, jobs: &mut VecDeque<Job>, mut job: Job) -> Job {
        let Some(start) = self.start else {
            return self.spread(jobs, job, 0);
        };
        let promoted = start.prepare(&mut job);
        if start.stages(&job) {
            return job;
        }
        self.spread(jobs, job, promoted)
    }
}
