//! Dry runs of test files on the current code and on detached snapshots of
//! other code. `fallow mutation claims` and `fallow mutation verify-tests`
//! share these steps.
//!
//! Each run is a dry run of one test file in a new companion, with no
//! mutant. The snapshots are the snapshots of `fallow audit`, so the
//! project files never change. The snapshots are adapter-level git work for
//! facts the engine does not model, as `docs/architecture-invariants.md`
//! allows.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Output;
use std::time::Duration;

use fallow_engine::changed_files::git_command_in as git_command;
use fallow_engine::repo_refs::TemporaryBaseWorktree;

use super::mutation::{
    DEFAULT_RUNNER_TIMEOUT, Planned, ProgrammaticResult, init_options, mutation_error,
    runtime_error,
};
use super::mutation_replay::start_runner;
use crate::mutation::companion::{COMPANION_FILES, InstalledCompanion, install};
use crate::mutation::discovery::discover_runtime;
use crate::mutation::ignore_cache_dir;
use crate::mutation::manifest::manifest;
use crate::mutation::protocol::{DryRunResult, InitRequest, LinkFault, Request, Response};
use crate::mutation::run_dir::{RunDir, write_run_dir};
use crate::mutation::transport::{CompanionSpawner as _, ProcessSpawner, SpawnFailure};

/// The code that a run belongs to. A companion that does not start on the
/// current code is an error of the command, because then no test can get a
/// verdict. On other code it is a run that gives no pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Side {
    Current,
    Other,
}

/// The result of one dry run of one test file.
pub(super) enum DryRun {
    /// The companion ran the file and reported its tests.
    Ran(Box<DryRunResult>),
    /// The run passed the runner timeout.
    Timeout,
    /// The companion did not start on other code, or gave no result.
    Error,
}

/// The facts that each run of a test file shares.
pub(super) struct RunContext<'a> {
    pub(super) planned: &'a Planned,
    companion: InstalledCompanion,
    runtime: PathBuf,
    wire_version: u32,
    session_token_env: String,
    run_dir: RunDir,
    timeout: Duration,
}

impl RunContext<'_> {
    fn spawner(&self, root: &Path) -> ProcessSpawner {
        ProcessSpawner {
            runtime: self.runtime.clone(),
            companion: self.companion.clone(),
            root: root.to_path_buf(),
            wire_version: self.wire_version,
            session_token_env: self.session_token_env.clone(),
        }
    }

    fn init(&self, root: &Path) -> InitRequest {
        let planned = self.planned;
        InitRequest {
            root: root.to_string_lossy().into_owned(),
            runner: planned.runner.name().to_owned(),
            config_path: planned.runner_config.clone(),
            run_dir: self.run_dir.dir.to_string_lossy().into_owned(),
            path_map: self.run_dir.path_map.clone(),
            options: init_options(
                planned.runner,
                root,
                &planned.plan.test_files,
                &planned.runner_projects,
            ),
        }
    }

    /// One dry run of `test_file` at `root` in a new companion. `what` names
    /// the companion in error messages, for example `claim`.
    pub(super) fn dry_run(
        &self,
        root: &Path,
        test_file: &str,
        side: Side,
        what: &str,
    ) -> ProgrammaticResult<DryRun> {
        let runner = self.planned.runner;
        let mut link = match self.spawner(root).spawn() {
            Ok(link) => link,
            Err(SpawnFailure::Integrity(message)) => {
                return Err(mutation_error(
                    "FALLOW_MUTATION_COMPANION_INTEGRITY",
                    message,
                ));
            }
            Err(SpawnFailure::Fault(fault)) => {
                return match side {
                    Side::Current => Err(runtime_error(
                        runner,
                        format!("the {what} companion did not start: {fault}"),
                    )),
                    Side::Other => Ok(DryRun::Error),
                };
            }
        };
        let started = start_runner(
            &mut link,
            self.init(root),
            runner.name(),
            self.timeout,
            |fault| {
                runtime_error(
                    runner,
                    format!("the {what} companion failed at init: {fault}"),
                )
            },
        );
        if let Err(error) = started {
            link.shutdown();
            return match side {
                Side::Current => Err(error),
                Side::Other => Ok(DryRun::Error),
            };
        }
        let request = Request::DryRun {
            test_files: vec![test_file.to_owned()],
        };
        let outcome = match link.request(&request, self.timeout) {
            Ok(Response::DryRun(result)) => DryRun::Ran(Box::new(result)),
            Err(LinkFault::Timeout) => DryRun::Timeout,
            Ok(_) | Err(_) => DryRun::Error,
        };
        link.shutdown();
        Ok(outcome)
    }
}

/// The companion, the runtime and the run directory of a command that runs
/// test files without mutants.
pub(super) fn run_context<'a>(
    planned: &'a Planned,
    runtime: Option<&Path>,
    runner_timeout: Option<Duration>,
) -> ProgrammaticResult<RunContext<'a>> {
    let manifest = manifest()
        .map_err(|message| mutation_error("FALLOW_MUTATION_PROTOCOL_INVALID", message))?;
    let runner = planned.runner;
    let runtime = discover_runtime(runtime, runner.runtimes())
        .map_err(|message| runtime_error(runner, message))?;
    let cache_error =
        |message: String| mutation_error("FALLOW_MUTATION_CACHE_WRITE_FAILED", message);
    ignore_cache_dir(&planned.cache_dir).map_err(|error| cache_error(error.to_string()))?;
    let mutation_cache = planned.cache_dir.join("mutation");
    let companion = install(&mutation_cache, COMPANION_FILES)
        .map_err(|message| mutation_error("FALLOW_MUTATION_COMPANION_INTEGRITY", message))?;
    let run_dir = write_run_dir(&mutation_cache, &[], Some(&companion)).map_err(cache_error)?;
    Ok(RunContext {
        planned,
        companion,
        runtime: runtime.path,
        wire_version: manifest.wire_protocol_version,
        session_token_env: manifest.session_token_env.clone(),
        run_dir,
        timeout: runner_timeout.unwrap_or(DEFAULT_RUNNER_TIMEOUT),
    })
}

/// Runs git in `cwd`. The error is a message for the caller to wrap.
pub(super) fn git_output(cwd: &Path, args: &[&str]) -> Result<Output, String> {
    git_command(cwd)
        .args(args)
        .output()
        .map_err(|error| format!("git did not start: {error}"))
}

/// The first line of the standard error of `output` that is not empty.
pub(super) fn stderr_line(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr)
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("no message")
        .trim()
        .to_owned()
}

/// The path of `relative` inside `snapshot` when no part of it below the
/// snapshot is a symbolic link. A snapshot of a ref holds the files of that
/// ref, and a link there must not move a write out of the snapshot.
fn safe_destination(snapshot: &Path, relative: &Path) -> Option<PathBuf> {
    let mut current = snapshot.to_path_buf();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            return None;
        };
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => return None,
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
    }
    Some(current)
}

/// Copies the file at `toplevel/relative` into the same place of
/// `snapshot`, or removes the file there when the source is gone.
pub(super) fn copy_into(toplevel: &Path, snapshot: &Path, relative: &Path) -> Result<(), String> {
    let source = toplevel.join(relative);
    let Some(destination) = safe_destination(snapshot, relative) else {
        return Err(format!(
            "`{}` passes through a symbolic link in the snapshot",
            relative.display()
        ));
    };
    let write_error =
        |error: std::io::Error| format!("cannot copy `{}`: {error}", relative.display());
    // `fs::metadata` follows a link, so a worktree file that a link replaced
    // gets the content that the runtime reads through the link.
    match fs::metadata(&source) {
        Ok(metadata) if metadata.is_file() => {
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent).map_err(write_error)?;
            }
            fs::copy(&source, &destination).map_err(write_error)?;
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if fs::symlink_metadata(&destination).is_ok_and(|metadata| metadata.is_file()) {
                fs::remove_file(&destination).map_err(write_error)?;
            }
        }
        Err(error) => return Err(write_error(error)),
    }
    Ok(())
}

/// The paths, relative to the toplevel, whose content in the worktree
/// differs from `HEAD`: changed, staged, deleted and untracked files that
/// git does not ignore.
pub(super) fn worktree_changed_paths(toplevel: &Path) -> Result<Vec<PathBuf>, String> {
    let output = git_output(
        toplevel,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--no-renames",
            "--ignore-submodules=all",
        ],
    )?;
    if !output.status.success() {
        return Err(format!("git status failed: {}", stderr_line(&output)));
    }
    Ok(output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|entry| entry.len() > 3)
        .map(|entry| PathBuf::from(String::from_utf8_lossy(&entry[3..]).into_owned()))
        .collect())
}

/// An exact snapshot of `git_ref` with the dependency context of the
/// project. `code` is the error code of a snapshot that git cannot create.
pub(super) fn create_snapshot(
    root: &Path,
    git_ref: &str,
    planned: &Planned,
    code: &'static str,
) -> ProgrammaticResult<TemporaryBaseWorktree> {
    TemporaryBaseWorktree::create_exact(root, git_ref, &planned.workspace_patterns).map_err(
        |error| {
            mutation_error(
                code,
                format!("cannot create the snapshot of `{git_ref}`: {error}"),
            )
        },
    )
}

/// A snapshot of `HEAD` with the files of `changed` copied from the
/// worktree: the current code in another directory. `code` is the error
/// code of a snapshot that git cannot create, and `copy_error` gives the
/// error of a file that cannot be copied.
pub(super) fn current_snapshot(
    root: &Path,
    toplevel: &Path,
    planned: &Planned,
    changed: &[PathBuf],
    code: &'static str,
    copy_error: fn(String) -> crate::ProgrammaticError,
) -> ProgrammaticResult<TemporaryBaseWorktree> {
    let snapshot = create_snapshot(root, "HEAD", planned, code)?;
    for path in changed {
        copy_into(toplevel, snapshot.path(), path).map_err(copy_error)?;
    }
    Ok(snapshot)
}
