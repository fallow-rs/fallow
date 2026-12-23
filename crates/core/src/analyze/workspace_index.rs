//! Fast ancestor-based lookup for workspace and package root directories.
//!
//! An [`AncestorIndex`] answers a per-file ownership query with at most one hash
//! probe per ancestor. A `Path::starts_with` scan compares each of the `W`
//! roots.

use std::path::Path;

use fallow_config::{ResolvedConfig, WorkspaceInfo};
use fallow_types::AncestorIndex;
use rustc_hash::FxHashSet;

/// Set of root directories for ancestor queries, deepest directory first.
pub(super) struct WorkspaceRootIndex<'a> {
    roots: AncestorIndex<&'a Path>,
}

impl<'a> WorkspaceRootIndex<'a> {
    /// Build an index from an arbitrary sequence of root directories.
    #[must_use]
    pub(super) fn from_roots(roots: impl IntoIterator<Item = &'a Path>) -> Self {
        // Two spellings of one directory are equal keys. The set keeps the
        // first spelling, and the index would keep the last one.
        let roots: FxHashSet<&'a Path> = roots.into_iter().collect();
        Self {
            roots: roots.into_iter().map(|root| (root, root)).collect(),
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
        Self::from_roots(
            std::iter::once(config.root.as_path())
                .chain(workspaces.iter().map(|ws| ws.root.as_path())),
        )
    }

    /// Return the deepest indexed root directory that contains `path`, if any.
    #[must_use]
    pub(super) fn deepest_ancestor(&self, path: &Path) -> Option<&'a Path> {
        self.roots.nearest(path).copied()
    }

    /// Iterate over every indexed root directory that contains `path`, ordered
    /// from deepest ancestor to shallowest.
    pub(super) fn ancestors_deepest_first<'s, 'p>(
        &'s self,
        path: &'p Path,
    ) -> impl Iterator<Item = &'a Path> + use<'a, 's, 'p> {
        self.roots.containing(path).copied()
    }

    /// Return `true` when any indexed root directory contains `path`.
    #[must_use]
    pub(super) fn contains_ancestor(&self, path: &Path) -> bool {
        self.deepest_ancestor(path).is_some()
    }
}

/// Derive source-walked workspaces using the module paths already discovered
/// in `graph`, avoiding redundant directory walks for non-empty workspaces.
///
/// Workspaces wholly excluded by hidden-directory traversal are also omitted
/// unless a discovered module lives inside them or an explicit `!` exception
/// in `ignorePatterns` admits both the hidden ancestor and the workspace
/// manifest.
#[must_use]
pub(super) fn source_walked_workspaces_for_graph(
    config: &ResolvedConfig,
    workspaces: &[WorkspaceInfo],
    graph: &crate::graph::ModuleGraph,
) -> Vec<WorkspaceInfo> {
    let mut walked = fallow_config::source_walked_workspaces_with_paths(
        &config.root,
        workspaces,
        graph.modules().iter().map(|module| module.path.as_path()),
    );
    if walked.is_empty() {
        return walked;
    }
    let workspace_index = WorkspaceRootIndex::from_workspaces(workspaces);
    let workspaces_with_modules: FxHashSet<&Path> = graph
        .modules()
        .iter()
        .filter_map(|module| workspace_index.deepest_ancestor(&module.path))
        .collect();
    walked.retain(|ws| !is_excluded_by_hidden_dir_traversal(ws, config, &workspaces_with_modules));
    walked
}

/// True when source discovery skipped every hidden directory on the path to
/// `ws.root` and no explicit `!` exception in `ignorePatterns` opted `ws` in.
fn is_excluded_by_hidden_dir_traversal(
    ws: &WorkspaceInfo,
    config: &ResolvedConfig,
    workspaces_with_modules: &FxHashSet<&Path>,
) -> bool {
    if workspaces_with_modules.contains(ws.root.as_path()) {
        return false;
    }
    let Ok(relative_ws) = ws.root.strip_prefix(&config.root) else {
        return false;
    };
    let mut prefix = std::path::PathBuf::new();
    let mut has_non_allowlisted_hidden = false;
    for component in relative_ws.components() {
        let std::path::Component::Normal(name) = component else {
            continue;
        };
        prefix.push(name);
        if name.to_string_lossy().starts_with('.') && !crate::discover::is_allowed_hidden_dir(name)
        {
            has_non_allowlisted_hidden = true;
            if !config.ignore_patterns.has_exceptions()
                || !config.ignore_patterns.admits_hidden_dir(&prefix)
            {
                return true;
            }
        }
    }
    if !has_non_allowlisted_hidden {
        return false;
    }
    !config
        .ignore_patterns
        .is_lifted(relative_ws.join("package.json"))
}

#[cfg(test)]
mod tests {
    use super::WorkspaceRootIndex;
    use std::path::Path;

    /// Callers compare or print the root, so the spelling must not depend on
    /// how many times discovery lists a directory.
    #[test]
    fn a_root_with_two_spellings_keeps_the_first_one() {
        let roots = ["/repo/./app", "/repo/app"].map(Path::new);
        let index = WorkspaceRootIndex::from_roots(roots);
        let found = index.deepest_ancestor(Path::new("/repo/app/src/a.ts"));
        assert_eq!(found.map(Path::as_os_str), Some(roots[0].as_os_str()));
    }
}
