//! Sidecar tracking for host dependency and generated-context overlays on a
//! shared reusable audit base worktree.
//!
//! When two linked worktrees share one materialized base snapshot, each run
//! replaces the host overlays (`node_modules`, `.nuxt`, `.astro`, `.svelte-kit`
//! copies) with its own checkout's context. Recording the relative overlay
//! paths in a trusted sibling `.overlays` sidecar lets the next run clean up
//! overlays that its own checkout does not supply.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::{
    read_trusted_sidecar, remove_file_if_exists, sidecar_metadata_is_trusted, sidecar_path,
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

/// Share the dependency and generated context of the checkout `repo_root`
/// with the base snapshot at `worktree_path`.
///
/// The snapshot then links its `node_modules` directories to the checkout.
/// The type-aware companion follows these links with the read scope of the
/// checkout (see [`fallow_config::register_snapshot_checkout`]).
pub fn materialize_base_dependency_context(
    repo_root: &Path,
    worktree_path: &Path,
    workspace_patterns: &[String],
) {
    fallow_engine::repo_refs::materialize_base_dependency_context(
        repo_root,
        worktree_path,
        workspace_patterns,
    );
    fallow_config::register_snapshot_checkout(worktree_path, repo_root);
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
) {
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
        if write_reusable_overlays(worktree_path, &union).is_err() {
            // Do not create untracked overlays if the pre-mutation sidecar
            // could not be persisted safely.
            return;
        }
    }

    let surviving = fallow_engine::repo_refs::sync_base_dependency_context(
        repo_root,
        worktree_path,
        workspace_patterns,
        &previous,
    );
    let _ = write_reusable_overlays(worktree_path, &surviving);
    fallow_config::register_snapshot_checkout(worktree_path, repo_root);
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
    static SEQ: AtomicU64 = AtomicU64::new(0);

    let sidecar = reusable_worktree_overlays_path(reusable_path);
    match std::fs::symlink_metadata(&sidecar) {
        Ok(metadata) if sidecar_metadata_is_trusted(&metadata) => {}
        Ok(_) => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "refusing to replace an untrusted audit cache .overlays sidecar",
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }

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

    let sequence = SEQ.fetch_add(1, Ordering::Relaxed);
    let temp_path = sidecar_path(
        reusable_path,
        &format!(
            "{REUSABLE_OVERLAYS_SUFFIX}.tmp-{}-{sequence}",
            std::process::id()
        ),
    );
    let result = (|| {
        let mut options = std::fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&temp_path)?;
        file.write_all(body.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&temp_path, &sidecar)
    })();
    if let Err(err) = &result {
        let _ = std::fs::remove_file(&temp_path);
        tracing::debug!(
            path = %sidecar.display(),
            error = %err,
            "failed to write reusable audit worktree .overlays sidecar",
        );
    }
    result
}
