//! Path aliases of the config files below the root of a plugin run.

use std::collections::hash_map::Entry;
use std::hash::BuildHasher;
use std::path::Path;

use fallow_graph::resolve::ScopedPathAlias;
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};

use super::{AggregatedPluginResult, CheckedAliasPrefix, PluginResult, nested_package_dir};
use crate::plugins::config_parser::path_to_config_string;

#[cfg(test)]
std::thread_local! {
    static ALIAS_PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The aliases of the nested configs of one plugin run.
///
/// A run also reads the configs of the packages below its root. Two packages
/// can map the same prefix to their own directories, so each alias applies to
/// the files of the package that declares it. A file outside that package, for
/// example a shared source file that the app bundles, can still use the alias
/// when no config of the root declares the prefix. The resolver does not use
/// that alias for a package that the importing package declares.
#[derive(Default)]
pub(super) struct NestedConfigAliases {
    aliases: Vec<NestedAlias>,
    /// The position in `aliases` of the first alias with each hash.
    position_by_hash: FxHashMap<u64, usize>,
    checked_prefixes: Vec<CheckedAliasPrefix>,
    /// The prefixes that a config of the root itself declares.
    root_prefixes: FxHashSet<String>,
}

struct NestedAlias {
    alias: ScopedPathAlias,
    /// Whether the plugin names the scope. Such a plugin also gives the root
    /// its own default aliases, and a default alias keeps its prefix: a missing
    /// `~/` target of the root app does not resolve into a nested app.
    has_plugin_scope: bool,
}

impl NestedConfigAliases {
    /// Move the aliases out of `plugin_result` when they belong to a package or
    /// an app below `root`. The aliases of any other config stay.
    pub(super) fn take(
        &mut self,
        plugin_result: &mut PluginResult,
        config_path: &Path,
        root: &Path,
    ) {
        let checked: FxHashSet<&str> = plugin_result
            .checked_alias_prefixes
            .iter()
            .map(String::as_str)
            .collect();
        for alias in std::mem::take(&mut plugin_result.scoped_path_aliases) {
            self.push(alias, true, &checked);
        }
        if !plugin_result.path_aliases.is_empty() {
            let package_scope = nested_package_dir(config_path, root)
                .and_then(|dir| Some(path_to_config_string(dir.strip_prefix(root).ok()?)));
            if let Some(scope) = package_scope {
                for (prefix, replacement) in std::mem::take(&mut plugin_result.path_aliases) {
                    let alias = ScopedPathAlias {
                        scope: scope.clone(),
                        prefix,
                        replacement,
                        fallback_scope: None,
                    };
                    self.push(alias, false, &checked);
                }
            }
        }
        let PluginResult {
            path_aliases,
            checked_alias_prefixes,
            ..
        } = plugin_result;
        checked_alias_prefixes.retain(|checked| path_aliases.iter().any(|(it, _)| it == checked));
        self.root_prefixes
            .extend(path_aliases.iter().map(|(prefix, _)| prefix.clone()));
    }

    /// Whether `aliases` holds `alias`. If not, its position becomes the next
    /// one, so the caller must add it.
    fn is_known(&mut self, alias: &ScopedPathAlias) -> bool {
        match self.position_by_hash.entry(FxBuildHasher.hash_one(alias)) {
            Entry::Vacant(entry) => {
                #[cfg(test)]
                ALIAS_PROBES.with(|count| count.set(count.get() + 1));
                entry.insert(self.aliases.len());
                false
            }
            Entry::Occupied(entry) => {
                #[cfg(test)]
                ALIAS_PROBES.with(|count| count.set(count.get() + 1));
                self.aliases[*entry.get()].alias == *alias
                    // Two aliases have the same hash, and the map holds one.
                    || self.aliases.iter().any(|nested| {
                        #[cfg(test)]
                        ALIAS_PROBES.with(|count| count.set(count.get() + 1));
                        nested.alias == *alias
                    })
            }
        }
    }

    fn push(&mut self, alias: ScopedPathAlias, has_plugin_scope: bool, checked: &FxHashSet<&str>) {
        if self.is_known(&alias) {
            return;
        }
        if checked.contains(alias.prefix.as_str()) {
            self.checked_prefixes.push(CheckedAliasPrefix {
                scope: alias.scope.clone(),
                prefix: alias.prefix.clone(),
            });
        }
        self.aliases.push(NestedAlias {
            alias,
            has_plugin_scope,
        });
    }

    /// Add the aliases to `result` after the configs of the root itself, so an
    /// alias of the root keeps its prefix. For a prefix that only nested
    /// configs declare, the last config gives the alias of the other files, and
    /// a missing target reports there too when the prefix is checked.
    pub(super) fn merge_into(mut self, result: &mut AggregatedPluginResult) {
        let shared = self.shared_aliases(&result.path_aliases);
        let checked: FxHashSet<&str> = self
            .checked_prefixes
            .iter()
            .map(|checked| checked.prefix.as_str())
            .collect();
        let shared_checks: Vec<CheckedAliasPrefix> = shared
            .iter()
            .filter(|(prefix, _)| checked.contains(prefix.as_str()))
            .map(|(prefix, _)| CheckedAliasPrefix {
                scope: String::new(),
                prefix: prefix.clone(),
            })
            .collect();
        let shared_targets: FxHashMap<&str, &str> = shared
            .iter()
            .map(|(prefix, target)| (prefix.as_str(), target.as_str()))
            .collect();
        for NestedAlias { alias, .. } in &mut self.aliases {
            #[cfg(test)]
            ALIAS_PROBES.with(|count| count.set(count.get() + 1));
            if shared_targets.get(alias.prefix.as_str()) == Some(&alias.replacement.as_str()) {
                alias.fallback_scope = Some(String::new());
            }
        }
        result.path_aliases.extend(shared);
        result
            .scoped_path_aliases
            .extend(self.aliases.into_iter().map(|nested| nested.alias));
        result.checked_alias_prefixes.extend(self.checked_prefixes);
        result.checked_alias_prefixes.extend(shared_checks);
    }

    /// The aliases that also apply outside their package: for each prefix that
    /// the root does not own, the last declared alias, in declaration order.
    fn shared_aliases(&self, root_aliases: &[(String, String)]) -> Vec<(String, String)> {
        let plugin_root_prefixes: FxHashSet<&str> = root_aliases
            .iter()
            .map(|(prefix, _)| prefix.as_str())
            .collect();
        let mut seen: FxHashSet<&str> = FxHashSet::default();
        let mut shared: Vec<(String, String)> = self
            .aliases
            .iter()
            .rev()
            .filter(|nested| {
                #[cfg(test)]
                ALIAS_PROBES.with(|count| count.set(count.get() + 1));
                let prefix = nested.alias.prefix.as_str();
                // A `/` alias names the root directory of one site.
                prefix != "/"
                    && !self.root_prefixes.contains(prefix)
                    && !(nested.has_plugin_scope && plugin_root_prefixes.contains(prefix))
                    && seen.insert(prefix)
            })
            .map(|nested| {
                (
                    nested.alias.prefix.clone(),
                    nested.alias.replacement.clone(),
                )
            })
            .collect();
        shared.reverse();
        shared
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

    fn shared(scope: &str, prefix: &str, replacement: &str) -> ScopedPathAlias {
        ScopedPathAlias {
            fallback_scope: Some(String::new()),
            ..alias(scope, prefix, replacement)
        }
    }

    fn pair(prefix: &str, replacement: &str) -> (String, String) {
        (prefix.to_owned(), replacement.to_owned())
    }

    fn check(scope: &str, prefix: &str) -> CheckedAliasPrefix {
        CheckedAliasPrefix {
            scope: scope.to_owned(),
            prefix: prefix.to_owned(),
        }
    }

    /// The last nested config gives the project-wide copy, and each alias with
    /// that target falls back to it. A repeated alias does not move.
    #[test]
    fn the_last_nested_alias_of_a_prefix_applies_outside_its_package() {
        let mut nested = NestedConfigAliases::default();
        let none = FxHashSet::default();
        for (scope, prefix, target) in [
            ("a", "@x", "libs/x"),
            ("a", "@y", "a/y"),
            ("a/deep", "@x", "a/deep/x"),
            ("b", "@y", "b/y"),
            ("b", "@x", "libs/x"),
            ("a", "@y", "a/y"),
            ("b", "/", "b"),
        ] {
            nested.push(alias(scope, prefix, target), false, &none);
        }
        let mut result = AggregatedPluginResult::default();
        nested.merge_into(&mut result);

        assert_eq!(
            result.path_aliases,
            [pair("@y", "b/y"), pair("@x", "libs/x")]
        );
        assert_eq!(
            result.scoped_path_aliases,
            [
                shared("a", "@x", "libs/x"),
                alias("a", "@y", "a/y"),
                alias("a/deep", "@x", "a/deep/x"),
                shared("b", "@y", "b/y"),
                shared("b", "@x", "libs/x"),
                alias("b", "/", "b"),
            ]
        );
    }

    /// A config of the root owns its prefixes. A default alias of a plugin owns
    /// its prefix only against the plugin that names the scope.
    #[test]
    fn the_root_keeps_its_prefixes() {
        let mut nested = NestedConfigAliases::default();
        nested.root_prefixes.insert("@root".to_owned());
        let checked = FxHashSet::from_iter(["@root", "~/", "#layers/a/"]);
        for (scope, prefix, has_plugin_scope) in [
            ("a", "@root", false),
            ("a", "~/", true),
            ("b", "@default", false),
            ("a", "#layers/a/", true),
            ("a", "#layers/a/", true),
        ] {
            nested.push(alias(scope, prefix, scope), has_plugin_scope, &checked);
        }
        let mut result = AggregatedPluginResult {
            path_aliases: vec![pair("~/", ""), pair("@default", "")],
            ..AggregatedPluginResult::default()
        };
        nested.merge_into(&mut result);

        assert_eq!(
            result.path_aliases,
            [
                pair("~/", ""),
                pair("@default", ""),
                pair("@default", "b"),
                pair("#layers/a/", "a"),
            ]
        );
        assert_eq!(
            result.scoped_path_aliases,
            [
                alias("a", "@root", "a"),
                alias("a", "~/", "a"),
                shared("b", "@default", "b"),
                shared("a", "#layers/a/", "a"),
            ]
        );
        assert_eq!(
            result.checked_alias_prefixes,
            [
                check("a", "@root"),
                check("a", "~/"),
                check("a", "#layers/a/"),
                check("", "#layers/a/"),
            ]
        );
    }

    /// Issue #8183: nested configs that inherit shared tsconfig `paths` push
    /// one scoped alias per `(package, path)`. Deduplicating and merging them
    /// must scale linearly with the pushed alias count (`N * N`) instead of
    /// scanning prior aliases or shared prefixes quadratically.
    #[test]
    fn nested_alias_deduplication_scales_linearly_with_package_count() {
        let measure = |packages: usize| -> usize {
            let shared_paths = packages;
            let mut nested = NestedConfigAliases::default();
            let none = FxHashSet::default();
            let before = ALIAS_PROBES.with(std::cell::Cell::get);
            for pass in 0..2 {
                for pkg in 0..packages {
                    let scope = format!("libs/pkg-{pkg:03}");
                    for path in 0..shared_paths {
                        let prefix = format!("@mono/shared-{path:03}");
                        let target = format!("libs/shared-{path:03}/src/index.ts");
                        nested.push(alias(&scope, &prefix, &target), false, &none);
                    }
                }
                assert_eq!(
                    nested.aliases.len(),
                    packages * shared_paths,
                    "pass {pass} must keep one entry per unique (package, path)"
                );
            }
            let mut result = AggregatedPluginResult::default();
            nested.merge_into(&mut result);
            let probes = ALIAS_PROBES.with(std::cell::Cell::get) - before;
            assert_eq!(result.scoped_path_aliases.len(), packages * shared_paths);
            assert_eq!(result.path_aliases.len(), shared_paths);
            assert!(
                result
                    .scoped_path_aliases
                    .iter()
                    .all(|entry| entry.fallback_scope.as_deref() == Some("")),
                "every shared inherited alias must keep the root fallback scope"
            );
            probes
        };

        let small = measure(10);
        let large = measure(40);
        // Total aliases grow by 16 (100 -> 1600): linear work grows by 16,
        // while `O(K * P)` merge scans grow by 64 and `O(K^2)` scans by 256.
        assert!(
            small > 0 && large <= 20 * small,
            "nested alias deduplication or merge grew super-linearly: {small} -> {large} probes"
        );
    }
}
