//! The union of two aggregated plugin results.

use super::{AggregatedPluginResult, PluginRegexValidationError, extend_unique, push_missing};

impl AggregatedPluginResult {
    /// Merge the result of each workspace run into `self`, with the workspace
    /// prefix applied. A workspace run gives its result and its workspace
    /// prefix, or its regex errors. Returns the regex errors of all runs.
    pub(crate) fn merge_workspace_results(
        &mut self,
        ws_results: Vec<Result<(Self, String), Vec<PluginRegexValidationError>>>,
    ) -> Result<(), Vec<PluginRegexValidationError>> {
        let mut regex_errors = Vec::new();
        for ws_result in ws_results {
            match ws_result {
                Ok((mut ws_result, ws_prefix)) => {
                    ws_result.apply_workspace_prefix(&ws_prefix);
                    ws_result.config_patterns.clear();
                    ws_result.script_used_packages.clear();
                    self.merge_into(ws_result);
                }
                Err(mut errors) => regex_errors.append(&mut errors),
            }
        }
        if regex_errors.is_empty() {
            Ok(())
        } else {
            Err(regex_errors)
        }
    }

    /// Merge `other` into `self`, taking the union of every field.
    ///
    /// Exhaustively destructures `Self` so adding a field to
    /// `AggregatedPluginResult` becomes a `missing field in pattern` compile
    /// error here instead of a silently-dropped field. See issue #444.
    ///
    /// Callers that need the workspace prefix applied must call
    /// [`Self::apply_workspace_prefix`] on `other` first; this method does not
    /// transform any path. Dedup-bearing fields (`active_plugins`, the virtual
    /// prefix/suffix, generated-pattern, and semantic framework-contract lists)
    /// deduplicate the incoming values against the contents already in `self`,
    /// matching the pre-#444 `seen`-set behavior. `entry_point_roles` is
    /// first-writer-wins.
    pub(crate) fn merge_into(&mut self, mut other: Self) {
        self.merge_dependency_credits(&mut other);
        self.merge_always_used(&mut other);
        self.merge_path_aliases(&mut other);
        self.merge_virtual_and_tsconfig_facts(&mut other);
        let Self {
            entry_patterns,
            // Only the config pass of one plugin run reads this field.
            replaced_entry_plugins: _,
            config_entry_patterns: _,
            replaced_used_export_plugins: _,
            config_used_export_patterns: _,
            entry_point_roles,
            config_patterns,
            // `merge_always_used` moved these fields.
            always_used: _,
            unloaded_config_files: _,
            discovered_always_used: _,
            project_root_always_used: _,
            used_exports,
            config_export_credits,
            used_class_members,
            framework_class_member_contracts,
            // `merge_dependency_credits` moved these fields.
            referenced_dependencies: _,
            package_referenced_dependencies: _,
            required_dependencies: _,
            dependency_references: _,
            setup_files,
            mocha_files,
            marked_files,
            test_alias_files,
            tooling_dependencies,
            plugin_tooling,
            script_used_packages,
            dependency_binaries: _,
            dev_dependency_names,
            // `merge_virtual_and_tsconfig_facts` moved these fields.
            virtual_module_prefixes: _,
            virtual_package_suffixes: _,
            generated_import_patterns: _,
            generated_type_import_prefixes: _,
            virtual_module_providers: _,
            // `merge_path_aliases` moved these fields.
            path_aliases: _,
            scoped_path_aliases: _,
            wildcard_aliases: _,
            checked_alias_prefixes: _,
            auto_imports,
            active_plugins,
            active_plugin_scopes,
            fixture_patterns,
            scss_include_paths,
            style_load_paths,
            static_dir_mappings,
            framework_static_dir_mappings,
            provided_dependencies,
            config_diagnostics,
            federation_sources,
            // `merge_virtual_and_tsconfig_facts` moved these fields.
            jsx_import_sources: _,
            jsx_package_credits: _,
            tsconfig_jsx_dirs: _,
            tsconfig_references: _,
            tsconfig_script_targets: _,
            web_server_app_dirs,
            resolved_config_files,
            production_output_bundling,
        } = other;

        self.entry_patterns.extend(entry_patterns);
        for (plugin_name, role) in entry_point_roles {
            self.entry_point_roles.entry(plugin_name).or_insert(role);
        }
        self.config_patterns.extend(config_patterns);
        self.used_exports.extend(used_exports);
        self.config_export_credits.extend(config_export_credits);
        self.used_class_members.extend(used_class_members);
        push_missing(
            &mut self.framework_class_member_contracts,
            framework_class_member_contracts,
        );
        self.setup_files.extend(setup_files);
        self.mocha_files.extend(mocha_files);
        self.marked_files.extend(marked_files);
        self.test_alias_files.extend(test_alias_files);
        self.tooling_dependencies.extend(tooling_dependencies);
        self.plugin_tooling.extend(plugin_tooling);
        self.dev_dependency_names.extend(dev_dependency_names);
        self.script_used_packages.extend(script_used_packages);
        self.auto_imports.extend(auto_imports);
        extend_unique(&mut self.active_plugins, active_plugins);
        push_missing(&mut self.active_plugin_scopes, active_plugin_scopes);
        self.fixture_patterns.extend(fixture_patterns);
        self.scss_include_paths.extend(scss_include_paths);
        push_missing(&mut self.style_load_paths, style_load_paths);
        self.static_dir_mappings.extend(static_dir_mappings);
        self.framework_static_dir_mappings
            .extend(framework_static_dir_mappings);
        self.provided_dependencies.extend(provided_dependencies);
        self.federation_sources.extend(federation_sources);
        push_missing(&mut self.web_server_app_dirs, web_server_app_dirs);
        push_missing(&mut self.config_diagnostics, config_diagnostics);
        self.resolved_config_files.extend(resolved_config_files);
        push_missing(
            &mut self.production_output_bundling,
            production_output_bundling,
        );
    }

    /// Move virtual-module, JSX, and tsconfig graph fields of `other` into `self`.
    fn merge_virtual_and_tsconfig_facts(&mut self, other: &mut Self) {
        extend_unique(
            &mut self.virtual_module_prefixes,
            std::mem::take(&mut other.virtual_module_prefixes),
        );
        extend_unique(
            &mut self.virtual_package_suffixes,
            std::mem::take(&mut other.virtual_package_suffixes),
        );
        extend_unique(
            &mut self.generated_import_patterns,
            std::mem::take(&mut other.generated_import_patterns),
        );
        extend_unique(
            &mut self.generated_type_import_prefixes,
            std::mem::take(&mut other.generated_type_import_prefixes),
        );
        push_missing(
            &mut self.virtual_module_providers,
            std::mem::take(&mut other.virtual_module_providers),
        );
        push_missing(
            &mut self.jsx_import_sources,
            std::mem::take(&mut other.jsx_import_sources),
        );
        push_missing(
            &mut self.jsx_package_credits,
            std::mem::take(&mut other.jsx_package_credits),
        );
        push_missing(
            &mut self.tsconfig_jsx_dirs,
            std::mem::take(&mut other.tsconfig_jsx_dirs),
        );
        push_missing(
            &mut self.tsconfig_references,
            std::mem::take(&mut other.tsconfig_references),
        );
        push_missing(
            &mut self.tsconfig_script_targets,
            std::mem::take(&mut other.tsconfig_script_targets),
        );
    }

    /// Move the fields of `other` that credit a dependency name without an
    /// import into `self`.
    fn merge_dependency_credits(&mut self, other: &mut Self) {
        self.referenced_dependencies
            .append(&mut other.referenced_dependencies);
        self.package_referenced_dependencies
            .append(&mut other.package_referenced_dependencies);
        push_missing(
            &mut self.required_dependencies,
            std::mem::take(&mut other.required_dependencies),
        );
        self.dependency_references
            .append(&mut other.dependency_references);
    }

    /// Move the path alias fields of `other` into `self`.
    fn merge_path_aliases(&mut self, other: &mut Self) {
        self.path_aliases.append(&mut other.path_aliases);
        self.scoped_path_aliases
            .append(&mut other.scoped_path_aliases);
        push_missing(
            &mut self.wildcard_aliases,
            std::mem::take(&mut other.wildcard_aliases),
        );
        push_missing(
            &mut self.checked_alias_prefixes,
            std::mem::take(&mut other.checked_alias_prefixes),
        );
    }

    /// Move the always-used file patterns of `other` into `self`.
    fn merge_always_used(&mut self, other: &mut Self) {
        self.always_used.append(&mut other.always_used);
        self.unloaded_config_files
            .extend(other.unloaded_config_files.drain());
        self.discovered_always_used
            .append(&mut other.discovered_always_used);
        // Each workspace that activates the plugin gives the same patterns.
        push_missing(
            &mut self.project_root_always_used,
            std::mem::take(&mut other.project_root_always_used),
        );
    }

    /// Prefix existing directory-scoped path aliases and convert package-level
    /// path aliases into workspace-scoped aliases.
    pub(super) fn prefix_workspace_path_aliases(&mut self, ws_prefix: &str) {
        self.scoped_path_aliases
            .retain_mut(|alias| prefix_scoped_alias(alias, ws_prefix));
        self.scoped_path_aliases
            .extend(
                self.path_aliases
                    .drain(..)
                    .filter_map(|(prefix, replacement)| {
                        let replacement = prefix_alias_replacement(&replacement, ws_prefix)?;
                        Some(fallow_graph::resolve::ScopedPathAlias {
                            scope: ws_prefix.to_string(),
                            prefix,
                            replacement,
                            fallback_scope: None,
                        })
                    }),
            );
    }
}

/// Map a package-relative scope to the root of the project.
pub(super) fn prefix_scope(scope: &mut String, ws_prefix: &str) {
    *scope = if scope.is_empty() {
        ws_prefix.to_string()
    } else {
        format!("{ws_prefix}/{scope}")
    };
}

/// Map a package-relative alias to the root of the project. Returns `false`
/// when its target is outside the project.
pub(super) fn prefix_scoped_alias(
    alias: &mut fallow_graph::resolve::ScopedPathAlias,
    ws_prefix: &str,
) -> bool {
    let Some(replacement) = prefix_alias_replacement(&alias.replacement, ws_prefix) else {
        return false;
    };
    alias.replacement = replacement;
    for scope in std::iter::once(&mut alias.scope).chain(&mut alias.fallback_scope) {
        let Some(prefixed) = prefix_alias_path(scope, ws_prefix) else {
            return false;
        };
        *scope = prefixed;
    }
    true
}

/// Map a package-relative wildcard alias to the root of the project. Returns
/// `false` when its target is outside the project.
pub(super) fn prefix_wildcard_alias(
    rule: &mut fallow_graph::resolve::WildcardAlias,
    ws_prefix: &str,
) -> bool {
    if rule.target_prefix.starts_with("../") {
        let resolved =
            super::super::resolve_parent_relative_pattern(&rule.target_prefix, ws_prefix);
        if resolved.starts_with("../") {
            return false;
        }
        rule.target_prefix = resolved;
    } else {
        rule.target_prefix = format!("{ws_prefix}/{}", rule.target_prefix);
    }
    prefix_scope(&mut rule.scope, ws_prefix);
    true
}

pub(super) fn prefix_alias_replacement(replacement: &str, ws_prefix: &str) -> Option<String> {
    if fallow_graph::resolve::is_package_alias_replacement(replacement) {
        Some(replacement.to_owned())
    } else {
        prefix_alias_path(replacement, ws_prefix)
    }
}

fn prefix_alias_path(replacement: &str, ws_prefix: &str) -> Option<String> {
    if replacement.starts_with("../") {
        let mut resolved = super::super::resolve_parent_relative_pattern(replacement, ws_prefix);
        // `../../` names an ancestor directory, which has no trailing slash.
        if replacement.trim_start_matches("../").is_empty() && resolved != replacement {
            resolved.truncate(resolved.trim_end_matches('/').len());
        }
        (!resolved.starts_with("../")).then_some(resolved)
    } else if replacement.is_empty() {
        Some(ws_prefix.to_string())
    } else {
        Some(format!("{ws_prefix}/{replacement}"))
    }
}
