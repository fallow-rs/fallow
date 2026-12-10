//! The dependency and generated-context overlays of a base view: links and
//! copies of the host checkout context inside the base worktree.

use std::path::{Path, PathBuf};

use super::{
    AuditMaterializedContextSlot, audit_materialized_context_slots, canonical_context_directory,
    validate_materialized_path,
};
use crate::base_worktree_context::{
    apply_overlay_slot, base_has_slot_parent, remove_overlay_entry,
};

/// Share dependency and generated context from the host checkout with a base view.
///
/// `workspace_patterns` are the `workspaces.patterns` of the resolved config.
pub fn materialize_base_dependency_context(
    repo_root: &Path,
    worktree_path: &Path,
    workspace_patterns: &[String],
) {
    let _ = sync_base_dependency_context(repo_root, worktree_path, workspace_patterns, &[]);
}

/// Relative overlay paths that `repo_root` would materialize into `worktree_path`.
/// Callers persist these before applying overlays so a crash mid-sync still leaves
/// a cleanup record for the next run.
#[must_use]
pub fn planned_base_dependency_overlays(
    repo_root: &Path,
    worktree_path: &Path,
    workspace_patterns: &[String],
) -> Vec<PathBuf> {
    active_materialized_context_slots(repo_root, worktree_path, workspace_patterns)
        .into_iter()
        .map(|(slot, _)| slot.relative)
        .collect()
}

/// Synchronize host dependency and generated-context overlays on `worktree_path`.
///
/// Removes stale entries from `previous_overlays` that the current host does not
/// supply before applying the current host's slots. Returns all relative overlay
/// paths remaining on disk (applied slots plus any stale overlay whose removal
/// failed, so the next run retries cleanup).
#[must_use]
pub fn sync_base_dependency_context(
    repo_root: &Path,
    worktree_path: &Path,
    workspace_patterns: &[String],
    previous_overlays: &[PathBuf],
) -> Vec<PathBuf> {
    let active_slots =
        active_materialized_context_slots(repo_root, worktree_path, workspace_patterns);
    let active_relatives: rustc_hash::FxHashSet<&Path> = active_slots
        .iter()
        .map(|(slot, _)| slot.relative.as_path())
        .collect();
    let previous_set: rustc_hash::FxHashSet<&Path> =
        previous_overlays.iter().map(PathBuf::as_path).collect();
    let mut surviving = Vec::new();

    for previous in previous_overlays {
        if active_relatives.contains(previous.as_path()) {
            continue;
        }
        if remove_overlay_entry(worktree_path, previous).is_err() {
            surviving.push(previous.clone());
        }
    }

    for (slot, source) in active_slots {
        let was_previous = previous_set.contains(slot.relative.as_path());
        if apply_overlay_slot(
            worktree_path,
            slot.kind,
            &slot.relative,
            &source,
            was_previous,
        ) {
            surviving.push(slot.relative);
        }
    }

    surviving.sort();
    surviving.dedup();
    surviving
}

fn active_materialized_context_slots(
    repo_root: &Path,
    worktree_path: &Path,
    workspace_patterns: &[String],
) -> Vec<(AuditMaterializedContextSlot, PathBuf)> {
    audit_materialized_context_slots(repo_root, workspace_patterns)
        .into_iter()
        .filter_map(|slot| {
            let source = canonical_context_directory(&slot.source).ok()?;
            if !base_has_slot_parent(worktree_path, slot.kind, &slot.relative)
                || validate_materialized_path(&slot.relative).is_err()
            {
                return None;
            }
            Some((slot, source))
        })
        .collect()
}
