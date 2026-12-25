//! [`verify_mutation_tests`]: whether the changed test files detect the
//! production change against a base ref (`fallow mutation verify-tests`).
//!
//! Each changed test file runs three times on the head code and, for the
//! tests that pass there, three times on the base code with the head test
//! file. Both sides run in detached snapshots, so the project files never
//! change and both sides see the same kind of checkout.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use fallow_engine::changed_files::resolve_git_toplevel;
use fallow_engine::repo_refs::{TemporaryBaseWorktree, base_analysis_root};
use fallow_output::{
    MutationClaimRunOutcome, MutationVerifyFileRun, MutationVerifyTestFile,
    MutationVerifyTestFileStatus, MutationVerifyTestResult, MutationVerifyTestVerdict,
    MutationVerifyTestsBase, MutationVerifyTestsOutput, MutationVerifyTestsSchemaVersion,
};
use fallow_types::envelope::ToolVersion;

use super::mutation::{ProgrammaticResult, plan_for};
use super::mutation_test_sides::{
    DryRun, RunContext, Side, copy_into, create_snapshot, current_snapshot, git_output,
    run_context, stderr_line, worktree_changed_paths,
};
use super::mutation_worktree::{guard_cache_dir, take_worktree_snapshot};
use crate::mutation::claims::{RUNS_PER_SIDE, run_outcome, side};
use crate::mutation::verify_tests::{base_verdict, head_verdict, summarize, verify_tests_error};
use crate::mutation::{MutationRunOptions, MutationRunScope, MutationVerifyTestsOptions};

const SNAPSHOT_FAILED: &str = "FALLOW_MUTATION_VERIFY_TESTS_SNAPSHOT_FAILED";

/// The merge base of `base` and `HEAD`.
fn merge_base(toplevel: &Path, base: &str) -> ProgrammaticResult<String> {
    let output = git_output(toplevel, &["merge-base", "--end-of-options", base, "HEAD"])
        .map_err(verify_tests_error)?;
    let commit = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if !output.status.success() || commit.is_empty() {
        return Err(verify_tests_error(format!(
            "`--base {base}` has no merge base with HEAD: {}",
            stderr_line(&output)
        )));
    }
    Ok(commit)
}

/// The three runs of one test file on one side.
fn run_file(
    context: &RunContext<'_>,
    root: &Path,
    file: &str,
    side_kind: Side,
) -> ProgrammaticResult<Vec<DryRun>> {
    std::iter::repeat_with(|| context.dry_run(root, file, side_kind, "verify-tests"))
        .take(RUNS_PER_SIDE)
        .collect()
}

/// The outcome of `test_id` in one run. An error outside each test, such
/// as a throw in an `after` hook, makes a pass or an assertion failure of
/// that run an `error`: the run does not show that the test alone passed or
/// failed.
fn outcome(run: &DryRun, test_id: &str) -> MutationClaimRunOutcome {
    match run {
        DryRun::Ran(result) if !result.unhandled_errors.is_empty() => {
            match run_outcome(result, test_id) {
                MutationClaimRunOutcome::Pass | MutationClaimRunOutcome::Assertion => {
                    MutationClaimRunOutcome::Error
                }
                other => other,
            }
        }
        DryRun::Ran(result) => run_outcome(result, test_id),
        DryRun::Timeout => MutationClaimRunOutcome::Timeout,
        DryRun::Error => MutationClaimRunOutcome::Error,
    }
}

/// The ids of the tests that any run reported, sorted.
fn test_ids(runs: &[DryRun]) -> BTreeSet<String> {
    runs.iter()
        .filter_map(|run| match run {
            DryRun::Ran(result) => Some(result.tests.iter().map(|test| test.test_id.clone())),
            DryRun::Timeout | DryRun::Error => None,
        })
        .flatten()
        .collect()
}

fn file_run(run: &DryRun) -> MutationVerifyFileRun {
    match run {
        DryRun::Ran(_) => MutationVerifyFileRun::NoTests,
        DryRun::Timeout => MutationVerifyFileRun::Timeout,
        DryRun::Error => MutationVerifyFileRun::Error,
    }
}

/// The two snapshots of a check. The base snapshot holds the head version
/// of each selected test file. It is absent when no production file
/// changed: then the base code is the head code.
struct Sides {
    head: TemporaryBaseWorktree,
    base: Option<TemporaryBaseWorktree>,
}

struct Check<'a> {
    root: &'a Path,
    context: RunContext<'a>,
    sides: Sides,
}

impl Check<'_> {
    fn verify_file(&self, file: &str) -> ProgrammaticResult<MutationVerifyTestFile> {
        let head_root = base_analysis_root(self.root, self.sides.head.path());
        let head_runs = run_file(&self.context, &head_root, file, Side::Current)?;
        let ids = test_ids(&head_runs);
        if ids.is_empty() {
            return Ok(MutationVerifyTestFile {
                file: file.to_owned(),
                status: MutationVerifyTestFileStatus::NoTests,
                tests: Vec::new(),
                head_runs: head_runs.iter().map(file_run).collect(),
            });
        }
        let heads: Vec<_> = ids
            .iter()
            .map(|id| side(head_runs.iter().map(|run| outcome(run, id)).collect()))
            .collect();
        let base_runs = match &self.sides.base {
            Some(base) if heads.iter().any(|head| head_verdict(head).is_none()) => {
                let base_root = base_analysis_root(self.root, base.path());
                run_file(&self.context, &base_root, file, Side::Other)?
            }
            _ => Vec::new(),
        };
        let tests = ids
            .into_iter()
            .zip(heads)
            .map(|(test_id, head)| match head_verdict(&head) {
                Some(verdict) => MutationVerifyTestResult {
                    test_id,
                    verdict,
                    head,
                    base: None,
                },
                None if self.sides.base.is_none() => MutationVerifyTestResult {
                    test_id,
                    verdict: MutationVerifyTestVerdict::PassesOnBase,
                    head,
                    base: None,
                },
                None => {
                    let base = side(base_runs.iter().map(|run| outcome(run, &test_id)).collect());
                    MutationVerifyTestResult {
                        verdict: base_verdict(&base),
                        test_id,
                        head,
                        base: Some(base),
                    }
                }
            })
            .collect();
        Ok(MutationVerifyTestFile {
            file: file.to_owned(),
            status: MutationVerifyTestFileStatus::Ran,
            tests,
            head_runs: Vec::new(),
        })
    }
}

/// The root-relative path of `file` as a toplevel-relative path.
fn toplevel_relative(root: &Path, toplevel: &Path, file: &str) -> PathBuf {
    root.strip_prefix(toplevel)
        .map_or_else(|_| PathBuf::from(file), |prefix| prefix.join(file))
}

/// Refuses a `--base` that is empty, starts with `-`, or names no commit,
/// before the plan runs.
fn check_base_ref(options: &MutationVerifyTestsOptions, base: &str) -> ProgrammaticResult<()> {
    if base.trim().is_empty() || base.starts_with('-') {
        return Err(verify_tests_error(
            "`--base` must be a non-empty ref that does not start with `-`",
        ));
    }
    let cwd = match &options.analysis.root {
        Some(root) => root.clone(),
        None => std::env::current_dir().map_err(|error| {
            verify_tests_error(format!("cannot read the working directory: {error}"))
        })?,
    };
    let toplevel = resolve_git_toplevel(&cwd).map_err(|error| {
        verify_tests_error(format!(
            "verify-tests needs a git repository: {}",
            error.describe()
        ))
    })?;
    let spec = format!("{base}^{{commit}}");
    let output = git_output(
        &toplevel,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &spec,
        ],
    )
    .map_err(verify_tests_error)?;
    if output.status.success() {
        Ok(())
    } else {
        Err(verify_tests_error(format!(
            "`--base {base}` is not a commit of this repository"
        )))
    }
}

/// The paths, relative to the toplevel, whose content in the worktree
/// differs from `commit`: changed, deleted and untracked files that git
/// does not ignore. A change that a later commit or the worktree undoes is
/// not listed.
fn changed_since(toplevel: &Path, commit: &str) -> ProgrammaticResult<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for args in [
        &["diff", "--name-only", "-z", "--no-renames", commit, "--"][..],
        &["ls-files", "--others", "--exclude-standard", "-z"][..],
    ] {
        let output = git_output(toplevel, args).map_err(verify_tests_error)?;
        if !output.status.success() {
            return Err(verify_tests_error(format!(
                "git {} failed: {}",
                args[0],
                stderr_line(&output)
            )));
        }
        paths.extend(
            output
                .stdout
                .split(|byte| *byte == 0)
                .filter(|entry| !entry.is_empty())
                .map(|entry| PathBuf::from(String::from_utf8_lossy(entry).into_owned())),
        );
    }
    Ok(paths)
}

/// Checks whether the test files that changed against `options.base` fail
/// on the base code and pass on the head code.
///
/// The selected files are the runner test files that the diff against the
/// merge base of `options.base` and `HEAD` adds or changes, with the
/// changes of the worktree. The base code is a snapshot of the merge base
/// with the head version of each selected test file. Other changed files,
/// such as fixtures and test helpers, stay at the base version.
///
/// # Errors
///
/// Returns `FALLOW_MUTATION_VERIFY_TESTS_INVALID` (exit 2) for a base ref
/// that is not a commit or has no merge base with `HEAD`, or a project
/// outside a git repository, before any test runs. Returns a runner error when the runner
/// does not start on the head code.
pub fn verify_mutation_tests(
    options: &MutationVerifyTestsOptions,
) -> ProgrammaticResult<MutationVerifyTestsOutput> {
    if let Some(base) = &options.base {
        check_base_ref(options, base)?;
    }
    let run_options = MutationRunOptions {
        analysis: options.analysis.clone(),
        scope: MutationRunScope::Changed {
            base: options.base.clone(),
        },
        runtime: options.runtime.clone(),
        runner_config: options.runner_config.clone(),
        runner_projects: options.runner_projects.clone(),
        allow_dirty: true,
        ..MutationRunOptions::default()
    };
    let planned = plan_for(&run_options, guard_cache_dir)?;
    let Some(base) = planned.base_ref.clone() else {
        return Err(verify_tests_error(
            "no base ref was found; pass `--base <ref>`, for example `--base origin/main`",
        ));
    };
    let base = base.as_str();
    let root = planned.resolved.root().to_path_buf();
    let toplevel = resolve_git_toplevel(&root).map_err(|error| {
        verify_tests_error(format!(
            "verify-tests needs a git repository: {}",
            error.describe()
        ))
    })?;
    let commit = merge_base(&toplevel, base)?;
    let real_root = dunce::canonicalize(&root).unwrap_or_else(|_| root.clone());
    let selected = planned.plan.changed_test_files.clone();
    let selected_paths: BTreeSet<PathBuf> = selected
        .iter()
        .map(|file| toplevel_relative(&real_root, &toplevel, file))
        .collect();
    let production_changed = changed_since(&toplevel, &commit)?
        .iter()
        .any(|path| !selected_paths.contains(path));
    let mut output = MutationVerifyTestsOutput {
        schema_version: MutationVerifyTestsSchemaVersion::V1,
        version: ToolVersion(env!("CARGO_PKG_VERSION").to_owned()),
        base: MutationVerifyTestsBase {
            git_ref: base.to_owned(),
            commit: commit.clone(),
        },
        runs_per_side: RUNS_PER_SIDE,
        production_changed,
        changed_paths: Vec::new(),
        summary: summarize(&[], production_changed),
        test_files: Vec::new(),
    };
    if selected.is_empty() {
        return Ok(output);
    }
    let worktree = worktree_changed_paths(&toplevel).map_err(verify_tests_error)?;
    let head = current_snapshot(
        &root,
        &toplevel,
        &planned,
        &worktree,
        SNAPSHOT_FAILED,
        verify_tests_error,
    )?;
    let base_snapshot = if production_changed {
        let snapshot = create_snapshot(&root, &commit, &planned, SNAPSHOT_FAILED)?;
        for file in &selected_paths {
            copy_into(&toplevel, snapshot.path(), file).map_err(verify_tests_error)?;
        }
        Some(snapshot)
    } else {
        None
    };
    let check = Check {
        root: &root,
        context: run_context(&planned, options.runtime.as_deref(), options.runner_timeout)?,
        sides: Sides {
            head,
            base: base_snapshot,
        },
    };
    let start = take_worktree_snapshot(&root, &planned.cache_dir, &[], None)?;
    let mut files = Vec::with_capacity(selected.len());
    for file in &selected {
        files.push(check.verify_file(file)?);
    }
    if let Some(start) = &start
        && let Some(end) = take_worktree_snapshot(&root, &planned.cache_dir, &[], Some(start))?
    {
        output.changed_paths = start.changed_paths(&end);
    }
    output.summary = summarize(&files, production_changed);
    output.test_files = files;
    Ok(output)
}
