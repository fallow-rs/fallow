//! Match file paths against the `files`, `include` and `exclude` entries of a
//! tsconfig, relative to the directory of that tsconfig.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use globset::{GlobSet, GlobSetBuilder};
use serde_json::Value;

use fallow_config::{MergedTsconfig, TsconfigFileSet, TsconfigPattern};

use super::fallbacks::normalize_path_lexically;
use super::specifier::{merged_tsconfig_cached, read_tsconfig_json_cached, same_path};
use super::types::ResolveContext;
use crate::read_trace::TracedPath;

pub(super) fn local_tsconfig_chain(ctx: &ResolveContext<'_>, from_file: &Path) -> Arc<[PathBuf]> {
    if let Some(chain) = ctx.tsconfig_cache.chain(from_file) {
        return chain;
    }
    let chain: Arc<[PathBuf]> = local_tsconfig_chain_uncached(ctx, from_file).into();
    ctx.tsconfig_cache
        .store_chain(from_file, Arc::clone(&chain));
    chain
}

fn nearest_tsconfig_path(ctx: &ResolveContext<'_>, from_file: &Path) -> Option<PathBuf> {
    let dir = from_file.parent()?;
    ctx.tsconfig_cache.nearest(dir, || {
        let root = ctx.root;
        let mut current = dir;
        loop {
            let candidate = current.join("tsconfig.json");
            if candidate.traced_is_file() {
                return Some(candidate);
            }
            if current == root {
                return None;
            }
            current = current.parent()?;
            if !current.starts_with(root) {
                return None;
            }
        }
    })
}

/// True when the analysed root has a tsconfig on the walk from `from_file` up
/// to the root, and no tsconfig of that walk contains the file.
///
/// A tsconfig contains the file through its `files`, `include` and `exclude`,
/// or through a direct reference that contains the file. This is the test
/// that the tsconfig discovery of `oxc_resolver` applies to each directory.
/// When this function returns true, that discovery would continue above the
/// root. The result is cached for each file.
pub(super) fn root_tsconfigs_leave_file_unowned(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
) -> bool {
    if !from_file.starts_with(ctx.root) {
        return false;
    }
    ctx.tsconfig_cache.unowned(from_file, || {
        let mut probe = from_file.to_path_buf();
        let mut found = false;
        while let Some(tsconfig) = nearest_tsconfig_path(ctx, &probe) {
            found = true;
            if tsconfig_or_reference_applies(ctx, &tsconfig, from_file) {
                return false;
            }
            let Some(dir) = tsconfig.parent() else {
                break;
            };
            if dir == ctx.root {
                break;
            }
            // `nearest_tsconfig_path` starts at the parent of its argument, so
            // the next lookup starts above this directory.
            probe = dir.to_path_buf();
        }
        found
    })
}

fn tsconfig_or_reference_applies(
    ctx: &ResolveContext<'_>,
    tsconfig: &Path,
    from_file: &Path,
) -> bool {
    tsconfig_applies_to_file(ctx, tsconfig, from_file)
        || tsconfig_references(ctx, tsconfig)
            .iter()
            .any(|reference| tsconfig_applies_to_file(ctx, reference, from_file))
}

/// The tsconfig files whose `paths`, `baseUrl` and `rootDirs` count for
/// `from_file`, in lookup order.
///
/// A config counts only when it contains the file, as in TypeScript. The
/// nearest config comes first when it contains the file. A solution-style
/// nearest config (`files: []`) does not contain it, so the referenced
/// configs that contain the file come first, and the nearest config is left
/// out. The `paths` that it inherits through `extends` then do not hide the
/// `paths` of the config that owns the file. When no config of the chain
/// contains the file, the nearest config is the fallback.
fn local_tsconfig_chain_uncached(ctx: &ResolveContext<'_>, from_file: &Path) -> Vec<PathBuf> {
    let Some(first) = nearest_tsconfig_path(ctx, from_file) else {
        return Vec::new();
    };
    let mut chain = Vec::new();
    let mut seen = rustc_hash::FxHashSet::default();
    collect_local_tsconfig_chain(ctx, from_file, &first, &mut chain, &mut seen);
    let Some((nearest, references)) = chain.split_first() else {
        return chain;
    };
    if references.is_empty() || tsconfig_applies_to_file(ctx, nearest, from_file) {
        return chain;
    }
    references.to_vec()
}

pub(super) fn collect_local_tsconfig_chain(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    tsconfig_path: &Path,
    chain: &mut Vec<PathBuf>,
    seen: &mut rustc_hash::FxHashSet<PathBuf>,
) {
    // `references` paths are joined verbatim. Two references can reach one
    // config under different `..` spellings, so the cycle check compares
    // normalized paths. The chain keeps the joined path, and each config
    // reads its `extends` chain through the merged reader, which resolves
    // `paths`, `baseUrl` and `rootDirs` against the config that sets them.
    if !seen.insert(normalize_path_lexically(tsconfig_path)) {
        return;
    }
    let Some(json) = read_tsconfig_json_cached(ctx, tsconfig_path) else {
        return;
    };
    chain.push(tsconfig_path.to_path_buf());

    let references = tsconfig_references_of(ctx, tsconfig_path, &json);
    for reference in references.iter() {
        if tsconfig_applies_to_file(ctx, reference, from_file) {
            collect_local_tsconfig_chain(ctx, from_file, reference, chain, seen);
        }
    }
}

/// The `references` of a tsconfig that point to an existing file.
fn tsconfig_references(ctx: &ResolveContext<'_>, tsconfig_path: &Path) -> Arc<[PathBuf]> {
    match read_tsconfig_json_cached(ctx, tsconfig_path) {
        Some(json) => tsconfig_references_of(ctx, tsconfig_path, &json),
        None => Arc::from([]),
    }
}

fn tsconfig_references_of(
    ctx: &ResolveContext<'_>,
    tsconfig_path: &Path,
    json: &Value,
) -> Arc<[PathBuf]> {
    ctx.tsconfig_cache.references(tsconfig_path, || {
        let tsconfig_dir = tsconfig_path.parent().unwrap_or(ctx.root);
        referenced_tsconfig_paths(tsconfig_dir, json)
            .into_iter()
            .filter(|reference| reference.traced_is_file())
            .collect()
    })
}

fn referenced_tsconfig_paths(base_dir: &Path, json: &Value) -> Vec<PathBuf> {
    json.get("references")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|reference| reference.get("path").and_then(Value::as_str))
        .map(|path| resolve_tsconfig_reference_path(base_dir, path))
        .collect()
}

pub(super) fn resolve_tsconfig_reference_path(base_dir: &Path, reference: &str) -> PathBuf {
    let path = base_dir.join(reference);
    if path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext == "json" || ext == "jsonc")
    {
        return path;
    }
    if path.traced_is_dir() {
        return path.join("tsconfig.json");
    }
    let mut with_json = OsString::from(path.as_os_str());
    with_json.push(".json");
    let with_json = PathBuf::from(with_json);
    if with_json.traced_is_file() {
        with_json
    } else {
        path.join("tsconfig.json")
    }
}

#[cfg(test)]
pub(super) fn glob_values_match(base_dir: &Path, values: &[Value], path: &Path) -> bool {
    let mut builder = GlobSetBuilder::new();
    let mut has_patterns = false;
    for value in values.iter().filter_map(Value::as_str) {
        let Ok(glob) = fallow_config::compile_path_glob(&tsconfig_entry_glob(base_dir, value).0)
        else {
            continue;
        };
        builder.add(glob);
        has_patterns = true;
    }
    has_patterns && builder.build().is_ok_and(|set| set.is_match(path))
}

/// Compiled `files`, `include`, and `exclude` rules of one merged tsconfig.
///
/// Import resolution tests each referenced tsconfig against every source file
/// that walks its chain. This type compiles the `include` globs once and
/// compiles the `exclude` globs on the first match, so resolution does not
/// rebuild the same `GlobSet` for each file.
pub(super) struct CompiledTsconfigScope {
    files: Vec<PathBuf>,
    include: IncludeScope,
    exclude_patterns: Option<Vec<TsconfigPattern>>,
    exclude_set: OnceLock<Option<GlobSet>>,
}

enum IncludeScope {
    /// Compiled `include` patterns with an optional shared literal prefix.
    Patterns {
        common_prefix: Option<PathBuf>,
        set: GlobSet,
    },
    /// No `files` and no `include`: every file under the tsconfig directory.
    DefaultDir(PathBuf),
    /// Empty or invalid `include`, or `files` without `include`.
    Never,
}

impl CompiledTsconfigScope {
    fn from_merged(merged: &MergedTsconfig, tsconfig_dir: PathBuf) -> Self {
        let files_entry = merged.file_set(TsconfigFileSet::Files);
        let files = files_entry.as_ref().map_or_else(Vec::new, |entry| {
            let base_dir = normalize_path_lexically(entry.origin());
            entry
                .strings()
                .unwrap_or_default()
                .into_iter()
                .filter_map(|file| merged.resolve_path(file, &base_dir))
                .collect()
        });

        let include = match merged.file_set_patterns(TsconfigFileSet::Include) {
            Some(patterns) => compile_patterns_with_prefix(&patterns)
                .map_or(IncludeScope::Never, |(common_prefix, set)| {
                    IncludeScope::Patterns { common_prefix, set }
                }),
            None if files_entry.is_none() => IncludeScope::DefaultDir(tsconfig_dir),
            None => IncludeScope::Never,
        };

        let exclude_patterns = merged.file_set_patterns(TsconfigFileSet::Exclude);

        Self {
            files,
            include,
            exclude_patterns,
            exclude_set: OnceLock::new(),
        }
    }

    fn matches(&self, from_file: &Path) -> bool {
        // `files` and `include` add up, as in TypeScript. An `exclude` does not
        // remove a listed file.
        if self.files.iter().any(|file| same_path(file, from_file)) {
            return true;
        }

        let include_matches = match &self.include {
            IncludeScope::Never => false,
            IncludeScope::DefaultDir(dir) => from_file.starts_with(dir),
            IncludeScope::Patterns { common_prefix, set } => {
                common_prefix
                    .as_ref()
                    .is_none_or(|prefix| from_file.starts_with(prefix))
                    && set.is_match(from_file)
            }
        };
        if !include_matches {
            return false;
        }

        !self.exclude_matches(from_file)
    }

    fn exclude_matches(&self, from_file: &Path) -> bool {
        let Some(patterns) = self.exclude_patterns.as_deref() else {
            return false;
        };
        let compiled = self
            .exclude_set
            .get_or_init(|| compile_patterns_with_prefix(patterns).map(|(_, set)| set));
        compiled.as_ref().is_some_and(|set| set.is_match(from_file))
    }
}

fn compile_patterns_with_prefix(
    patterns: &[TsconfigPattern],
) -> Option<(Option<PathBuf>, GlobSet)> {
    let mut builder = GlobSetBuilder::new();
    let mut has_patterns = false;
    let mut common_prefix: Option<PathBuf> = None;
    let mut prefix_valid = true;

    for pattern in patterns {
        let base_dir = normalize_path_lexically(&pattern.base);
        let (glob_str, literal, rest) = tsconfig_entry_glob(&base_dir, &pattern.pattern);
        let Ok(glob) = fallow_config::compile_path_glob(&glob_str) else {
            continue;
        };
        builder.add(glob);
        has_patterns = true;

        if prefix_valid {
            if rest.contains("..") {
                prefix_valid = false;
                common_prefix = None;
            } else {
                common_prefix = match common_prefix {
                    None => Some(literal),
                    Some(existing) => common_path_prefix(&existing, &literal),
                };
                if common_prefix.is_none() {
                    prefix_valid = false;
                }
            }
        }
    }

    if !has_patterns {
        return None;
    }
    let set = builder.build().ok()?;
    Some((common_prefix, set))
}

fn common_path_prefix(a: &Path, b: &Path) -> Option<PathBuf> {
    let mut prefix = PathBuf::new();
    let mut matched = false;
    for (left, right) in a.components().zip(b.components()) {
        if left == right {
            prefix.push(left.as_os_str());
            matched = true;
        } else {
            break;
        }
    }
    matched.then_some(prefix)
}

/// Build the glob for one `include` or `exclude` entry. tsc reads only `*`
/// and `?` as wildcards, so the tsconfig directory, the entry segments before
/// the first wildcard and any bracket or brace are literal path text. A
/// directory such as `app/[id]` then matches only itself. tsc keeps `*` and
/// `?` inside one path segment, and only `**/` crosses directories.
fn tsconfig_entry_glob<'a>(base_dir: &Path, value: &'a str) -> (String, PathBuf, &'a str) {
    let glob_start = value
        .find(['*', '?'])
        .map(|wildcard| value[..wildcard].rfind('/').map_or(0, |slash| slash + 1));
    let (literal, rest) = value.split_at(glob_start.unwrap_or(value.len()));
    let literal = resolve_tsconfig_relative_path(base_dir, literal);
    let rest = if glob_start.is_none() && literal.traced_is_dir() {
        "**/*"
    } else {
        rest
    };
    let mut glob = globset::escape(&literal.to_string_lossy().replace('\\', "/"));
    if !rest.is_empty() && !glob.ends_with('/') {
        glob.push('/');
    }
    for symbol in rest.chars() {
        if matches!(symbol, '[' | ']' | '{' | '}') {
            glob.extend(['[', symbol, ']']);
        } else {
            glob.push(symbol);
        }
    }
    (glob, literal, rest)
}

/// Join a tsconfig `files`, `include` or `exclude` entry to its directory
/// without `./` and `..`, as the globs match path text (issue #3946).
fn resolve_tsconfig_relative_path(base_dir: &Path, path: &str) -> PathBuf {
    normalize_path_lexically(&base_dir.join(path))
}

/// True when the tsconfig at `tsconfig_path`, after its `extends` chain,
/// contains `from_file` through `files`, `include` and `exclude`.
pub(super) fn tsconfig_applies_to_file(
    ctx: &ResolveContext<'_>,
    tsconfig_path: &Path,
    from_file: &Path,
) -> bool {
    let normalized = normalize_path_lexically(tsconfig_path);
    let Some(scope) = ctx.tsconfig_cache.scope(&normalized, || {
        let merged = merged_tsconfig_cached(ctx, tsconfig_path)?;
        // `references` paths are joined verbatim, so a folder can carry `./`
        // and `..` segments that a normalized file path never has.
        let tsconfig_dir = normalize_path_lexically(tsconfig_path.parent().unwrap_or(ctx.root));
        Some(Arc::new(CompiledTsconfigScope::from_merged(
            &merged,
            tsconfig_dir,
        )))
    }) else {
        return false;
    };
    scope.matches(from_file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_path_prefix_finds_shared_ancestor() {
        let a = Path::new("/repo/packages/editor/src");
        let b = Path::new("/repo/packages/tldraw/src");
        assert_eq!(
            common_path_prefix(a, b),
            Some(PathBuf::from("/repo/packages"))
        );
    }

    #[test]
    fn common_path_prefix_returns_none_for_disjoint_relative_paths() {
        let a = Path::new("packages/editor");
        let b = Path::new("apps/web");
        assert_eq!(common_path_prefix(a, b), None);
    }

    #[test]
    fn compile_patterns_with_prefix_handles_multiple_bases_and_parent_globs() {
        let patterns = vec![
            TsconfigPattern {
                base: PathBuf::from("/repo/packages/app"),
                pattern: "src/**/*.ts".to_owned(),
            },
            TsconfigPattern {
                base: PathBuf::from("/repo/packages/app"),
                pattern: "../shared/**/*.ts".to_owned(),
            },
        ];
        let (prefix, set) =
            compile_patterns_with_prefix(&patterns).expect("patterns should compile");
        assert_eq!(prefix, Some(PathBuf::from("/repo/packages")));
        assert!(set.is_match("/repo/packages/app/src/index.ts"));
        assert!(set.is_match("/repo/packages/shared/util.ts"));
        assert!(!set.is_match("/repo/other/file.ts"));
    }

    #[test]
    fn compile_patterns_with_prefix_drops_prefix_when_wildcard_tail_has_parent_segment() {
        let patterns = vec![TsconfigPattern {
            base: PathBuf::from("/repo/packages/app"),
            pattern: "*/../shared/*.ts".to_owned(),
        }];
        let (prefix, _set) =
            compile_patterns_with_prefix(&patterns).expect("pattern should compile");
        assert_eq!(prefix, None);
    }

    #[test]
    #[cfg_attr(miri, ignore = "the filesystem is blocked by Miri isolation")]
    fn compiled_scope_matches_files_even_when_excluded_and_caches_exclude_set() {
        let include = vec![TsconfigPattern {
            base: PathBuf::from("/repo/pkg"),
            pattern: "src/**/*.ts".to_owned(),
        }];
        let exclude = vec![TsconfigPattern {
            base: PathBuf::from("/repo/pkg"),
            pattern: "src/generated/**/*.ts".to_owned(),
        }];
        let (common_prefix, set) =
            compile_patterns_with_prefix(&include).expect("include should compile");
        let scope = CompiledTsconfigScope {
            files: vec![PathBuf::from("/repo/pkg/src/generated/keep.ts")],
            include: IncludeScope::Patterns { common_prefix, set },
            exclude_patterns: Some(exclude),
            exclude_set: OnceLock::new(),
        };

        assert!(scope.exclude_set.get().is_none());
        assert!(!scope.matches(Path::new("/repo/other/file.ts")));
        assert!(
            scope.exclude_set.get().is_none(),
            "exclude stays uncompiled until include matches"
        );
        assert!(scope.matches(Path::new("/repo/pkg/src/generated/keep.ts")));
        assert!(
            scope.exclude_set.get().is_none(),
            "explicit files bypass exclude"
        );
        assert!(scope.matches(Path::new("/repo/pkg/src/index.ts")));
        assert!(scope.exclude_set.get().is_some());
        assert!(!scope.matches(Path::new("/repo/pkg/src/generated/skip.ts")));
    }
}
