//! The scan for package directories that no workspace pattern declares.

use std::path::{Path, PathBuf};

use super::{
    WorkspaceDiagnostic, WorkspaceDiagnosticKind, WorkspaceInfo, collect_declared_patterns,
    deno_json::{load_member_package_manifest, manifest_declares_package},
    dir_has_package_manifest,
    negation::NegatedPatterns,
    nested_project::is_nested_project,
};
use crate::permutation::{PermutationSite, sort_permuted};

/// Find directories containing `package.json` that are not declared as workspaces.
///
/// Only meaningful in monorepos that declare workspaces (via `package.json` `workspaces`
/// field or `pnpm-workspace.yaml`). Scans up to two directory levels deep, skipping
/// hidden directories, `node_modules`, and `build`.
#[must_use]
pub fn find_undeclared_workspaces(
    root: &Path,
    declared: &[WorkspaceInfo],
) -> Vec<WorkspaceDiagnostic> {
    find_undeclared_workspaces_with_ignores(root, declared, &crate::IgnorePatternSet::empty())
}

/// Find directories containing `package.json` that are not declared as workspaces,
/// excluding candidates covered by the supplied ignore globset.
///
/// This is the ignore-aware variant used by the full analyzer after config
/// resolution. See [`find_undeclared_workspaces`] for the compatibility wrapper.
///
/// Directories whose project-root-relative path matches `ignore_patterns` are skipped
/// so users who already excluded a path via `ignorePatterns` don't see a redundant
/// "not declared as workspace" warning. See issue #193.
#[must_use]
pub fn find_undeclared_workspaces_with_ignores(
    root: &Path,
    declared: &[WorkspaceInfo],
    ignore_patterns: &crate::IgnorePatternSet,
) -> Vec<WorkspaceDiagnostic> {
    find_undeclared_workspaces_with_workspace_ignores(
        root,
        declared,
        ignore_patterns,
        &crate::IgnoreWorkspacesMatcher::empty(),
    )
}

/// Like [`find_undeclared_workspaces_with_ignores`], also skipping directories
/// excluded by `ignoreWorkspaces` so ignored workspaces never surface as
/// undeclared-workspace diagnostics.
#[must_use]
pub fn find_undeclared_workspaces_with_workspace_ignores(
    root: &Path,
    declared: &[WorkspaceInfo],
    ignore_patterns: &crate::IgnorePatternSet,
    ignore_workspaces: &crate::IgnoreWorkspacesMatcher,
) -> Vec<WorkspaceDiagnostic> {
    let declared_patterns = collect_declared_patterns(root, &[]).unwrap_or_default();
    if declared_patterns.is_empty() {
        return Vec::new();
    }
    // A user who excludes a folder with a `!` pattern needs no hint to declare it.
    let negated = NegatedPatterns::new(declared_patterns.iter().map(|p| p.pattern.as_str()));

    let declared_roots: rustc_hash::FxHashSet<PathBuf> = declared
        .iter()
        .map(|w| dunce::canonicalize(&w.root).unwrap_or_else(|_| w.root.clone()))
        .collect();

    let canonical_root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());

    let mut undeclared = Vec::new();

    let Ok(top_entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };

    for entry in top_entries.filter_map(Result::ok) {
        if is_undeclared_scan_skip_dir(&entry.file_name().to_string_lossy())
            || !super::parsers::entry_is_dir(&entry)
        {
            continue;
        }
        let path = entry.path();

        let mut input = UndeclaredScanInput {
            root,
            canonical_root: &canonical_root,
            declared_roots: &declared_roots,
            ignore_patterns,
            ignore_workspaces,
            negated: &negated,
            undeclared: &mut undeclared,
        };
        check_undeclared(&path, &mut input);
        // The children of an independent nested project belong to that project.
        if !is_nested_project(&path) {
            scan_child_dirs_for_undeclared(&path, &mut input);
        }
    }

    undeclared
}

/// Put the undeclared workspaces of a report in the order of their paths.
///
/// The scan returns them in the order in which the file system lists the
/// folders. A caller that keeps the first of two paths to one folder must do
/// so before this call, so that the order does not change the entry it keeps.
///
/// `Path` compares component by component, so the order is the same for each
/// path separator and each locale.
pub fn sort_undeclared_workspaces(undeclared: &mut [WorkspaceDiagnostic]) {
    sort_permuted(undeclared, PermutationSite::UndeclaredWorkspaces, |a, b| {
        a.path.cmp(&b.path)
    });
}

/// Whether an undeclared-workspace scan should skip a directory by leaf name.
pub(super) fn is_undeclared_scan_skip_dir(name: &str) -> bool {
    name.starts_with('.') || name == "node_modules" || name == "build"
}

/// Borrowed inputs threaded through the second-level undeclared-workspace scan.
struct UndeclaredScanInput<'a> {
    root: &'a Path,
    canonical_root: &'a Path,
    declared_roots: &'a rustc_hash::FxHashSet<PathBuf>,
    ignore_patterns: &'a crate::IgnorePatternSet,
    ignore_workspaces: &'a crate::IgnoreWorkspacesMatcher,
    negated: &'a NegatedPatterns,
    undeclared: &'a mut Vec<WorkspaceDiagnostic>,
}

/// Check each immediate child of `parent` for an undeclared workspace.
fn scan_child_dirs_for_undeclared(parent: &Path, input: &mut UndeclaredScanInput<'_>) {
    let Ok(child_entries) = std::fs::read_dir(parent) else {
        return;
    };
    for child in child_entries.filter_map(Result::ok) {
        if is_undeclared_scan_skip_dir(&child.file_name().to_string_lossy())
            || !super::parsers::entry_is_dir(&child)
        {
            continue;
        }
        let child_path = child.path();
        check_undeclared(&child_path, input);
    }
}

/// Check a single directory for an undeclared workspace.
fn check_undeclared(dir: &Path, input: &mut UndeclaredScanInput<'_>) {
    if !dir_has_package_manifest(dir) || !manifest_declares_package(dir) {
        return;
    }
    let canonical = dunce::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    if canonical == *input.canonical_root || input.declared_roots.contains(&canonical) {
        return;
    }
    if is_ignored_scan_dir(input.root, dir, input.ignore_patterns)
        || is_ignored_workspace_candidate(input.root, dir, input.ignore_workspaces)
        || input.negated.excludes(input.root, dir)
    {
        return;
    }
    input.undeclared.push(WorkspaceDiagnostic::new(
        input.root,
        dir.to_path_buf(),
        WorkspaceDiagnosticKind::UndeclaredWorkspace,
    ));
}

/// Whether `ignore_patterns` excludes a directory, or its manifest, that the
/// undeclared-workspace scan or the nested-project scan visits.
pub(super) fn is_ignored_scan_dir(
    root: &Path,
    dir: &Path,
    ignore_patterns: &crate::IgnorePatternSet,
) -> bool {
    let relative = dir.strip_prefix(root).unwrap_or(dir);
    let relative_str = relative.to_string_lossy().replace('\\', "/");
    // An exclusion silences an advisory, so `excludes` credits the glob.
    ignore_patterns.excludes(relative_str.as_str())
        || ignore_patterns.excludes(format!("{relative_str}/package.json").as_str())
        || ignore_patterns.excludes(format!("{relative_str}/deno.json").as_str())
        || ignore_patterns.excludes(format!("{relative_str}/deno.jsonc").as_str())
}

fn is_ignored_workspace_candidate(
    root: &Path,
    dir: &Path,
    ignore_workspaces: &crate::IgnoreWorkspacesMatcher,
) -> bool {
    if ignore_workspaces.is_empty() {
        return false;
    }
    if ignore_workspaces.is_ignored_path(root, dir) {
        return true;
    }
    let relative = dir.strip_prefix(root).unwrap_or(dir);
    let relative_str = relative.to_string_lossy().replace('\\', "/");
    let pkg_name = load_member_package_manifest(dir)
        .ok()
        .flatten()
        .map(|(name, _, _)| name);
    ignore_workspaces.matches_dir_and_name(&relative_str, pkg_name.as_deref())
}
