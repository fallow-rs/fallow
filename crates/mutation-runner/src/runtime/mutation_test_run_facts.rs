//! The dry-run facts that a test run of the project wrote (issue #5535).
//!
//! A mutation run reads the facts files in
//! `<cache dir>/mutation/test-runs/<plan id>/` when its own plan id has a
//! plan, and joins them (see `mutation_test_run_read`). The facts of a test
//! file stand in front of the dry-run cache: the run uses them when the
//! dry-run key of the file in the run equals the key of the facts (the plan
//! part that the plan step wrote, with the runner version, the runtime
//! version and the capabilities of the test run). A file with no usable
//! facts falls back to the dry-run cache and the dry run.
//!
//! In a run with reach selection, the facts of a test file also hold the
//! reach probes of the file. The run takes them out of the facts and writes
//! the reach record of each test file whose facts it used (see
//! [`TestRunFacts::share_probes`]).
//!
//! When the run finds no facts, it says why when it can: `no-facts` when the
//! plan of its scope exists and no Vitest process wrote facts, `other-scope`
//! when the last plan step of the same commit had another plan id.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use fallow_output::MutationTestRunFactsOutput;
use rustc_hash::{FxHashMap, FxHashSet};

use super::mutation_test_run::{LATEST_FILE, Latest, PLAN_FILE, TEST_RUNS_DIR, TestRunPlan};
use super::mutation_test_run_read::{FileProbes, UNREADABLE, facts_files, join, parse};
use crate::mutation::dry_run_cache::{DryRunCache, compose_key};
use crate::mutation::protocol::Ready;
use crate::mutation::scheduler::{DryRunLookup, ShareProbes, StoredDryRun};

/// The fallback reason of a file that the test run did not run.
const NOT_IN_TEST_RUN: &str = "not-in-test-run";
/// The fallback reason of a file whose key in the run differs.
const KEY_CHANGED: &str = "key-changed";
/// The refusal when the plan exists and no process wrote facts.
const NO_FACTS: &str = "no-facts";
/// The refusal when the last plan step of this commit had another scope.
const OTHER_SCOPE: &str = "other-scope";

/// The usable facts of one test file.
#[derive(Debug)]
struct FileFacts {
    key: String,
    stored: StoredDryRun,
    probes: FileProbes,
}

/// The counts of the report.
#[derive(Debug, Default)]
struct Counts {
    used: FxHashSet<String>,
    reasons: BTreeMap<String, usize>,
}

/// The facts of a test run, in front of the dry-run cache of the run.
#[derive(Debug)]
pub(super) struct TestRunFacts {
    inner: Arc<DryRunCache>,
    /// The run refusal: each file falls back with this reason.
    refused: Option<String>,
    /// The usable facts of each file.
    files: FxHashMap<String, FileFacts>,
    /// The first reason of each file whose facts the run cannot use.
    unusable: FxHashMap<String, String>,
    counts: Mutex<Counts>,
}

/// True when the last plan step of the commit of `root` had another plan
/// id than `plan_id`. A plan step of an earlier commit (for example from a
/// cache of an earlier pipeline) says nothing about this run.
fn other_scope(runs: &Path, plan_id: &str, root: &Path) -> bool {
    let Ok(latest) = parse::<Latest>(&runs.join(LATEST_FILE)) else {
        return false;
    };
    let head = fallow_engine::repo_refs::head_sha(root).ok().flatten();
    latest.plan_id != plan_id && head.is_some() && latest.head == head
}

/// True when a plan step of the test run ran at the commit of `root`, or
/// when neither the plan step nor `root` has a commit. The
/// default reach selection mode then gives no probes: the facts replace the
/// dry run, so no dry run is left to narrow, and the plan of the mutation
/// run must be equal to the plan of the test run.
pub(super) fn planned_at_head(mutation_cache: &Path, root: &Path) -> bool {
    let Ok(latest) = parse::<Latest>(&mutation_cache.join(TEST_RUNS_DIR).join(LATEST_FILE)) else {
        return false;
    };
    latest.head == fallow_engine::repo_refs::head_sha(root).ok().flatten()
}

impl TestRunFacts {
    /// The facts of the test run of the plan of `cache` in `mutation_cache`,
    /// for the project at `root`. `None` when no test run planned this scope
    /// or another scope of the same commit.
    pub(super) fn open(
        mutation_cache: &Path,
        cache: Arc<DryRunCache>,
        root: &Path,
    ) -> Option<Self> {
        let plan_id = cache.plan_id();
        let runs = mutation_cache.join(TEST_RUNS_DIR);
        let dir = runs.join(&plan_id);
        if std::fs::symlink_metadata(dir.join(PLAN_FILE)).is_err() {
            return other_scope(&runs, &plan_id, root)
                .then(|| Self::refused(cache, OTHER_SCOPE.to_owned()));
        }
        let read = parse::<TestRunPlan>(&dir.join(PLAN_FILE))
            .and_then(|plan| facts_files(&dir).map(|paths| (plan, paths)));
        let Ok((plan, paths)) = read else {
            return Some(Self::refused(cache, UNREADABLE.to_owned()));
        };
        if paths.is_empty() {
            return Some(Self::refused(cache, NO_FACTS.to_owned()));
        }
        let joined = join(&paths, &plan, &plan_id);
        if joined.accepted == 0 {
            let reason = joined
                .refusals
                .first()
                .cloned()
                .unwrap_or_else(|| NO_FACTS.to_owned());
            return Some(Self::refused(cache, reason));
        }
        let files = joined
            .files
            .into_iter()
            .map(|(name, facts)| {
                let inputs = facts.key_inputs;
                let key = compose_key(
                    &plan.key_parts[&name],
                    &inputs.runner_version,
                    &inputs.runtime_version,
                    &inputs.capabilities,
                );
                (
                    name,
                    FileFacts {
                        key,
                        stored: facts.stored,
                        probes: facts.probes,
                    },
                )
            })
            .collect();
        Some(Self {
            inner: cache,
            refused: None,
            files,
            unusable: joined.unusable,
            counts: Mutex::new(Counts::default()),
        })
    }

    /// The facts of the plan of `dry_cache`, when the run has a dry-run
    /// cache and a test run wrote facts for its plan.
    pub(super) fn open_for(
        mutation_cache: &Path,
        dry_cache: Option<&Arc<DryRunCache>>,
        root: &Path,
    ) -> Option<Arc<Self>> {
        Self::open(mutation_cache, Arc::clone(dry_cache?), root).map(Arc::new)
    }

    /// The dry-run lookup of the run: the facts of a test run in front of
    /// the dry-run cache, or the dry-run cache alone.
    pub(super) fn lookup(
        facts: Option<&Arc<Self>>,
        dry_cache: Option<&Arc<DryRunCache>>,
    ) -> Option<Arc<dyn DryRunLookup>> {
        facts
            .map(|facts| Arc::clone(facts) as Arc<dyn DryRunLookup>)
            .or_else(|| dry_cache.map(|cache| Arc::clone(cache) as Arc<dyn DryRunLookup>))
    }

    fn refused(inner: Arc<DryRunCache>, reason: String) -> Self {
        Self {
            inner,
            refused: Some(reason),
            files: FxHashMap::default(),
            unusable: FxHashMap::default(),
            counts: Mutex::new(Counts::default()),
        }
    }

    fn count(&self, reason: &str) {
        if let Ok(mut counts) = self.counts.lock() {
            *counts.reasons.entry(reason.to_owned()).or_default() += 1;
        }
    }

    /// The report part of the facts.
    pub(super) fn output(&self) -> MutationTestRunFactsOutput {
        let counts = self.counts.lock().map_or_else(
            |_| (0, BTreeMap::new()),
            |counts| (counts.used.len(), counts.reasons.clone()),
        );
        MutationTestRunFactsOutput {
            used: counts.0,
            fell_back: counts.1.values().sum(),
            fallback_reasons: counts.1,
            refused: self.refused.clone(),
        }
    }

    /// The test files whose facts the run used.
    pub(super) fn used(&self) -> usize {
        self.counts.lock().map_or(0, |counts| counts.used.len())
    }

    /// The reach probes of each test file whose facts the run used, as one
    /// dry-run share for the reach record. With module isolation, each test
    /// file of a test run has its own module state, so each probe of a file
    /// belongs to that file alone, and the share has no probes outside each
    /// file. A file that cannot prove that it has each probe of its own run,
    /// or that has no test that passed, gets no record. `None` when the run
    /// used no facts.
    pub(super) fn share_probes(&self) -> Option<ShareProbes> {
        let mut used: Vec<String> = self.counts.lock().ok()?.used.iter().cloned().collect();
        used.sort_unstable();
        let mut share = ShareProbes::default();
        for file in &used {
            let Some(facts) = self.files.get(file) else {
                continue;
            };
            share.files.push(file.clone());
            if facts.probes.recordable {
                share
                    .entered
                    .insert(file.clone(), facts.probes.entered.clone());
            } else {
                share.failed.insert(file.clone());
            }
        }
        (!share.files.is_empty()).then_some(share)
    }
}

impl DryRunLookup for TestRunFacts {
    fn key(&self, ready: &Ready, test_file: &str) -> String {
        self.inner.key(ready, test_file)
    }

    fn get(&self, test_file: &str, key: &str) -> Option<StoredDryRun> {
        let reason = if let Some(reason) = &self.refused {
            reason.as_str()
        } else if let Some(facts) = self.files.get(test_file) {
            if facts.key == key {
                if let Ok(mut counts) = self.counts.lock() {
                    counts.used.insert(test_file.to_owned());
                }
                return Some(facts.stored.clone());
            }
            KEY_CHANGED
        } else if let Some(reason) = self.unusable.get(test_file) {
            reason.as_str()
        } else {
            NOT_IN_TEST_RUN
        };
        self.count(reason);
        self.inner.get(test_file, key)
    }

    fn refused(&self, test_file: &str, reason: &'static str) {
        let was_used = self
            .counts
            .lock()
            .is_ok_and(|mut counts| counts.used.remove(test_file));
        if was_used {
            self.count(reason);
        }
    }
}

#[cfg(test)]
#[path = "mutation_test_run_facts_tests.rs"]
#[expect(clippy::unwrap_used, reason = "tests unwrap to keep assertions short")]
mod tests;
