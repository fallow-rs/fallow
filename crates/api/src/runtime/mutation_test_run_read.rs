//! The read and the join of the facts files of a test run (issue #5535).
//!
//! Each Vitest process of a test run writes one facts file in the plan
//! directory. The join takes the usable facts of each test file from all
//! files. A test file in two files falls back, because two processes cannot
//! both give the facts of one dry run. A process that a reason refuses gives
//! no fact; its files fall back with its reason. The facts of the files of
//! another process stay usable: with module isolation each test file has its
//! own module state, the static hits of a file are its own, and the loaded
//! files of the run are the union of the loaded files of the used test files.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use rustc_hash::{FxHashMap, FxHashSet};
use serde::Deserialize;

use super::mutation_test_run::{FACTS_PREFIX, PLAN_FORMAT, TestRunPlan, refuse_link};
use crate::mutation::protocol::{Capabilities, TestStatus};
use crate::mutation::scheduler::{StoredDryRun, StoredTest, is_probe};

/// The version of the facts file shape. The plugin writes it.
const FACTS_FORMAT: u32 = 2;
/// The largest facts file that a run reads.
const MAX_FACTS_BYTES: u64 = 512 * 1024 * 1024;

pub(super) const NOT_IN_PLAN: &str = "not-in-plan";
pub(super) const FILE_IN_TWO_RUNS: &str = "file-in-two-runs";
pub(super) const UNREADABLE: &str = "unreadable";
const FORMAT_MISMATCH: &str = "format-mismatch";
const OTHER_PLAN: &str = "other-plan";
const UNHANDLED_ERROR: &str = "unhandled-error";
const HITS_NOT_RECORDED: &str = "hits-not-recorded";
const ROOT_DIFFERS: &str = "root-differs";
const CONFIG_DIFFERS: &str = "config-differs";
const PROJECTS_DIFFER: &str = "projects-differ";
const FILE_ERROR: &str = "file-error";
const FAILED_TEST: &str = "failed-test";

#[derive(Debug, Deserialize)]
struct FactsTest {
    test_id: String,
    #[serde(default)]
    duration_ms: Option<f64>,
    status: TestStatus,
    /// True when the runtime recorded a hit of instrumented code in the test,
    /// also a hit that a later step lost.
    #[serde(default)]
    seen: bool,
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
    /// True when the file has each reach probe of its own run, also the
    /// probes of its last hooks. A file without it gets no reach record.
    #[serde(default)]
    own_probes: bool,
    #[serde(default)]
    loaded: Vec<String>,
    #[serde(default)]
    setup_ms: Option<f64>,
    #[serde(default)]
    duplicate_test_ids: Vec<String>,
    /// True when the runtime recorded a hit of instrumented code in the file.
    /// No default: a file without the field is not a file of this format.
    seen: bool,
    #[serde(default)]
    unusable: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct UnhandledFact {
    #[serde(default)]
    file: Option<String>,
}

/// The facts file of one Vitest process.
#[derive(Debug, Deserialize)]
struct Facts {
    format: u32,
    plan_id: String,
    nonce: String,
    runner_version: String,
    runtime_version: String,
    capabilities: Capabilities,
    /// The names of the projects that ran.
    #[serde(default)]
    projects: Vec<String>,
    /// The `project` option of the run.
    #[serde(default)]
    project_filter: Vec<String>,
    /// True when the run named its config file.
    #[serde(default)]
    config_option: bool,
    /// The absolute path of the config file of the run.
    #[serde(default)]
    config_file: Option<String>,
    /// True when the run gave a `root` option.
    #[serde(default)]
    root_option: bool,
    /// The working directory of the run.
    #[serde(default)]
    cwd: String,
    files: BTreeMap<String, FactsFile>,
    #[serde(default)]
    unhandled_errors: Vec<UnhandledFact>,
    #[serde(default)]
    unusable: Vec<String>,
}

/// The usable facts of one test file, with the key that they need.
#[derive(Debug)]
pub(super) struct FileFacts {
    pub(super) key_inputs: KeyInputs,
    pub(super) stored: StoredDryRun,
    pub(super) probes: FileProbes,
}

/// The reach probe ids of one test file of a test run. The facts of the file
/// hold no probe id: a probe id is no mutant id of the plan.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct FileProbes {
    /// The probe ids of the tests, the module loads and the hooks of the file.
    pub(super) entered: BTreeSet<String>,
    /// True when the file can get a reach record: it has each probe of its
    /// own run, a test of it passed, and no test of it was skipped.
    pub(super) recordable: bool,
}

/// The runner facts of the process that gave the facts of a file.
#[derive(Debug, Clone)]
pub(super) struct KeyInputs {
    pub(super) runner_version: String,
    pub(super) runtime_version: String,
    pub(super) capabilities: Capabilities,
}

/// The joined facts of each facts file of a plan.
#[derive(Debug, Default)]
pub(super) struct Joined {
    pub(super) files: FxHashMap<String, FileFacts>,
    /// The first reason of each file whose facts the run cannot use.
    pub(super) unusable: FxHashMap<String, String>,
    /// The reason of each process that gave no fact.
    pub(super) refusals: Vec<String>,
    /// The count of processes that gave facts.
    pub(super) accepted: usize,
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

pub(super) fn parse<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let bytes = read_regular(path)?;
    serde_json::from_slice(&bytes).map_err(|error| error.to_string())
}

/// The facts files of each process in the plan directory `dir`, sorted.
pub(super) fn facts_files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = std::fs::read_dir(dir)
        .map_err(|error| format!("cannot read {}: {error}", dir.display()))?;
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.starts_with(FACTS_PREFIX) && name.ends_with(".json")
        })
        .map(|entry| entry.path())
        .collect();
    files.sort();
    Ok(files)
}

fn canonical(path: &Path) -> PathBuf {
    dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn sorted(names: &[String]) -> Vec<&str> {
    let mut names: Vec<&str> = names.iter().map(String::as_str).collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// The reason when the run of `facts` is not the run that the plan
/// describes: another directory, config file or set of projects. A companion
/// starts Vitest from the root with the config and the projects of the plan.
fn identity_refusal(facts: &Facts, plan: &TestRunPlan) -> Option<&'static str> {
    let root = canonical(Path::new(&plan.root));
    if facts.root_option || canonical(Path::new(&facts.cwd)) != root {
        return Some(ROOT_DIFFERS);
    }
    let config_matches = match &plan.config_path {
        Some(config) => facts
            .config_file
            .as_deref()
            .is_some_and(|file| canonical(Path::new(file)) == canonical(&root.join(config))),
        None => !facts.config_option,
    };
    if !config_matches {
        return Some(CONFIG_DIFFERS);
    }
    let projects_match = if plan.projects.is_empty() {
        facts.project_filter.is_empty()
    } else {
        sorted(&facts.projects) == sorted(&plan.projects)
    };
    (!projects_match).then_some(PROJECTS_DIFFER)
}

/// True when a test or a file recorded a hit of instrumented code, but its
/// facts have no hit. Such facts cannot be true. A test or a file that runs
/// no mutated code recorded no hit, so a project with no covering test
/// passes. `seen` counts mutant hits only, so the check ignores the reach
/// probe ids: a test that lost its mutant hits can keep its probes.
fn hits_not_recorded(facts: &Facts) -> bool {
    let no_mutant = |ids: &[String]| ids.iter().all(|id| is_probe(id));
    facts
        .files
        .values()
        .filter(|file| file.unusable.is_empty())
        .any(|file| {
            let file_lost = file.seen
                && no_mutant(&file.static_hits)
                && file.hits.values().all(|ids| no_mutant(ids));
            file_lost
                || file.tests.iter().any(|test| {
                    test.seen
                        && file
                            .hits
                            .get(&test.test_id)
                            .is_none_or(|ids| no_mutant(ids))
                })
        })
}

/// The reason that refuses each fact of the process of `facts`, or `None`.
fn process_refusal(facts: &Facts, plan: &TestRunPlan, plan_id: &str) -> Option<String> {
    if facts.format != FACTS_FORMAT || plan.format != PLAN_FORMAT {
        return Some(FORMAT_MISMATCH.to_owned());
    }
    if facts.plan_id != plan_id || plan.plan_id != plan_id || facts.nonce != plan.nonce {
        return Some(OTHER_PLAN.to_owned());
    }
    if let Some(reason) = facts.unusable.first() {
        return Some(reason.clone());
    }
    if let Some(reason) = identity_refusal(facts, plan) {
        return Some(reason.to_owned());
    }
    if facts
        .unhandled_errors
        .iter()
        .any(|error| error.file.is_none())
    {
        return Some(UNHANDLED_ERROR.to_owned());
    }
    hits_not_recorded(facts).then(|| HITS_NOT_RECORDED.to_owned())
}

/// The first reason why the facts of `file` are unusable, or `None`.
fn file_reason(name: &str, file: &FactsFile, error_files: &FxHashSet<&str>) -> Option<String> {
    if let Some(reason) = file.unusable.first() {
        return Some(reason.clone());
    }
    if error_files.contains(name) {
        return Some(FILE_ERROR.to_owned());
    }
    file.tests
        .iter()
        .any(|test| test.status == TestStatus::Fail)
        .then(|| FAILED_TEST.to_owned())
}

/// The probe ids of `file`, taken out of its hits and its static hits. Each
/// id that starts with `r` is a probe id. An id that is no probe of the plan
/// matches no function, so it cannot make a record drop a test file.
///
/// A file with a skipped or a `todo` test gets no record. The test command
/// can run with another environment than a later dry run, so a test that
/// the test run skipped can run there and enter functions that the record
/// does not hold.
fn take_probes(file: &mut FactsFile) -> FileProbes {
    let mut entered: BTreeSet<String> = BTreeSet::new();
    for hits in file.hits.values_mut() {
        entered.extend(hits.iter().filter(|id| is_probe(id)).cloned());
        hits.retain(|id| !is_probe(id));
    }
    file.hits.retain(|_, hits| !hits.is_empty());
    entered.extend(file.static_hits.iter().filter(|id| is_probe(id)).cloned());
    file.static_hits.retain(|id| !is_probe(id));
    let passed = file
        .tests
        .iter()
        .any(|test| test.status == TestStatus::Pass);
    let each_ran = file
        .tests
        .iter()
        .all(|test| matches!(test.status, TestStatus::Pass | TestStatus::Fail));
    FileProbes {
        entered,
        recordable: file.own_probes && passed && each_ran,
    }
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

impl Joined {
    /// Marks `name` as unusable for `reason`, unless it has a reason already.
    fn refuse(&mut self, name: &str, reason: &str) {
        self.unusable
            .entry(name.to_owned())
            .or_insert_with(|| reason.to_owned());
    }

    /// Adds the facts of one process.
    fn add(&mut self, facts: Facts, plan: &TestRunPlan, seen: &mut FxHashSet<String>) {
        let error_files: FxHashSet<String> = facts
            .unhandled_errors
            .iter()
            .filter_map(|error| error.file.clone())
            .collect();
        let error_files: FxHashSet<&str> = error_files.iter().map(String::as_str).collect();
        let inputs = KeyInputs {
            runner_version: facts.runner_version,
            runtime_version: facts.runtime_version,
            capabilities: facts.capabilities,
        };
        for (name, mut file) in facts.files {
            if !seen.insert(name.clone()) {
                self.files.remove(&name);
                self.unusable
                    .insert(name.clone(), FILE_IN_TWO_RUNS.to_owned());
                continue;
            }
            if let Some(reason) = file_reason(&name, &file, &error_files) {
                self.refuse(&name, &reason);
            } else if !plan.key_parts.contains_key(&name) {
                self.refuse(&name, NOT_IN_PLAN);
            } else {
                let probes = take_probes(&mut file);
                let stored = stored(file, &plan.path_map);
                self.files.insert(
                    name,
                    FileFacts {
                        key_inputs: inputs.clone(),
                        stored,
                        probes,
                    },
                );
            }
        }
    }
}

/// Joins the facts files `paths` of the plan `plan`.
pub(super) fn join(paths: &[PathBuf], plan: &TestRunPlan, plan_id: &str) -> Joined {
    let mut joined = Joined::default();
    let mut seen = FxHashSet::default();
    for path in paths {
        let Ok(facts) = parse::<Facts>(path) else {
            joined.refusals.push(UNREADABLE.to_owned());
            continue;
        };
        if let Some(reason) = process_refusal(&facts, plan, plan_id) {
            for name in facts.files.keys() {
                if seen.insert(name.clone()) {
                    joined.refuse(name, &reason);
                } else {
                    joined.files.remove(name);
                    joined
                        .unusable
                        .insert(name.clone(), FILE_IN_TWO_RUNS.to_owned());
                }
            }
            joined.refusals.push(reason);
            continue;
        }
        joined.accepted += 1;
        joined.add(facts, plan, &mut seen);
    }
    joined
}
