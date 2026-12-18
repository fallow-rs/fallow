//! Fast ancestor-based lookup for workspace and package root directories.
//!
//! Replacing `O(W)` linear `Path::starts_with` scans with `FxHashSet` probes
//! over `path.ancestors()` reduces per-file ownership queries from `O(W)`
//! path-component comparisons to `O(path depth)` hash probes while preserving
//! deepest-ancestor semantics.

use std::path::Path;

use fallow_config::{ResolvedConfig, WorkspaceInfo};
use rustc_hash::{FxBuildHasher, FxHashSet};

/// Set of root directories queried by walking a path's ancestors deepest-first.
pub(super) struct WorkspaceRootIndex<'a> {
    roots: FxHashSet<&'a Path>,
}

impl<'a> WorkspaceRootIndex<'a> {
    /// Build an index from an arbitrary sequence of root directories.
    #[must_use]
    pub(super) fn from_roots(roots: impl IntoIterator<Item = &'a Path>) -> Self {
        Self {
            roots: roots.into_iter().collect(),
        }
    }

    /// Build an index from all discovered workspace roots.
    #[must_use]
    pub(super) fn from_workspaces(workspaces: &'a [WorkspaceInfo]) -> Self {
        Self::from_roots(workspaces.iter().map(|ws| ws.root.as_path()))
    }

    /// Build an index from the project root and all discovered workspace roots.
    #[must_use]
    pub(super) fn from_config_and_workspaces(
        config: &'a ResolvedConfig,
        workspaces: &'a [WorkspaceInfo],
    ) -> Self {
        let mut roots = FxHashSet::with_capacity_and_hasher(workspaces.len() + 1, FxBuildHasher);
        roots.insert(config.root.as_path());
        roots.extend(workspaces.iter().map(|ws| ws.root.as_path()));
        Self { roots }
    }

    /// Return the deepest indexed root directory that contains `path`, if any.
    #[must_use]
    pub(super) fn deepest_ancestor(&self, path: &Path) -> Option<&'a Path> {
        if self.roots.is_empty() {
            return None;
        }
        path.ancestors()
            .find_map(|ancestor| self.roots.get(ancestor).copied())
    }

    /// Iterate over every indexed root directory that contains `path`, ordered
    /// from deepest ancestor to shallowest.
    pub(super) fn ancestors_deepest_first<'s, 'p>(
        &'s self,
        path: &'p Path,
    ) -> impl Iterator<Item = &'a Path> + use<'a, 's, 'p> {
        path.ancestors()
            .filter_map(|ancestor| self.roots.get(ancestor).copied())
    }

    /// Return `true` when any indexed root directory contains `path`.
    #[must_use]
    pub(super) fn contains_ancestor(&self, path: &Path) -> bool {
        self.deepest_ancestor(path).is_some()
    }
}

/// Derive source-walked workspaces using the module paths already discovered
/// in `graph`, avoiding redundant directory walks for non-empty workspaces.
#[must_use]
pub(super) fn source_walked_workspaces_for_graph(
    root: &Path,
    workspaces: &[WorkspaceInfo],
    graph: &crate::graph::ModuleGraph,
) -> Vec<WorkspaceInfo> {
    fallow_config::source_walked_workspaces_with_paths(
        root,
        workspaces,
        graph.modules().iter().map(|module| module.path.as_path()),
    )
}
