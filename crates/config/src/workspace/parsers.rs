use std::path::{Path, PathBuf};

use rustc_hash::FxHashSet;

use super::deno_json::{dir_has_package_manifest, load_member_package_manifest};
use super::diagnostics::{
    WorkspaceDiagnostic, WorkspaceDiagnosticKind, is_ignored_workspace_dir, is_skip_listed_dir,
};

/// Parse `tsconfig.json` at the project root and extract workspace-candidate
/// `references[].path` directories.
///
/// Per the TypeScript Project References spec, `path` may point at either a
/// directory containing `tsconfig.json` OR a config file directly. Workspace
/// discovery only cares about directory references because file references
/// cannot host a `package.json`. File references are already followed for
/// entry-point and alias extraction by the TypeScript plugin in
/// `core::plugins::typescript::parse_tsconfig_references`; here they are
/// skipped silently to keep the two reference-resolution sites consistent.
///
/// Returns directories that exist on disk. tsconfig.json is JSONC (comments + trailing commas).
///
/// Test-only wrapper around [`parse_tsconfig_references_with_diagnostics`] that drops
/// any emitted diagnostics. Production callers use the diagnostics-aware variant.
#[cfg(test)]
fn parse_tsconfig_references(root: &Path) -> Vec<PathBuf> {
    let mut diagnostics = Vec::new();
    parse_tsconfig_references_with_diagnostics(
        root,
        &crate::IgnorePatternSet::empty(),
        &mut diagnostics,
    )
}

/// Parse `tsconfig.json` at the project root and extract workspace-candidate
/// `references[].path` directories, surfacing parse errors and unresolved
/// references as workspace diagnostics.
///
/// Severity policy (mirrors what tsc itself does):
/// - `tsconfig.json` missing: silent (many JS-only projects have none).
/// - `tsconfig.json` exists but fails to parse as JSONC: emit
///   [`WorkspaceDiagnosticKind::MalformedTsconfig`].
/// - a config in the `extends` chain of `tsconfig.json` exists but fails to
///   parse: emit [`WorkspaceDiagnosticKind::MalformedTsconfig`] with the path
///   of that config. Without it, its path aliases and compiler options are
///   lost and imports can be misreported.
/// - `references[].path` points to an existing **file**: silent. The
///   TypeScript Project References spec allows `path` to target a config
///   file directly; the TypeScript plugin already follows these to extract
///   entry points and path aliases, so workspace discovery skips them
///   rather than misreporting them as missing directories.
/// - `references[].path` points to a path that exists as neither a directory
///   nor a file: emit
///   [`WorkspaceDiagnosticKind::TsconfigReferenceDirMissing`], filtered through
///   `ignore_patterns` so user-excluded paths stay quiet.
pub(super) fn parse_tsconfig_references_with_diagnostics(
    root: &Path,
    ignore_patterns: &crate::IgnorePatternSet,
    diagnostics: &mut Vec<WorkspaceDiagnostic>,
) -> Vec<PathBuf> {
    let tsconfig_path = root.join("tsconfig.json");
    let Some(content) = read_root_tsconfig(root) else {
        return Vec::new();
    };

    let content = content.trim_start_matches('\u{FEFF}');

    let value: serde_json::Value = match crate::jsonc::parse_to_value(content) {
        Ok(v) => v,
        Err(error) => {
            let diag = WorkspaceDiagnostic::new(
                root,
                tsconfig_path,
                WorkspaceDiagnosticKind::MalformedTsconfig {
                    error: error.to_string(),
                },
            );
            diagnostics.push(diag);
            return Vec::new();
        }
    };

    // A parent outside the root is a normal `extends` target, but its syntax
    // is not a problem of this project, so it gets no diagnostic.
    for (parent_path, error) in super::tsconfig::malformed_extends_parents(&tsconfig_path, &value)
        .into_iter()
        .filter(|(parent_path, _)| fallow_types::read_guard::is_inside_root(root, parent_path))
    {
        diagnostics.push(WorkspaceDiagnostic::new(
            root,
            parent_path,
            WorkspaceDiagnosticKind::MalformedTsconfig { error },
        ));
    }

    let Some(refs) = value.get("references").and_then(|v| v.as_array()) else {
        return Vec::new();
    };

    let canonical_root = dunce::canonicalize(root).ok();
    let mut results = Vec::new();
    for r in refs {
        let Some(raw_path) = r.get("path").and_then(|p| p.as_str()) else {
            continue;
        };
        let cleaned = raw_path.strip_prefix("./").unwrap_or(raw_path);
        let candidate = root.join(cleaned);
        // Each step must stay inside the root, so a reference that leaves
        // the root and comes back through `..` gets the same answer whether
        // the entry outside exists or not.
        if fallow_types::read_guard::is_inside_root(root, &candidate) {
            if candidate.is_dir() {
                results.push(candidate);
            }
            continue;
        }
        // Only a reference that stays inside the root, and names nothing
        // there, is a missing directory of this project. A reference outside
        // the root gets no diagnostic.
        let missing_inside = canonical_root.as_deref().is_some_and(|canonical| {
            crate::project_read::project_entry(canonical, Path::new(cleaned))
                == crate::project_read::ProjectEntry::Missing
        });
        if !missing_inside {
            continue;
        }

        let relative = candidate
            .strip_prefix(root)
            .unwrap_or(candidate.as_path())
            .to_path_buf();
        if is_ignored_workspace_dir(&relative, ignore_patterns) {
            continue;
        }

        let diag = WorkspaceDiagnostic::new(
            root,
            candidate,
            WorkspaceDiagnosticKind::TsconfigReferenceDirMissing,
        );
        diagnostics.push(diag);
    }
    results
}

/// The content of the `tsconfig.json` at `root`. A file that is missing, a
/// link that resolves outside `root`, a file that is not a regular file and
/// a very large file give `None`. Each refusal except a missing file logs a
/// warning that names the path only.
fn read_root_tsconfig(root: &Path) -> Option<String> {
    match fallow_types::read_guard::read_to_string_inside(
        root,
        Path::new("tsconfig.json"),
        fallow_types::read_guard::DEFAULT_MAX_READ_BYTES,
    ) {
        Ok(content) => Some(content),
        Err(refusal) if refusal.is_not_found() => None,
        Err(refusal) => {
            tracing::warn!("{refusal}");
            None
        }
    }
}

/// Read `compilerOptions.rootDir` of the `tsconfig.json` at the project root,
/// through its `extends` chain.
///
/// A value that the root config sets is returned as written, without a
/// leading `./` or a trailing `/`. An inherited value, and a value that
/// starts with `${configDir}`, resolves against its config folder, and is
/// returned relative to `root`, or as an absolute path when it is outside
/// `root`.
///
/// Returns `None` if the file is missing, malformed, or no config of the
/// chain sets `rootDir`.
pub fn parse_tsconfig_root_dir(root: &Path) -> Option<String> {
    let source = read_root_tsconfig(root)?;
    let tsconfig = super::MergedTsconfig::read_with_source(&root.join("tsconfig.json"), &source)?;
    let option = tsconfig.compiler_option("rootDir")?;
    let value = option.as_str()?;
    if option.origin() == tsconfig.config_dir() && !value.starts_with("${configDir}") {
        return Some(
            value
                .strip_prefix("./")
                .unwrap_or(value)
                .trim_end_matches('/')
                .to_owned(),
        );
    }
    let resolved = tsconfig.resolve_path(value, option.origin())?;
    let Ok(relative) = resolved.strip_prefix(tsconfig.config_dir()) else {
        return Some(resolved.to_string_lossy().into_owned());
    };
    if relative.as_os_str().is_empty() {
        return Some(".".to_owned());
    }
    Some(relative.to_string_lossy().replace('\\', "/"))
}

/// Expand a workspace glob pattern to matching directories.
///
/// Returns `(original_path, canonical_path)` tuples so callers can skip redundant
/// `canonicalize()` calls.
///
/// `canonical_root` is pre-computed to avoid repeated `canonicalize()` syscalls.
///
/// Test-only wrapper around [`expand_workspace_glob_with_diagnostics`] that
/// drops any glob-matched-no-package.json diagnostics. Production callers use
/// the diagnostics-aware variant.
#[cfg(test)]
fn expand_workspace_glob(
    root: &Path,
    pattern: &str,
    canonical_root: &Path,
) -> Vec<(PathBuf, PathBuf)> {
    let mut diagnostics = Vec::new();
    expand_workspace_glob_with_diagnostics(
        root,
        pattern,
        pattern,
        canonical_root,
        &crate::IgnorePatternSet::empty(),
        &mut diagnostics,
    )
}

/// Diagnostics-aware variant of `expand_workspace_glob` (the test-only
/// back-compat wrapper above).
///
/// Emits [`WorkspaceDiagnosticKind::GlobMatchedNoPackageJson`] when a glob match
/// a non-recursive glob resolves to a directory that contains no
/// `package.json`, with two filters applied first:
/// 1. The directory's leaf name is checked against [`is_skip_listed_dir`]
///    (build artifacts, tooling caches, hidden directories). pnpm/npm/yarn
///    silently filter the same set; fallow follows suit.
/// 2. The project-root-relative path is checked against `ignore_patterns`.
///    User-excluded paths produce no diagnostic.
///
/// `raw_pattern` is the user-supplied glob (e.g. `packages/*`) and goes into the
/// diagnostic's message; `expanded_pattern` is the normalized glob string used
/// for matching (e.g. `packages/*` after trailing-slash expansion).
pub(super) fn expand_workspace_glob_with_diagnostics(
    root: &Path,
    raw_pattern: &str,
    expanded_pattern: &str,
    canonical_root: &Path,
    ignore_patterns: &crate::IgnorePatternSet,
    diagnostics: &mut Vec<WorkspaceDiagnostic>,
) -> Vec<(PathBuf, PathBuf)> {
    if expanded_pattern.contains("**") {
        return expand_recursive_workspace_pattern(
            root,
            raw_pattern,
            expanded_pattern,
            canonical_root,
        );
    }

    match crate::glob_validation::expand_disk_glob(root, expanded_pattern) {
        Some(paths) => {
            use rayon::prelude::*;
            // A glob such as `packages/*` matches hundreds of directories in a
            // large monorepo. The probes of each match run in parallel, and the
            // matches are then handled in glob order.
            let paths: Vec<PathBuf> = paths.filter_map(Result::ok).collect();
            let probes: Vec<GlobbedDirProbe> = paths
                .into_par_iter()
                .map(|path| GlobbedDirProbe::new(path, canonical_root))
                .collect();
            let mut results = Vec::new();
            for probe in probes {
                collect_globbed_workspace_dir(
                    probe,
                    &mut GlobbedWorkspaceContext {
                        root,
                        raw_pattern,
                        canonical_root,
                        ignore_patterns,
                        results: &mut results,
                        diagnostics,
                    },
                );
            }
            results
        }
        None => {
            tracing::warn!("invalid workspace glob pattern '{raw_pattern}'");
            Vec::new()
        }
    }
}

/// The file system facts of one non-recursive glob match.
enum GlobbedDirProbe {
    /// Not a directory, below `node_modules`, or not inside the project root.
    Skipped,
    /// A directory inside the project root, with its canonical path and
    /// whether it holds a package manifest.
    Member {
        path: PathBuf,
        canonical: PathBuf,
        has_manifest: bool,
    },
}

impl GlobbedDirProbe {
    /// A match that does not resolve inside the project root is skipped
    /// before a probe of its content.
    fn new(path: PathBuf, canonical_root: &Path) -> Self {
        if !path.is_dir() || path.components().any(|c| c.as_os_str() == "node_modules") {
            return Self::Skipped;
        }
        let Some(canonical) = dunce::canonicalize(&path)
            .ok()
            .filter(|cp| cp.starts_with(canonical_root))
        else {
            return Self::Skipped;
        };
        let has_manifest = dir_has_package_manifest(&path);
        Self::Member {
            path,
            canonical,
            has_manifest,
        }
    }
}

struct GlobbedWorkspaceContext<'a, 'b> {
    root: &'a Path,
    raw_pattern: &'a str,
    canonical_root: &'a Path,
    ignore_patterns: &'a crate::IgnorePatternSet,
    results: &'b mut Vec<(PathBuf, PathBuf)>,
    diagnostics: &'b mut Vec<WorkspaceDiagnostic>,
}

/// Process one non-recursive glob match: keep package directories, recover named
/// packages under a bare grouping directory, or emit a no-package.json
/// diagnostic. See issue #842 for the recovery path.
///
/// A match that does not resolve inside the project root is skipped before
/// a probe of its content, so a match behind a link out of the project gives
/// no diagnostic and no recovered package.
fn collect_globbed_workspace_dir(
    probe: GlobbedDirProbe,
    ctx: &mut GlobbedWorkspaceContext<'_, '_>,
) {
    let GlobbedDirProbe::Member {
        path,
        canonical: cp,
        has_manifest,
    } = probe
    else {
        return;
    };
    if has_manifest {
        ctx.results.push((path, cp));
        return;
    }
    let recovered = recover_nested_packages(&path, ctx.canonical_root, ctx.ignore_patterns);
    if recovered.is_empty() {
        maybe_emit_glob_no_pkg_diag(
            ctx.root,
            ctx.raw_pattern,
            &path,
            ctx.ignore_patterns,
            ctx.diagnostics,
        );
    } else {
        let raw_pattern = ctx.raw_pattern;
        // The user's glob is one level too shallow: it named the bare grouping
        // directory, not the package below it. Recovery keeps the deep package
        // discovered, but nudge the user toward the glob the package manager
        // itself would need.
        tracing::debug!(
            "workspace glob '{raw_pattern}' matched '{}' which has no package.json/deno.json; \
             recovered {} nested package(s) one level down. Consider '{raw_pattern}/*' \
             so package managers resolve them as workspace members too.",
            path.display(),
            recovered.len()
        );
        ctx.results.extend(recovered);
    }
}

/// Descend one level into a glob-matched directory that has no `package.json`
/// of its own and recover any immediate child that is a real, named package.
///
/// This handles the common `packages/<group>/<pkg>` layout where the root
/// declares a one-level glob like `packages/*`: the glob matches the bare
/// grouping directory (`packages/themes`), which has no manifest, so the deeper
/// real package (`packages/themes/my-theme`) is never discovered and every file
/// beneath it is misattributed to the project root, producing false
/// `unlisted-dependencies`. See issue #842.
///
/// Recovery is conservative to avoid sweeping in non-packages: children are
/// skipped when their leaf name is in the conventional skip list (build output,
/// caches, hidden dirs) or `node_modules`, when their project-root-relative path
/// matches the user's `ignore_patterns` (so a path the user excluded via
/// `ignorePatterns` is a reliable opt-out and is never recovered), and a child
/// is only registered when its `package.json` loads AND declares a `name` (so
/// fixtures, build artifacts, and `__mocks__` manifests without a name are not
/// treated as workspaces). Descends exactly one level: deeper
/// `packages/<group>/<sub>/<pkg>` layouts are intentionally out of scope and
/// should use a recursive (`**`) glob. Returns `(path, canonical_path)` pairs in
/// the same shape as the glob expander.
fn recover_nested_packages(
    path: &Path,
    canonical_root: &Path,
    ignore_patterns: &crate::IgnorePatternSet,
) -> Vec<(PathBuf, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(path) else {
        return Vec::new();
    };
    let mut recovered = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        let child = entry.path();
        if !child.is_dir() {
            continue;
        }
        let leaf = entry.file_name();
        let leaf = leaf.to_string_lossy();
        if leaf == "node_modules" || is_skip_listed_dir(&leaf) {
            continue;
        }
        let Some(cp) = dunce::canonicalize(&child)
            .ok()
            .filter(|cp| cp.starts_with(canonical_root))
        else {
            continue;
        };
        // Honor the user's `ignorePatterns`: a recovered child the user already
        // excluded must not be registered as a workspace (mirrors the
        // suppression contract on the normal no-package-json glob path).
        let relative = cp.strip_prefix(canonical_root).unwrap_or(cp.as_path());
        if is_ignored_workspace_dir(relative, ignore_patterns) {
            continue;
        }
        // Gate on a real, named package so fixtures / build output / mock
        // manifests under the grouping directory are not registered.
        let Ok(Some((_name, pkg, _deps))) = load_member_package_manifest(&child) else {
            continue;
        };
        if pkg.name.is_none() {
            continue;
        }
        recovered.push((child, cp));
    }
    recovered
}

/// Emit a `glob-matched-no-package-json` diagnostic if the path is neither
/// in the conventional skip list nor in the user `ignorePatterns`.
///
/// Path normalisation: macOS canonicalises `/tmp/<repo>` to
/// `/private/tmp/<repo>`. If `root` was supplied as the canonical form (the
/// CLI prints `/private/...` in `loaded config:` confirming this) but the
/// `glob::glob` paths use the symlinked `/tmp/...` form, a naive
/// `path.strip_prefix(root)` falls through to the full absolute path and the
/// `ignorePatterns` check misses. Canonicalise both before stripping so the
/// suppression contract holds end-to-end.
fn maybe_emit_glob_no_pkg_diag(
    root: &Path,
    raw_pattern: &str,
    path: &Path,
    ignore_patterns: &crate::IgnorePatternSet,
    diagnostics: &mut Vec<WorkspaceDiagnostic>,
) {
    let leaf = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if is_skip_listed_dir(&leaf) {
        return;
    }
    let canonical_root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let canonical_path = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let relative = canonical_path
        .strip_prefix(&canonical_root)
        .unwrap_or(canonical_path.as_path())
        .to_path_buf();
    if is_ignored_workspace_dir(&relative, ignore_patterns) {
        return;
    }
    let diag = WorkspaceDiagnostic::new(
        root,
        path.to_path_buf(),
        WorkspaceDiagnosticKind::GlobMatchedNoPackageJson {
            pattern: raw_pattern.to_string(),
        },
    );
    diagnostics.push(diag);
}

/// The directory segments of `pattern` before its first segment that has a
/// glob character. The recursive walk starts there.
fn literal_dir_prefix(pattern: &str) -> &str {
    let Some(meta) = pattern.find(['*', '?', '[', '{']) else {
        return pattern;
    };
    pattern[..meta]
        .rfind('/')
        .map_or("", |slash| &pattern[..slash])
}

/// Expand a recursive workspace glob pattern (containing `**`) by walking the
/// directory tree manually, pruning `node_modules` during traversal.
///
/// This avoids the `glob` crate's O(n) expansion where n includes all files
/// inside `node_modules/` (catastrophic with pnpm's deep symlink trees).
///
/// A matched directory without a package manifest gives no diagnostic. pnpm
/// skips such a directory when it expands `**`, and with `packages/**` every
/// source directory below a workspace matches.
fn expand_recursive_workspace_pattern(
    root: &Path,
    raw_pattern: &str,
    expanded_pattern: &str,
    canonical_root: &Path,
) -> Vec<(PathBuf, PathBuf)> {
    let pattern = crate::glob_validation::normalize_path_pattern(expanded_pattern);
    let Some(matcher) = crate::glob_validation::compile_path_glob(pattern)
        .ok()
        .and_then(|glob| crate::glob_validation::try_compile_matcher(&glob).ok())
    else {
        tracing::warn!("invalid workspace glob pattern '{raw_pattern}'");
        return Vec::new();
    };

    // pnpm reads `**` as zero or more folders, so `pkgs/**` also matches
    // `pkgs` itself. The glob needs at least one folder for a trailing `**`,
    // so the pattern without that segment matches the zero-folder case.
    let zero_depth_matcher = pattern
        .strip_suffix("/**")
        .and_then(|prefix| crate::glob_validation::compile_path_glob(prefix).ok())
        .and_then(|glob| crate::glob_validation::try_compile_matcher(&glob).ok());

    let base_dir: PathBuf = root
        .join(literal_dir_prefix(pattern))
        .components()
        .collect();

    let mut results = Vec::new();
    let mut input = WorkspaceDirWalkInput {
        matcher: &matcher,
        zero_depth_matcher: zero_depth_matcher.as_ref(),
        root,
        canonical_root,
        results: &mut results,
    };
    if base_dir.is_dir() {
        collect_matched_workspace_dir(&base_dir, &mut input);
    }
    if let Ok(canonical_base) = dunce::canonicalize(&base_dir)
        && canonical_base.starts_with(canonical_root)
    {
        let mut walk = WorkspaceDirWalk {
            canonical_base: &canonical_base,
            visited: FxHashSet::from_iter([canonical_base.clone()]),
        };
        walk_workspace_dirs(&base_dir, &canonical_base, &mut walk, &mut input);
    }
    results
}

/// Borrowed inputs of the recursive workspace directory walk.
struct WorkspaceDirWalkInput<'a> {
    matcher: &'a crate::PathMatcher,
    zero_depth_matcher: Option<&'a crate::PathMatcher>,
    root: &'a Path,
    canonical_root: &'a Path,
    results: &'a mut Vec<(PathBuf, PathBuf)>,
}

/// The folders that the recursive workspace walk has entered, by real path.
struct WorkspaceDirWalk<'a> {
    canonical_base: &'a Path,
    visited: FxHashSet<PathBuf>,
}

/// Recursively walk directories, skipping `node_modules` and `.git`, collecting
/// directories that match the glob pattern and contain a package manifest.
///
/// `canonical_dir` is the real path of `dir`. The walk enters each real
/// folder once. It does not enter a link whose target is outside the project
/// root, inside the walked base folder (the walk reaches that target through
/// its real path), or the base folder or a folder above it, so a link loop or
/// a link out of the project does not take the walk with it.
fn walk_workspace_dirs(
    dir: &Path,
    canonical_dir: &Path,
    walk: &mut WorkspaceDirWalk<'_>,
    input: &mut WorkspaceDirWalkInput<'_>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    // Sorted entries keep the first path to each real folder stable.
    let mut entries: Vec<std::fs::DirEntry> = entries.flatten().collect();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name();
        if name == "node_modules" || name == ".git" {
            continue;
        }
        collect_matched_workspace_dir(&path, input);
        let is_link = entry.file_type().is_ok_and(|kind| kind.is_symlink());
        let canonical_child = if is_link {
            match dunce::canonicalize(&path) {
                Ok(target)
                    if target.starts_with(input.canonical_root)
                        && !target.starts_with(walk.canonical_base)
                        && !walk.canonical_base.starts_with(&target) =>
                {
                    target
                }
                _ => continue,
            }
        } else {
            canonical_dir.join(&name)
        };
        if walk.visited.insert(canonical_child.clone()) {
            walk_workspace_dirs(&path, &canonical_child, walk, input);
        }
    }
}

/// Collect `path` when the pattern matches it and it has a package manifest
/// inside the project root.
fn collect_matched_workspace_dir(path: &Path, input: &mut WorkspaceDirWalkInput<'_>) {
    let Ok(relative) = path.strip_prefix(input.root) else {
        return;
    };
    let relative = relative.to_string_lossy().replace('\\', "/");
    if relative.is_empty() {
        return;
    }
    let matches = input.matcher.is_match(relative.as_str())
        || input
            .zero_depth_matcher
            .is_some_and(|matcher| matcher.is_match(relative.as_str()));
    if matches
        && dir_has_package_manifest(path)
        && let Ok(cp) = dunce::canonicalize(path)
        && cp.starts_with(input.canonical_root)
    {
        input.results.push((path.to_path_buf(), cp));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference_diagnostics(root: &Path) -> (Vec<PathBuf>, Vec<WorkspaceDiagnostic>) {
        let mut diagnostics = Vec::new();
        let refs = parse_tsconfig_references_with_diagnostics(
            root,
            &crate::IgnorePatternSet::empty(),
            &mut diagnostics,
        );
        (refs, diagnostics)
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_tsconfig_link_out_of_the_root_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(
            dir.path().join("tsconfig.json"),
            r#"{ "references": [{ "path": "./other-project-name" }] }"#,
        )
        .unwrap();
        std::os::unix::fs::symlink(dir.path().join("tsconfig.json"), root.join("tsconfig.json"))
            .unwrap();

        let (refs, diagnostics) = reference_diagnostics(&root);
        assert!(refs.is_empty(), "{refs:?}");
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_reference_with_a_dot_dot_after_a_link_gets_no_diagnostic() {
        let dir = tempfile::tempdir().unwrap();
        let outer = dunce::canonicalize(dir.path()).unwrap();
        let root = outer.join("project");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::os::unix::fs::symlink(&root, root.join("sub/home")).unwrap();
        std::fs::write(
            root.join("tsconfig.json"),
            r#"{ "references": [{ "path": "./sub/home/../../missing-sibling" }] }"#,
        )
        .unwrap();

        let (_, diagnostics) = reference_diagnostics(&root);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn references_and_extends_outside_the_root_get_no_diagnostic() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(dir.path().join("base.json"), "{ not json").unwrap();
        std::fs::write(
            root.join("tsconfig.json"),
            r#"{ "extends": "../base.json",
                 "references": [{ "path": "../missing-sibling" }, { "path": "./missing-inside" }] }"#,
        )
        .unwrap();

        let (_, diagnostics) = reference_diagnostics(&root);
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        assert!(
            diagnostics[0].path.ends_with("missing-inside"),
            "{diagnostics:?}"
        );
    }

    #[test]
    fn tsconfig_references_from_dir() {
        let temp_dir = std::env::temp_dir().join("fallow-test-tsconfig-refs");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(temp_dir.join("packages/core")).unwrap();
        std::fs::create_dir_all(temp_dir.join("packages/ui")).unwrap();

        std::fs::write(
            temp_dir.join("tsconfig.json"),
            r#"{
                "references": [
                    {"path": "./packages/core"},
                    {"path": "./packages/ui"},
                ],
            }"#,
        )
        .unwrap();

        let refs = parse_tsconfig_references(&temp_dir);
        assert_eq!(refs.len(), 2);
        assert!(refs.iter().any(|p| p.ends_with("packages/core")));
        assert!(refs.iter().any(|p| p.ends_with("packages/ui")));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    /// Windows applies `..` by text before it opens a path, so the case
    /// exists on Unix only.
    #[test]
    #[cfg(unix)]
    fn tsconfig_reference_that_leaves_and_reenters_the_root_is_not_a_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("proj");
        std::fs::create_dir_all(root.join("pkg")).unwrap();
        std::fs::write(
            root.join("tsconfig.json"),
            r#"{ "references": [{ "path": "../other/../proj/pkg" }] }"#,
        )
        .unwrap();
        let missing = parse_tsconfig_references(&root);
        std::fs::create_dir_all(dir.path().join("other")).unwrap();
        assert_eq!(parse_tsconfig_references(&root), missing);
        assert!(missing.is_empty());
    }

    #[test]
    fn tsconfig_references_no_file() {
        let refs = parse_tsconfig_references(std::path::Path::new("/nonexistent"));
        assert!(refs.is_empty());
    }

    #[test]
    fn tsconfig_references_no_references_field() {
        let temp_dir = std::env::temp_dir().join("fallow-test-tsconfig-no-refs");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();

        std::fs::write(
            temp_dir.join("tsconfig.json"),
            r#"{"compilerOptions": {"strict": true}}"#,
        )
        .unwrap();

        let refs = parse_tsconfig_references(&temp_dir);
        assert!(refs.is_empty());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn tsconfig_references_skips_nonexistent_dirs() {
        let temp_dir = std::env::temp_dir().join("fallow-test-tsconfig-missing-dir");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(temp_dir.join("packages/core")).unwrap();

        std::fs::write(
            temp_dir.join("tsconfig.json"),
            r#"{"references": [{"path": "./packages/core"}, {"path": "./packages/missing"}]}"#,
        )
        .unwrap();

        let refs = parse_tsconfig_references(&temp_dir);
        assert_eq!(refs.len(), 1);
        assert!(refs[0].ends_with("packages/core"));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn tsconfig_references_skip_file_paths_silently() {
        let temp_dir = std::env::temp_dir().join("fallow-test-tsconfig-file-refs");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(temp_dir.join("build")).unwrap();
        std::fs::create_dir_all(temp_dir.join("dist/types")).unwrap();
        std::fs::create_dir_all(temp_dir.join("packages/foo")).unwrap();

        std::fs::write(
            temp_dir.join("build/tsconfig.app.json"),
            r#"{"compilerOptions": {}}"#,
        )
        .unwrap();
        std::fs::write(
            temp_dir.join("dist/types/index.d.json"),
            r#"{"compilerOptions": {}}"#,
        )
        .unwrap();
        std::fs::write(
            temp_dir.join("packages/foo/tsconfig.lib.json"),
            r#"{"compilerOptions": {}}"#,
        )
        .unwrap();
        std::fs::write(
            temp_dir.join("tsconfig.base.json"),
            r#"{"compilerOptions": {}}"#,
        )
        .unwrap();

        std::fs::write(
            temp_dir.join("tsconfig.json"),
            r#"{
                "references": [
                    {"path": "./build/tsconfig.app.json"},
                    {"path": "./dist/types/index.d.json"},
                    {"path": "./packages/foo/tsconfig.lib.json"},
                    {"path": "./tsconfig.base.json"}
                ]
            }"#,
        )
        .unwrap();

        let mut diagnostics = Vec::new();
        let refs = parse_tsconfig_references_with_diagnostics(
            &temp_dir,
            &crate::IgnorePatternSet::empty(),
            &mut diagnostics,
        );

        assert!(
            refs.is_empty(),
            "file references at any path should not be workspace candidates; got: {refs:?}"
        );
        assert!(
            diagnostics.is_empty(),
            "file references must not trigger TsconfigReferenceDirMissing; got: {diagnostics:?}"
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn tsconfig_references_mixed_file_and_dir() {
        let temp_dir = std::env::temp_dir().join("fallow-test-tsconfig-mixed-refs");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(temp_dir.join("packages/core")).unwrap();
        std::fs::create_dir_all(temp_dir.join("apps/web")).unwrap();
        std::fs::write(
            temp_dir.join("tsconfig.shared.json"),
            r#"{"compilerOptions": {}}"#,
        )
        .unwrap();
        std::fs::write(
            temp_dir.join("apps/web/tsconfig.json"),
            r#"{"compilerOptions": {}}"#,
        )
        .unwrap();

        std::fs::write(
            temp_dir.join("tsconfig.json"),
            r#"{
                "references": [
                    {"path": "./packages/core"},
                    {"path": "./tsconfig.shared.json"},
                    {"path": "./apps/web/tsconfig.json"}
                ]
            }"#,
        )
        .unwrap();

        let mut diagnostics = Vec::new();
        let refs = parse_tsconfig_references_with_diagnostics(
            &temp_dir,
            &crate::IgnorePatternSet::empty(),
            &mut diagnostics,
        );

        assert_eq!(
            refs.len(),
            1,
            "only the directory reference should be returned"
        );
        assert!(refs[0].ends_with("packages/core"));
        assert!(
            diagnostics.is_empty(),
            "file references must not trigger diagnostics; got: {diagnostics:?}"
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn tsconfig_references_malformed_json() {
        let temp_dir = std::env::temp_dir().join("fallow-test-tsconfig-malformed");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();

        std::fs::write(
            temp_dir.join("tsconfig.json"),
            r"{ this is not valid json at all",
        )
        .unwrap();

        let refs = parse_tsconfig_references(&temp_dir);
        assert!(refs.is_empty());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn malformed_extends_parent_emits_malformed_tsconfig_diagnostic() {
        let temp_dir = tempfile::tempdir().unwrap();
        let root = temp_dir.path();
        std::fs::write(
            root.join("tsconfig.json"),
            r#"{ "extends": "./base.json" }"#,
        )
        .unwrap();
        std::fs::write(
            root.join("base.json"),
            r#"{ "compilerOptions": { "baseUrl": "." "paths": { "@/*": ["src/*"] } } }"#,
        )
        .unwrap();

        let mut diagnostics = Vec::new();
        parse_tsconfig_references_with_diagnostics(
            root,
            &crate::IgnorePatternSet::empty(),
            &mut diagnostics,
        );

        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        let diag = &diagnostics[0];
        assert_eq!(
            diag.path.file_name(),
            Some(std::ffi::OsStr::new("base.json"))
        );
        assert!(
            matches!(
                &diag.kind,
                WorkspaceDiagnosticKind::MalformedTsconfig { error } if !error.is_empty()
            ),
            "{diag:?}"
        );
    }

    #[test]
    fn healthy_extends_chain_emits_no_diagnostic() {
        let temp_dir = tempfile::tempdir().unwrap();
        let root = temp_dir.path();
        std::fs::create_dir_all(root.join("configs")).unwrap();
        std::fs::write(
            root.join("tsconfig.json"),
            r#"{ "extends": ["./configs/base", "./configs/strict.json"], }"#,
        )
        .unwrap();
        std::fs::write(
            root.join("configs/base.json"),
            "{ // shared\n \"extends\": \"./strict.json\", }",
        )
        .unwrap();
        std::fs::write(
            root.join("configs/strict.json"),
            r#"{ "extends": "../tsconfig.json" }"#,
        )
        .unwrap();

        let mut diagnostics = Vec::new();
        parse_tsconfig_references_with_diagnostics(
            root,
            &crate::IgnorePatternSet::empty(),
            &mut diagnostics,
        );

        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn malformed_grandparent_in_array_extends_is_reported() {
        let temp_dir = tempfile::tempdir().unwrap();
        let root = temp_dir.path();
        std::fs::write(
            root.join("tsconfig.json"),
            r#"{ "extends": ["./ok.json", "./mid.json"] }"#,
        )
        .unwrap();
        std::fs::write(root.join("ok.json"), "{}").unwrap();
        std::fs::write(root.join("mid.json"), r#"{ "extends": "./bad" }"#).unwrap();
        std::fs::write(root.join("bad.json"), "{ compilerOptions: {} }").unwrap();

        let mut diagnostics = Vec::new();
        parse_tsconfig_references_with_diagnostics(
            root,
            &crate::IgnorePatternSet::empty(),
            &mut diagnostics,
        );

        let names: Vec<_> = diagnostics
            .iter()
            .filter_map(|diag| diag.path.file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsStr::new("bad.json")]);
    }

    #[test]
    fn tsconfig_references_empty_array() {
        let temp_dir = std::env::temp_dir().join("fallow-test-tsconfig-empty-refs");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();

        std::fs::write(temp_dir.join("tsconfig.json"), r#"{"references": []}"#).unwrap();

        let refs = parse_tsconfig_references(&temp_dir);
        assert!(refs.is_empty());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn expand_workspace_glob_exact_path() {
        let temp_dir = std::env::temp_dir().join("fallow-test-expand-exact");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(temp_dir.join("packages/core")).unwrap();
        std::fs::write(
            temp_dir.join("packages/core/package.json"),
            r#"{"name": "core"}"#,
        )
        .unwrap();

        let canonical_root = dunce::canonicalize(&temp_dir).unwrap();
        let results = expand_workspace_glob(&temp_dir, "packages/core", &canonical_root);
        assert_eq!(results.len(), 1);
        assert!(results[0].0.ends_with("packages/core"));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn expand_workspace_glob_star() {
        let temp_dir = std::env::temp_dir().join("fallow-test-expand-star");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(temp_dir.join("packages/a")).unwrap();
        std::fs::create_dir_all(temp_dir.join("packages/b")).unwrap();
        std::fs::create_dir_all(temp_dir.join("packages/c")).unwrap();
        std::fs::write(temp_dir.join("packages/a/package.json"), r#"{"name": "a"}"#).unwrap();
        std::fs::write(temp_dir.join("packages/b/package.json"), r#"{"name": "b"}"#).unwrap();

        let canonical_root = dunce::canonicalize(&temp_dir).unwrap();
        let results = expand_workspace_glob(&temp_dir, "packages/*", &canonical_root);
        assert_eq!(results.len(), 2);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn expand_workspace_glob_star_under_a_root_with_glob_characters() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("app [1]");
        std::fs::create_dir_all(root.join("packages/a")).unwrap();
        std::fs::write(root.join("packages/a/package.json"), r#"{"name": "a"}"#).unwrap();

        let canonical_root = dunce::canonicalize(&root).unwrap();
        let results = expand_workspace_glob(&root, "packages/*", &canonical_root);
        assert_eq!(results.len(), 1);
    }

    #[test]
    fn expand_workspace_glob_nested() {
        let temp_dir = std::env::temp_dir().join("fallow-test-expand-nested");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(temp_dir.join("packages/scope/a")).unwrap();
        std::fs::create_dir_all(temp_dir.join("packages/scope/b")).unwrap();
        std::fs::write(
            temp_dir.join("packages/scope/a/package.json"),
            r#"{"name": "@scope/a"}"#,
        )
        .unwrap();
        std::fs::write(
            temp_dir.join("packages/scope/b/package.json"),
            r#"{"name": "@scope/b"}"#,
        )
        .unwrap();

        let canonical_root = dunce::canonicalize(&temp_dir).unwrap();
        let results = expand_workspace_glob(&temp_dir, "packages/**/*", &canonical_root);
        assert_eq!(results.len(), 2);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn tsconfig_root_dir_extracted() {
        let temp_dir = std::env::temp_dir().join("fallow-test-tsconfig-rootdir");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();

        std::fs::write(
            temp_dir.join("tsconfig.json"),
            r#"{ "compilerOptions": { "rootDir": "./src" } }"#,
        )
        .unwrap();

        assert_eq!(parse_tsconfig_root_dir(&temp_dir), Some("src".to_string()));
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn tsconfig_root_dir_lib() {
        let temp_dir = std::env::temp_dir().join("fallow-test-tsconfig-rootdir-lib");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();

        std::fs::write(
            temp_dir.join("tsconfig.json"),
            r#"{ "compilerOptions": { "rootDir": "lib/" } }"#,
        )
        .unwrap();

        assert_eq!(parse_tsconfig_root_dir(&temp_dir), Some("lib".to_string()));
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn tsconfig_root_dir_missing_field() {
        let temp_dir = std::env::temp_dir().join("fallow-test-tsconfig-rootdir-nofield");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();

        std::fs::write(
            temp_dir.join("tsconfig.json"),
            r#"{ "compilerOptions": { "strict": true } }"#,
        )
        .unwrap();

        assert_eq!(parse_tsconfig_root_dir(&temp_dir), None);
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn tsconfig_root_dir_no_file() {
        assert_eq!(parse_tsconfig_root_dir(Path::new("/nonexistent")), None);
    }

    #[test]
    fn tsconfig_root_dir_with_comments() {
        let temp_dir = std::env::temp_dir().join("fallow-test-tsconfig-rootdir-comments");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();

        std::fs::write(
            temp_dir.join("tsconfig.json"),
            "{\n  // Root directory\n  \"compilerOptions\": { \"rootDir\": \"app\" }\n}",
        )
        .unwrap();

        assert_eq!(parse_tsconfig_root_dir(&temp_dir), Some("app".to_string()));
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn tsconfig_root_dir_dot_value() {
        let temp_dir = std::env::temp_dir().join("fallow-test-tsconfig-rootdir-dot");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();

        std::fs::write(
            temp_dir.join("tsconfig.json"),
            r#"{ "compilerOptions": { "rootDir": "." } }"#,
        )
        .unwrap();

        assert_eq!(parse_tsconfig_root_dir(&temp_dir), Some(".".to_string()));
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn tsconfig_root_dir_parent_traversal() {
        let temp_dir = std::env::temp_dir().join("fallow-test-tsconfig-rootdir-parent");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();

        std::fs::write(
            temp_dir.join("tsconfig.json"),
            r#"{ "compilerOptions": { "rootDir": "../other" } }"#,
        )
        .unwrap();

        assert_eq!(
            parse_tsconfig_root_dir(&temp_dir),
            Some("../other".to_string())
        );
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn expand_workspace_glob_no_matches() {
        let temp_dir = std::env::temp_dir().join("fallow-test-expand-nomatch");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();

        let canonical_root = dunce::canonicalize(&temp_dir).unwrap();
        let results = expand_workspace_glob(&temp_dir, "nonexistent/*", &canonical_root);
        assert!(results.is_empty());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn tsconfig_root_dir_with_config_dir_token() {
        let temp = tempfile::tempdir().expect("temporary folder");
        std::fs::write(
            temp.path().join("tsconfig.json"),
            r#"{"compilerOptions":{"rootDir":"${configDir}/app"}}"#,
        )
        .unwrap();

        assert_eq!(
            parse_tsconfig_root_dir(temp.path()),
            Some("app".to_string())
        );
    }

    #[test]
    fn tsconfig_root_dir_with_trailing_commas() {
        let temp_dir = std::env::temp_dir().join("fallow-test-rootdir-trailing-comma");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();

        std::fs::write(
            temp_dir.join("tsconfig.json"),
            "{\n  \"compilerOptions\": {\n    \"rootDir\": \"app\",\n  },\n}",
        )
        .unwrap();

        assert_eq!(parse_tsconfig_root_dir(&temp_dir), Some("app".to_string()));
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn expand_workspace_glob_trailing_slash() {
        let temp_dir = std::env::temp_dir().join("fallow-test-expand-trailing");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(temp_dir.join("packages/a")).unwrap();
        std::fs::write(temp_dir.join("packages/a/package.json"), r#"{"name": "a"}"#).unwrap();

        let canonical_root = dunce::canonicalize(&temp_dir).unwrap();
        let results = expand_workspace_glob(&temp_dir, "packages/*", &canonical_root);
        assert_eq!(results.len(), 1);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn expand_workspace_glob_excludes_node_modules() {
        let temp_dir = std::env::temp_dir().join("fallow-test-expand-no-nodemod");
        let _ = std::fs::remove_dir_all(&temp_dir);

        let nm_pkg = temp_dir.join("packages/foo/node_modules/bar");
        std::fs::create_dir_all(&nm_pkg).unwrap();
        std::fs::write(nm_pkg.join("package.json"), r#"{"name":"bar"}"#).unwrap();

        let ws_pkg = temp_dir.join("packages/foo");
        std::fs::write(ws_pkg.join("package.json"), r#"{"name":"foo"}"#).unwrap();

        let canonical_root = dunce::canonicalize(&temp_dir).unwrap();
        let results = expand_workspace_glob(&temp_dir, "packages/**", &canonical_root);

        assert!(results.iter().any(|(_orig, canon)| {
            canon
                .to_string_lossy()
                .replace('\\', "/")
                .contains("packages/foo")
                && !canon.to_string_lossy().contains("node_modules")
        }));
        assert!(
            !results
                .iter()
                .any(|(_, cp)| cp.to_string_lossy().contains("node_modules"))
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn expand_workspace_glob_skips_dirs_without_pkg() {
        let temp_dir = std::env::temp_dir().join("fallow-test-expand-no-pkg");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(temp_dir.join("packages/with-pkg")).unwrap();
        std::fs::create_dir_all(temp_dir.join("packages/without-pkg")).unwrap();
        std::fs::write(
            temp_dir.join("packages/with-pkg/package.json"),
            r#"{"name": "with"}"#,
        )
        .unwrap();

        let canonical_root = dunce::canonicalize(&temp_dir).unwrap();
        let results = expand_workspace_glob(&temp_dir, "packages/*", &canonical_root);
        assert_eq!(results.len(), 1);
        assert!(
            results[0]
                .0
                .to_string_lossy()
                .replace('\\', "/")
                .ends_with("packages/with-pkg")
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn expand_workspace_glob_recovers_nested_package_under_bare_intermediate() {
        // Reporter layout (issue #842): root glob `packages/*` matches the bare
        // grouping dir `packages/themes` (no package.json); the real package is
        // one level deeper at `packages/themes/my-theme`. A nameless manifest and
        // a non-package dir under the same grouping dir must NOT be recovered.
        let temp_dir = std::env::temp_dir().join("fallow-test-expand-nested-recover");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(temp_dir.join("packages/themes/my-theme")).unwrap();
        std::fs::create_dir_all(temp_dir.join("packages/themes/no-name")).unwrap();
        std::fs::create_dir_all(temp_dir.join("packages/themes/just-src")).unwrap();
        std::fs::write(
            temp_dir.join("packages/themes/my-theme/package.json"),
            r#"{"name": "my-theme", "dependencies": {"react": "^18"}}"#,
        )
        .unwrap();
        // Nameless manifest: must be rejected (fixtures / build output shape).
        std::fs::write(
            temp_dir.join("packages/themes/no-name/package.json"),
            r#"{"private": true}"#,
        )
        .unwrap();
        // `just-src` has no package.json at all: nothing to recover.

        let canonical_root = dunce::canonicalize(&temp_dir).unwrap();
        let results = expand_workspace_glob(&temp_dir, "packages/*", &canonical_root);

        let names: Vec<String> = results
            .iter()
            .map(|(p, _)| p.to_string_lossy().replace('\\', "/"))
            .collect();
        assert_eq!(
            results.len(),
            1,
            "only the named nested package should be recovered, got {names:?}"
        );
        assert!(
            names[0].ends_with("packages/themes/my-theme"),
            "recovered path should be the deep named package, got {names:?}"
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn expand_workspace_glob_recovery_honors_ignore_patterns() {
        // A nested package the user excluded via `ignorePatterns` must NOT be
        // recovered, so `ignorePatterns` stays a reliable opt-out. See issue #842.
        let temp_dir = std::env::temp_dir().join("fallow-test-recover-ignore");
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(temp_dir.join("packages/themes/my-theme")).unwrap();
        std::fs::write(
            temp_dir.join("packages/themes/my-theme/package.json"),
            r#"{"name": "my-theme"}"#,
        )
        .unwrap();

        let canonical_root = dunce::canonicalize(&temp_dir).unwrap();
        let mut builder = globset::GlobSetBuilder::new();
        builder.add(globset::Glob::new("packages/themes/my-theme").unwrap());
        let ignore = crate::IgnorePatternSet::from(builder.build().unwrap());
        let mut diagnostics = Vec::new();
        let results = expand_workspace_glob_with_diagnostics(
            &temp_dir,
            "packages/*",
            "packages/*",
            &canonical_root,
            &ignore,
            &mut diagnostics,
        );
        assert!(
            results.is_empty(),
            "an ignored nested package must not be recovered, got {results:?}"
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn expand_recursive_glob_prunes_node_modules() {
        let temp_dir = std::env::temp_dir().join("fallow-test-expand-recursive-prune");
        let _ = std::fs::remove_dir_all(&temp_dir);

        std::fs::create_dir_all(temp_dir.join("packages/app")).unwrap();
        std::fs::write(
            temp_dir.join("packages/app/package.json"),
            r#"{"name": "app"}"#,
        )
        .unwrap();
        std::fs::create_dir_all(temp_dir.join("packages/lib")).unwrap();
        std::fs::write(
            temp_dir.join("packages/lib/package.json"),
            r#"{"name": "lib"}"#,
        )
        .unwrap();

        let nm_dep = temp_dir.join("packages/app/node_modules/dep");
        std::fs::create_dir_all(&nm_dep).unwrap();
        std::fs::write(nm_dep.join("package.json"), r#"{"name": "dep"}"#).unwrap();

        let canonical_root = dunce::canonicalize(&temp_dir).unwrap();
        let results = expand_workspace_glob(&temp_dir, "packages/**/*", &canonical_root);

        let found_names: Vec<String> = results
            .iter()
            .map(|(orig, _)| orig.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert!(
            found_names.contains(&"app".to_string()),
            "should find packages/app"
        );
        assert!(
            found_names.contains(&"lib".to_string()),
            "should find packages/lib"
        );
        assert!(
            !results
                .iter()
                .any(|(_, cp)| cp.to_string_lossy().contains("node_modules")),
            "should NOT include packages inside node_modules"
        );
        assert_eq!(
            results.len(),
            2,
            "should find exactly 2 workspace packages (node_modules pruned)"
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn expand_recursive_glob_preserves_nested_workspace_roots() {
        let temp_dir = std::env::temp_dir().join("fallow-test-expand-recursive-workspace-prune");
        let _ = std::fs::remove_dir_all(&temp_dir);

        std::fs::create_dir_all(temp_dir.join("apps/app/packages/nested")).unwrap();
        std::fs::write(temp_dir.join("apps/app/package.json"), r#"{"name":"app"}"#).unwrap();
        std::fs::write(
            temp_dir.join("apps/app/packages/nested/package.json"),
            r#"{"name":"nested"}"#,
        )
        .unwrap();

        let canonical_root = dunce::canonicalize(&temp_dir).unwrap();
        let results = expand_workspace_glob(&temp_dir, "apps/**", &canonical_root);
        let mut paths: Vec<_> = results
            .iter()
            .map(|(path, _)| path.strip_prefix(&temp_dir).unwrap().to_path_buf())
            .collect();
        paths.sort();

        assert_eq!(
            paths,
            vec![
                PathBuf::from("apps/app"),
                PathBuf::from("apps/app/packages/nested")
            ]
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn expand_recursive_glob_prunes_deeply_nested_node_modules() {
        let temp_dir = std::env::temp_dir().join("fallow-test-expand-deep-prune");
        let _ = std::fs::remove_dir_all(&temp_dir);

        std::fs::create_dir_all(temp_dir.join("packages/core")).unwrap();
        std::fs::write(
            temp_dir.join("packages/core/package.json"),
            r#"{"name": "core"}"#,
        )
        .unwrap();

        let deep_nm = temp_dir.join("packages/core/node_modules/.pnpm/react@18/node_modules/react");
        std::fs::create_dir_all(&deep_nm).unwrap();
        std::fs::write(deep_nm.join("package.json"), r#"{"name": "react"}"#).unwrap();

        let canonical_root = dunce::canonicalize(&temp_dir).unwrap();
        let results = expand_workspace_glob(&temp_dir, "packages/**/*", &canonical_root);

        assert_eq!(
            results.len(),
            1,
            "should find exactly 1 workspace package, pruning deep node_modules"
        );
        assert!(
            results[0]
                .0
                .to_string_lossy()
                .replace('\\', "/")
                .ends_with("packages/core"),
            "the single result should be packages/core"
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    fn write_member(root: &Path, relative: &str) {
        let dir = root.join(relative);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("package.json"), r#"{"name": "member"}"#).unwrap();
    }

    fn expanded_members(root: &Path, pattern: &str) -> Vec<String> {
        let canonical_root = dunce::canonicalize(root).unwrap();
        let mut paths: Vec<String> = expand_workspace_glob(root, pattern, &canonical_root)
            .iter()
            .map(|(path, _)| {
                path.strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        paths.sort();
        paths
    }

    #[test]
    fn expand_recursive_glob_under_a_root_with_glob_characters() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("repo[old]");
        write_member(&root, "packages/a");

        assert_eq!(expanded_members(&root, "packages/**"), ["packages/a"]);
    }

    #[test]
    fn expand_recursive_glob_with_a_wildcard_directory_prefix() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path();
        write_member(root, "pkg-a");
        write_member(root, "pkg-a/lib");
        write_member(root, "other/lib");

        assert_eq!(expanded_members(root, "pkg-*/**"), ["pkg-a", "pkg-a/lib"]);
    }

    #[test]
    fn expand_recursive_glob_with_a_character_class() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path();
        write_member(root, "packages/a/x");
        write_member(root, "packages/b/x");
        write_member(root, "packages/c/x");

        assert_eq!(
            expanded_members(root, "packages/[ab]/**"),
            ["packages/a/x", "packages/b/x"]
        );
    }

    #[test]
    fn expand_recursive_glob_matches_the_zero_depth_folder() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path();
        write_member(root, "packages");
        write_member(root, "packages/a");

        assert_eq!(
            expanded_members(root, "packages/**"),
            ["packages", "packages/a"]
        );
    }

    #[test]
    fn expand_recursive_glob_keeps_the_dot_slash_form() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path();
        write_member(root, "packages");
        write_member(root, "packages/a");
        write_member(root, "packages/a/b");

        assert_eq!(
            expanded_members(root, "./packages/**"),
            expanded_members(root, "packages/**")
        );
        assert_eq!(expanded_members(root, "./packages/**").len(), 3);
    }

    /// A link to the base folder or a folder above it, a pair of links
    /// between sibling folders, or a link to a folder outside the project
    /// does not take the recursive walk into a loop, into an unmatched folder
    /// such as `apps/`, or out of the project.
    #[cfg(unix)]
    #[test]
    fn expand_recursive_glob_does_not_descend_through_an_ancestor_or_external_link() {
        let base = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let root = base.path();
        write_member(root, "packages/a");
        write_member(outside.path(), "external");
        std::os::unix::fs::symlink(root.join("packages"), root.join("packages/a/loop")).unwrap();
        std::os::unix::fs::symlink(outside.path(), root.join("packages/outside")).unwrap();
        write_member(root, "apps/web");
        std::os::unix::fs::symlink(root, root.join("packages/a/up")).unwrap();
        write_member(root, "packages/b");
        std::os::unix::fs::symlink(root.join("packages/b"), root.join("packages/b-link")).unwrap();
        std::os::unix::fs::symlink(root.join("packages/b"), root.join("packages/a/to-b")).unwrap();
        std::os::unix::fs::symlink(root.join("packages/a"), root.join("packages/b/to-a")).unwrap();

        assert_eq!(
            expanded_members(root, "packages/**"),
            [
                "packages/a",
                "packages/a/to-b",
                "packages/b",
                "packages/b-link",
                "packages/b/to-a"
            ]
        );
    }

    /// A glob match behind a link out of the project gives no diagnostic
    /// and no recovered package, so the output does not depend on what the
    /// link target holds.
    #[cfg(unix)]
    #[test]
    fn expand_workspace_glob_skips_a_match_behind_a_link_out_of_the_project() {
        let base = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let root = base.path();
        std::fs::create_dir_all(outside.path().join("bare")).unwrap();
        write_member(outside.path(), "group/pkg");
        std::fs::create_dir_all(root.join("vendor")).unwrap();
        std::os::unix::fs::symlink(outside.path(), root.join("vendor/linked")).unwrap();

        let canonical_root = dunce::canonicalize(root).unwrap();
        for pattern in ["vendor/*", "vendor/linked/*"] {
            let mut diagnostics = Vec::new();
            let results = expand_workspace_glob_with_diagnostics(
                root,
                pattern,
                pattern,
                &canonical_root,
                &crate::IgnorePatternSet::empty(),
                &mut diagnostics,
            );
            assert!(results.is_empty(), "{pattern}: {results:?}");
            assert!(diagnostics.is_empty(), "{pattern}: {diagnostics:?}");
        }
    }

    #[test]
    fn literal_dir_prefix_stops_before_the_first_glob_segment() {
        assert_eq!(literal_dir_prefix("packages/**"), "packages");
        assert_eq!(literal_dir_prefix("pkg-*/**"), "");
        assert_eq!(literal_dir_prefix("a/b/[xy]/**"), "a/b");
        assert_eq!(literal_dir_prefix("**"), "");
    }
}
