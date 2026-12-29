//! Path aliases of the config files below the root of a plugin run.

use std::path::Path;

use fallow_graph::resolve::ScopedPathAlias;
use rustc_hash::FxHashSet;

use super::{AggregatedPluginResult, CheckedAliasPrefix, PluginResult, config_scope};
use crate::plugins::config_parser::path_to_config_string;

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
        for alias in std::mem::take(&mut plugin_result.scoped_path_aliases) {
            self.push(alias, true, &plugin_result.checked_alias_prefixes);
        }
        if !plugin_result.path_aliases.is_empty() {
            let package_scope = config_scope::nearest_package_dir(config_path, root)
                .and_then(|dir| Some(path_to_config_string(dir.strip_prefix(root).ok()?)));
            if let Some(scope) = package_scope {
                for (prefix, replacement) in std::mem::take(&mut plugin_result.path_aliases) {
                    let alias = ScopedPathAlias {
                        scope: scope.clone(),
                        prefix,
                        replacement,
                        fallback_scope: None,
                    };
                    self.push(alias, false, &plugin_result.checked_alias_prefixes);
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

    fn push(&mut self, alias: ScopedPathAlias, has_plugin_scope: bool, checked: &[String]) {
        if self.aliases.iter().any(|nested| nested.alias == alias) {
            return;
        }
        if checked.contains(&alias.prefix) {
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
        let mut shared: Vec<(String, String)> = Vec::new();
        for nested in &self.aliases {
            let ScopedPathAlias {
                prefix,
                replacement,
                ..
            } = &nested.alias;
            // A `/` alias names the root directory of one site.
            if prefix == "/" {
                continue;
            }
            let root_owns_prefix = self.root_prefixes.contains(prefix)
                || nested.has_plugin_scope
                    && result.path_aliases.iter().any(|(root, _)| root == prefix);
            if root_owns_prefix {
                continue;
            }
            shared.retain(|(existing, _)| existing != prefix);
            shared.push((prefix.clone(), replacement.clone()));
        }
        let shared_checks: Vec<CheckedAliasPrefix> = shared
            .iter()
            .filter(|(prefix, _)| self.checked_prefixes.iter().any(|it| it.prefix == *prefix))
            .map(|(prefix, _)| CheckedAliasPrefix {
                scope: String::new(),
                prefix: prefix.clone(),
            })
            .collect();
        for ScopedPathAlias {
            prefix,
            replacement,
            fallback_scope,
            ..
        } in self.aliases.iter_mut().map(|nested| &mut nested.alias)
        {
            if shared
                .iter()
                .any(|(shared_prefix, target)| shared_prefix == prefix && target == replacement)
            {
                *fallback_scope = Some(String::new());
            }
        }
        result.path_aliases.extend(shared);
        result
            .scoped_path_aliases
            .extend(self.aliases.into_iter().map(|nested| nested.alias));
        result.checked_alias_prefixes.extend(self.checked_prefixes);
        result.checked_alias_prefixes.extend(shared_checks);
    }
}
