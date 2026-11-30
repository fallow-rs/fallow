//! The plan step of a test run of the project that gives the dry-run facts
//! of a later `fallow mutation` run (issue #5535).
//!
//! The step plans as `fallow mutation` does, installs the companion, writes
//! the run directory, and writes `plan.json` to
//! `<cache dir>/mutation/test-runs/<plan id>/`. The Vitest plugin of the
//! companion reads the plan through [`TEST_RUN_PLAN_ENV`], serves the
//! instrumented files to the test run of the project, and writes
//! `facts.json` next to the plan. A later mutation run with the same plan id
//! reads the facts (see `mutation_test_run_facts`).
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
use crate::mutation::MutationRunOptions;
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

/// The environment variable that names the plan file for the plugin.
pub const TEST_RUN_PLAN_ENV: &str = "FALLOW_MUTATION_TEST_RUN";
/// The version of the plan file shape. The plugin refuses another version.
pub(super) const PLAN_FORMAT: u32 = 1;
/// The directory of the plans and facts below `<cache dir>/mutation`.
pub(super) const TEST_RUNS_DIR: &str = "test-runs";
pub(super) const PLAN_FILE: &str = "plan.json";
pub(super) const FACTS_FILE: &str = "facts.json";
/// The plugin module below the installed companion.
const PLUGIN_MODULE: &str = "test-run/vitest.mjs";
/// The most plan directories that the plan step keeps.
const KEPT_PLANS: usize = 8;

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
    /// The absolute path of the facts file that the plugin writes.
    pub(super) facts: String,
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
    if planned.plan.probes.is_some() {
        return Some("the test run gives no facts for a run with reach selection yet".to_owned());
    }
    if !options.kill_matrix_targets.is_empty() {
        return Some("a kill matrix target needs its own dry run".to_owned());
    }
    None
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
    let planned = plan_for(options, guard_cache_dir)?;
    if let Some(reason) = unarmed_reason(&planned, options) {
        return Ok(unarmed(reason));
    }
    let plan = &planned.plan;
    let schedule = schedule_plan(plan);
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
        (plan, &root),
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
    let facts = dir.join(FACTS_FILE);
    remove_file_or_link(&facts).map_err(cache_error)?;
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
        facts: facts.to_string_lossy().into_owned(),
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
    prune_plans(&mutation_cache.join(TEST_RUNS_DIR), &dir);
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
/// guess of the runner answer only arms the test run, it never drops a
/// needed fact.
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
/// `current`, skips each symlink, and does nothing when `runs` is a link.
fn prune_plans(runs: &Path, current: &Path) {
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
            Some((meta.modified().ok()?, entry.path()))
        })
        .collect();
    if dirs.len() < KEPT_PLANS {
        return;
    }
    dirs.sort();
    let surplus = dirs.len() + 1 - KEPT_PLANS;
    for (_, dir) in dirs.into_iter().take(surplus) {
        let _ = fs::remove_dir_all(dir);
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

    #[test]
    fn the_prune_keeps_the_newest_plans_and_the_current_one() {
        let base = tempfile::tempdir().unwrap();
        let runs = base.path().join(TEST_RUNS_DIR);
        for index in 0..(KEPT_PLANS + 3) {
            fs::create_dir_all(runs.join(format!("p{index:02}"))).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let current = runs.join("p00");
        prune_plans(&runs, &current);
        let left = fs::read_dir(&runs).unwrap().count();
        assert_eq!(left, KEPT_PLANS);
        assert!(current.is_dir());
        assert!(!runs.join("p01").exists());
    }
}
