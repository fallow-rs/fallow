//! Index of the plugin path aliases that apply to one directory.
//!
//! A package that extends a shared tsconfig repeats each `paths` entry of it,
//! so a monorepo can have packages times entries aliases. A lookup reads only
//! the aliases of the matching prefixes in the ancestor directories of the
//! importing file.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use rustc_hash::FxHashMap;

use super::fallbacks::alias_match_remainder;
use super::types::ScopedPathAlias;

#[cfg(test)]
std::thread_local! {
    static ALIAS_LOOKUPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The scoped path aliases of one resolver run, with an index that the first
/// lookup builds.
#[derive(Default)]
pub(super) struct ScopedAliases<'a> {
    root: PathBuf,
    aliases: &'a [ScopedPathAlias],
    index: OnceLock<Index>,
}

/// Positions instead of borrowed aliases keep [`ScopedAliases`] covariant.
#[derive(Default)]
struct Index {
    /// The scope directories, each with its number in [`Entry::dir`].
    dirs: FxHashMap<PathBuf, u32>,
    /// The aliases of each prefix. The key has no `$` exact marker.
    by_prefix: FxHashMap<String, PrefixAliases>,
    /// The length of the longest key of `by_prefix`.
    longest_prefix: usize,
}

#[derive(Default)]
struct PrefixAliases {
    /// Sorted by directory and then by position.
    entries: Vec<Entry>,
    /// The positions of the aliases that also apply in a wider scope, sorted
    /// by [`shared_key`], with one position for each key.
    shared: Vec<u32>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Entry {
    dir: u32,
    /// The position in [`ScopedAliases::aliases`].
    position: u32,
}

/// The part of an alias prefix that the specifier text contains.
fn prefix_key(prefix: &str) -> &str {
    prefix
        .strip_suffix('$')
        .filter(|key| !key.is_empty())
        .unwrap_or(prefix)
}

/// What [`ScopedAliases::is_shared`] compares: the wider scope, the prefix and
/// the replacement.
fn shared_key(alias: &ScopedPathAlias) -> (Option<&str>, &str, &str) {
    (
        alias.fallback_scope.as_deref(),
        &alias.prefix,
        &alias.replacement,
    )
}

impl Index {
    fn new(root: &Path, aliases: &[ScopedPathAlias]) -> Self {
        let mut index = Self::default();
        let mut by_prefix: FxHashMap<&str, PrefixAliases> = FxHashMap::default();
        let mut dir_of_scope: FxHashMap<&str, u32> = FxHashMap::default();
        for (position, alias) in (0..).zip(aliases) {
            let dir = *dir_of_scope.entry(&alias.scope).or_insert_with(|| {
                let next = u32::try_from(index.dirs.len()).unwrap_or(u32::MAX);
                *index.dirs.entry(root.join(&alias.scope)).or_insert(next)
            });
            let key = prefix_key(&alias.prefix);
            index.longest_prefix = index.longest_prefix.max(key.len());
            let group = by_prefix.entry(key).or_default();
            group.entries.push(Entry { dir, position });
            if alias.fallback_scope.is_some() {
                group.shared.push(position);
            }
        }
        let key = |position: &u32| shared_key(&aliases[*position as usize]);
        for group in by_prefix.values_mut() {
            group.entries.sort_unstable();
            group.shared.sort_unstable_by(|a, b| key(a).cmp(&key(b)));
            group.shared.dedup_by(|a, b| key(a) == key(b));
        }
        index.by_prefix = by_prefix
            .into_iter()
            .map(|(prefix, group)| (prefix.to_owned(), group))
            .collect();
        index
    }

    /// The entries of each prefix key that can match `specifier`. The `a/b`
    /// specifier can match the prefixes `a/b`, `a` and `a/`.
    fn matching_keys(&self, specifier: &str) -> Vec<&[Entry]> {
        let boundaries = specifier
            .match_indices('/')
            .map(|(slash, _)| slash)
            .take_while(|slash| *slash <= self.longest_prefix)
            .flat_map(|slash| [&specifier[..slash], &specifier[..=slash]]);
        std::iter::once(specifier)
            .chain(boundaries)
            .filter(|key| key.len() <= self.longest_prefix)
            .filter_map(|key| self.by_prefix.get(key))
            .map(|group| group.entries.as_slice())
            .collect()
    }

    /// The positions of the `lists` entries whose scope contains `path`, in
    /// declaration order.
    fn positions_in_scope(&self, lists: &[&[Entry]], path: &Path) -> Vec<u32> {
        if lists.is_empty() {
            return Vec::new();
        }
        let mut positions: Vec<u32> = path
            .ancestors()
            .filter_map(|dir| self.dirs.get(dir).copied())
            .flat_map(|dir| {
                lists.iter().flat_map(move |entries| {
                    let start = entries.partition_point(|entry| entry.dir < dir);
                    #[cfg(test)]
                    let matched = entries[start..]
                        .iter()
                        .take_while(|entry| entry.dir == dir)
                        .count();
                    #[cfg(test)]
                    ALIAS_LOOKUPS.with(|count| count.set(count.get() + matched + 1));
                    entries[start..]
                        .iter()
                        .take_while(move |entry| entry.dir == dir)
                        .map(|entry| entry.position)
                })
            })
            .collect();
        // `a//b` gives the prefix `a/` two times.
        positions.sort_unstable();
        positions.dedup();
        positions
    }
}

impl<'a> ScopedAliases<'a> {
    pub(super) fn new(root: &Path, aliases: &'a [ScopedPathAlias]) -> Self {
        Self {
            root: root.to_path_buf(),
            aliases,
            index: OnceLock::new(),
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.aliases.is_empty()
    }

    /// All aliases in declaration order.
    pub(super) fn iter(&self) -> std::slice::Iter<'a, ScopedPathAlias> {
        #[cfg(test)]
        ALIAS_LOOKUPS.with(|count| count.set(count.get() + self.aliases.len()));
        self.aliases.iter()
    }

    fn index(&self) -> &Index {
        self.index
            .get_or_init(|| Index::new(&self.root, self.aliases))
    }

    fn at(&self, positions: Vec<u32>) -> impl Iterator<Item = &'a ScopedPathAlias> {
        let aliases = self.aliases;
        positions
            .into_iter()
            .map(move |position| &aliases[position as usize])
    }

    /// The aliases that match `specifier` and whose scope contains `path`, in
    /// declaration order.
    pub(super) fn matching(
        &self,
        path: &Path,
        specifier: &str,
    ) -> impl Iterator<Item = &'a ScopedPathAlias> {
        let positions = if self.is_empty() {
            Vec::new()
        } else {
            let index = self.index();
            index.positions_in_scope(&index.matching_keys(specifier), path)
        };
        #[cfg(test)]
        ALIAS_LOOKUPS.with(|count| count.set(count.get() + positions.len()));
        self.at(positions)
            .filter(move |alias| alias_match_remainder(specifier, &alias.prefix).is_some())
    }

    /// The aliases with exactly this prefix and a scope that contains `path`,
    /// in declaration order.
    pub(super) fn with_prefix(
        &self,
        path: &Path,
        prefix: &str,
    ) -> impl Iterator<Item = &'a ScopedPathAlias> {
        let positions = if self.is_empty() {
            Vec::new()
        } else {
            let index = self.index();
            let group = index.by_prefix.get(prefix_key(prefix));
            let entries = group.map(|group| group.entries.as_slice());
            index.positions_in_scope(entries.as_slice(), path)
        };
        self.at(positions)
            .filter(move |alias| alias.prefix == prefix)
    }

    /// The aliases with exactly this prefix in any scope, in declaration order.
    pub(super) fn with_prefix_in_any_scope(
        &self,
        prefix: &str,
    ) -> impl Iterator<Item = &'a ScopedPathAlias> {
        let mut positions: Vec<u32> = if self.is_empty() {
            Vec::new()
        } else {
            let group = self.index().by_prefix.get(prefix_key(prefix));
            group
                .into_iter()
                .flat_map(|group| &group.entries)
                .map(|entry| entry.position)
                .collect()
        };
        positions.sort_unstable();
        self.at(positions)
            .filter(move |alias| alias.prefix == prefix)
    }

    /// Whether the alias of a nested config also applies in the wider `scope`.
    pub(super) fn is_shared(&self, scope: &str, prefix: &str, replacement: &str) -> bool {
        if self.is_empty() {
            return false;
        }
        let wanted = (Some(scope), prefix, replacement);
        self.index()
            .by_prefix
            .get(prefix_key(prefix))
            .is_some_and(|group| {
                group
                    .shared
                    .binary_search_by(|position| {
                        shared_key(&self.aliases[*position as usize]).cmp(&wanted)
                    })
                    .is_ok()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alias(scope: &str, prefix: &str, replacement: &str) -> ScopedPathAlias {
        ScopedPathAlias {
            scope: scope.to_owned(),
            prefix: prefix.to_owned(),
            replacement: replacement.to_owned(),
            fallback_scope: None,
        }
    }

    /// The index gives the result of a scan of all aliases, in the same order.
    #[test]
    fn lookup_equals_a_scan_of_all_aliases() {
        let prefixes = [
            "@a", "@a/", "@a/b", "@a/b$", "@a$", "@", "/", "", "$", "$lib/", "~/",
        ];
        let scopes = [
            "pkg/a",
            "pkg",
            "",
            "pkg/a/",
            "pkg/ab",
            "/other/pkg",
            "./pkg",
        ];
        let aliases: Vec<ScopedPathAlias> = prefixes
            .iter()
            .flat_map(|prefix| scopes.iter().map(move |scope| alias(scope, prefix, scope)))
            .chain([alias("pkg/a", "@a", "again")])
            .collect();
        let root = Path::new("/repo");
        let index = ScopedAliases::new(root, &aliases);
        for prefix in prefixes {
            let scanned: Vec<_> = aliases
                .iter()
                .filter(|alias| alias.prefix == prefix)
                .collect();
            let found: Vec<_> = index.with_prefix_in_any_scope(prefix).collect();
            assert_eq!(found, scanned, "{prefix} in any scope");
        }
        for file in [
            "pkg/a/x.ts",
            "pkg/ab/x.ts",
            "pkg/x.ts",
            "x.ts",
            "/other/pkg/x.ts",
        ] {
            let path = root.join(file);
            let in_scope = |alias: &&ScopedPathAlias| path.starts_with(root.join(&alias.scope));
            for specifier in [
                "@a", "@a/", "@a/b", "@a/b/c", "@a//b", "@a$", "@ab", "@/x", "/x/y", "/", "", "$",
                "$/x", "$lib/x", "~/x", "./x", "react",
            ] {
                let scanned: Vec<_> = aliases
                    .iter()
                    .filter(in_scope)
                    .filter(|alias| alias_match_remainder(specifier, &alias.prefix).is_some())
                    .collect();
                let found: Vec<_> = index.matching(&path, specifier).collect();
                assert_eq!(found, scanned, "{specifier} in {file}");
            }
            for prefix in prefixes {
                let scanned: Vec<_> = aliases
                    .iter()
                    .filter(in_scope)
                    .filter(|alias| alias.prefix == prefix)
                    .collect();
                let found: Vec<_> = index.with_prefix(&path, prefix).collect();
                assert_eq!(found, scanned, "{prefix} in {file}");
            }
        }
    }

    #[test]
    fn a_shared_alias_needs_the_same_scope_prefix_and_replacement() {
        let mut shared = alias("pkg/a", "@a", "pkg/a/src");
        shared.fallback_scope = Some("pkg".to_owned());
        let aliases = [shared, alias("pkg/b", "@b", "pkg/b/src")];
        let index = ScopedAliases::new(Path::new("/repo"), &aliases);
        assert!(index.is_shared("pkg", "@a", "pkg/a/src"));
        assert!(!index.is_shared("", "@a", "pkg/a/src"));
        assert!(!index.is_shared("pkg", "@a", "pkg/b/src"));
        assert!(!index.is_shared("pkg/b", "@b", "pkg/b/src"));
    }

    /// Issue #8183: when `N` packages each inherit `N` tsconfig path aliases,
    /// resolving one alias import and one external import per package must
    /// scale linearly with `N` instead of scanning all `N * N` scoped aliases.
    #[test]
    fn inherited_alias_lookups_scale_linearly_with_package_count() {
        let root = Path::new("/repo");
        let measure = |packages: usize| -> usize {
            let mut aliases = Vec::with_capacity(packages * packages);
            for pkg in 0..packages {
                let scope = format!("libs/pkg-{pkg:03}");
                for target in 0..packages {
                    aliases.push(alias(
                        &scope,
                        &format!("@mono/pkg-{target:03}$"),
                        &format!("libs/pkg-{target:03}/src/index.ts"),
                    ));
                }
            }
            let index = ScopedAliases::new(root, &aliases);
            let before = ALIAS_LOOKUPS.with(std::cell::Cell::get);
            for pkg in 0..packages {
                let file = root.join(format!("libs/pkg-{pkg:03}/src/use.ts"));
                let next = (pkg + 1) % packages;
                let specifier = format!("@mono/pkg-{next:03}");
                let found: Vec<_> = index.matching(&file, &specifier).collect();
                assert_eq!(found.len(), 1, "expected one alias match for {specifier}");
                assert_eq!(
                    found[0].replacement,
                    format!("libs/pkg-{next:03}/src/index.ts")
                );
                assert!(
                    index.matching(&file, "react").next().is_none(),
                    "bare external package must not match scoped aliases"
                );
            }
            ALIAS_LOOKUPS.with(std::cell::Cell::get) - before
        };

        let small = measure(10);
        let large = measure(40);
        // Linear work grows by 4, while scanning all `N * N` aliases grows by 64.
        assert!(
            small > 0 && large <= 5 * small,
            "scoped alias lookups grew super-linearly: {small} -> {large} checks"
        );
    }

    /// Issue #8183: verify the resolver call site (`applicable_path_aliases`)
    /// uses the scoped alias index instead of scanning `iter()`.
    #[cfg(not(miri))]
    #[test]
    fn applicable_path_aliases_scale_linearly_with_package_count() {
        use rustc_hash::{FxHashMap, FxHashSet};

        use super::super::fallbacks::applicable_path_aliases;
        use super::super::package_manifests::PackageManifests;
        use super::super::react_native;
        use super::super::specifier;
        use super::super::style_context::{StyleResolvers, StylesheetIds};
        use super::super::types::{CanonicalizeCache, ResolveContext, TsconfigCache};

        let root = Path::new("/repo");
        let resolver = specifier::create_resolver(root, &[], &[]);
        let script_resolver = specifier::create_script_resolver(&resolver);
        let style_resolvers = StyleResolvers::new(&[], &[]);
        let stylesheet_ids = StylesheetIds::default();
        let extensions = react_native::build_extensions(&[]);
        let path_to_id = FxHashMap::default();
        let raw_path_to_id = FxHashMap::default();
        let workspace_roots = FxHashMap::default();
        let package_manifests = PackageManifests::default();
        let condition_names = react_native::build_condition_names(&[], &[]);
        let tsconfig_errors = std::sync::Mutex::new(FxHashSet::default());
        let tsconfig_cache = TsconfigCache::default();
        let canonicalize_cache = CanonicalizeCache::default();

        let measure = |packages: usize| -> usize {
            let mut aliases = Vec::with_capacity(packages * packages);
            for pkg in 0..packages {
                let scope = format!("libs/pkg-{pkg:03}");
                for target in 0..packages {
                    aliases.push(alias(
                        &scope,
                        &format!("@mono/pkg-{target:03}$"),
                        &format!("libs/pkg-{target:03}/src/index.ts"),
                    ));
                }
            }
            let scoped_path_aliases = ScopedAliases::new(root, &aliases);
            let ctx = ResolveContext {
                resolver: &resolver,
                script_resolver: &script_resolver,
                style_resolvers: &style_resolvers,
                stylesheet_ids: &stylesheet_ids,
                extensions: &extensions,
                path_to_id: &path_to_id,
                raw_path_to_id: &raw_path_to_id,
                workspace_roots: &workspace_roots,
                package_manifests: &package_manifests,
                has_deno_import_maps: false,
                condition_names: &condition_names,
                path_aliases: &[],
                scoped_path_aliases: &scoped_path_aliases,
                scss_include_paths: &[],
                style_load_paths: &[],
                static_dir_mappings: &[],
                framework_static_dir_mappings: &[],
                root,
                canonical_fallback: None,
                tsconfig_errors: &tsconfig_errors,
                tsconfig_cache: &tsconfig_cache,
                canonicalize_cache: &canonicalize_cache,
            };

            let before = ALIAS_LOOKUPS.with(std::cell::Cell::get);
            for pkg in 0..packages {
                let file = root.join(format!("libs/pkg-{pkg:03}/src/use.ts"));
                let next = (pkg + 1) % packages;
                let spec = format!("@mono/pkg-{next:03}");
                let found = applicable_path_aliases(&ctx, &file, &spec);
                assert_eq!(
                    found,
                    vec![(
                        format!("@mono/pkg-{next:03}$").as_str(),
                        format!("libs/pkg-{next:03}/src/index.ts").as_str()
                    )]
                );
                assert!(applicable_path_aliases(&ctx, &file, "react").is_empty());
            }
            ALIAS_LOOKUPS.with(std::cell::Cell::get) - before
        };

        let small = measure(10);
        let large = measure(40);
        assert!(
            small > 0 && large <= 5 * small,
            "resolver applicable_path_aliases grew super-linearly: {small} -> {large} checks"
        );
    }
}
