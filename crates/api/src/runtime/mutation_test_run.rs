//! The plan step of a test run of the project that gives the dry-run facts
//! of a later `fallow mutation` run (issue #5535).
//!
//! The step plans as `fallow mutation` does, installs the companion, writes
//! the run directory, and writes `plan.json` to
//! `<cache dir>/mutation/test-runs/<plan id>/`. The Vitest plugin of the
//! companion reads the plan through [`TEST_RUN_PLAN_ENV`], serves the
//! instrumented files to the test run of the project, and writes one
//! `facts-<process>.json` for each Vitest process next to the plan. A later
//! mutation run with the same plan id joins the facts (see
//! `mutation_test_run_facts`). `test-runs/latest.json` names the plan id and
//! the commit of the last plan step, so a mutation run with other scope flags
//! can say so.
//!
//! The plan holds the dry-run key part of each test file that needs no
//! answer of the runner (`DryRunCache::plan_part`). The mutation run adds the
//! runner facts of the test run and compares the key with its own key.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::mutation::{
    Planned, ProgrammaticResult, guard_cache_dir, init_request, mutation_error, plan_for,
    run_files, schedule_plan,
};
use super::mutation_cache::{dry_run_cache, key_files};
use crate::mutation::companion::{COMPANION_FILES, install};
use crate::mutation::discovery::discover_runtime;
use crate::mutation::dry_run_cache::DryRunCache;
use crate::mutation::ignore_cache_dir;
use crate::mutation::protocol::{Capabilities, Ready};
use crate::mutation::result_cache::ResultCache;
use crate::mutation::run_dir::write_run_dir;
use crate::mutation::runner_select::Runner;
use crate::mutation::runner_version::{check_runner_version, runner_range};
use crate::mutation::scheduler::DryRunLookup;
use crate::mutation::{MutationRunOptions, ReachSelectionMode, ReachSelectionSource};

pub use crate::mutation::TEST_RUN_PLAN_ENV;
/// The version of the plan file shape. The plugin refuses another version.
pub(super) const PLAN_FORMAT: u32 = 2;
/// The directory of the plans and facts below `<cache dir>/mutation`.
pub(super) const TEST_RUNS_DIR: &str = "test-runs";
pub(super) const PLAN_FILE: &str = "plan.json";
/// The name prefix of a facts file of one Vitest process.
pub(super) const FACTS_PREFIX: &str = "facts-";
/// The file below the test runs directory that names the last plan step.
pub(super) const LATEST_FILE: &str = "latest.json";
/// The plugin module below the installed companion.
const PLUGIN_MODULE: &str = "test-run/vitest.mjs";
/// The most plan directories that the plan step keeps.
const KEPT_PLANS: usize = 8;
/// A plan directory younger than this age is never pruned: a test run of it
/// can still be in progress, also in another process of the same workspace.
const PLAN_MIN_AGE: std::time::Duration = std::time::Duration::from_hours(24);

/// The plan file.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct TestRunPlan {
    pub(super) format: u32,
    pub(super) fallow_version: String,
    pub(super) plan_id: String,
    /// A new value for each plan step, so that the facts of an earlier test
    /// run of the same plan never pass as the facts of this one.
    pub(super) nonce: String,
    pub(super) root: String,
    pub(super) config_path: Option<String>,
    pub(super) run_dir: String,
    pub(super) path_map: BTreeMap<String, String>,
    pub(super) projects: Vec<String>,
    /// The absolute path of the plugin module of the installed companion,
    /// so the plugin code is the code of this binary.
    pub(super) plugin: String,
    /// The absolute path of the directory in which each Vitest process
    /// writes its facts file.
    pub(super) facts_dir: String,
    /// The dry-run key part of each static test file of the plan.
    pub(super) key_parts: BTreeMap<String, String>,
}

/// The result of the plan step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MutationTestRunPreparation {
    /// The plan is ready: give `plan_file` to the test run in
    /// [`TEST_RUN_PLAN_ENV`].
    Armed {
        /// The plan file.
        plan_file: PathBuf,
        /// The plan id, the directory name of the plan below the cache.
        plan_id: String,
        /// The covered mutants of the plan.
        mutants: usize,
        /// The static test files of the plan.
        test_files: usize,
    },
    /// The test run gives no facts for this plan. Run the tests without the
    /// variable.
    Unarmed {
        /// Why the plan gives no facts.
        reason: String,
    },
}

fn unarmed(reason: impl Into<String>) -> MutationTestRunPreparation {
    MutationTestRunPreparation::Unarmed {
        reason: reason.into(),
    }
}

/// The reason why the test run cannot give facts for `planned`, if any.
fn unarmed_reason(planned: &Planned, options: &MutationRunOptions) -> Option<String> {
    if planned.runner != Runner::Vitest {
        return Some(format!(
            "the test run gives dry-run facts only for Vitest, and the runner of this plan is `{}`",
            planned.runner.name()
        ));
    }
    if planned.resolved.no_cache {
        return Some("--no-cache turns the dry-run facts off".to_owned());
    }
    if !options.kill_matrix_targets.is_empty() {
        return Some("a kill matrix target needs its own dry run".to_owned());
    }
    // The test run reads the run directory after this process ends, and
    // the run directory of authored mutants holds their text. No authored
    // text may stay on disk after the run.
    if !options.authored.is_empty() {
        return Some("authored mutants (`--mutants`) need their own dry run".to_owned());
    }
    None
}

/// The options of the test run. The default reach selection mode adds no
/// probes to the test run: its facts replace the dry run, so no dry run is
/// left to narrow. The mutation run on these facts also plans without
/// probes (see `mutation_reach::yields_to_test_run`), so both plans are
/// equal. An explicit mode stays.
pub(super) fn without_default_reach(options: &MutationRunOptions) -> MutationRunOptions {
    let mut options = options.clone();
    if options.reach_selection_source == ReachSelectionSource::Default {
        options.reach_selection = ReachSelectionMode::Off;
    }
    options
}

/// Plans the mutation run of `options` and writes the plan of the test run.
///
/// # Errors
///
/// Returns the planning error, or an error when the companion, the run
/// directory or the plan file cannot be written.
pub fn prepare_mutation_test_run(
    options: &MutationRunOptions,
) -> ProgrammaticResult<MutationTestRunPreparation> {
    let options = &without_default_reach(options);
    let planned = plan_for(options, guard_cache_dir)?;
    if let Some(reason) = unarmed_reason(&planned, options) {
        return Ok(unarmed(reason));
    }
    let plan = &planned.plan;
    let schedule = schedule_plan(plan, &[], &[]);
    if schedule.mutants.is_empty() || schedule.test_files.is_empty() {
        return Ok(unarmed("the plan has no covered mutant to test"));
    }
    let cache_error =
        |message: String| mutation_error("FALLOW_MUTATION_CACHE_WRITE_FAILED", message);
    ignore_cache_dir(&planned.cache_dir).map_err(|error| cache_error(error.to_string()))?;
    let mutation_cache = planned.cache_dir.join("mutation");
    let companion = install(&mutation_cache, COMPANION_FILES)
        .map_err(|message| mutation_error("FALLOW_MUTATION_COMPANION_INTEGRITY", message))?;
    let run_dir =
        write_run_dir(&mutation_cache, &run_files(plan), Some(&companion)).map_err(cache_error)?;
    let root = planned.resolved.root().to_path_buf();
    let files = key_files(
        plan,
        planned.runner_config.as_deref(),
        &planned.runner_projects,
    );
    let keys = Arc::new(ResultCache::keys_only(
        &mutation_cache,
        &root,
        planned.runner.name(),
        files,
    ));
    let init = init_request(&planned, &root, &run_dir);
    let cache = dry_run_cache(
        &keys,
        &mutation_cache,
        (&planned, &root),
        planned.operators.as_deref(),
        &init,
    );
    if cache_covers_each_file(&cache, &schedule.test_files, &planned, options) {
        return Ok(unarmed(
            "the dry-run cache already holds the facts of each test file of the plan",
        ));
    }
    let plan_id = cache.plan_id();
    let dir = plan_dir(&mutation_cache, &plan_id).map_err(cache_error)?;
    remove_facts(&dir).map_err(cache_error)?;
    let document = TestRunPlan {
        format: PLAN_FORMAT,
        fallow_version: env!("CARGO_PKG_VERSION").to_owned(),
        plan_id: plan_id.clone(),
        nonce: nonce(),
        root: init.root,
        config_path: init.config_path,
        run_dir: init.run_dir,
        path_map: init.path_map,
        projects: init.options.projects,
        plugin: companion
            .dir()
            .join(PLUGIN_MODULE)
            .to_string_lossy()
            .into_owned(),
        facts_dir: dir.to_string_lossy().into_owned(),
        key_parts: schedule
            .test_files
            .iter()
            .map(|file| (file.clone(), cache.plan_part(file)))
            .collect(),
    };
    let plan_file = dir.join(PLAN_FILE);
    let bytes = serde_json::to_vec_pretty(&document)
        .map_err(|error| cache_error(format!("cannot serialize the test run plan: {error}")))?;
    write_new_file(&plan_file, &bytes).map_err(cache_error)?;
    write_latest(&mutation_cache.join(TEST_RUNS_DIR), &plan_id, &root).map_err(cache_error)?;
    prune_plans(
        &mutation_cache.join(TEST_RUNS_DIR),
        &dir,
        std::time::SystemTime::now(),
    );
    Ok(MutationTestRunPreparation::Armed {
        plan_file,
        plan_id,
        mutants: schedule.mutants.len(),
        test_files: schedule.test_files.len(),
    })
}

/// The `ready` answer that a Vitest companion of the run gives when the
/// project uses module isolation, the Vitest default. The capabilities are
/// the ones of `vitestCapabilities(true)` in the Vitest adapter.
fn expected_ready(planned: &Planned, options: &MutationRunOptions) -> Option<Ready> {
    let range = runner_range(planned.runner).ok()?;
    let root = planned.resolved.root();
    let runner_version = check_runner_version(planned.runner, range, root).installed_version?;
    let runtime = discover_runtime(options.runtime.as_deref(), planned.runner.runtimes()).ok()?;
    Some(Ready {
        runner_version,
        runtime_version: runtime.version,
        test_files: Vec::new(),
        capabilities: Capabilities {
            per_test_attribution: true,
            test_filter: true,
            hot_switch: true,
            bail: true,
            fresh_modules_per_run: true,
            batch_mutants: false,
            replay: true,
            record: true,
            adopt: true,
            worker_check: true,
        },
        notes: Vec::new(),
    })
}

/// True when the dry-run cache holds facts with the key of the run for
/// each test file of the plan, so the facts of a test run would replace no
/// dry run. The test run then records nothing and costs nothing. A wrong
/// guess of the runner answer never changes a verdict. It can arm the test
/// run for no gain, or leave it off when the real answer differs (for example
/// `isolate: false`), and then the mutation run dry-runs each file: both only
/// cost time.
fn cache_covers_each_file(
    cache: &DryRunCache,
    test_files: &[String],
    planned: &Planned,
    options: &MutationRunOptions,
) -> bool {
    expected_ready(planned, options).is_some_and(|ready| covers(cache, test_files, &ready))
}

/// True when `cache` holds facts for each of `test_files` with the key of
/// a run whose companion answers `ready`.
pub(super) fn covers(cache: &DryRunCache, test_files: &[String], ready: &Ready) -> bool {
    test_files
        .iter()
        .all(|file| cache.get(file, &cache.key(ready, file)).is_some())
}

/// A value that two plan steps do not share.
fn nonce() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    format!("{}-{nanos}", std::process::id())
}

/// Refuses `path` when it is a symlink. A path that does not exist passes.
pub(super) fn refuse_link(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(format!(
            "{} is a symlink, so fallow does not read or write the test run facts through it. Remove the link",
            path.display()
        )),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("cannot read {}: {error}", path.display())),
    }
}

/// The directory of `plan_id`, created as a real directory. A symlink at
/// the test runs directory or at the plan directory stops the step.
pub(super) fn plan_dir(mutation_cache: &Path, plan_id: &str) -> Result<PathBuf, String> {
    let runs = mutation_cache.join(TEST_RUNS_DIR);
    refuse_link(mutation_cache)?;
    refuse_link(&runs)?;
    let dir = runs.join(plan_id);
    refuse_link(&dir)?;
    fs::create_dir_all(&dir).map_err(|error| format!("cannot write {}: {error}", dir.display()))?;
    Ok(dir)
}

/// The last plan step: its plan id and the commit that it planned.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Latest {
    pub(super) plan_id: String,
    pub(super) head: Option<String>,
}

/// Writes `latest.json` in `runs` for `plan_id` at the commit of `root`.
fn write_latest(runs: &Path, plan_id: &str, root: &Path) -> Result<(), String> {
    let latest = Latest {
        plan_id: plan_id.to_owned(),
        head: fallow_engine::repo_refs::head_sha(root).ok().flatten(),
    };
    let bytes = serde_json::to_vec(&latest)
        .map_err(|error| format!("cannot serialize the test run plan: {error}"))?;
    write_new_file(&runs.join(LATEST_FILE), &bytes)
}

/// Removes each facts file of an earlier test run of the plan in `dir`.
fn remove_facts(dir: &Path) -> Result<(), String> {
    let entries =
        fs::read_dir(dir).map_err(|error| format!("cannot read {}: {error}", dir.display()))?;
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(FACTS_PREFIX) || name == "facts.json" {
            remove_file_or_link(&entry.path())?;
        }
    }
    Ok(())
}

/// Removes the file or the link at `path`, never its target.
fn remove_file_or_link(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("cannot remove {}: {error}", path.display())),
    }
}

/// Writes `bytes` to a new temporary file and renames it to `path`. The
/// temporary file is created with `create_new`, which does not follow a
/// symlink, and the rename replaces a link at `path` instead of writing
/// through it.
pub(super) fn write_new_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let temporary = path.with_extension(format!("json.{}.tmp", std::process::id()));
    let _ = fs::remove_file(&temporary);
    let written = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .and_then(|mut file| file.write_all(bytes))
        .and_then(|()| fs::rename(&temporary, path));
    written.map_err(|error| {
        let _ = fs::remove_file(&temporary);
        format!("cannot write {}: {error}", path.display())
    })
}

/// Removes the oldest plan directories above [`KEPT_PLANS`]. It keeps
/// `current` and each directory whose plan is younger than [`PLAN_MIN_AGE`]
/// at `now`, skips each symlink, and does nothing when `runs` is a link.
fn prune_plans(runs: &Path, current: &Path, now: std::time::SystemTime) {
    if !fs::symlink_metadata(runs).is_ok_and(|meta| meta.is_dir()) {
        return;
    }
    let Ok(entries) = fs::read_dir(runs) else {
        return;
    };
    let mut dirs: Vec<(std::time::SystemTime, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path() != current)
        .filter_map(|entry| {
            let meta = fs::symlink_metadata(entry.path()).ok()?;
            if !meta.is_dir() {
                return None;
            }
            let planned = fs::symlink_metadata(entry.path().join(PLAN_FILE))
                .and_then(|plan| plan.modified())
                .or_else(|_| meta.modified())
                .ok()?;
            Some((planned, entry.path()))
        })
        .collect();
    if dirs.len() < KEPT_PLANS {
        return;
    }
    dirs.sort();
    let surplus = dirs.len() + 1 - KEPT_PLANS;
    for (planned, dir) in dirs.into_iter().take(surplus) {
        let young = now
            .duration_since(planned)
            .map_or(true, |age| age < PLAN_MIN_AGE);
        if !young {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

#[cfg(all(test, unix))]
#[expect(clippy::unwrap_used, reason = "tests unwrap to keep assertions short")]
mod tests {
    use super::*;

    #[test]
    fn a_symlink_at_the_test_runs_directory_stops_the_plan_step() {
        let base = tempfile::tempdir().unwrap();
        let cache = base.path().join("mutation");
        let outside = base.path().join("outside");
        fs::create_dir_all(&cache).unwrap();
        fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, cache.join(TEST_RUNS_DIR)).unwrap();
        let error = plan_dir(&cache, "p1").unwrap_err();
        assert!(error.contains("symlink"), "{error}");
        assert!(!outside.join("p1").exists());
    }

    #[test]
    fn the_plan_write_replaces_a_link_and_never_writes_its_target() {
        let base = tempfile::tempdir().unwrap();
        let target = base.path().join("target.json");
        fs::write(&target, "keep").unwrap();
        let path = base.path().join(PLAN_FILE);
        std::os::unix::fs::symlink(&target, &path).unwrap();
        write_new_file(&path, b"{}").unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "keep");
        assert!(
            !fs::symlink_metadata(&path)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "{}");
    }

    /// Makes `count` plan directories in `runs`, each with a plan file of
    /// the age `age_of(index)`.
    fn plans(runs: &Path, count: usize, age_of: impl Fn(usize) -> std::time::Duration) {
        let now = std::time::SystemTime::now();
        for index in 0..count {
            let dir = runs.join(format!("p{index:02}"));
            fs::create_dir_all(&dir).unwrap();
            let plan = fs::File::create(dir.join(PLAN_FILE)).unwrap();
            plan.set_modified(now - age_of(index)).unwrap();
        }
    }

    #[test]
    fn the_prune_keeps_the_newest_old_plans_and_the_current_one() {
        let base = tempfile::tempdir().unwrap();
        let runs = base.path().join(TEST_RUNS_DIR);
        let day = 24 * 60 * 60;
        // p00 is the oldest plan.
        plans(&runs, KEPT_PLANS + 3, |index| {
            std::time::Duration::from_secs(day * (20 - index as u64))
        });
        let current = runs.join("p00");
        prune_plans(&runs, &current, std::time::SystemTime::now());
        assert_eq!(fs::read_dir(&runs).unwrap().count(), KEPT_PLANS);
        assert!(current.is_dir());
        assert!(!runs.join("p01").exists());
    }

    #[test]
    fn the_prune_never_removes_a_plan_that_a_test_run_can_still_use() {
        let base = tempfile::tempdir().unwrap();
        let runs = base.path().join(TEST_RUNS_DIR);
        plans(&runs, KEPT_PLANS + 3, |index| {
            std::time::Duration::from_secs(60 * index as u64)
        });
        prune_plans(&runs, &runs.join("new"), std::time::SystemTime::now());
        assert_eq!(fs::read_dir(&runs).unwrap().count(), KEPT_PLANS + 3);
    }

    #[test]
    fn a_new_plan_step_removes_the_facts_of_the_earlier_test_run() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path();
        for name in ["facts-1-a.json", "facts.json", PLAN_FILE] {
            fs::write(dir.join(name), "{}").unwrap();
        }
        remove_facts(dir).unwrap();
        let left: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, vec![PLAN_FILE.to_owned()]);
    }
}
