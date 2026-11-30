//! The dry-run facts that a test run of the project wrote (issue #5535).
//!
//! A mutation run reads `<cache dir>/mutation/test-runs/<plan id>/facts.json`
//! when its own plan id has such a file. The facts of a test file stand in
//! front of the dry-run cache: the run uses them when the dry-run key of
//! the file in the run equals the key of the facts (the plan part that the
//! plan step wrote, with the runner version, the runtime version and the
//! capabilities of the test run). A file with no usable facts falls back to
//! the dry-run cache and the dry run.
//!
//! The run refuses each fact of a test run:
//!
//! - with an option that makes the facts unlike a dry run (the plugin lists
//!   them, for example `isolate-false` or `test-name-filter`);
//! - with an error outside each test file;
//! - in which a test file saw hits of instrumented code but reports none.
//!   Such facts cannot be true, and a run on them would report covered
//!   mutants as `no_coverage`. A test file that never ran a mutant reports
//!   no hit and saw none, so a project with no covering test passes.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use fallow_output::MutationTestRunFactsOutput;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Deserialize;

use super::mutation_test_run::{
    FACTS_FILE, PLAN_FILE, PLAN_FORMAT, TEST_RUNS_DIR, TestRunPlan, refuse_link,
};
use crate::mutation::dry_run_cache::{DryRunCache, compose_key};
use crate::mutation::protocol::{Capabilities, Ready, TestStatus};
use crate::mutation::scheduler::{DryRunLookup, StoredDryRun, StoredTest};

/// The version of the facts file shape. The plugin writes it.
const FACTS_FORMAT: u32 = 1;
/// The largest facts file that a run reads.
const MAX_FACTS_BYTES: u64 = 512 * 1024 * 1024;

/// The fallback reason of a file that the test run did not run.
const NOT_IN_TEST_RUN: &str = "not-in-test-run";
/// The fallback reason of a file that the test run ran, but that is not a
/// static test file of the plan, so the plan step wrote no key part for it.
const NOT_IN_PLAN: &str = "not-in-plan";
/// The fallback reason of a file whose key in the run differs.
const KEY_CHANGED: &str = "key-changed";
/// The run refusal of facts that cannot be true.
const HITS_LOST: &str = "hits-lost";

#[derive(Debug, Deserialize)]
struct FactsTest {
    test_id: String,
    #[serde(default)]
    duration_ms: Option<f64>,
    status: TestStatus,
    #[serde(default)]
    index: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct FactsFile {
    tests: Vec<FactsTest>,
    #[serde(default)]
    hits: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    static_hits: Vec<String>,
    #[serde(default)]
    loaded: Vec<String>,
    #[serde(default)]
    setup_ms: Option<f64>,
    #[serde(default)]
    duplicate_test_ids: Vec<String>,
    /// True when the runtime recorded a hit of instrumented code in the
    /// file, also a hit that the attribution lost. No default: a file
    /// without the field is not a file of this format.
    seen: bool,
    /// The reasons that make the facts of this file unusable.
    #[serde(default)]
    unusable: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct UnhandledFact {
    #[serde(default)]
    file: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Facts {
    format: u32,
    plan_id: String,
    nonce: String,
    runner_version: String,
    runtime_version: String,
    capabilities: Capabilities,
    files: BTreeMap<String, FactsFile>,
    #[serde(default)]
    unhandled_errors: Vec<UnhandledFact>,
    /// The reasons that make each fact of the run unusable.
    #[serde(default)]
    unusable: Vec<String>,
}

/// The usable facts of one test file.
#[derive(Debug)]
struct FileFacts {
    key: String,
    stored: StoredDryRun,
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

/// Reads a regular file of at most [`MAX_FACTS_BYTES`]. A symlink, a
/// directory or a larger file gives an error.
fn read_regular(path: &Path) -> Result<Vec<u8>, String> {
    refuse_link(path)?;
    let meta = std::fs::metadata(path).map_err(|error| error.to_string())?;
    if !meta.is_file() || meta.len() > MAX_FACTS_BYTES {
        return Err(format!("{} is not a facts file", path.display()));
    }
    std::fs::read(path).map_err(|error| error.to_string())
}

fn parse<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let bytes = read_regular(path)?;
    serde_json::from_slice(&bytes).map_err(|error| error.to_string())
}

/// The run refusal of `facts` for the plan `plan`, or `None`.
fn run_refusal(facts: &Facts, plan: &TestRunPlan, plan_id: &str) -> Option<String> {
    if facts.format != FACTS_FORMAT || plan.format != PLAN_FORMAT {
        return Some("format".to_owned());
    }
    if facts.plan_id != plan_id || plan.plan_id != plan_id || facts.nonce != plan.nonce {
        return Some("other-plan".to_owned());
    }
    if let Some(reason) = facts.unusable.first() {
        return Some(reason.clone());
    }
    if facts
        .unhandled_errors
        .iter()
        .any(|error| error.file.is_none())
    {
        return Some("run-error".to_owned());
    }
    let lost = facts.files.values().any(|file| {
        file.unusable.is_empty()
            && file.seen
            && file.static_hits.is_empty()
            && file.hits.values().all(Vec::is_empty)
    });
    lost.then(|| HITS_LOST.to_owned())
}

/// The first reason why the facts of `file` are unusable, or `None`.
fn file_reason(name: &str, file: &FactsFile, error_files: &FxHashSet<&str>) -> Option<String> {
    if let Some(reason) = file.unusable.first() {
        return Some(reason.clone());
    }
    if error_files.contains(name) {
        return Some("file-error".to_owned());
    }
    file.tests
        .iter()
        .any(|test| test.status == TestStatus::Fail)
        .then(|| "failed-test".to_owned())
}

fn stored(file: FactsFile, path_map: &BTreeMap<String, String>) -> StoredDryRun {
    let mut static_hits = file.static_hits;
    static_hits.sort_unstable();
    static_hits.dedup();
    let mut loaded_paths: Vec<String> = file
        .loaded
        .into_iter()
        .filter(|path| path_map.contains_key(path))
        .collect();
    loaded_paths.sort_unstable();
    loaded_paths.dedup();
    StoredDryRun {
        tests: file
            .tests
            .into_iter()
            .map(|test| StoredTest {
                test_id: test.test_id,
                duration_ms: test.duration_ms,
                status: test.status,
                index: test.index,
            })
            .collect(),
        hits: file.hits,
        file_hits: None,
        static_hits,
        loaded_paths,
        setup_ms: file.setup_ms,
        dry_run_ms: None,
        duplicate_test_ids: file.duplicate_test_ids,
        bound: Vec::new(),
        bound_keys: None,
        from_test_run: true,
    }
}

impl TestRunFacts {
    /// The facts of the test run of the plan of `cache` in `mutation_cache`.
    /// `None` when no test run wrote facts for this plan.
    pub(super) fn open(mutation_cache: &Path, cache: Arc<DryRunCache>) -> Option<Self> {
        let plan_id = cache.plan_id();
        let dir = mutation_cache.join(TEST_RUNS_DIR).join(&plan_id);
        let facts_path = dir.join(FACTS_FILE);
        std::fs::symlink_metadata(&facts_path).ok()?;
        let read = parse::<TestRunPlan>(&dir.join(PLAN_FILE))
            .and_then(|plan| parse::<Facts>(&facts_path).map(|facts| (plan, facts)));
        let Ok((plan, facts)) = read else {
            return Some(Self::refused(cache, "unreadable".to_owned()));
        };
        if let Some(reason) = run_refusal(&facts, &plan, &plan_id) {
            return Some(Self::refused(cache, reason));
        }
        let error_files: FxHashSet<&str> = facts
            .unhandled_errors
            .iter()
            .filter_map(|error| error.file.as_deref())
            .collect();
        let mut unusable = FxHashMap::default();
        let mut usable = Vec::new();
        for (name, file) in &facts.files {
            if let Some(reason) = file_reason(name, file, &error_files) {
                unusable.insert(name.clone(), reason);
            } else if plan.key_parts.contains_key(name) {
                usable.push(name.clone());
            } else {
                unusable.insert(name.clone(), NOT_IN_PLAN.to_owned());
            }
        }
        let Facts {
            files: mut all,
            runner_version,
            runtime_version,
            capabilities,
            ..
        } = facts;
        let files = usable
            .into_iter()
            .filter_map(|name| {
                let file = all.remove(&name)?;
                let key = compose_key(
                    &plan.key_parts[&name],
                    &runner_version,
                    &runtime_version,
                    &capabilities,
                );
                let stored = stored(file, &plan.path_map);
                Some((name, FileFacts { key, stored }))
            })
            .collect();
        Some(Self {
            inner: cache,
            refused: None,
            files,
            unusable,
            counts: Mutex::new(Counts::default()),
        })
    }

    /// The facts of the plan of `dry_cache`, when the run has a dry-run
    /// cache and a test run wrote facts for its plan.
    pub(super) fn open_for(
        mutation_cache: &Path,
        dry_cache: Option<&Arc<DryRunCache>>,
    ) -> Option<Arc<Self>> {
        Self::open(mutation_cache, Arc::clone(dry_cache?)).map(Arc::new)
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
