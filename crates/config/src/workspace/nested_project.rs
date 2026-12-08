//! Independent projects nested below the workspace root.

use std::path::{Path, PathBuf};

use super::{
    DeclaredPattern, ManifestCache, WorkspaceDiagnostic, WorkspaceDiagnosticKind, WorkspaceInfo,
    collect_declared_patterns, expand_patterns_to_workspaces, missing_dir_patterns,
    pnpm_workspace_packages, register_matched_workspace,
    undeclared::{is_ignored_scan_dir, is_undeclared_scan_skip_dir},
};

/// Whether `dir` is the root of its own project: it holds a `package.json`
/// and also a `pnpm-workspace.yaml` or a lockfile.
///
/// pnpm treats a directory with a `pnpm-workspace.yaml` as the root of its
/// own project. A directory with its own lockfile installs its dependencies
/// apart from the root, for example a documentation site in `docs/`. A
/// workspace member that the root forgot to declare usually has no lockfile
/// of its own, so the undeclared-workspace diagnostic still reports it.
#[must_use]
pub fn is_nested_project(dir: &Path) -> bool {
    dir.join("package.json").is_file()
        && (dir.join(PNPM_WORKSPACE_FILE).is_file()
            || crate::PackageManager::from_lockfile(dir).is_some())
}

const PNPM_WORKSPACE_FILE: &str = "pnpm-workspace.yaml";

/// Matches project-root-relative directories against the workspace patterns
/// that the root manifests declare. The fallow config `workspaces.patterns`
/// is not part of it: those patterns add directories to the analysis, and
/// pnpm does not read them.
pub struct ManifestPatternMatcher {
    positive: globset::GlobSet,
    negative: globset::GlobSet,
}

impl ManifestPatternMatcher {
    /// Build the matcher. A root manifest that does not parse gives a matcher
    /// that declares nothing; discovery reports the parse error.
    #[must_use]
    pub fn load(root: &Path) -> Self {
        let declared = collect_declared_patterns(root, &[]).unwrap_or_default();
        Self::from_patterns(declared.iter().map(|declared| declared.pattern.as_str()))
    }

    /// Build the matcher from workspace patterns, as a root manifest
    /// declares them. A `!` pattern excludes.
    #[must_use]
    pub fn from_patterns<'p>(patterns: impl Iterator<Item = &'p str>) -> Self {
        let mut positive = globset::GlobSetBuilder::new();
        let mut negative = globset::GlobSetBuilder::new();
        for declared in patterns {
            let (builder, pattern) = match declared.strip_prefix('!') {
                Some(rest) => (&mut negative, rest),
                None => (&mut positive, declared),
            };
            let pattern = crate::glob_validation::normalize_path_pattern(pattern);
            let pattern = if pattern.ends_with('/') {
                format!("{pattern}*")
            } else {
                pattern.to_owned()
            };
            if let Ok(glob) = crate::glob_validation::compile_path_glob(&pattern) {
                builder.add(glob);
            }
        }
        Self {
            positive: positive
                .build()
                .unwrap_or_else(|_| globset::GlobSet::empty()),
            negative: negative
                .build()
                .unwrap_or_else(|_| globset::GlobSet::empty()),
        }
    }

    /// Whether a workspace pattern of the root manifests declares `dir`.
    #[must_use]
    pub fn declares(&self, root: &Path, dir: &Path) -> bool {
        let relative = dir.strip_prefix(root).unwrap_or(dir);
        let relative = relative.to_string_lossy().replace('\\', "/");
        self.positive.is_match(relative.as_str()) && !self.negative.is_match(relative.as_str())
    }
}

/// Whether the workspace at `ws_root` is an independent pnpm project: it has
/// its own `pnpm-workspace.yaml` and no workspace pattern of the root
/// manifests declares it.
///
/// pnpm resolves the `catalog:` references of such a project against its own
/// catalog, so the root catalog checks leave its manifest out. The rule also
/// holds when the fallow config `workspaces.patterns` adds the directory to
/// the analysis.
#[must_use]
pub fn is_independent_pnpm_project(root: &Path, ws_root: &Path) -> bool {
    if !ws_root.join(PNPM_WORKSPACE_FILE).is_file() || ws_root.strip_prefix(root).is_err() {
        return false;
    }
    let canonical = |path: &Path| dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if canonical(ws_root) == canonical(root) {
        return false;
    }
    !ManifestPatternMatcher::load(root).declares(root, ws_root)
}

/// Borrowed inputs of the nested-project scan.
pub(super) struct NestedProjectScan<'a> {
    pub(super) root: &'a Path,
    pub(super) canonical_root: &'a Path,
    pub(super) ignore_patterns: &'a crate::IgnorePatternSet,
}

/// Directories up to two levels below the root that are independent
/// projects, in sorted order. The scan skips the same directories as the
/// undeclared-workspace scan, skips directories that `ignore_patterns`
/// excludes, and does not look inside a project it found.
fn nested_project_roots(scan: &NestedProjectScan<'_>) -> Vec<PathBuf> {
    let matcher = ManifestPatternMatcher::load(scan.root);
    let is_candidate = |dir: &Path| {
        is_nested_project(dir)
            && !matcher.declares(scan.root, dir)
            && !is_ignored_scan_dir(scan.root, dir, scan.ignore_patterns)
    };
    let mut roots = Vec::new();
    for top in scan_dirs(scan.root) {
        if is_nested_project(&top) {
            if is_candidate(&top) {
                roots.push(top);
            }
            continue;
        }
        roots.extend(
            scan_dirs(&top)
                .into_iter()
                .filter(|child| is_candidate(child)),
        );
    }
    roots.sort();
    roots
}

/// The child directories of `parent` that the workspace scans visit.
fn scan_dirs(parent: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(parent) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| {
            !is_undeclared_scan_skip_dir(&entry.file_name().to_string_lossy())
                && super::parsers::entry_is_dir(entry)
        })
        .map(|entry| entry.path())
        .collect()
}

/// Register each independent project below the root as a workspace, with
/// one `nested-project-root` diagnostic, and register the members that the
/// `packages` list of its `pnpm-workspace.yaml` declares.
///
/// The project's `package.json` then owns its files and dependencies, and
/// framework plugins activate from it. A directory that an earlier source
/// already registered, for example the fallow config `workspaces.patterns`,
/// keeps that registration and gets no diagnostic. The members of such a
/// project are registered all the same.
pub(super) fn collect_nested_project_workspaces(
    scan: &NestedProjectScan<'_>,
    workspaces: &mut Vec<(WorkspaceInfo, Vec<String>)>,
    diagnostics: &mut Vec<WorkspaceDiagnostic>,
    manifest_cache: &mut ManifestCache,
) {
    let canonical = |path: &Path| dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let known: rustc_hash::FxHashSet<PathBuf> = workspaces
        .iter()
        .map(|(ws, _)| canonical(&ws.root))
        .collect();
    for dir in nested_project_roots(scan) {
        let canonical_dir = canonical(&dir);
        if !canonical_dir.starts_with(scan.canonical_root) {
            continue;
        }
        if !known.contains(&canonical_dir) {
            let registered_before = workspaces.len();
            register_matched_workspace(
                scan.root,
                dir.clone(),
                workspaces,
                diagnostics,
                manifest_cache,
            );
            if workspaces.len() > registered_before {
                diagnostics.push(WorkspaceDiagnostic::new(
                    scan.root,
                    dir.clone(),
                    WorkspaceDiagnosticKind::NestedProjectRoot,
                ));
            }
        }
        let declared = nested_declared_patterns(&dir);
        diagnostics.extend(missing_dir_patterns(&dir, &declared).map(|missing| {
            WorkspaceDiagnostic::new(
                scan.root,
                missing.source.clone(),
                WorkspaceDiagnosticKind::WorkspacePatternDirMissing {
                    pattern: missing.pattern.clone(),
                },
            )
        }));
        let patterns = nested_member_patterns(scan.root, &dir, &declared);
        workspaces.extend(expand_patterns_to_workspaces(
            scan.root,
            &patterns,
            scan.canonical_root,
            scan.ignore_patterns,
            diagnostics,
            manifest_cache,
        ));
    }
}

/// The `packages` entries of the `pnpm-workspace.yaml` in `project_dir`, as
/// written in the file. Each entry names that file as its source.
///
/// The file must resolve inside `project_dir`, the same rule as the root
/// `pnpm-workspace.yaml` of the analysis root.
pub(super) fn nested_declared_patterns(project_dir: &Path) -> Vec<DeclaredPattern> {
    let source = project_dir.join(PNPM_WORKSPACE_FILE);
    let Some(content) = super::pnpm_workspace::read_pnpm_workspace(project_dir) else {
        return Vec::new();
    };
    pnpm_workspace_packages(&content)
        .into_iter()
        .map(|pattern| DeclaredPattern {
            pattern,
            source: source.clone(),
        })
        .collect()
}

/// The `packages` entries in `declared`, rewritten relative to the analysis
/// root.
///
/// pnpm reads these entries relative to `project_dir`. An entry that names
/// `project_dir` itself (`.`) gives no pattern, because the caller registers
/// the project root. An absolute entry, or an entry with a `..` segment, also
/// gives no pattern, so the expansion stays inside `project_dir`.
fn nested_member_patterns(
    root: &Path,
    project_dir: &Path,
    declared: &[DeclaredPattern],
) -> Vec<String> {
    let relative = project_dir.strip_prefix(root).unwrap_or(project_dir);
    let prefix = relative.to_string_lossy().replace('\\', "/");
    declared
        .iter()
        .filter_map(|declared| prefix_member_pattern(&prefix, &declared.pattern))
        .collect()
}

/// Prefix one pnpm `packages` entry with the project directory `prefix`.
/// A negated entry keeps its `!`.
fn prefix_member_pattern(prefix: &str, pattern: &str) -> Option<String> {
    let (negation, mut body) = match pattern.strip_prefix('!') {
        Some(rest) => ("!", rest),
        None => ("", pattern),
    };
    while let Some(rest) = body.strip_prefix("./") {
        body = rest;
    }
    if body.is_empty()
        || body == "."
        || body.starts_with('/')
        || Path::new(body).is_absolute()
        || body.split('/').any(|segment| segment == "..")
    {
        return None;
    }
    Some(format!(
        "{negation}{}",
        crate::glob_validation::literal_dir_glob(prefix, body)
    ))
}
