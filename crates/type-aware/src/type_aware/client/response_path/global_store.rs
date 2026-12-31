//! Find the pnpm global virtual store that a project links to.
//!
//! The companion reads the declaration files of such a store only when a
//! dependency link of the project leads into it (see `read-scope.mjs` of the
//! companion). This module applies the same rule to the paths that the
//! companion returns. [`fallow_config::global_store_links_dir`] recognizes the
//! store.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

const NODE_MODULES: &str = "node_modules";

/// True when a dependency link of the project leads into the store directory
/// `links`. The search reads the `node_modules` of `root`, of each directory
/// above it up to `base`, and of each workspace package.
pub(super) fn project_links_to(links: &Path, root: &Path, base: &Path) -> bool {
    root.ancestors()
        .take_while(|dir| dir.starts_with(base))
        .any(|dir| modules_link_to(dir, links))
        || workspace_dirs(root, base)
            .iter()
            .any(|dir| modules_link_to(dir, links))
}

/// The resolved directories of the workspace packages below `base`.
fn workspace_dirs(root: &Path, base: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::iter::once(root)
        .chain((base != root).then_some(base))
        .flat_map(fallow_config::discover_workspaces_serial)
        .filter_map(|workspace| dunce::canonicalize(workspace.root).ok())
        .filter(|dir| dir.starts_with(base))
        .collect();
    dirs.sort_unstable();
    dirs.dedup();
    dirs
}

fn modules_link_to(holder: &Path, links: &Path) -> bool {
    let is_link_into_store = |path: &Path| {
        path.symlink_metadata()
            .is_ok_and(|metadata| metadata.is_symlink())
            && dunce::canonicalize(path).is_ok_and(|target| target.starts_with(links))
    };
    entries(&holder.join(NODE_MODULES)).any(|entry| {
        let is_scope = entry
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|name| name.starts_with('@'));
        if is_scope {
            entries(&entry).any(|package| is_link_into_store(&package))
        } else {
            is_link_into_store(&entry)
        }
    })
}

fn entries(dir: &Path) -> impl Iterator<Item = PathBuf> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
}
