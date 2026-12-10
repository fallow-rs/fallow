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

    let snapshot =
        dunce::canonicalize(worktree_path).unwrap_or_else(|_| worktree_path.to_path_buf());
    let mut links = Vec::new();
    for (slot, source) in active_slots {
        let was_previous = previous_set.contains(slot.relative.as_path());
        if apply_overlay_slot(
            worktree_path,
            slot.kind,
            &slot.relative,
            &source,
            was_previous,
        ) {
            links.push(fallow_config::SnapshotLink {
                snapshot: snapshot.join(&slot.relative),
                checkout: source,
            });
            surviving.push(slot.relative);
        }
    }
    register_snapshot_checkout(repo_root, &snapshot, links);

    surviving.sort();
    surviving.dedup();
    surviving
}

/// Record the checkout relation of the base view at `snapshot` (see
/// [`fallow_config::register_snapshot_checkout`]). The type-aware checker of
/// the base pass then reads the overlay targets in the checkout, at their
/// paths in the base view.
///
/// A link whose resolved target is outside the read scope base of the
/// checkout (see [`fallow_config::project_scope_base`]), such as a
/// `node_modules` link to a shared store, is left out. So the base pass reads
/// no directory that the head pass may not read.
fn register_snapshot_checkout(
    repo_root: &Path,
    snapshot: &Path,
    mut links: Vec<fallow_config::SnapshotLink>,
) {
    let root = dunce::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
    let scope = fallow_config::project_scope_base(&root);
    links.retain(|link| link.checkout.starts_with(&scope));
    // The tree pair covers only the read scope base of the checkout. The
    // companion reads an ignored checkout file below the tree pair, so the
    // base pass reads no file that the head pass may not read.
    let tree = fallow_types::audit_snapshot::snapshot_root(snapshot).and_then(|top| {
        let checkout_top = fallow_config::project_checkout_top(&root)?;
        let inside = scope.strip_prefix(checkout_top).ok()?;
        Some(fallow_config::SnapshotLink {
            snapshot: top.join(inside),
            checkout: scope.clone(),
        })
    });
    fallow_config::register_snapshot_checkout(
        snapshot,
        fallow_config::SnapshotCheckout { links, tree },
    );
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

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::super::TemporaryBaseWorktree;

    fn git(root: &Path, args: &[&str]) {
        let output = crate::git_fixture::fixture_git_command_with_identity(
            root,
            crate::git_fixture::FixtureIdentity::RepositoryConfig,
        )
        .args(args)
        .output()
        .expect("git command starts");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn committed_repo(parent: &Path) -> std::path::PathBuf {
        let repo = parent.join("repo");
        fs::create_dir_all(&repo).expect("create repo");
        fs::write(repo.join(".gitignore"), "node_modules\n").expect("write gitignore");
        fs::write(repo.join("index.ts"), "export const a = 1;\n").expect("write source");
        git(&repo, &["init", "-b", "main"]);
        git(&repo, &["config", "user.name", "Test User"]);
        git(&repo, &["config", "user.email", "test@example.com"]);
        git(&repo, &["config", "commit.gpgsign", "false"]);
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "initial"]);
        repo
    }

    /// A `node_modules` link of the checkout to a directory outside the
    /// checkout gives the base pass no read access there, because the head
    /// pass has none either.
    #[cfg(unix)]
    #[test]
    fn a_dependency_directory_outside_the_checkout_is_not_recorded() {
        let temp = tempfile::tempdir().expect("temp dir");
        let repo = committed_repo(temp.path());
        let store = temp.path().join("store");
        fs::create_dir_all(store.join("dep")).expect("create store");
        std::os::unix::fs::symlink(&store, repo.join("node_modules")).expect("link store");

        let worktree =
            TemporaryBaseWorktree::create(&repo, "HEAD", &[]).expect("temporary worktree");

        let relation = fallow_config::snapshot_checkout(worktree.path())
            .expect("the snapshot records its checkout relation");
        assert_eq!(
            relation.links,
            Vec::new(),
            "the store is outside the checkout"
        );
        assert!(relation.tree.is_some());
    }

    /// The programmatic base snapshot records its checkout relation while it
    /// exists, so the type-aware companion of its base pass reads the linked
    /// `node_modules` of the checkout.
    #[test]
    fn a_temporary_base_worktree_records_its_checkout_until_drop() {
        let temp = tempfile::tempdir().expect("temp dir");
        let repo = committed_repo(temp.path());
        fs::create_dir_all(repo.join("node_modules/dep")).expect("create dependency");
        let checkout = dunce::canonicalize(&repo).expect("resolve repo");

        let worktree =
            TemporaryBaseWorktree::create(&repo, "HEAD", &[]).expect("temporary worktree");
        let snapshot = dunce::canonicalize(worktree.path()).expect("resolve snapshot");

        let relation = fallow_config::snapshot_checkout(worktree.path())
            .expect("the snapshot records its checkout relation");
        assert_eq!(
            relation.links,
            vec![fallow_config::SnapshotLink {
                snapshot: snapshot.join("node_modules"),
                checkout: checkout.join("node_modules"),
            }]
        );
        assert_eq!(
            relation.tree,
            Some(fallow_config::SnapshotLink { snapshot, checkout })
        );

        let path = worktree.path().to_path_buf();
        drop(worktree);
        fs::create_dir_all(&path).expect("recreate the snapshot path");
        assert_eq!(
            fallow_config::snapshot_checkout(&path),
            None,
            "the relation ends with the snapshot"
        );
        fs::remove_dir_all(&path).expect("remove the snapshot path");
    }
}
