//! The exact snapshot variant of [`TemporaryBaseWorktree`] and the
//! materialization mode switch of detached worktrees.

use std::fs;
use std::path::Path;

use super::{
    BlobMaterializationMode, TemporaryBaseWorktree, base_worktree_path, deregister_base_worktree,
    make_worktree_root_private, materialize_base_dependency_context, materialize_committed_tree,
    populate_worktree_index, register_no_checkout_worktree, remove_registered_worktree,
    resolve_registered_commit, sweep_orphan_audit_worktrees, write_raw_materialization_marker,
};
use crate::{EngineError, EngineResult};

impl TemporaryBaseWorktree {
    /// Create a detached snapshot of `base_ref` like [`Self::create`], with
    /// each file byte for byte as in the commit. A binary file keeps its
    /// content instead of a 0-byte stub, so tests can run in the snapshot.
    ///
    /// # Errors
    ///
    /// The same errors as [`Self::create`].
    pub fn create_exact(
        repo_root: &Path,
        base_ref: &str,
        workspace_patterns: &[String],
    ) -> EngineResult<Self> {
        Self::create_with(
            repo_root,
            base_ref,
            workspace_patterns,
            BlobMaterializationMode::Full,
        )
    }

    pub(super) fn create_with(
        repo_root: &Path,
        base_ref: &str,
        workspace_patterns: &[String],
        mode: BlobMaterializationMode,
    ) -> EngineResult<Self> {
        sweep_orphan_audit_worktrees(repo_root);
        let path = base_worktree_path()?;
        create_detached_worktree_with(repo_root, &path, base_ref, mode)?;
        if let Err(error) = deregister_base_worktree(repo_root, &path) {
            remove_registered_worktree(repo_root, &path);
            let _ = fs::remove_dir_all(&path);
            return Err(EngineError::new(format!(
                "could not deregister the temporary worktree for base ref `{base_ref}`: {error}"
            )));
        }
        let worktree = Self { path };
        materialize_base_dependency_context(repo_root, &worktree.path, workspace_patterns);
        Ok(worktree)
    }
}

pub(super) fn create_detached_worktree_with(
    repo_root: &Path,
    destination: &Path,
    base_ref: &str,
    mode: BlobMaterializationMode,
) -> EngineResult<()> {
    if !destination.is_absolute() {
        return Err(EngineError::new(format!(
            "base worktree destination must be absolute: {}",
            destination.display()
        )));
    }

    register_no_checkout_worktree(repo_root, destination, base_ref)?;
    let result = make_worktree_root_private(destination)
        .and_then(|()| resolve_registered_commit(destination, base_ref))
        .and_then(|commit| {
            populate_worktree_index(destination, &commit)?;
            materialize_committed_tree(repo_root, destination, &commit, mode)
        })
        .and_then(|()| write_raw_materialization_marker(destination));
    if let Err(error) = result {
        remove_registered_worktree(repo_root, destination);
        let _ = fs::remove_dir_all(destination);
        return Err(error);
    }
    Ok(())
}
