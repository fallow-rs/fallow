//! Project identity for the impact report.

use super::*;

/// The git common dir and toplevel for `root`, from the result of the combined
/// probe.
///
/// One git call answers both in a work tree. Outside a repository, or without
/// git, each single probe fails in the same way, so both paths fall back to
/// the root and no more git processes start. After another git error, for
/// example in a bare repository, each single probe decides on its own.
pub(super) fn identity_paths_from(
    root: &Path,
    combined: Result<(PathBuf, PathBuf), ChangedFilesError>,
    common_dir: impl FnOnce() -> Option<PathBuf>,
    toplevel: impl FnOnce() -> Option<PathBuf>,
) -> (PathBuf, PathBuf) {
    match combined {
        Ok(paths) => paths,
        Err(ChangedFilesError::NotARepository | ChangedFilesError::GitMissing(_)) => {
            let fallback = resolve_or_root(None, root);
            (fallback.clone(), fallback)
        }
        Err(_) => (
            resolve_or_root(common_dir(), root),
            resolve_or_root(toplevel(), root),
        ),
    }
}

/// Resolve (and memoize) the `(project_key, worktree_key, display_name)` for
/// `root`. `project_key` collapses all worktrees of a repo onto one identity via
/// the git common dir (falling back to the canonicalized root for non-git);
/// `worktree_key` is the per-tree toplevel (namespaces the attribution frontier
/// so concurrent worktrees do not prune each other's baseline); `display_name`
/// is the repo's basename for legible cross-repo rows. All three derive from a
/// single common-dir + toplevel resolution so the git subprocesses run at most
/// once per root per run (`fallow audit` is the perf-priority path).
pub(super) fn project_identity(root: &Path) -> ProjectIdentity {
    let cache = IDENTITY_CACHE.get_or_init(|| std::sync::Mutex::new(FxHashMap::default()));
    if let Ok(map) = cache.lock()
        && let Some(found) = map.get(root)
    {
        return found.clone();
    }
    let (common, toplevel) = identity_paths_from(
        root,
        fallow_engine::changed_files::resolve_git_common_dir_and_toplevel(root),
        || fallow_engine::changed_files::resolve_git_common_dir(root).ok(),
        || fallow_engine::changed_files::resolve_git_toplevel(root).ok(),
    );
    let identity = (
        hash_path_identity(&common),
        hash_path_identity(&toplevel),
        repo_basename(&common),
    );
    if let Ok(mut map) = cache.lock() {
        map.insert(root.to_path_buf(), identity.clone());
    }
    identity
}

/// The largest `.git` pointer file or `HEAD` file that the branch probe reads.
const MAX_GIT_POINTER_BYTES: u64 = 64 * 1024;

/// The branch that the checkout of `root` is on: the branch name, or
/// `detached:<commit>`. `None` outside a repository.
///
/// The value changes during the process, so it has no memo. The common case
/// reads `HEAD` from the git directory and starts no git process.
pub(super) fn current_branch_token(root: &Path) -> Option<String> {
    let root = dunce::canonicalize(root).ok()?;
    let dot_git = root
        .ancestors()
        .map(|dir| dir.join(".git"))
        .find(|path| path.symlink_metadata().is_ok())?;
    head_file(&dot_git)
        .and_then(|head| {
            fallow_io::read_guard::read_to_string_bounded(&head, MAX_GIT_POINTER_BYTES).ok()
        })
        .and_then(|head| branch_token_from_head(&head))
        .or_else(|| fallow_engine::repo_refs::current_branch_token_from_git(&root))
}

/// The `HEAD` file behind `.git`, which is a folder, or a file that names the
/// git directory of a linked worktree or a submodule.
fn head_file(dot_git: &Path) -> Option<PathBuf> {
    if dot_git.is_dir() {
        return Some(dot_git.join("HEAD"));
    }
    let pointer =
        fallow_io::read_guard::read_to_string_bounded(dot_git, MAX_GIT_POINTER_BYTES).ok()?;
    let git_dir = pointer.lines().next()?.strip_prefix("gitdir:")?.trim();
    if git_dir.is_empty() {
        return None;
    }
    Some(dot_git.parent()?.join(git_dir).join("HEAD"))
}

/// The branch token in the content of a `HEAD` file. `None` for the
/// `refs/heads/.invalid` placeholder of a reftable repository and for each
/// other form that only git can resolve.
pub(super) fn branch_token_from_head(head: &str) -> Option<String> {
    let line = head.lines().next()?.trim();
    if let Some(reference) = line.strip_prefix("ref:") {
        return reference
            .trim()
            .strip_prefix("refs/heads/")
            .filter(|branch| !branch.is_empty() && *branch != ".invalid")
            .map(ToOwned::to_owned);
    }
    let is_commit = matches!(line.len(), 40 | 64) && line.bytes().all(|b| b.is_ascii_hexdigit());
    is_commit.then(|| format!("detached:{line}"))
}

/// Populate the project-identity memo from an already-executed
/// `resolve_git_common_dir_and_toplevel` result so background report probes
/// share one git subprocess. Inserts under both `root` and `alias` when they
/// differ (for example canonical vs relative spelling).
pub fn warm_project_identity_from_git(
    root: &Path,
    alias: &Path,
    combined: Result<(PathBuf, PathBuf), ChangedFilesError>,
) {
    let cache = IDENTITY_CACHE.get_or_init(|| std::sync::Mutex::new(FxHashMap::default()));
    if cache
        .lock()
        .is_ok_and(|map| map.contains_key(root) && (alias == root || map.contains_key(alias)))
    {
        return;
    }
    let (common, toplevel) = identity_paths_from(
        root,
        combined,
        || fallow_engine::changed_files::resolve_git_common_dir(root).ok(),
        || fallow_engine::changed_files::resolve_git_toplevel(root).ok(),
    );
    let identity = (
        hash_path_identity(&common),
        hash_path_identity(&toplevel),
        repo_basename(&common),
    );
    if let Ok(mut map) = cache.lock() {
        if alias != root {
            map.insert(alias.to_path_buf(), identity.clone());
        }
        map.insert(root.to_path_buf(), identity);
    }
}

/// Refuse a history whose analysis identity differs from the current run.
pub(super) fn validate_store_identity(
    store: &ImpactStore,
    current: &fallow_types::semantic::SemanticAnalysisIdentity,
) -> Result<(), String> {
    let has_history = !store.records.is_empty()
        || !store.project_records.is_empty()
        || !store.frontier.is_empty()
        || !store.clone_frontier.is_empty();
    if !has_history {
        return Ok(());
    }
    let incompatible = store.analysis_identity.incompatible_fields(current);
    if incompatible.is_empty() {
        return Ok(());
    }
    Err(format!(
        "impact history has an incompatible analysis identity ({}); run `fallow project impact reset` before switching semantic analysis modes or capability sets.{}",
        incompatible.join(", "),
        fallow_types::semantic::incompatible_identity_advice(&incompatible),
    ))
}
