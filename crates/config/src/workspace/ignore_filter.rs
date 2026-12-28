//! Workspace discovery filtering for `ignoreWorkspaces`.

use std::path::{Path, PathBuf};

use rustc_hash::FxHashMap;

use super::{
    WorkspaceDiagnostic, WorkspaceDiagnosticKind, WorkspaceInfo, WorkspaceLoadError,
    collect_workspaces_and_diagnostics, emit_diagnostics,
};

/// Refresh the bound `ignoreWorkspaces` snapshot for `config.root` without
/// emitting diagnostics, returning the immutable snapshot for one walk.
#[must_use]
pub fn refresh_ignore_workspaces_snapshot(
    config: &crate::ResolvedConfig,
) -> crate::BoundIgnoreWorkspacesSnapshot {
    if config.ignore_workspaces.is_empty() {
        return crate::BoundIgnoreWorkspacesSnapshot::default();
    }
    let _ = collect_workspaces_and_diagnostics(
        &config.root,
        &config.ignore_patterns,
        &config.workspace_patterns,
        &config.ignore_workspaces,
        super::WorkspaceIo::Parallel,
    );
    config.ignore_workspaces.snapshot_for(&config.root)
}

/// Like [`super::discover_workspaces_with_patterns`], leaving out workspaces
/// matched by `ignore_workspaces` and binding the kept and ignored roots on the
/// matcher.
#[must_use]
pub fn discover_workspaces_for_patterns_and_ignores(
    root: &Path,
    extra_patterns: &[String],
    ignore_workspaces: &crate::IgnoreWorkspacesMatcher,
) -> Vec<WorkspaceInfo> {
    collect_workspaces_and_diagnostics(
        root,
        &crate::IgnorePatternSet::empty(),
        extra_patterns,
        ignore_workspaces,
        super::WorkspaceIo::Parallel,
    )
    .map(|(workspaces, _)| workspaces)
    .unwrap_or_default()
}

/// Like [`super::discover_workspaces_with_diagnostics_and_patterns`], excluding
/// workspaces matched by `ignore_workspaces`, suppressing diagnostics inside
/// ignored workspaces, and binding kept and ignored workspace roots onto
/// `ignore_workspaces`.
///
/// # Errors
///
/// Returns [`WorkspaceLoadError`] when the project root's `package.json`
/// exists but is not valid JSON.
pub fn discover_workspaces_with_config(
    root: &Path,
    ignore_patterns: &crate::IgnorePatternSet,
    extra_patterns: &[String],
    ignore_workspaces: &crate::IgnoreWorkspacesMatcher,
) -> Result<(Vec<WorkspaceInfo>, Vec<WorkspaceDiagnostic>), WorkspaceLoadError> {
    // A scope base can come from a canonical directory, so the clear follows
    // the start of the canonical directories.
    let _canonical_dirs = crate::manifest_pass::begin_analysis_canonical_dirs();
    crate::clear_project_scope_bases();
    let (workspaces, mut diagnostics) = collect_workspaces_and_diagnostics(
        root,
        ignore_patterns,
        extra_patterns,
        ignore_workspaces,
        super::WorkspaceIo::Parallel,
    )?;
    // A Git checkout can also contain independent projects.
    let base = crate::project_scope_base(root);
    if base != root
        && let Ok(member) = dunce::canonicalize(root)
        && member != base
        && crate::ManifestPatternMatcher::load(&base).declares(&base, &member)
    {
        diagnostics.push(WorkspaceDiagnostic::new(
            root,
            root.join("package.json"),
            WorkspaceDiagnosticKind::RootInsideWorkspace,
        ));
    }
    emit_diagnostics(root, &diagnostics);

    Ok((workspaces, diagnostics))
}

/// Deduplicate workspaces by canonical path, preserving the first occurrence
/// and collecting every lexical alias path that resolved to the same canonical
/// workspace directory (for example a symlinked workspace and its target).
pub(super) fn dedupe_with_aliases(
    workspaces: &mut Vec<(WorkspaceInfo, Vec<String>)>,
) -> Vec<Vec<PathBuf>> {
    let mut index_by_canonical: FxHashMap<PathBuf, usize> = FxHashMap::default();
    let mut deduped = Vec::with_capacity(workspaces.len());
    let mut aliases: Vec<Vec<PathBuf>> = Vec::with_capacity(workspaces.len());
    for (ws, deps) in std::mem::take(workspaces) {
        let canonical = dunce::canonicalize(&ws.root).unwrap_or_else(|_| ws.root.clone());
        if let Some(&idx) = index_by_canonical.get(&canonical) {
            if !aliases[idx].contains(&ws.root) {
                aliases[idx].push(ws.root);
            }
        } else {
            let idx = deduped.len();
            index_by_canonical.insert(canonical, idx);
            aliases.push(vec![ws.root.clone()]);
            deduped.push((ws, deps));
        }
    }
    *workspaces = deduped;
    aliases
}

/// Mark workspaces depended on by other kept workspaces as
/// `is_internal_dependency`.
pub(super) fn mark_internal_dependencies_only(workspaces: &mut [(WorkspaceInfo, Vec<String>)]) {
    let all_dep_names: rustc_hash::FxHashSet<String> = workspaces
        .iter()
        .flat_map(|(_, deps)| deps.iter().cloned())
        .collect();

    for (ws, _) in &mut *workspaces {
        ws.is_internal_dependency = all_dep_names.contains(&ws.name);
    }
}

/// Deduplicate workspaces by canonical path and mark internal dependencies.
/// Retained for direct unit tests of `mark_internal_dependencies`.
#[cfg(test)]
pub(super) fn mark_internal_dependencies(workspaces: &mut Vec<(WorkspaceInfo, Vec<String>)>) {
    let _ = dedupe_with_aliases(workspaces);
    mark_internal_dependencies_only(workspaces);
}

/// Remove workspaces matched by `ignore_workspaces`, bind kept and ignored
/// roots onto the matcher, and drop candidate-directory diagnostics rooted
/// inside ignored workspaces.
///
/// Root-level diagnostics (for example `MalformedTsconfig` on `tsconfig.json`
/// or `WorkspacePatternDirMissing` anchored at `package.json`) are never
/// matched against `ignoreWorkspaces` patterns, so even `ignoreWorkspaces: ["*"]`
/// preserves root errors. `GlobMatchedNoPackageJson` directories are not real
/// workspaces and never increment the ignored-workspace count used to gate
/// `unused-catalog-entries`.
pub(super) fn apply_ignore_workspaces(
    root: &Path,
    ignore_workspaces: &crate::IgnoreWorkspacesMatcher,
    workspaces: &mut Vec<(WorkspaceInfo, Vec<String>)>,
    aliases: Vec<Vec<PathBuf>>,
    diagnostics: &mut Vec<WorkspaceDiagnostic>,
) {
    if ignore_workspaces.is_empty() {
        return;
    }
    let canonical_root = dunce::canonicalize(root).ok();
    let mut kept = Vec::with_capacity(workspaces.len());
    let mut kept_roots = Vec::with_capacity(workspaces.len());
    let mut ignored_roots = Vec::new();
    let mut ignored_workspace_count = 0usize;

    for ((ws, deps), ws_aliases) in std::mem::take(workspaces).into_iter().zip(aliases) {
        let mut rel_paths = Vec::with_capacity(ws_aliases.len() * 2);
        for alias in &ws_aliases {
            for rel in
                crate::config::collect_relative_strings(root, canonical_root.as_deref(), alias)
            {
                if !rel_paths.contains(&rel) {
                    rel_paths.push(rel);
                }
            }
        }
        if ignore_workspaces.matches_paths_and_name(&rel_paths, Some(&ws.name)) {
            ignored_workspace_count += 1;
            ignored_roots.extend(ws_aliases);
        } else {
            kept_roots.extend(ws_aliases);
            kept.push((ws, deps));
        }
    }

    // A declared workspace directory with a malformed `package.json` matched by
    // `ignoreWorkspaces` has no `WorkspaceInfo`, so bind its directory for file
    // pruning too (without treating non-workspace `GlobMatchedNoPackageJson`
    // folders as ignored workspaces).
    for diag in diagnostics.iter() {
        if matches!(
            diag.kind,
            WorkspaceDiagnosticKind::MalformedPackageJson { .. }
        ) && diagnostic_matches_ignored_workspace(
            root,
            canonical_root.as_deref(),
            &diag.path,
            ignore_workspaces,
        ) {
            ignored_workspace_count += 1;
            ignored_roots.push(diag.path.clone());
        }
    }

    ignore_workspaces.bind(root, &kept_roots, &ignored_roots, ignored_workspace_count);
    diagnostics.retain(|diag| {
        if ignore_workspaces.is_ignored_path(root, &diag.path) {
            return false;
        }
        if is_candidate_workspace_dir_diagnostic(&diag.kind)
            && diagnostic_matches_ignored_workspace(
                root,
                canonical_root.as_deref(),
                &diag.path,
                ignore_workspaces,
            )
        {
            return false;
        }
        true
    });
    *workspaces = kept;
}

const fn is_candidate_workspace_dir_diagnostic(kind: &WorkspaceDiagnosticKind) -> bool {
    matches!(
        kind,
        WorkspaceDiagnosticKind::MalformedPackageJson { .. }
            | WorkspaceDiagnosticKind::GlobMatchedNoPackageJson { .. }
            | WorkspaceDiagnosticKind::TsconfigReferenceDirMissing
    )
}

fn diagnostic_matches_ignored_workspace(
    root: &Path,
    canonical_root: Option<&Path>,
    path: &Path,
    ignore_workspaces: &crate::IgnoreWorkspacesMatcher,
) -> bool {
    if path == root {
        return false;
    }
    let inside_root = path.strip_prefix(root).is_ok()
        || canonical_root.is_some_and(|c_root| {
            dunce::canonicalize(path)
                .is_ok_and(|c_path| c_path != c_root && c_path.starts_with(c_root))
        });
    if !inside_root {
        return false;
    }
    let rel_paths = crate::config::collect_relative_strings(root, canonical_root, path);
    ignore_workspaces.matches_paths_and_name(&rel_paths, None)
}
