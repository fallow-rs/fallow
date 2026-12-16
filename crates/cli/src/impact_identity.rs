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
