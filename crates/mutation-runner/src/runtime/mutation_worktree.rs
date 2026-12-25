//! The worktree and cache directory guards of a mutation run.
//!
//! The guards run before the tests start. At the end of the run, this module
//! compares the worktree with its start state.

use std::path::{Path, PathBuf};

use fallow_engine::mutation::MutationPlan;
use fallow_output::MutationWorktreeCheck;
use rustc_hash::FxHashSet;

use super::mutation::{Planned, ProgrammaticResult, mutation_error, plan_for};
use super::mutation_authored::guard_mutant_ids;
use crate::ProgrammaticError;
use crate::mutation::MutationRunOptions;
use crate::mutation::authored_run_dir::sweep_authored;
use crate::mutation::worktree::{Exclusions, WorktreeSnapshot, canonical_path, snapshot};

fn unsafe_cache_dir(message: String) -> ProgrammaticError {
    mutation_error("FALLOW_MUTATION_UNSAFE_CACHE_DIR", message)
        .with_help(
            "set FALLOW_CACHE_DIR, or cache.dir inside the project, to a directory that holds no project file, such as .fallow",
        )
        .with_context("cache.dir")
}

/// Refuses a cache directory that is the root or a directory above it. The
/// worktree check leaves the mutation cache out. The analysis writes a
/// `.gitignore` that ignores the whole cache directory. Thus such a cache
/// directory hides each stray write from the check. Also refuses a symlink on
/// the way to the mutation run directories that leaves the project (see
/// [`crate::mutation::check_cache_links`]).
pub(super) fn guard_cache_dir(root: &Path, cache_dir: &Path) -> ProgrammaticResult<()> {
    if canonical_path(root).starts_with(canonical_path(cache_dir)) {
        return Err(unsafe_cache_dir(format!(
            "the cache directory `{}` is the project root or a directory above it, so the worktree check cannot see stray writes",
            cache_dir.display()
        )));
    }
    crate::mutation::check_cache_links(root, cache_dir)
        .map_err(|error| unsafe_cache_dir(error.to_string()))
}

/// Refuses a cache directory that holds a planned source or test file.
fn guard_cache_holds_no_planned_file(
    root: &Path,
    cache_dir: &Path,
    plan: &MutationPlan,
) -> ProgrammaticResult<()> {
    let root = canonical_path(root);
    let cache = canonical_path(cache_dir);
    let inside = plan
        .files
        .iter()
        .map(|file| file.path.as_str())
        .chain(plan.test_files.iter().map(String::as_str))
        .chain(plan.overlay_sources.keys().map(String::as_str))
        .chain(
            plan.overlay_file_test_files
                .values()
                .flatten()
                .map(String::as_str),
        )
        .find(|path| root.join(path).starts_with(&cache));
    let Some(path) = inside else {
        return Ok(());
    };
    Err(unsafe_cache_dir(format!(
        "the cache directory `{}` holds the project file `{path}`, so the worktree check cannot see stray writes",
        cache_dir.display()
    )))
}

pub(super) fn take_worktree_snapshot(
    root: &Path,
    cache_dir: &Path,
    output_paths: &[PathBuf],
    start: Option<&WorktreeSnapshot>,
) -> ProgrammaticResult<Option<WorktreeSnapshot>> {
    // The caller writes a relative output path against the process
    // directory, which can be below the root.
    let cwd = std::env::current_dir().unwrap_or_else(|_| root.to_path_buf());
    let outputs = output_paths.iter().map(|path| cwd.join(path));
    // Only the mutation cache is left out of the status check. The analysis
    // caches next to it are git-ignored. A change of an ignored file shows
    // only in the ignored-file check, so that check leaves the whole cache out.
    let exclusions = Exclusions {
        paths: std::iter::once(cache_dir.join("mutation"))
            .chain(outputs)
            .collect(),
        ignored: vec![cache_dir.to_path_buf()],
    };
    snapshot(root, &exclusions, start)
        .map_err(|message| mutation_error("FALLOW_MUTATION_WORKTREE_CHECK_FAILED", message))
}

/// The worktree facts at the end of a run.
pub(super) struct WorktreeEnd {
    /// The paths that changed since the start snapshot.
    pub(super) changed_paths: Vec<String>,
    /// Why the end snapshot failed. Stray writes are then unknown.
    pub(super) check_error: Option<String>,
}

/// The end-of-run worktree check of a run that started with `start`.
pub(super) fn settle_run(
    start: Option<&WorktreeSnapshot>,
    planned: &Planned,
    output_paths: &[PathBuf],
) -> WorktreeEnd {
    settle_worktree(start, |start| {
        take_worktree_snapshot(
            planned.resolved.root(),
            &planned.cache_dir,
            output_paths,
            Some(start),
        )
    })
}

/// Compares the worktree with `start`. A failed end snapshot is a fact of
/// the report, never a reason to drop the run result or its error.
fn settle_worktree(
    start: Option<&WorktreeSnapshot>,
    take_end: impl FnOnce(&WorktreeSnapshot) -> ProgrammaticResult<Option<WorktreeSnapshot>>,
) -> WorktreeEnd {
    let Some(start) = start else {
        return WorktreeEnd {
            changed_paths: Vec::new(),
            check_error: None,
        };
    };
    match take_end(start) {
        Ok(end) => WorktreeEnd {
            changed_paths: end.map(|end| start.changed_paths(&end)).unwrap_or_default(),
            check_error: None,
        },
        Err(error) => WorktreeEnd {
            changed_paths: Vec::new(),
            check_error: Some(error.message),
        },
    }
}

/// Adds the worktree facts to the error of a failed run.
pub(super) fn with_worktree_facts(
    mut error: ProgrammaticError,
    end: &WorktreeEnd,
) -> ProgrammaticError {
    if !end.changed_paths.is_empty() {
        error.message = format!(
            "{}; the run changed these worktree paths: {}",
            error.message,
            end.changed_paths.join(", ")
        );
    }
    if let Some(check_error) = &end.check_error {
        error.message = format!(
            "{}; the end-of-run worktree check failed: {check_error}",
            error.message
        );
    }
    error
}

pub(super) const fn path_noun(count: usize) -> &'static str {
    if count == 1 { "path" } else { "paths" }
}

fn guard_worktree(allow_dirty: bool, start: Option<&WorktreeSnapshot>) -> ProgrammaticResult<()> {
    if allow_dirty {
        return Ok(());
    }
    let Some(start) = start else {
        return Err(mutation_error(
            "FALLOW_MUTATION_NOT_A_REPOSITORY",
            "mutation testing runs the tests against changed code and needs a git worktree to detect stray writes",
        )
        .with_help("run inside a git worktree, or pass --allow-dirty"));
    };
    let dirty = start.dirty_paths();
    if dirty.is_empty() {
        return Ok(());
    }
    let shown: Vec<&str> = dirty.iter().take(10).map(String::as_str).collect();
    Err(mutation_error(
        "FALLOW_MUTATION_DIRTY_WORKTREE",
        format!(
            "the git worktree has {} uncommitted {}: {}",
            dirty.len(),
            path_noun(dirty.len()),
            shown.join(", ")
        ),
    )
    .with_help("commit or stash the changes, or pass --allow-dirty"))
}

/// The guards that need the plan: the test-only worktree of a recheck, the
/// requested mutant ids, and the cache directory.
fn guard_planned(
    options: &MutationRunOptions,
    planned: &Planned,
    start: Option<&WorktreeSnapshot>,
) -> ProgrammaticResult<()> {
    if options.test_changes_only && !options.allow_dirty {
        guard_test_changes_only(planned, start)?;
    }
    guard_mutant_ids(options, &planned.plan)?;
    super::mutation_divergence::guard_divergences(options, planned.operators.as_deref())?;
    guard_cache_holds_no_planned_file(planned.resolved.root(), &planned.cache_dir, &planned.plan)?;
    Ok(())
}

/// Refuses a dirty path that is not a test file, so a run with
/// [`MutationRunOptions::test_changes_only`] proves a change of the tests
/// only. A test file is a path that the test path rules match, or a test
/// file of the plan.
fn guard_test_changes_only(
    planned: &Planned,
    start: Option<&WorktreeSnapshot>,
) -> ProgrammaticResult<()> {
    let Some(start) = start else {
        return Ok(());
    };
    let root = planned.resolved.root();
    let test_files: FxHashSet<&str> = planned
        .plan
        .test_files
        .iter()
        .chain(planned.plan.overlay_file_test_files.values().flatten())
        .map(String::as_str)
        .collect();
    let changed: Vec<String> = start
        .dirty_paths()
        .into_iter()
        .filter(|path| {
            !test_files.contains(path.as_str())
                && !fallow_engine::test_paths::is_test_path_str(root, path)
        })
        .collect();
    if changed.is_empty() {
        return Ok(());
    }
    let shown: Vec<&str> = changed.iter().take(10).map(String::as_str).collect();
    Err(mutation_error(
        "FALLOW_MUTATION_NON_TEST_CHANGE",
        format!(
            "the git worktree changes {} {} that {} not a test file: {}",
            changed.len(),
            path_noun(changed.len()),
            if changed.len() == 1 { "is" } else { "are" },
            shown.join(", ")
        ),
    )
    .with_help(
        "a recheck proves a change of the tests only; commit or stash the other changes, then run `fallow mutation` again for new results",
    ))
}

/// The worktree check of the report: the dirty paths at the start and the
/// paths that the run changed.
pub(super) fn worktree_check(
    start: Option<&WorktreeSnapshot>,
    allow_dirty: bool,
    changed_paths: Vec<String>,
) -> MutationWorktreeCheck {
    MutationWorktreeCheck {
        checked: start.is_some(),
        allow_dirty,
        dirty_at_start: start.map(WorktreeSnapshot::dirty_paths).unwrap_or_default(),
        changed_paths,
    }
}

/// Plans a run and applies the guards of the cache directory and of the
/// worktree. Returns the plan and the worktree snapshot at the start.
pub(super) fn prepare_planned(
    options: &MutationRunOptions,
) -> ProgrammaticResult<(Planned, Option<WorktreeSnapshot>)> {
    let mut start_snapshot = None;
    let planned = plan_for(options, |root, cache_dir| {
        guard_cache_dir(root, cache_dir)?;
        // An authored run directory of an earlier run that ended with
        // `SIGKILL` goes first, also when this run stops at a later check.
        sweep_authored(&cache_dir.join("mutation").join("runs"));
        start_snapshot = take_worktree_snapshot(root, cache_dir, &options.output_paths, None)?;
        if options.test_changes_only && !options.allow_dirty && start_snapshot.is_some() {
            return Ok(());
        }
        guard_worktree(options.allow_dirty, start_snapshot.as_ref())
    })?;
    guard_planned(options, &planned, start_snapshot.as_ref())?;
    Ok((planned, start_snapshot))
}

#[cfg(test)]
mod tests {
    use super::super::mutation::tests::empty_plan;
    use super::*;

    #[test]
    fn a_failed_end_check_keeps_the_execute_error_and_reports_the_check_error() {
        let start = WorktreeSnapshot::default();
        let end = settle_worktree(Some(&start), |_| {
            Err(mutation_error(
                "FALLOW_MUTATION_WORKTREE_CHECK_FAILED",
                "git status failed",
            ))
        });
        assert!(end.changed_paths.is_empty());
        assert_eq!(end.check_error.as_deref(), Some("git status failed"));

        let error = with_worktree_facts(
            mutation_error(
                "FALLOW_MUTATION_SETUP_FAILED",
                "the companion did not start",
            ),
            &end,
        );
        assert_eq!(error.code.as_deref(), Some("FALLOW_MUTATION_SETUP_FAILED"));
        assert!(
            error.message.starts_with("the companion did not start"),
            "{}",
            error.message
        );
        assert!(
            error.message.contains("git status failed"),
            "{}",
            error.message
        );
    }

    #[test]
    fn a_cache_dir_at_or_above_the_root_is_refused() {
        let dir = tempfile::tempdir().expect("dir");
        let root = dir.path().join("project");
        std::fs::create_dir_all(root.join("src")).expect("dir");
        for cache in [root.clone(), root.join("."), dir.path().to_path_buf()] {
            let error = guard_cache_dir(&root, &cache).expect_err("refused");
            assert_eq!(
                error.code.as_deref(),
                Some("FALLOW_MUTATION_UNSAFE_CACHE_DIR")
            );
            assert_eq!(error.exit_code, 2);
            assert_eq!(error.context.as_deref(), Some("cache.dir"));
        }
        assert!(guard_cache_dir(&root, &root.join(".fallow")).is_ok());
        assert!(guard_cache_dir(&root, &root.join("src")).is_ok());
    }

    #[test]
    fn a_cache_dir_that_holds_a_planned_file_is_refused() {
        let dir = tempfile::tempdir().expect("dir");
        let root = dir.path();
        let mut plan = empty_plan();
        plan.files.push(fallow_engine::mutation::PlannedFile {
            path: "src/a.ts".to_owned(),
            source_sha256: String::new(),
            instrumented_code: String::new(),
            static_test_files: Vec::new(),
        });
        plan.test_files.push("test/a.test.ts".to_owned());

        let error = guard_cache_holds_no_planned_file(root, &root.join("src"), &plan)
            .expect_err("the cache holds a planned source file");
        assert_eq!(
            error.code.as_deref(),
            Some("FALLOW_MUTATION_UNSAFE_CACHE_DIR")
        );
        assert!(error.message.contains("src/a.ts"), "{}", error.message);
        let error = guard_cache_holds_no_planned_file(root, &root.join("test"), &plan)
            .expect_err("the cache holds a planned test file");
        assert!(
            error.message.contains("test/a.test.ts"),
            "{}",
            error.message
        );
        assert!(guard_cache_holds_no_planned_file(root, &root.join(".fallow"), &plan).is_ok());
    }

    #[test]
    fn no_start_snapshot_needs_no_end_check() {
        let end = settle_worktree(None, |_| panic!("no end check without a start snapshot"));
        assert!(end.changed_paths.is_empty());
        assert!(end.check_error.is_none());
    }
}
