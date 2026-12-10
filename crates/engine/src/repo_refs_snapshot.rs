//! The exact snapshot variant of [`TemporaryBaseWorktree`] and the
//! materialization mode switch of detached worktrees.

use std::fs;
use std::path::Path;

use super::overlays::materialize_executable_base_dependency_context;
use super::{
    BlobMaterializationMode, TemporaryBaseWorktree, base_worktree_path, deregister_base_worktree,
    git_toplevel, make_worktree_root_private, materialize_base_dependency_context,
    materialize_committed_tree, planned_base_dependency_overlays, populate_worktree_index,
    register_no_checkout_worktree, remove_registered_worktree, remove_symlink,
    resolve_registered_commit, sweep_orphan_audit_worktrees, symlink_dependency_dir,
    write_raw_materialization_marker,
};
use crate::{EngineError, EngineResult};

impl TemporaryBaseWorktree {
    /// Create a detached snapshot of `base_ref` like [`Self::create`], with
    /// each file byte for byte as in the commit. A binary file keeps its
    /// content instead of a 0-byte stub, so tests can run in the snapshot.
    /// A workspace package that a linked `node_modules` folder holds resolves
    /// to the package inside the snapshot, so a test that imports it by name
    /// runs the code of `base_ref`.
    ///
    /// # Errors
    ///
    /// The same errors as [`Self::create`], and an error when a `node_modules`
    /// folder with a workspace package cannot be relinked.
    pub fn create_exact(
        repo_root: &Path,
        base_ref: &str,
        workspace_patterns: &[String],
    ) -> EngineResult<Self> {
        let snapshot = Self::create_with(
            repo_root,
            base_ref,
            workspace_patterns,
            BlobMaterializationMode::Full,
        )?;
        relink_workspace_packages(repo_root, &snapshot.path, workspace_patterns).map_err(
            |error| {
                EngineError::new(format!(
                    "could not link the workspace packages of the snapshot of `{base_ref}`: {error}"
                ))
            },
        )?;
        Ok(snapshot)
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
        // An exact snapshot runs the tests of mutation testing, so it must
        // not write through a link into the checkout.
        if mode == BlobMaterializationMode::Full {
            materialize_executable_base_dependency_context(
                repo_root,
                &worktree.path,
                workspace_patterns,
            );
        } else {
            materialize_base_dependency_context(repo_root, &worktree.path, workspace_patterns);
        }
        Ok(worktree)
    }
}

impl Drop for TemporaryBaseWorktree {
    fn drop(&mut self) {
        // The snapshot was deregistered in `create`, so cleanup removes only
        // the directory and runs no `git` subprocess.
        fallow_config::forget_snapshot_checkout(&self.path);
        let _ = fs::remove_dir_all(&self.path);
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

/// The path inside `snapshot` of the host entry `entry` when the entry is a
/// workspace package: its real path is inside the host toplevel and outside
/// each `node_modules` folder.
fn workspace_target(top: &Path, snapshot: &Path, entry: &Path) -> Option<std::path::PathBuf> {
    let real = dunce::canonicalize(entry).ok()?;
    let relative = real.strip_prefix(top).ok()?;
    let in_dependencies = relative
        .components()
        .any(|part| part.as_os_str() == "node_modules");
    (!in_dependencies).then(|| snapshot.join(relative))
}

/// Links `name` of the host folder `host` into the snapshot folder `folder`:
/// a workspace package to its copy in the snapshot, a folder to the host
/// folder, and a file as a copy.
fn link_entry(
    top: &Path,
    snapshot: &Path,
    host: &Path,
    folder: &Path,
    name: &std::ffi::OsStr,
) -> std::io::Result<()> {
    let source = host.join(name);
    let destination = folder.join(name);
    if let Some(target) = workspace_target(top, snapshot, &source) {
        return symlink_dependency_dir(&target, &destination);
    }
    if fs::metadata(&source)?.is_dir() {
        symlink_dependency_dir(&source, &destination)
    } else {
        fs::copy(&source, &destination).map(|_| ())
    }
}

/// True when a host `node_modules` entry, or an entry of a scope folder such
/// as `@acme`, is a workspace package.
fn holds_workspace_package(top: &Path, snapshot: &Path, entry: &Path) -> bool {
    if workspace_target(top, snapshot, entry).is_some() {
        return true;
    }
    let is_scope = entry
        .file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with('@'));
    is_scope
        && fs::read_dir(entry).is_ok_and(|children| {
            children
                .flatten()
                .any(|child| workspace_target(top, snapshot, &child.path()).is_some())
        })
}

/// Replaces each linked `node_modules` folder of `snapshot` that holds a
/// workspace package with a real folder. A package manager links a
/// workspace package with a relative link such as `../packages/lib`. Through
/// a linked folder, that link resolves to the host checkout, so a test in
/// the snapshot would import the host code. The new folder links each
/// workspace package to its copy in the snapshot and each other entry to the
/// host entry.
fn relink_workspace_packages(
    repo_root: &Path,
    snapshot: &Path,
    workspace_patterns: &[String],
) -> std::io::Result<()> {
    let Some(top) = git_toplevel(repo_root) else {
        return Ok(());
    };
    for relative in planned_base_dependency_overlays(repo_root, snapshot, workspace_patterns) {
        let link = snapshot.join(&relative);
        if relative
            .file_name()
            .is_none_or(|name| name != "node_modules")
        {
            continue;
        }
        let Ok(metadata) = fs::symlink_metadata(&link) else {
            continue;
        };
        if !metadata.file_type().is_symlink() {
            continue;
        }
        let host = dunce::canonicalize(&link)?;
        let entries: Vec<_> = fs::read_dir(&host)?.flatten().collect();
        if !entries
            .iter()
            .any(|entry| holds_workspace_package(&top, snapshot, &entry.path()))
        {
            continue;
        }
        remove_symlink(&link, &metadata)?;
        fs::create_dir(&link)?;
        for entry in entries {
            let name = entry.file_name();
            let source = entry.path();
            if name.to_string_lossy().starts_with('@')
                && holds_workspace_package(&top, snapshot, &source)
            {
                let scope = link.join(&name);
                fs::create_dir(&scope)?;
                for child in fs::read_dir(&source)?.flatten() {
                    link_entry(&top, snapshot, &source, &scope, &child.file_name())?;
                }
            } else {
                link_entry(&top, snapshot, &host, &link, &name)?;
            }
        }
    }
    Ok(())
}
