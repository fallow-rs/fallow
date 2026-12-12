//! `workspaces.settings[].ignorePluginEntries`: the plugin entry and fixture
//! patterns that do not seed the files of a workspace.
//!
//! A plugin that runs at the project root gives unprefixed patterns, such as
//! `**/__tests__/**/*.{js,ts}`, which also match files inside each workspace.
//! So the filter checks each matched file against the items of its deepest
//! workspace, not the patterns of one workspace plugin pass. A rule carries
//! the name that its plugin declares, before any workspace prefix, so the
//! comparison does not depend on which pass gave the rule.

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
    /// Build the filter, or `None` when no workspace has an item.
    /// `workspaces` holds each discovered workspace root with the items of
    /// the keys that select it.
    ///
    /// A workspace without items stays in the ownership index, so a nested
    /// workspace that no key selects never gets the items of its parent.
    pub(super) fn new(
        items: Vec<IgnoredPluginEntry>,
        workspaces: Vec<(PathBuf, Vec<usize>)>,
    ) -> Option<Self> {
        if workspaces.iter().all(|(_, items)| items.is_empty()) {
            return None;
        }
        let workspaces: Vec<FilteredWorkspace> = workspaces
            .into_iter()
            .map(|(root, items)| FilteredWorkspace { root, items })
            .collect();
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
    /// holds it, or `None` when that workspace has no item. A nested
    /// workspace does not get the items of its parent.
    #[must_use]
    pub fn scope_of(&self, path: &Path) -> Option<PluginEntryScope<'_>> {
        let workspace = self
            .owners
            .owner_of(path)
            .and_then(|index| self.workspaces.get(index))
            .filter(|workspace| !workspace.items.is_empty())?;
        Some(PluginEntryScope {
            filter: self,
            workspace,
        })
    }

    /// Warn once for each item that named no rule that matched a file of its
    /// workspace in this pass, for example a misspelled pattern.
    pub fn warn_unused(&self) {
        for (index, (item, hit)) in self.items.iter().zip(&self.hits).enumerate() {
            let selected = self
                .workspaces
                .iter()
                .any(|workspace| workspace.items.contains(&index));
            if selected && !hit.load(Ordering::Relaxed) {
                super::workspace_settings::warn_once(&format!(
                    "workspaces.settings['{}'].ignorePluginEntries item '{}' named no \
                     built-in plugin pattern that matched a file of the workspace.",
                    item.key, item.name
                ));
            }
        }
    }
}

impl PluginEntryScope<'_> {
    /// Whether an item of this workspace names the plugin pattern `name`, as
    /// the plugin declares it before any workspace prefix.
    #[must_use]
    pub fn removes(&self, name: &str) -> bool {
        let mut removed = false;
        for &index in &self.workspace.items {
            if names_pattern(&self.filter.items[index].name, name) {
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
    fn a_nested_workspace_without_items_keeps_every_rule() {
        let filter = PluginEntryFilter::new(
            vec![IgnoredPluginEntry {
                key: "packages/a".to_string(),
                name: "**/fixtures/**".to_string(),
            }],
            vec![
                (PathBuf::from("/p/packages/a"), vec![0]),
                (PathBuf::from("/p/packages/a/nested"), vec![]),
            ],
        )
        .unwrap();
        let scope = filter
            .scope_of(Path::new("/p/packages/a/test/fixtures/x.js"))
            .unwrap();
        assert!(scope.removes("**/fixtures/**/*.{ts,js}"));
        assert!(
            filter
                .scope_of(Path::new("/p/packages/a/nested/test/fixtures/x.js"))
                .is_none()
        );
        assert!(filter.scope_of(Path::new("/p/packages/b/x.js")).is_none());
    }
}
