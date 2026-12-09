//! [`validate_mutation_claims`]: the verdict of each defect claim of a claim
//! document (`fallow mutation claims`).
//!
//! Each run is a dry run of the test file of a claim in a new companion,
//! with no mutant. The control and the placebo run in detached snapshots
//! (the snapshots of `fallow audit`), so the project files never change.
//! The snapshots are adapter-level git work for facts the engine does not
//! model, as `docs/architecture-invariants.md` allows.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Output;
use std::time::Duration;

use fallow_engine::changed_files::{git_command_in as git_command, resolve_git_toplevel};
use fallow_engine::repo_refs::{TemporaryBaseWorktree, base_analysis_root};
use fallow_output::{
    MutationClaimControlKind, MutationClaimResult, MutationClaimRunOutcome, MutationClaimSide,
    MutationClaimVerdict, MutationClaimsOutput, MutationClaimsSchemaVersion, MutationClaimsSummary,
};
use fallow_types::envelope::ToolVersion;
use rustc_hash::FxHashMap;

use super::mutation::{
    DEFAULT_RUNNER_TIMEOUT, Planned, ProgrammaticResult, guard_cache_dir, init_options,
    mutation_error, plan_for, runtime_error, take_worktree_snapshot,
};
use super::mutation_replay::start_runner;
use crate::mutation::claims::{
    Claim, ClaimControl, RUNS_PER_SIDE, authority_matches, claims_error, control_verdict,
    current_verdict, final_verdict, parse_claims, run_outcome, side,
};
use crate::mutation::companion::{COMPANION_FILES, InstalledCompanion, install};
use crate::mutation::discovery::discover_runtime;
use crate::mutation::ignore_cache_dir;
use crate::mutation::manifest::manifest;
use crate::mutation::protocol::{InitRequest, LinkFault, Request, Response};
use crate::mutation::run_dir::{RunDir, write_run_dir};
use crate::mutation::transport::{CompanionSpawner as _, ProcessSpawner, SpawnFailure};
use crate::mutation::{MutationClaimsOptions, MutationRunOptions, MutationRunScope};

/// The facts that each run of a test file shares.
struct RunContext<'a> {
    planned: &'a Planned,
    companion: InstalledCompanion,
    runtime: PathBuf,
    wire_version: u32,
    session_token_env: String,
    run_dir: RunDir,
    timeout: Duration,
}

/// The side of a claim that a run belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Current,
    Other,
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

    /// One dry run of the test file of `claim` at `root` in a new companion.
    /// A companion that does not start is an error of the command on the
    /// current code, because then no claim can get a verdict. On a control
    /// or a placebo it is a run that gives no pass.
    fn run_once(
        &self,
        root: &Path,
        claim: &Claim,
        side: Side,
    ) -> ProgrammaticResult<MutationClaimRunOutcome> {
        let runner = self.planned.runner;
        let start_error = |message: String| match side {
            Side::Current => Err(runtime_error(runner, message)),
            Side::Other => Ok(MutationClaimRunOutcome::Error),
        };
        let mut link = match self.spawner(root).spawn() {
            Ok(link) => link,
            Err(SpawnFailure::Integrity(message)) => {
                return Err(mutation_error(
                    "FALLOW_MUTATION_COMPANION_INTEGRITY",
                    message,
                ));
            }
            Err(SpawnFailure::Fault(fault)) => {
                return start_error(format!("the claim companion did not start: {fault}"));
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
                    format!("the claim companion failed at init: {fault}"),
                )
            },
        );
        if let Err(error) = started {
            link.shutdown();
            return match side {
                Side::Current => Err(error),
                Side::Other => Ok(MutationClaimRunOutcome::Error),
            };
        }
        let request = Request::DryRun {
            test_files: vec![claim.test_file.clone()],
        };
        let outcome = match link.request(&request, self.timeout) {
            Ok(Response::DryRun(result)) => run_outcome(&result, &claim.test_id),
            Err(LinkFault::Timeout) => MutationClaimRunOutcome::Timeout,
            Ok(_) | Err(_) => MutationClaimRunOutcome::Error,
        };
        link.shutdown();
        Ok(outcome)
    }

    fn run_side(
        &self,
        root: &Path,
        claim: &Claim,
        side_kind: Side,
    ) -> ProgrammaticResult<MutationClaimSide> {
        let mut runs = Vec::with_capacity(RUNS_PER_SIDE);
        for _ in 0..RUNS_PER_SIDE {
            runs.push(self.run_once(root, claim, side_kind)?);
        }
        Ok(side(runs))
    }
}

fn git_output(cwd: &Path, args: &[&str]) -> ProgrammaticResult<Output> {
    git_command(cwd)
        .args(args)
        .output()
        .map_err(|error| claims_error(format!("git did not start: {error}")))
}

fn stderr_line(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr)
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("no message")
        .trim()
        .to_owned()
}

/// The commit of `git_ref`.
fn resolve_ref(toplevel: &Path, claim: &Claim, git_ref: &str) -> ProgrammaticResult<String> {
    let spec = format!("{git_ref}^{{commit}}");
    let output = git_output(
        toplevel,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &spec,
        ],
    )?;
    let commit = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if !output.status.success() || commit.is_empty() {
        return Err(claims_error(format!(
            "claim `{}`: the control ref `{git_ref}` is not a commit of this repository",
            claim.id
        )));
    }
    Ok(commit)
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
fn copy_into(toplevel: &Path, snapshot: &Path, relative: &Path) -> ProgrammaticResult<()> {
    let source = toplevel.join(relative);
    let Some(destination) = safe_destination(snapshot, relative) else {
        return Err(claims_error(format!(
            "`{}` passes through a symbolic link in the snapshot",
            relative.display()
        )));
    };
    let write_error = |error: std::io::Error| {
        claims_error(format!("cannot copy `{}`: {error}", relative.display()))
    };
    match fs::symlink_metadata(&source) {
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
fn changed_paths(toplevel: &Path) -> ProgrammaticResult<Vec<PathBuf>> {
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
        return Err(claims_error(format!(
            "git status failed: {}",
            stderr_line(&output)
        )));
    }
    Ok(output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|entry| entry.len() > 3)
        .map(|entry| PathBuf::from(String::from_utf8_lossy(&entry[3..]).into_owned()))
        .collect())
}

fn create_snapshot(
    root: &Path,
    git_ref: &str,
    planned: &Planned,
) -> ProgrammaticResult<TemporaryBaseWorktree> {
    TemporaryBaseWorktree::create_exact(root, git_ref, &planned.workspace_patterns).map_err(
        |error| {
            mutation_error(
                "FALLOW_MUTATION_CLAIMS_SNAPSHOT_FAILED",
                format!("cannot create the snapshot of `{git_ref}`: {error}"),
            )
        },
    )
}

/// Applies the patch at `patch` to the files of `snapshot`. A throwaway
/// bare repository serves as the git directory, because a snapshot has no
/// repository of its own.
fn apply_patch(snapshot: &Path, patch: &Path) -> ProgrammaticResult<()> {
    let mut bare = snapshot.as_os_str().to_owned();
    bare.push(".git-dir");
    let bare = PathBuf::from(bare);
    let result = apply_patch_with(snapshot, &bare, patch);
    let _ = fs::remove_dir_all(&bare);
    result
}

fn apply_patch_with(snapshot: &Path, bare: &Path, patch: &Path) -> ProgrammaticResult<()> {
    let bare_path = bare.to_string_lossy().into_owned();
    let init = git_output(snapshot, &["init", "--bare", "-q", &bare_path])?;
    if !init.status.success() {
        return Err(claims_error(format!(
            "git init failed: {}",
            stderr_line(&init)
        )));
    }
    let git_dir = format!("--git-dir={bare_path}");
    let work_tree = format!("--work-tree={}", snapshot.to_string_lossy());
    let patch = patch.to_string_lossy();
    let output = git_output(snapshot, &[&git_dir, &work_tree, "apply", "--", &patch])?;
    if !output.status.success() {
        return Err(claims_error(format!(
            "the patch `{patch}` does not apply to the snapshot: {}",
            stderr_line(&output)
        )));
    }
    Ok(())
}

/// The real path of the root-relative `relative`, when it exists. A path
/// whose real path is outside the root is an error of the document.
fn contained(
    root: &Path,
    claim: &Claim,
    field: &str,
    relative: &str,
) -> ProgrammaticResult<Option<PathBuf>> {
    let Ok(real) = dunce::canonicalize(root.join(relative)) else {
        return Ok(None);
    };
    let real_root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    if !real.starts_with(&real_root) {
        return Err(claims_error(format!(
            "claim `{}`: `{field}` `{relative}` resolves to a path outside the project root",
            claim.id
        )));
    }
    Ok(Some(real))
}

/// Refuses a claim whose test file, ref or patch cannot give a run, or
/// whose paths leave the root, before any test runs. Gives the commit of
/// each `ref` control, and an empty string for a `patch` control.
fn check_inputs(root: &Path, toplevel: &Path, claims: &[Claim]) -> ProgrammaticResult<Vec<String>> {
    let mut commits = Vec::with_capacity(claims.len());
    for claim in claims {
        let test = contained(root, claim, "test.file", &claim.test_file)?;
        if !test.is_some_and(|path| path.is_file()) {
            return Err(claims_error(format!(
                "claim `{}`: the test file `{}` does not exist",
                claim.id, claim.test_file
            )));
        }
        contained(root, claim, "authority.file", &claim.authority_file)?;
        match &claim.control {
            ClaimControl::Ref(git_ref) => commits.push(resolve_ref(toplevel, claim, git_ref)?),
            ClaimControl::Patch(patch) => {
                let path = contained(root, claim, "control.patch", patch)?;
                let applies = match &path {
                    Some(path) if path.is_file() => {
                        let shown = path.to_string_lossy().into_owned();
                        git_output(toplevel, &["apply", "--check", "--", &shown])?
                    }
                    _ => {
                        return Err(claims_error(format!(
                            "claim `{}`: the patch `{patch}` does not exist",
                            claim.id
                        )));
                    }
                };
                if !applies.status.success() {
                    return Err(claims_error(format!(
                        "claim `{}`: the patch `{patch}` does not apply to the current code: {}",
                        claim.id,
                        stderr_line(&applies)
                    )));
                }
                commits.push(String::new());
            }
        }
    }
    Ok(commits)
}

/// The snapshots of one validation. All of them exist before the first
/// test runs, so no write of a test in the project reaches a snapshot.
struct Snapshots {
    placebo: TemporaryBaseWorktree,
    /// The control snapshot of each claim, by index. Claims that share the
    /// ref and the test file share a snapshot. Each snapshot holds the
    /// overlay of one test file only.
    controls: Vec<usize>,
    pool: Vec<TemporaryBaseWorktree>,
}

struct ClaimInputs<'a> {
    root: &'a Path,
    toplevel: &'a Path,
    planned: &'a Planned,
}

impl ClaimInputs<'_> {
    fn snapshot_root(&self, snapshot: &TemporaryBaseWorktree) -> PathBuf {
        base_analysis_root(self.root, snapshot.path())
    }

    /// The root-relative path of `relative` as a toplevel-relative path.
    fn toplevel_relative(&self, relative: &str) -> PathBuf {
        let root = dunce::canonicalize(self.root).unwrap_or_else(|_| self.root.to_path_buf());
        root.strip_prefix(self.toplevel)
            .map_or_else(|_| PathBuf::from(relative), |prefix| prefix.join(relative))
    }

    /// A snapshot of `HEAD` with the changed files of the worktree: the
    /// current code in another directory.
    fn current_snapshot(&self, changed: &[PathBuf]) -> ProgrammaticResult<TemporaryBaseWorktree> {
        let snapshot = create_snapshot(self.root, "HEAD", self.planned)?;
        for path in changed {
            copy_into(self.toplevel, snapshot.path(), path)?;
        }
        Ok(snapshot)
    }

    /// The control snapshot of `claim`. A `ref` control gets the test file
    /// of the worktree, so each side runs the same test on other code. A
    /// patch that changes the test file is refused, because the control
    /// must run the test of the claim.
    fn control_snapshot(
        &self,
        claim: &Claim,
        commit: &str,
        changed: &[PathBuf],
    ) -> ProgrammaticResult<TemporaryBaseWorktree> {
        let test_file = self.toplevel_relative(&claim.test_file);
        match &claim.control {
            ClaimControl::Ref(_) => {
                let snapshot = create_snapshot(self.root, commit, self.planned)?;
                copy_into(self.toplevel, snapshot.path(), &test_file)?;
                Ok(snapshot)
            }
            ClaimControl::Patch(patch) => {
                let snapshot = self.current_snapshot(changed)?;
                apply_patch(snapshot.path(), &self.root.join(patch))?;
                let before = fs::read(self.toplevel.join(&test_file)).ok();
                let after = fs::read(snapshot.path().join(&test_file)).ok();
                if before != after {
                    return Err(claims_error(format!(
                        "claim `{}`: the patch `{patch}` changes the test file `{}`; a patch control must leave the test as it is",
                        claim.id, claim.test_file
                    )));
                }
                Ok(snapshot)
            }
        }
    }

    fn snapshots(&self, claims: &[Claim], commits: &[String]) -> ProgrammaticResult<Snapshots> {
        let changed = changed_paths(self.toplevel)?;
        let placebo = self.current_snapshot(&changed)?;
        let mut shared: FxHashMap<(&str, &str), usize> = FxHashMap::default();
        let mut controls = Vec::with_capacity(claims.len());
        let mut pool: Vec<TemporaryBaseWorktree> = Vec::new();
        for (claim, commit) in claims.iter().zip(commits) {
            let key = matches!(claim.control, ClaimControl::Ref(_))
                .then_some((commit.as_str(), claim.test_file.as_str()));
            if let Some(index) = key.and_then(|key| shared.get(&key)) {
                controls.push(*index);
                continue;
            }
            pool.push(self.control_snapshot(claim, commit, &changed)?);
            if let Some(key) = key {
                shared.insert(key, pool.len() - 1);
            }
            controls.push(pool.len() - 1);
        }
        Ok(Snapshots {
            placebo,
            controls,
            pool,
        })
    }

    fn validate(
        &self,
        context: &RunContext<'_>,
        snapshots: &Snapshots,
        index: usize,
        claim: &Claim,
    ) -> ProgrammaticResult<MutationClaimResult> {
        let authority_found =
            fs::read_to_string(self.root.join(&claim.authority_file)).is_ok_and(|content| {
                authority_matches(&content, claim.authority_line, &claim.authority_text)
            });
        let current = context.run_side(self.root, claim, Side::Current)?;
        let mut control = None;
        let mut placebo = None;
        let verdict = if let Some(verdict) = current_verdict(&current) {
            verdict
        } else {
            let snapshot = &snapshots.pool[snapshots.controls[index]];
            let control_runs =
                context.run_side(&self.snapshot_root(snapshot), claim, Side::Other)?;
            let verdict = control_verdict(&control_runs);
            control = Some(control_runs);
            match verdict {
                Some(verdict) => verdict,
                None if !authority_found => MutationClaimVerdict::StaleAuthority,
                None => {
                    let root = self.snapshot_root(&snapshots.placebo);
                    let placebo_runs = context.run_side(&root, claim, Side::Other)?;
                    let verdict = final_verdict(authority_found, &placebo_runs);
                    placebo = Some(placebo_runs);
                    verdict
                }
            }
        };
        Ok(MutationClaimResult {
            id: claim.id.clone(),
            verdict,
            test_file: claim.test_file.clone(),
            test_id: claim.test_id.clone(),
            control_kind: match claim.control {
                ClaimControl::Ref(_) => MutationClaimControlKind::Ref,
                ClaimControl::Patch(_) => MutationClaimControlKind::Patch,
            },
            authority_found,
            current,
            control,
            placebo,
        })
    }
}

fn run_context<'a>(
    planned: &'a Planned,
    options: &MutationClaimsOptions,
) -> ProgrammaticResult<RunContext<'a>> {
    let manifest = manifest()
        .map_err(|message| mutation_error("FALLOW_MUTATION_PROTOCOL_INVALID", message))?;
    let runner = planned.runner;
    let runtime = discover_runtime(options.runtime.as_deref(), runner.runtimes())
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
        timeout: options.runner_timeout.unwrap_or(DEFAULT_RUNNER_TIMEOUT),
    })
}

/// Validates each claim of a claim document and gives its verdict.
///
/// The test of each claim runs three times on the current code. When each
/// run fails with an assertion, it runs three times on the control. When
/// each control run passes and the cited text is found, it runs three times
/// on the placebo: the current code in a snapshot of `HEAD` with the
/// changed files of the worktree.
///
/// # Errors
///
/// Returns `FALLOW_MUTATION_CLAIMS_INVALID` (exit 2) for an invalid
/// document, a missing test file, a ref that is not a commit, or a patch
/// that does not apply, before any test runs. Returns a runner error when
/// the runner does not start on the current code.
pub fn validate_mutation_claims(
    options: &MutationClaimsOptions,
) -> ProgrammaticResult<MutationClaimsOutput> {
    let claims = parse_claims(&options.document)?;
    let mut test_files: Vec<PathBuf> = claims
        .iter()
        .map(|claim| PathBuf::from(&claim.test_file))
        .collect();
    test_files.sort();
    test_files.dedup();
    let run_options = MutationRunOptions {
        analysis: options.analysis.clone(),
        scope: MutationRunScope::Paths(test_files),
        runtime: options.runtime.clone(),
        runner_config: options.runner_config.clone(),
        runner_projects: options.runner_projects.clone(),
        allow_dirty: true,
        ..MutationRunOptions::default()
    };
    let planned = plan_for(&run_options, guard_cache_dir)?;
    let root = planned.resolved.root().to_path_buf();
    let toplevel = resolve_git_toplevel(&root).map_err(|error| {
        claims_error(format!(
            "claim validation needs a git repository: {}",
            error.describe()
        ))
    })?;
    let commits = check_inputs(&root, &toplevel, &claims)?;
    let context = run_context(&planned, options)?;
    let inputs = ClaimInputs {
        root: &root,
        toplevel: &toplevel,
        planned: &planned,
    };
    let snapshots = inputs.snapshots(&claims, &commits)?;
    let start = take_worktree_snapshot(&root, &planned.cache_dir, &[], None)?;
    let mut results = Vec::with_capacity(claims.len());
    for (index, claim) in claims.iter().enumerate() {
        results.push(inputs.validate(&context, &snapshots, index, claim)?);
    }
    let changed_paths = match &start {
        Some(start) => take_worktree_snapshot(&root, &planned.cache_dir, &[], Some(start))?
            .map(|end| start.changed_paths(&end))
            .unwrap_or_default(),
        None => Vec::new(),
    };
    let confirmed = results
        .iter()
        .filter(|result| result.verdict == MutationClaimVerdict::Confirmed)
        .count();
    Ok(MutationClaimsOutput {
        schema_version: MutationClaimsSchemaVersion::V1,
        version: ToolVersion(env!("CARGO_PKG_VERSION").to_owned()),
        runs_per_side: RUNS_PER_SIDE,
        changed_paths,
        summary: MutationClaimsSummary {
            claims: results.len(),
            confirmed,
            not_confirmed: results.len() - confirmed,
        },
        claims: results,
    })
}
