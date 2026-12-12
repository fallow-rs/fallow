//! `workspaces.settings[].ignorePluginEntries`: the plugin entry and fixture
//! patterns that do not seed the files of a workspace.
//!
//! A plugin that runs at the project root gives unprefixed patterns, such as
//! `**/__tests__/**/*.{js,ts}`, which also match files inside each workspace.
//! So the filter checks each matched file against the names of its deepest
//! workspace, not the patterns of one workspace plugin pass.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::WorkspaceOwners;

/// One `ignorePluginEntries` item of one settings key.
#[derive(Debug)]
pub(super) struct IgnoredPluginEntry {
    pub(super) key: String,
    pub(super) name: String,
}

/// A workspace and the indices of the items that apply to it.
#[derive(Debug)]
struct FilteredWorkspace {
    root: PathBuf,
    /// The project-root-relative root with a trailing `/`, such as
    /// `packages/a/`. A workspace plugin pass gives patterns with this prefix.
    prefix: String,
    items: Vec<usize>,
}

/// The `ignorePluginEntries` items of one analysis pass, bound to the
/// discovered workspaces.
#[derive(Debug)]
pub struct PluginEntryFilter {
    items: Vec<IgnoredPluginEntry>,
    /// Set when an item removed a plugin entry point in this pass.
    hits: Vec<AtomicBool>,
    workspaces: Vec<FilteredWorkspace>,
    owners: WorkspaceOwners,
}

/// The `ignorePluginEntries` items that apply to one file.
#[derive(Clone, Copy)]
pub struct PluginEntryScope<'f> {
    filter: &'f PluginEntryFilter,
    workspace: &'f FilteredWorkspace,
}

impl PluginEntryFilter {
    /// Build the filter, or `None` when no selected workspace has an item.
    /// `workspaces` holds each workspace root, its project-root-relative
    /// path, and the items of the keys that select it.
    pub(super) fn new(
        items: Vec<IgnoredPluginEntry>,
        workspaces: Vec<(PathBuf, String, Vec<usize>)>,
    ) -> Option<Self> {
        let workspaces: Vec<FilteredWorkspace> = workspaces
            .into_iter()
            .filter(|(_, _, items)| !items.is_empty())
            .map(|(root, relative, items)| FilteredWorkspace {
                root,
                prefix: format!("{relative}/"),
                items,
            })
            .collect();
        if workspaces.is_empty() {
            return None;
        }
        let owners = WorkspaceOwners::from_roots(
            workspaces.iter().map(|workspace| workspace.root.as_path()),
        );
        let hits = items.iter().map(|_| AtomicBool::new(false)).collect();
        Some(Self {
            items,
            hits,
            workspaces,
            owners,
        })
    }

    /// The items for the file at `path`, from the deepest workspace that
    /// holds it. A nested workspace does not get the items of its parent.
    #[must_use]
    pub fn scope_of(&self, path: &Path) -> Option<PluginEntryScope<'_>> {
        let workspace = self
            .owners
            .owner_of(path)
            .and_then(|index| self.workspaces.get(index))?;
        Some(PluginEntryScope {
            filter: self,
            workspace,
        })
    }

    /// Warn once for each item that removed no plugin entry point in this
    /// pass, for example a misspelled pattern.
    pub fn warn_unused(&self) {
        for (index, (item, hit)) in self.items.iter().zip(&self.hits).enumerate() {
            let selected = self
                .workspaces
                .iter()
                .any(|workspace| workspace.items.contains(&index));
            if selected && !hit.load(Ordering::Relaxed) {
                super::workspace_settings::warn_once(&format!(
                    "workspaces.settings['{}'].ignorePluginEntries item '{}' removed no \
                     plugin entry point. No built-in plugin pattern of the workspace has \
                     this name, or a plugin config file replaced the pattern.",
                    item.key, item.name
                ));
            }
        }
    }
}

impl PluginEntryScope<'_> {
    /// Whether an item of this workspace names the plugin `pattern`.
    ///
    /// A pattern of a workspace plugin pass starts with the workspace root,
    /// so the comparison drops that prefix first.
    #[must_use]
    pub fn removes(&self, pattern: &str) -> bool {
        let pattern = pattern
            .strip_prefix(self.workspace.prefix.as_str())
            .unwrap_or(pattern);
        let mut removed = false;
        for &index in &self.workspace.items {
            if names_pattern(&self.filter.items[index].name, pattern) {
                self.filter.hits[index].store(true, Ordering::Relaxed);
                removed = true;
            }
        }
        removed
    }
}

/// Whether `item` names `pattern`: `*` names every pattern, and a pattern
/// has two names, its full text and its folder part. The folder part of
/// `**/__tests__/**/*.{js,ts}` is `**/__tests__/**`.
fn names_pattern(item: &str, pattern: &str) -> bool {
    item == "*" || item == pattern || folder_part(pattern) == Some(item)
}

/// The pattern without its last segment, when that segment is a file name
/// glob that starts with `*.`.
fn folder_part(pattern: &str) -> Option<&str> {
    let (folder, file) = pattern.rsplit_once('/')?;
    file.starts_with("*.").then_some(folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_names_the_full_pattern_or_its_folder_part() {
        let pattern = "**/__tests__/**/*.{js,jsx,ts,tsx,mjs,cjs,mts,cts}";
        assert!(names_pattern("**/__tests__/**", pattern));
        assert!(names_pattern(pattern, pattern));
        assert!(names_pattern("*", pattern));
        assert!(!names_pattern("**/__tests__", pattern));
        assert!(!names_pattern("**/fixtures/**", pattern));
    }

    #[test]
    fn a_workspace_prefix_is_dropped_before_the_comparison() {
        let filter = PluginEntryFilter::new(
            vec![IgnoredPluginEntry {
                key: "packages/*".to_string(),
                name: "**/fixtures/**".to_string(),
            }],
            vec![(
                PathBuf::from("/p/packages/a"),
                "packages/a".to_string(),
                vec![0],
            )],
        )
        .unwrap();
        let scope = filter
            .scope_of(Path::new("/p/packages/a/test/fixtures/x.js"))
            .unwrap();
        assert!(scope.removes("packages/a/**/fixtures/**/*.{ts,js}"));
        assert!(scope.removes("**/fixtures/**/*.{ts,js}"));
        assert!(!scope.removes("packages/a/src/**/*.test.ts"));
        assert!(filter.scope_of(Path::new("/p/packages/b/x.js")).is_none());
    }
}
