//! Sidecar tracking for host dependency and generated-context overlays on a
//! shared reusable audit base worktree.
//!
//! When two linked worktrees share one materialized base snapshot, each run
//! replaces the host overlays (`node_modules`, `.nuxt`, `.astro`, `.svelte-kit`
//! copies) with its own checkout's context. Recording the relative overlay
//! paths in a trusted sibling `.overlays` sidecar lets the next run clean up
//! overlays that its own checkout does not supply.

use std::path::{Path, PathBuf};

use super::{
    ensure_sidecar_is_trusted_or_absent, read_trusted_sidecar, remove_file_if_exists, sidecar_path,
    write_trusted_sidecar_atomic,
};

/// Sidecar filename suffix recording applied host overlay relative paths.
pub(super) const REUSABLE_OVERLAYS_SUFFIX: &str = ".overlays";

/// Maximum trusted `.overlays` sidecar size (256 KiB).
const MAX_OVERLAYS_SIDECAR_BYTES: u64 = 256 * 1024;

/// Sidecar path recording the relative paths of host overlays currently
/// materialized inside `reusable_path`.
pub fn reusable_worktree_overlays_path(reusable_path: &Path) -> PathBuf {
    sidecar_path(reusable_path, REUSABLE_OVERLAYS_SUFFIX)
}

/// Synchronize host overlays on a shared reusable base worktree while
/// maintaining the trusted `.overlays` sidecar.
///
/// Atomically persists the union of previous and planned overlays BEFORE
/// mutating the tree, so an interrupted run still leaves a cleanup record for
/// the next run, then atomically updates the sidecar to the exact set of
/// overlays remaining on disk.
pub(super) fn sync_reusable_worktree_overlays(
    repo_root: &Path,
    worktree_path: &Path,
    workspace_patterns: &[String],
) -> std::io::Result<()> {
    let overlays_path = reusable_worktree_overlays_path(worktree_path);
    if let Err(err) = ensure_sidecar_is_trusted_or_absent(&overlays_path, REUSABLE_OVERLAYS_SUFFIX)
    {
        fallow_config::forget_snapshot_checkout(worktree_path);
        return Err(err);
    }

    let previous = read_reusable_overlays(worktree_path);
    let planned = fallow_engine::repo_refs::planned_base_dependency_overlays(
        repo_root,
        worktree_path,
        workspace_patterns,
    );

    if !previous.is_empty() || !planned.is_empty() {
        let mut union = previous.clone();
        union.extend(planned);
        union.sort();
        union.dedup();
        if let Err(err) = write_reusable_overlays(worktree_path, &union) {
            // Do not create untracked overlays if the pre-mutation sidecar
            // could not be persisted safely. The overlays of an earlier run
            // may belong to another checkout, so no relation stays recorded.
            fallow_config::forget_snapshot_checkout(worktree_path);
            return Err(err);
        }
    }

    let surviving = fallow_engine::repo_refs::sync_base_dependency_context(
        repo_root,
        worktree_path,
        workspace_patterns,
        &previous,
    );
    if let Err(err) = write_reusable_overlays(worktree_path, &surviving) {
        fallow_config::forget_snapshot_checkout(worktree_path);
        return Err(err);
    }
    Ok(())
}

pub(super) fn read_reusable_overlays(reusable_path: &Path) -> Vec<PathBuf> {
    let Some(contents) = read_trusted_sidecar(
        &reusable_worktree_overlays_path(reusable_path),
        MAX_OVERLAYS_SIDECAR_BYTES,
    ) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = contents
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(PathBuf::from)
        .collect();
    paths.sort();
    paths.dedup();
    paths
}

pub(super) fn write_reusable_overlays(
    reusable_path: &Path,
    overlays: &[PathBuf],
) -> std::io::Result<()> {
    let sidecar = reusable_worktree_overlays_path(reusable_path);
    ensure_sidecar_is_trusted_or_absent(&sidecar, REUSABLE_OVERLAYS_SUFFIX)?;

    let mut body = String::new();
    for path in overlays {
        let Some(text) = path.to_str() else {
            continue;
        };
        if text.is_empty() || text.contains(['\n', '\r', '\0']) {
            continue;
        }
        body.push_str(&text.replace('\\', "/"));
        body.push('\n');
    }
    if body.is_empty() {
        return remove_file_if_exists(&sidecar);
    }

    let result =
        write_trusted_sidecar_atomic(reusable_path, REUSABLE_OVERLAYS_SUFFIX, body.as_bytes());
    if let Err(err) = &result {
        tracing::debug!(
            path = %sidecar.display(),
            error = %err,
            "failed to write reusable audit worktree .overlays sidecar",
        );
    }
    result
}
