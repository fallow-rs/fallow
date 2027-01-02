//! [`validate_mutation_claims`]: the verdict of each defect claim of a claim
//! document (`fallow mutation claims`).
//!
//! Each run is a dry run of the test file of a claim in a new companion,
//! with no mutant. The control and the placebo run in detached snapshots
//! (the snapshots of `fallow audit`), so the project files never change.
//! The snapshots are adapter-level git work for facts the engine does not
//! model, as `docs/architecture-invariants.md` allows.

use std::fs;
use std::path::{Path, PathBuf};

use fallow_engine::changed_files::resolve_git_toplevel;
use fallow_engine::repo_refs::{TemporaryBaseWorktree, base_analysis_root};
use fallow_output::{
    MutationClaimControlKind, MutationClaimResult, MutationClaimRunOutcome, MutationClaimSide,
    MutationClaimVerdict, MutationClaimsOutput, MutationClaimsSchemaVersion, MutationClaimsSummary,
};
use fallow_types::envelope::ToolVersion;
use rustc_hash::FxHashMap;

use super::mutation::{Planned, ProgrammaticResult, plan_for};
use super::mutation_test_sides::{
    DryRun, RunContext, Side, copy_into, create_snapshot, current_snapshot, git_output,
    run_context, stderr_line, worktree_changed_paths,
};
use super::mutation_worktree::{guard_cache_dir, take_worktree_snapshot};
use crate::mutation::claims::{
    Claim, ClaimControl, RUNS_PER_SIDE, authority_matches, claims_error, control_verdict,
    current_verdict, final_verdict, parse_claims, run_outcome, side,
};
use crate::mutation::{MutationClaimsOptions, MutationRunOptions, MutationRunScope};

const SNAPSHOT_FAILED: &str = "FALLOW_MUTATION_CLAIMS_SNAPSHOT_FAILED";

/// One dry run of the test file of `claim` at `root`.
fn run_once(
    context: &RunContext<'_>,
    root: &Path,
    claim: &Claim,
    side_kind: Side,
) -> ProgrammaticResult<MutationClaimRunOutcome> {
    Ok(
        match context.dry_run(root, &claim.test_file, side_kind, "claim")? {
            DryRun::Ran(result) => run_outcome(&result, &claim.test_id),
            DryRun::Timeout => MutationClaimRunOutcome::Timeout,
            DryRun::Error => MutationClaimRunOutcome::Error,
        },
    )
}

fn run_side(
    context: &RunContext<'_>,
    root: &Path,
    claim: &Claim,
    side_kind: Side,
) -> ProgrammaticResult<MutationClaimSide> {
    let mut runs = Vec::with_capacity(RUNS_PER_SIDE);
    for _ in 0..RUNS_PER_SIDE {
        runs.push(run_once(context, root, claim, side_kind)?);
    }
    Ok(side(runs))
}

fn git(cwd: &Path, args: &[&str]) -> ProgrammaticResult<std::process::Output> {
    git_output(cwd, args).map_err(claims_error)
}

/// The commit of `git_ref`.
fn resolve_ref(toplevel: &Path, claim: &Claim, git_ref: &str) -> ProgrammaticResult<String> {
    let spec = format!("{git_ref}^{{commit}}");
    let output = git(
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
    let init = git(snapshot, &["init", "--bare", "-q", &bare_path])?;
    if !init.status.success() {
        return Err(claims_error(format!(
            "git init failed: {}",
            stderr_line(&init)
        )));
    }
    let git_dir = format!("--git-dir={bare_path}");
    let work_tree = format!("--work-tree={}", snapshot.to_string_lossy());
    let patch = patch.to_string_lossy();
    let output = git(snapshot, &[&git_dir, &work_tree, "apply", "--", &patch])?;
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
                        git(toplevel, &["apply", "--check", "--", &shown])?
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
        current_snapshot(
            self.root,
            self.toplevel,
            self.planned,
            changed,
            SNAPSHOT_FAILED,
            claims_error,
        )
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
                let snapshot = create_snapshot(self.root, commit, self.planned, SNAPSHOT_FAILED)?;
                copy_into(self.toplevel, snapshot.path(), &test_file).map_err(claims_error)?;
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
        let changed = worktree_changed_paths(self.toplevel).map_err(claims_error)?;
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
        let authority_found = fallow_io::read_guard::read_to_string_inside(
            self.root,
            Path::new(&claim.authority_file),
            fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
        )
        .is_ok_and(|content| {
            authority_matches(&content, claim.authority_line, &claim.authority_text)
        });
        let current = run_side(context, self.root, claim, Side::Current)?;
        let mut control = None;
        let mut placebo = None;
        let verdict = if let Some(verdict) = current_verdict(&current) {
            verdict
        } else {
            let snapshot = &snapshots.pool[snapshots.controls[index]];
            let control_runs =
                run_side(context, &self.snapshot_root(snapshot), claim, Side::Other)?;
            let verdict = control_verdict(&control_runs);
            control = Some(control_runs);
            match verdict {
                Some(verdict) => verdict,
                None if !authority_found => MutationClaimVerdict::StaleAuthority,
                None => {
                    let root = self.snapshot_root(&snapshots.placebo);
                    let placebo_runs = run_side(context, &root, claim, Side::Other)?;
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
    let context = run_context(&planned, options.runtime.as_deref(), options.runner_timeout)?;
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
            .map_or_default(|end| start.changed_paths(&end)),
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
