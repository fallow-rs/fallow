//! Compiled `ignoreWorkspaces` matcher and per-root bound workspace index.
//!
//! Entries in `ignoreWorkspaces` match discovered workspaces by package name or
//! by project-root-relative directory path, using single-segment `*` globs and
//! leading `!` re-inclusion exceptions. Once workspace discovery partitions a
//! root's workspaces into kept and ignored sets, [`IgnoreWorkspacesMatcher::bind`]
//! stores an immutable [`BoundIgnoreWorkspacesSnapshot`] keyed by canonical root
//! so file discovery, multi-root callers, and audit base/head passes cannot
//! overwrite each other's ownership index.

use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use rustc_hash::{FxHashMap, FxHashSet};

use super::glob_validation::{
    PathMatcher, compile_path_glob, normalize_ignore_workspace_body, try_compile_matcher,
};
use crate::workspace::WorkspaceInfo;
use crate::workspace_owners::WorkspaceOwners;

/// A single compiled entry from `ignoreWorkspaces` (without any leading `!`).
#[derive(Debug, Clone)]
enum WorkspacePattern {
    /// Pattern with no glob metacharacters, matched by exact equality.
    Exact(String),
    /// Compiled single-segment path glob (`*` stays within one segment).
    Glob(PathMatcher),
}

impl WorkspacePattern {
    fn compile(body: &str) -> Option<Self> {
        let normalized = normalize_ignore_workspace_body(body);
        if normalized.is_empty() {
            return None;
        }
        if !normalized.contains(['*', '?', '[', '{']) {
            return Some(Self::Exact(normalized));
        }
        let glob = compile_path_glob(&normalized).ok()?;
        let matcher = try_compile_matcher(&glob).ok()?;
        Some(Self::Glob(matcher))
    }

    fn is_match(&self, candidate: &str) -> bool {
        match self {
            Self::Exact(exact) => exact == candidate,
            Self::Glob(matcher) => matcher.is_match(candidate),
        }
    }
}

/// Immutable workspace ownership state for one project root snapshot.
#[derive(Debug)]
struct BoundIgnoredWorkspaces {
    /// Number of kept workspace relative paths placed at the front of `owners`.
    kept_count: usize,
    /// Number of real discovered workspaces excluded by `ignoreWorkspaces`.
    ignored_workspace_count: usize,
    /// Deepest-root lookup across kept (`0..kept_count`) and ignored
    /// (`kept_count..`) root-relative workspace directories (both lexical and
    /// canonical paths inside the root).
    owners: WorkspaceOwners,
    /// Root-relative ignored workspace directories that have no kept workspace
    /// nested beneath them. Source discovery prunes these directories in
    /// `filter_entry` without reading their contents.
    prunable_dirs: FxHashSet<PathBuf>,
}

impl BoundIgnoredWorkspaces {
    fn is_ignored_relative(&self, relative: &Path) -> bool {
        self.owners
            .owner_of(relative)
            .is_some_and(|owner| owner >= self.kept_count)
    }
}

/// Immutable per-root handle for lock-free ownership checks during walks.
#[derive(Debug, Clone, Default)]
pub struct BoundIgnoreWorkspacesSnapshot(Option<Arc<BoundIgnoredWorkspaces>>);

impl BoundIgnoreWorkspacesSnapshot {
    /// True when `relative` (a project-root-relative path) belongs to an
    /// ignored workspace in this snapshot.
    #[must_use]
    pub fn is_ignored_relative(&self, relative: &Path) -> bool {
        self.0
            .as_ref()
            .is_some_and(|bound| bound.is_ignored_relative(relative))
    }

    /// True when `relative` (a project-root-relative directory path) is an
    /// ignored workspace root with no kept workspace nested beneath it.
    #[must_use]
    pub fn is_prunable_relative(&self, relative: &Path) -> bool {
        self.0
            .as_ref()
            .is_some_and(|bound| bound.prunable_dirs.contains(relative))
    }

    /// True when `abs` (either lexical or canonical under `root`) belongs to an
    /// ignored workspace in this snapshot.
    #[must_use]
    pub fn is_ignored_abs(&self, root: &Path, canonical_root: Option<&Path>, abs: &Path) -> bool {
        let Some(bound) = self.0.as_ref() else {
            return false;
        };
        if let Ok(rel) = abs.strip_prefix(root)
            && bound.is_ignored_relative(rel)
        {
            return true;
        }
        canonical_root.is_some_and(|c_root| {
            abs.strip_prefix(c_root)
                .is_ok_and(|rel| bound.is_ignored_relative(rel))
        })
    }
}

/// Compiled `ignoreWorkspaces` configuration shared across clones of
/// [`crate::ResolvedConfig`], with per-root immutable discovery snapshots.
#[derive(Debug, Clone, Default)]
pub struct IgnoreWorkspacesMatcher {
    patterns: Vec<String>,
    positive: Vec<WorkspacePattern>,
    exceptions: Vec<WorkspacePattern>,
    bound: Arc<RwLock<FxHashMap<PathBuf, Arc<BoundIgnoredWorkspaces>>>>,
}

impl IgnoreWorkspacesMatcher {
    /// A matcher that ignores no workspace.
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }

    /// Compile `ignoreWorkspaces` entries into a reusable matcher.
    ///
    /// Positive entries select workspaces to exclude; `!`-prefixed entries
    /// re-include workspaces matched by positive entries. Invalid patterns are
    /// dropped because config load validates them first.
    #[must_use]
    pub fn compile(patterns: &[String]) -> Self {
        let mut positive = Vec::new();
        let mut exceptions = Vec::new();
        for pattern in patterns {
            let trimmed = pattern.trim();
            if let Some(body) = trimmed.strip_prefix('!') {
                if let Some(compiled) = WorkspacePattern::compile(body) {
                    exceptions.push(compiled);
                }
            } else if let Some(compiled) = WorkspacePattern::compile(trimmed) {
                positive.push(compiled);
            }
        }
        Self {
            patterns: patterns.to_vec(),
            positive,
            exceptions,
            bound: Arc::new(RwLock::new(FxHashMap::default())),
        }
    }

    /// True when no `ignoreWorkspaces` patterns were configured.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.patterns.is_empty()
    }

    /// The raw `ignoreWorkspaces` entries as written in the config.
    #[must_use]
    pub fn patterns(&self) -> &[String] {
        &self.patterns
    }

    /// True when a project-root-relative directory path matches a positive
    /// `ignoreWorkspaces` pattern and no `!` exception matches that path.
    #[must_use]
    pub fn matches_path_only(&self, relative_path: &str) -> bool {
        self.matches_dir_and_name(relative_path, None)
    }

    /// True when a workspace with the given project-root-relative directory
    /// path and optional package name is excluded by `ignoreWorkspaces`.
    #[must_use]
    pub fn matches_dir_and_name(&self, relative_path: &str, name: Option<&str>) -> bool {
        if self.positive.is_empty() {
            return false;
        }
        let normalized = normalize_ignore_workspace_body(relative_path);
        let matches = |pattern: &WorkspacePattern| {
            pattern.is_match(&normalized) || name.is_some_and(|ws_name| pattern.is_match(ws_name))
        };
        self.positive.iter().any(matches) && !self.exceptions.iter().any(matches)
    }

    /// True when a workspace with one or more root-relative directory spellings
    /// (for example a symlink alias and its canonical target) and a package
    /// name is excluded by `ignoreWorkspaces`.
    #[must_use]
    pub fn matches_paths_and_name(&self, relative_paths: &[String], name: Option<&str>) -> bool {
        if self.positive.is_empty() {
            return false;
        }
        let normalized: Vec<String> = relative_paths
            .iter()
            .map(|path| normalize_ignore_workspace_body(path))
            .filter(|path| !path.is_empty())
            .collect();
        let matches = |pattern: &WorkspacePattern| {
            normalized.iter().any(|path| pattern.is_match(path))
                || name.is_some_and(|ws_name| pattern.is_match(ws_name))
        };
        self.positive.iter().any(matches) && !self.exceptions.iter().any(matches)
    }

    /// True when `workspace` is excluded by `ignoreWorkspaces`.
    #[must_use]
    pub fn matches_workspace(&self, root: &Path, workspace: &WorkspaceInfo) -> bool {
        if self.positive.is_empty() {
            return false;
        }
        let canonical_root = dunce::canonicalize(root).ok();
        let rel_paths = collect_relative_strings(root, canonical_root.as_deref(), &workspace.root);
        self.matches_paths_and_name(&rel_paths, Some(&workspace.name))
    }

    /// Record the kept and ignored workspace directories discovered under
    /// `root` as an immutable snapshot for `root`.
    ///
    /// Both lexical and canonical paths inside `root` are indexed so symlinked
    /// workspace directories cannot leak files via their canonical path.
    /// `ignored_workspace_count` counts real excluded workspaces only (used to
    /// decide whether project-wide manifest checks like `unused-catalog-entries`
    /// remain provable).
    pub fn bind(
        &self,
        root: &Path,
        kept_roots: &[PathBuf],
        ignored_roots: &[PathBuf],
        ignored_workspace_count: usize,
    ) {
        if self.is_empty() {
            return;
        }
        let canonical_root = dunce::canonicalize(root).ok();
        let kept_rel = collect_all_relative_paths(root, canonical_root.as_deref(), kept_roots);
        let ignored_rel =
            collect_all_relative_paths(root, canonical_root.as_deref(), ignored_roots);
        let owners =
            WorkspaceOwners::from_roots(kept_rel.iter().chain(&ignored_rel).map(PathBuf::as_path));
        let prunable_dirs: FxHashSet<PathBuf> = ignored_rel
            .iter()
            .filter(|ignored| !kept_rel.iter().any(|kept| kept.starts_with(ignored)))
            .cloned()
            .collect();
        let bound = Arc::new(BoundIgnoredWorkspaces {
            kept_count: kept_rel.len(),
            ignored_workspace_count,
            owners,
            prunable_dirs,
        });
        let key = root_key(root, canonical_root.as_deref());
        if let Ok(mut guard) = self.bound.write() {
            guard.insert(key, bound);
        }
    }

    /// Return the immutable bound snapshot for `root`, if workspace discovery
    /// has already bound `root`.
    #[must_use]
    pub fn snapshot_for(&self, root: &Path) -> BoundIgnoreWorkspacesSnapshot {
        if self.is_empty() {
            return BoundIgnoreWorkspacesSnapshot(None);
        }
        let key = root_key(root, dunce::canonicalize(root).ok().as_deref());
        let bound = self
            .bound
            .read()
            .ok()
            .and_then(|guard| guard.get(&key).cloned());
        BoundIgnoreWorkspacesSnapshot(bound)
    }

    /// True when workspace discovery has bound roots for `root`.
    #[must_use]
    pub fn is_bound_for(&self, root: &Path) -> bool {
        if self.is_empty() {
            return false;
        }
        let key = root_key(root, dunce::canonicalize(root).ok().as_deref());
        self.bound
            .read()
            .is_ok_and(|guard| guard.contains_key(&key))
    }

    /// True when workspace discovery for `root` excluded at least one real
    /// workspace through this matcher.
    #[must_use]
    pub fn has_ignored_workspaces_for(&self, root: &Path) -> bool {
        self.snapshot_for(root)
            .0
            .is_some_and(|bound| bound.ignored_workspace_count > 0)
    }

    /// True when `relative` (a path relative to `root`) belongs to an ignored
    /// workspace of `root`.
    #[must_use]
    pub fn is_ignored_relative_for(&self, root: &Path, relative: &Path) -> bool {
        self.snapshot_for(root).is_ignored_relative(relative)
    }

    /// True when `relative` (a directory relative to `root`) is a prunable
    /// ignored workspace root of `root`.
    #[must_use]
    pub fn is_prunable_relative_for(&self, root: &Path, relative: &Path) -> bool {
        self.snapshot_for(root).is_prunable_relative(relative)
    }

    /// True when `path` (an absolute path under `root`) belongs to an ignored
    /// workspace of `root`, checking both lexical and canonical spellings.
    #[must_use]
    pub fn is_ignored_path(&self, root: &Path, path: &Path) -> bool {
        if self.is_empty() {
            return false;
        }
        let snapshot = self.snapshot_for(root);
        let canonical_root = dunce::canonicalize(root).ok();
        if snapshot.is_ignored_abs(root, canonical_root.as_deref(), path) {
            return true;
        }
        dunce::canonicalize(path).is_ok_and(|canonical| {
            snapshot.is_ignored_abs(root, canonical_root.as_deref(), &canonical)
        })
    }
}

fn root_key(root: &Path, canonical_root: Option<&Path>) -> PathBuf {
    canonical_root.map_or_else(|| root.to_path_buf(), Path::to_path_buf)
}

fn collect_all_relative_paths(
    root: &Path,
    canonical_root: Option<&Path>,
    dirs: &[PathBuf],
) -> Vec<PathBuf> {
    let mut seen = FxHashSet::default();
    let mut out = Vec::with_capacity(dirs.len());
    for dir in dirs {
        if let Ok(rel) = dir.strip_prefix(root)
            && !rel.as_os_str().is_empty()
            && seen.insert(rel.to_path_buf())
        {
            out.push(rel.to_path_buf());
        }
        if let Some(c_root) = canonical_root
            && let Ok(c_dir) = dunce::canonicalize(dir)
            && let Ok(rel) = c_dir.strip_prefix(c_root)
            && !rel.as_os_str().is_empty()
            && seen.insert(rel.to_path_buf())
        {
            out.push(rel.to_path_buf());
        }
    }
    out
}

pub fn collect_relative_strings(
    root: &Path,
    canonical_root: Option<&Path>,
    dir: &Path,
) -> Vec<String> {
    let mut out = Vec::with_capacity(2);
    if let Ok(rel) = dir.strip_prefix(root)
        && !rel.as_os_str().is_empty()
    {
        out.push(rel.to_string_lossy().replace('\\', "/"));
    }
    if let Some(c_root) = canonical_root
        && let Ok(c_dir) = dunce::canonicalize(dir)
        && let Ok(rel) = c_dir.strip_prefix(c_root)
        && !rel.as_os_str().is_empty()
    {
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if !out.contains(&rel_str) {
            out.push(rel_str);
        }
    }
    if out.is_empty() {
        out.push(dir.to_string_lossy().replace('\\', "/"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws(root: &Path, rel: &str, name: &str) -> WorkspaceInfo {
        WorkspaceInfo {
            root: root.join(rel),
            name: name.to_owned(),
            is_internal_dependency: false,
        }
    }

    #[test]
    fn matches_exact_name_exact_path_and_globs() {
        let root = Path::new("/project");
        let matcher = IgnoreWorkspacesMatcher::compile(&[
            "services/*".to_owned(),
            "infra/cdk".to_owned(),
            "@acme/legacy-*".to_owned(),
        ]);

        assert!(matcher.matches_workspace(root, &ws(root, "services/api", "@acme/api")));
        assert!(!matcher.matches_workspace(root, &ws(root, "services/deep/worker", "worker")));
        assert!(matcher.matches_workspace(root, &ws(root, "infra/cdk", "cdk-stack")));
        assert!(matcher.matches_workspace(root, &ws(root, "packages/old", "@acme/legacy-ui")));
        assert!(!matcher.matches_workspace(root, &ws(root, "apps/web", "@acme/web")));
    }

    #[test]
    fn negation_re_includes_workspace_by_path_or_name() {
        let root = Path::new("/project");
        let matcher = IgnoreWorkspacesMatcher::compile(&[
            "services/**".to_owned(),
            "!services/gateway".to_owned(),
            "!@acme/shared".to_owned(),
        ]);

        assert!(matcher.matches_workspace(root, &ws(root, "services/api", "@acme/api")));
        assert!(!matcher.matches_workspace(root, &ws(root, "services/gateway", "@acme/gw")));
        assert!(
            !matcher.matches_workspace(root, &ws(root, "services/nested/shared", "@acme/shared"))
        );
    }

    #[test]
    fn normalizes_leading_dot_slash_and_trailing_slash() {
        let root = Path::new("/project");
        let matcher = IgnoreWorkspacesMatcher::compile(&[
            "./infra/cdk/".to_owned(),
            "./services/*/".to_owned(),
        ]);

        assert!(matcher.matches_workspace(root, &ws(root, "infra/cdk", "cdk")));
        assert!(matcher.matches_workspace(root, &ws(root, "services/api", "api")));
    }

    #[test]
    fn bind_prunes_non_nested_ignored_and_preserves_nested_kept_workspace() {
        let root = Path::new("/project");
        let matcher = IgnoreWorkspacesMatcher::compile(&[
            "services/*".to_owned(),
            "packages/**".to_owned(),
            "!packages/outer/sub".to_owned(),
        ]);

        let kept = vec![root.join("apps/web"), root.join("packages/outer/sub")];
        let ignored = vec![root.join("services/api"), root.join("packages/outer")];
        matcher.bind(root, &kept, &ignored, 2);

        assert!(matcher.has_ignored_workspaces_for(root));
        assert!(matcher.is_prunable_relative_for(root, Path::new("services/api")));
        assert!(!matcher.is_prunable_relative_for(root, Path::new("packages/outer")));
        assert!(matcher.is_ignored_relative_for(root, Path::new("services/api/src/index.ts")));
        assert!(matcher.is_ignored_relative_for(root, Path::new("packages/outer/src/index.ts")));
        assert!(
            !matcher.is_ignored_relative_for(root, Path::new("packages/outer/sub/src/index.ts"))
        );
        assert!(!matcher.is_ignored_relative_for(root, Path::new("apps/web/src/index.ts")));
        assert!(!matcher.is_ignored_relative_for(root, Path::new("src/root.ts")));
    }

    #[test]
    fn cloned_matcher_isolates_bindings_by_project_root() {
        let root_a = Path::new("/project-a");
        let root_b = Path::new("/project-b");
        let matcher_a = IgnoreWorkspacesMatcher::compile(&["packages/*".to_owned()]);
        let matcher_b = matcher_a.clone();

        matcher_a.bind(root_a, &[], &[root_a.join("packages/a")], 1);
        matcher_b.bind(root_b, &[], &[root_b.join("packages/b")], 1);

        assert!(matcher_a.is_ignored_relative_for(root_a, Path::new("packages/a/src/x.ts")));
        assert!(!matcher_a.is_ignored_relative_for(root_a, Path::new("packages/b/src/x.ts")));
        assert!(matcher_b.is_ignored_relative_for(root_b, Path::new("packages/b/src/x.ts")));
        assert!(!matcher_b.is_ignored_relative_for(root_b, Path::new("packages/a/src/x.ts")));
    }
}
