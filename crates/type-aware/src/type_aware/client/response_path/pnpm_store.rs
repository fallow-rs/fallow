//! Recognize the pnpm global virtual store that a project links to.
//!
//! With `enableGlobalVirtualStore`, pnpm keeps each package in
//! `<store>/links/[<scope>/]<name>/<version>/<hash>/node_modules/<name>` and
//! links it into the `node_modules` of the project. The companion reads the
//! declaration files of such a store only when a dependency link of the
//! project leads into it (see `read-scope.mjs` of the companion). This module
//! applies the same rule to the paths that the companion returns.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

const NODE_MODULES: &str = "node_modules";

/// The shortest hash in a store path that counts.
const MIN_HASH_LENGTH: usize = 16;

/// The `links` directory of the pnpm store that holds the resolved path
/// `real`, or `None` for a path that is not in a package of a pnpm store.
pub(super) fn links_dir(real: &Path) -> Option<PathBuf> {
    let links = real
        .ancestors()
        .skip(1)
        .filter(|dir| dir.file_name() == Some(OsStr::new(NODE_MODULES)))
        .find_map(links_dir_of_modules)?;
    is_store_root(links.parent()?).then(|| links.to_path_buf())
}

/// The `links` directory above the `node_modules` directory of a store entry.
fn links_dir_of_modules(modules: &Path) -> Option<&Path> {
    let hash = modules.parent()?;
    let is_hash = hash.file_name()?.to_str().is_some_and(|name| {
        name.len() >= MIN_HASH_LENGTH && name.bytes().all(|byte| byte.is_ascii_hexdigit())
    });
    if !is_hash {
        return None;
    }
    let holder = hash.parent()?.parent()?.parent()?;
    let name = holder.file_name()?.to_str()?;
    let links = if name.starts_with('@') {
        holder.parent()?
    } else {
        holder
    };
    (links.file_name()? == "links").then_some(links)
}

/// True for the layout of a pnpm store: a `files` directory beside `index.db`
/// (pnpm 11 and later) or beside an `index` directory (pnpm 10).
fn is_store_root(dir: &Path) -> bool {
    let metadata = |name: &str| dir.join(name).symlink_metadata().ok();
    metadata("files").is_some_and(|files| files.is_dir())
        && (metadata("index.db").is_some_and(|index| index.is_file())
            || metadata("index").is_some_and(|index| index.is_dir()))
}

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
