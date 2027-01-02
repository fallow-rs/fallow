#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

#[path = "integration_test/bom_package_json.rs"]
mod bom_package_json;
#[path = "integration_test/command_file_references.rs"]
mod command_file_references;
#[path = "integration_test/common.rs"]
mod common;
#[path = "integration_test/enum_member_type_uses.rs"]
mod enum_member_type_uses;
#[path = "integration_test/process_command_credits.rs"]
mod process_command_credits;
use common::analyze as run;
#[path = "integration_test/fixture_file_exports.rs"]
mod fixture_file_exports;
#[path = "integration_test/hidden_dotdir_workspaces.rs"]
mod hidden_dotdir_workspaces;
#[path = "integration_test/pnpm_include_catalogs.rs"]
mod pnpm_include_catalogs;

#[path = "integration_test/ag_ui_agent_hooks.rs"]
mod ag_ui_agent_hooks;
#[path = "integration_test/alchemy_plugin.rs"]
mod alchemy_plugin;
#[path = "integration_test/analog.rs"]
mod analog;
#[path = "integration_test/angular_collections.rs"]
mod angular_collections;
#[path = "integration_test/angular_ng_package.rs"]
mod angular_ng_package;
#[path = "integration_test/angular_unrendered_component.rs"]
mod angular_unrendered_component;
#[path = "integration_test/astro_integration_entrypoints.rs"]
mod astro_integration_entrypoints;
#[path = "integration_test/astro_script_style_imports.rs"]
mod astro_script_style_imports;
#[path = "integration_test/astro_starlight_config.rs"]
mod astro_starlight_config;
#[path = "integration_test/astro_unrendered_component.rs"]
mod astro_unrendered_component;
#[path = "integration_test/astro_unused_component_prop.rs"]
mod astro_unused_component_prop;
#[path = "integration_test/babel_module_prefix.rs"]
mod babel_module_prefix;
#[path = "integration_test/babel_plugin_dependencies.rs"]
mod babel_plugin_dependencies;
#[path = "integration_test/babel_scoped_names.rs"]
mod babel_scoped_names;
#[path = "integration_test/barrel_exports.rs"]
mod barrel_exports;
#[path = "integration_test/basic_analysis.rs"]
mod basic_analysis;
#[path = "integration_test/biome_extends_packages.rs"]
mod biome_extends_packages;
#[path = "integration_test/bundler_entry_object_map.rs"]
mod bundler_entry_object_map;
#[path = "integration_test/bundler_nested_config_entry.rs"]
mod bundler_nested_config_entry;
#[path = "integration_test/caching.rs"]
mod caching;
#[path = "integration_test/callback_wrapper_provenance.rs"]
mod callback_wrapper_provenance;
#[path = "integration_test/changesets_local_modules.rs"]
mod changesets_local_modules;
#[path = "integration_test/class_factory_property_provenance.rs"]
mod class_factory_property_provenance;
#[path = "integration_test/class_member_default_alias.rs"]
mod class_member_default_alias;
#[path = "integration_test/class_member_inferred_receivers.rs"]
mod class_member_inferred_receivers;
#[path = "integration_test/class_value_projections.rs"]
mod class_value_projections;
#[path = "integration_test/class_value_source_shapes.rs"]
mod class_value_source_shapes;
#[path = "integration_test/config_export_forms.rs"]
mod config_export_forms;
#[path = "integration_test/config_file_targets_credit.rs"]
mod config_file_targets_credit;
#[path = "integration_test/config_function_locals.rs"]
mod config_function_locals;
#[path = "integration_test/config_glob_star_segment.rs"]
mod config_glob_star_segment;
#[path = "integration_test/config_required_dependencies.rs"]
mod config_required_dependencies;
#[path = "integration_test/config_workers.rs"]
mod config_workers;
#[path = "integration_test/config_working_directory.rs"]
mod config_working_directory;
#[path = "integration_test/contract_consumers.rs"]
mod contract_consumers;
#[path = "integration_test/copied_script_source.rs"]
mod copied_script_source;
#[path = "integration_test/credit_merged_namespaces.rs"]
mod credit_merged_namespaces;
#[path = "integration_test/css_in_js_styled.rs"]
mod css_in_js_styled;
#[path = "integration_test/css_modules.rs"]
mod css_modules;
#[path = "integration_test/css_package_subpath.rs"]
mod css_package_subpath;
#[path = "integration_test/css_url_package_credit.rs"]
mod css_url_package_credit;
#[path = "integration_test/cycles_allow.rs"]
mod cycles_allow;
#[path = "integration_test/cycles_elided_type_imports.rs"]
mod cycles_elided_type_imports;
#[path = "integration_test/cycles_ignore_lazy_imports.rs"]
mod cycles_ignore_lazy_imports;
#[path = "integration_test/cycles_type_used_value_imports.rs"]
mod cycles_type_used_value_imports;
#[path = "integration_test/declaration_runtime_sibling.rs"]
mod declaration_runtime_sibling;
#[path = "integration_test/deno_workspace.rs"]
mod deno_workspace;
#[path = "integration_test/dependencies.rs"]
mod dependencies;
#[path = "integration_test/deprecated_exports.rs"]
mod deprecated_exports;
#[path = "integration_test/directory_resolution.rs"]
mod directory_resolution;
#[path = "integration_test/dotenv_plugin.rs"]
mod dotenv_plugin;
#[path = "integration_test/dprint_plugin.rs"]
mod dprint_plugin;
#[path = "integration_test/dumi.rs"]
mod dumi;
#[path = "integration_test/duplicate_export_aliases.rs"]
mod duplicate_export_aliases;
#[path = "integration_test/duplicate_export_framework_forwards.rs"]
mod duplicate_export_framework_forwards;
#[path = "integration_test/duplicate_prop_shape.rs"]
mod duplicate_prop_shape;
#[path = "integration_test/dynamic_import_glob_excludes.rs"]
mod dynamic_import_glob_excludes;
#[path = "integration_test/dynamic_import_parent_patterns.rs"]
mod dynamic_import_parent_patterns;
#[path = "integration_test/dynamic_import_specifier_shapes.rs"]
mod dynamic_import_specifier_shapes;
#[path = "integration_test/dynamic_import_then.rs"]
mod dynamic_import_then;
#[path = "integration_test/dynamic_imports.rs"]
mod dynamic_imports;
#[path = "integration_test/editorconfig_checker_plugin.rs"]
mod editorconfig_checker_plugin;
#[path = "integration_test/effect_dead_code.rs"]
mod effect_dead_code;
#[path = "integration_test/effect_schema_exports_as_types.rs"]
mod effect_schema_exports_as_types;
#[path = "integration_test/egg_framework_plugin.rs"]
mod egg_framework_plugin;
#[path = "integration_test/entry_dot_slash_prefix.rs"]
mod entry_dot_slash_prefix;
#[path = "integration_test/entry_load_closure.rs"]
mod entry_load_closure;
#[path = "integration_test/entry_output_mapping.rs"]
mod entry_output_mapping;
#[path = "integration_test/entry_point_spans.rs"]
mod entry_point_spans;
#[path = "integration_test/esbuild_entry_points.rs"]
mod esbuild_entry_points;
#[path = "integration_test/eslint_extends_crediting.rs"]
mod eslint_extends_crediting;
#[path = "integration_test/eve_agent_plugin.rs"]
mod eve_agent_plugin;
#[path = "integration_test/expo_config_plugins.rs"]
mod expo_config_plugins;
#[path = "integration_test/external_plugins.rs"]
mod external_plugins;
#[path = "integration_test/false_positive_fixes.rs"]
mod false_positive_fixes;
#[path = "integration_test/flow_style_pnpm_workspace.rs"]
mod flow_style_pnpm_workspace;
#[path = "integration_test/framework_convention_coverage_astro_gatsby.rs"]
mod framework_convention_coverage_astro_gatsby;
#[path = "integration_test/framework_convention_coverage_common.rs"]
mod framework_convention_coverage_common;
#[path = "integration_test/framework_convention_coverage_docusaurus.rs"]
mod framework_convention_coverage_docusaurus;
#[path = "integration_test/framework_convention_coverage_electron.rs"]
mod framework_convention_coverage_electron;
#[path = "integration_test/framework_convention_coverage_expo_tanstack.rs"]
mod framework_convention_coverage_expo_tanstack;
#[path = "integration_test/framework_convention_coverage_mintlify.rs"]
mod framework_convention_coverage_mintlify;
#[path = "integration_test/framework_convention_coverage_router.rs"]
mod framework_convention_coverage_router;
#[path = "integration_test/framework_convention_coverage_vitepress.rs"]
mod framework_convention_coverage_vitepress;
#[path = "integration_test/frameworks.rs"]
mod frameworks;
#[path = "integration_test/github_action_manifest_entries.rs"]
mod github_action_manifest_entries;
#[path = "integration_test/graph_cache_transparency.rs"]
mod graph_cache_transparency;
#[path = "integration_test/graphql_config_plugin.rs"]
mod graphql_config_plugin;
#[path = "integration_test/graphql_imports.rs"]
mod graphql_imports;
#[path = "integration_test/gulp_plugin.rs"]
mod gulp_plugin;
#[path = "integration_test/hoisted_root_plugin_activation.rs"]
mod hoisted_root_plugin_activation;
#[path = "integration_test/hono_html_tagged_template.rs"]
mod hono_html_tagged_template;
#[path = "integration_test/html_entry.rs"]
mod html_entry;
#[path = "integration_test/import_load_kinds.rs"]
mod import_load_kinds;
#[path = "integration_test/import_meta_resolve_package.rs"]
mod import_meta_resolve_package;
#[path = "integration_test/issue_1032_tsconfig_sibling_src_paths.rs"]
mod issue_1032_tsconfig_sibling_src_paths;
#[path = "integration_test/issue_1304_effect_schema_same_name.rs"]
mod issue_1304_effect_schema_same_name;
#[path = "integration_test/issue_2349_module_augmentation.rs"]
mod issue_2349_module_augmentation;
#[path = "integration_test/issue_2356_local_namespace.rs"]
mod issue_2356_local_namespace;
#[path = "integration_test/issue_2357_ambient_star_reexport.rs"]
mod issue_2357_ambient_star_reexport;
#[path = "integration_test/issue_2365_import_equals.rs"]
mod issue_2365_import_equals;
#[path = "integration_test/issue_2372_star_barrel_whole_module.rs"]
mod issue_2372_star_barrel_whole_module;
#[path = "integration_test/issue_2373_entry_namespace_chain.rs"]
mod issue_2373_entry_namespace_chain;
#[path = "integration_test/issue_2374_default_specifier.rs"]
mod issue_2374_default_specifier;
#[path = "integration_test/issue_2375_ambient_type_star.rs"]
mod issue_2375_ambient_type_star;
#[path = "integration_test/issue_4579_entry_reexport_via_star_barrel.rs"]
mod issue_4579_entry_reexport_via_star_barrel;
#[path = "integration_test/issue_546_storybook_runtime_resources.rs"]
mod issue_546_storybook_runtime_resources;
#[path = "integration_test/issue_6691_re_export_graph.rs"]
mod issue_6691_re_export_graph;
#[path = "integration_test/issue_7317_factory_instance_credit.rs"]
mod issue_7317_factory_instance_credit;
#[path = "integration_test/issue_914_pnpm_bare_binary.rs"]
mod issue_914_pnpm_bare_binary;
#[path = "integration_test/issue_948_vscode_provider_members.rs"]
mod issue_948_vscode_provider_members;
#[path = "integration_test/issue_952_package_path_resolution.rs"]
mod issue_952_package_path_resolution;
#[path = "integration_test/issue_954_pino_transport_target.rs"]
mod issue_954_pino_transport_target;
#[path = "integration_test/jsconfig_paths.rs"]
mod jsconfig_paths;
#[path = "integration_test/jsdoc_import_tag.rs"]
mod jsdoc_import_tag;
#[path = "integration_test/jsx_assets_and_jsdoc.rs"]
mod jsx_assets_and_jsdoc;
#[path = "integration_test/jsx_automatic_runtime.rs"]
mod jsx_automatic_runtime;
#[path = "integration_test/jsx_import_source_pragma.rs"]
mod jsx_import_source_pragma;
#[path = "integration_test/kibana_framework_plugin.rs"]
mod kibana_framework_plugin;
#[path = "integration_test/lingui_plugin.rs"]
mod lingui_plugin;
#[path = "integration_test/link_dependency_workspaces.rs"]
mod link_dependency_workspaces;
#[path = "integration_test/lit_unrendered_element.rs"]
mod lit_unrendered_element;
#[path = "integration_test/lit_unused_state.rs"]
mod lit_unused_state;
#[path = "integration_test/member_detection.rs"]
mod member_detection;
#[path = "integration_test/metro_extra_node_modules.rs"]
mod metro_extra_node_modules;
#[path = "integration_test/mkdocs_extra_assets.rs"]
mod mkdocs_extra_assets;
#[path = "integration_test/module_dir_path_references.rs"]
mod module_dir_path_references;
#[path = "integration_test/module_object_escapes.rs"]
mod module_object_escapes;
#[path = "integration_test/monorepo_scaling.rs"]
mod monorepo_scaling;
#[path = "integration_test/n8n_plugin.rs"]
mod n8n_plugin;
#[path = "integration_test/nested_local_path_dependency.rs"]
mod nested_local_path_dependency;
#[path = "integration_test/nesting_too_deep_diagnostic.rs"]
mod nesting_too_deep_diagnostic;
#[path = "integration_test/nextjs_turbopack_resolve_alias.rs"]
mod nextjs_turbopack_resolve_alias;
#[path = "integration_test/nub_script_commands.rs"]
mod nub_script_commands;
#[path = "integration_test/nx_project_json.rs"]
mod nx_project_json;
#[path = "integration_test/oclif_plugin.rs"]
mod oclif_plugin;
#[path = "integration_test/openapi_ts_plugin.rs"]
mod openapi_ts_plugin;
#[path = "integration_test/opentelemetry_plugin.rs"]
mod opentelemetry_plugin;
#[path = "integration_test/orm_entity_reflection.rs"]
mod orm_entity_reflection;
#[path = "integration_test/output_extension_sibling.rs"]
mod output_extension_sibling;
#[path = "integration_test/package_dist_to_src_entries.rs"]
mod package_dist_to_src_entries;
#[cfg(unix)]
#[path = "integration_test/package_manager_layouts.rs"]
mod package_manager_layouts;
#[path = "integration_test/parse_degraded_diagnostic.rs"]
mod parse_degraded_diagnostic;
#[path = "integration_test/redwoodsdk.rs"]
mod redwoodsdk;
#[path = "integration_test/relative_tsconfig_output_import.rs"]
mod relative_tsconfig_output_import;
#[path = "integration_test/release_it_plugin.rs"]
mod release_it_plugin;
#[path = "integration_test/rspress_theme.rs"]
mod rspress_theme;
#[path = "integration_test/rules_config.rs"]
mod rules_config;
#[path = "integration_test/runner_config_commands.rs"]
mod runner_config_commands;
#[path = "integration_test/runtime_loaded_folders.rs"]
mod runtime_loaded_folders;
#[path = "integration_test/safe_analysis.rs"]
mod safe_analysis;
#[path = "integration_test/sfc_parsing.rs"]
mod sfc_parsing;
#[path = "integration_test/sibling_isolation.rs"]
mod sibling_isolation;
#[path = "integration_test/signature_backing_unused_backer.rs"]
mod signature_backing_unused_backer;
#[path = "integration_test/size_limit_plugin.rs"]
mod size_limit_plugin;
#[path = "integration_test/skipped_file_reachability_caveat.rs"]
mod skipped_file_reachability_caveat;
#[path = "integration_test/solid_start.rs"]
mod solid_start;
#[path = "integration_test/ssr_load_module.rs"]
mod ssr_load_module;
#[path = "integration_test/strapi_plugin.rs"]
mod strapi_plugin;
#[path = "integration_test/style_preprocessor_packages.rs"]
mod style_preprocessor_packages;
#[path = "integration_test/stylelint_config_strings.rs"]
mod stylelint_config_strings;
#[path = "integration_test/svelte_config.rs"]
mod svelte_config;
#[path = "integration_test/svelte_dead_event.rs"]
mod svelte_dead_event;
#[path = "integration_test/svelte_props_duplicate_export.rs"]
mod svelte_props_duplicate_export;
#[path = "integration_test/symlink_root_containment.rs"]
mod symlink_root_containment;
#[path = "integration_test/tool_convention_entries.rs"]
mod tool_convention_entries;
#[path = "integration_test/tsc_project_entries.rs"]
mod tsc_project_entries;
#[path = "integration_test/tsconfig_paths_into_node_modules.rs"]
mod tsconfig_paths_into_node_modules;
#[path = "integration_test/tsconfig_solution_owner_paths.rs"]
mod tsconfig_solution_owner_paths;
#[path = "integration_test/tsdown_root_workspace_globs.rs"]
mod tsdown_root_workspace_globs;
#[path = "integration_test/type_test_entries.rs"]
mod type_test_entries;
#[path = "integration_test/typed_receiver_scoping.rs"]
mod typed_receiver_scoping;
#[path = "integration_test/typeof_import_module_type.rs"]
mod typeof_import_module_type;
#[path = "integration_test/types_only_package_entry.rs"]
mod types_only_package_entry;
#[path = "integration_test/unmeasured_zero_diagnostics.rs"]
mod unmeasured_zero_diagnostics;
#[path = "integration_test/unplugin_icons_plugin.rs"]
mod unplugin_icons_plugin;
#[path = "integration_test/unreachable_exports.rs"]
mod unreachable_exports;
#[path = "integration_test/vercel_api_directory_functions.rs"]
mod vercel_api_directory_functions;
#[path = "integration_test/vite_plugin_pages_plugin.rs"]
mod vite_plugin_pages_plugin;
#[path = "integration_test/vite_plugin_pwa_plugin.rs"]
mod vite_plugin_pwa_plugin;
#[path = "integration_test/vitest_inline_projects_tests_dir.rs"]
mod vitest_inline_projects_tests_dir;
#[path = "integration_test/vitest_jsx_import_source.rs"]
mod vitest_jsx_import_source;
#[path = "integration_test/vitest_jsx_project_scopes.rs"]
mod vitest_jsx_project_scopes;
#[path = "integration_test/waku.rs"]
mod waku;
#[path = "integration_test/workspace_config_file_dependency_scope.rs"]
mod workspace_config_file_dependency_scope;
#[path = "integration_test/workspace_package_json_inline_config.rs"]
mod workspace_package_json_inline_config;
#[path = "integration_test/workspaces.rs"]
mod workspaces;

#[path = "integration_test/absent_component_listeners.rs"]
mod absent_component_listeners;
#[path = "integration_test/absent_component_props.rs"]
mod absent_component_props;
#[path = "integration_test/absent_component_slots.rs"]
mod absent_component_slots;
#[path = "integration_test/boundary_violations.rs"]
mod boundary_violations;
#[path = "integration_test/capability_e_route_exports.rs"]
mod capability_e_route_exports;
#[path = "integration_test/computed_enum_key_members.rs"]
mod computed_enum_key_members;
#[path = "integration_test/config_file_loading.rs"]
mod config_file_loading;
#[path = "integration_test/create_require_inline.rs"]
mod create_require_inline;
#[path = "integration_test/css_modules_composes_from.rs"]
mod css_modules_composes_from;
#[path = "integration_test/css_modules_unused.rs"]
mod css_modules_unused;
#[path = "integration_test/dev_dep_in_prod.rs"]
mod dev_dep_in_prod;
#[path = "integration_test/invalid_client_exports.rs"]
mod invalid_client_exports;
#[path = "integration_test/issue_7366_convention_routes.rs"]
mod issue_7366_convention_routes;
#[path = "integration_test/macro_import_build_time.rs"]
mod macro_import_build_time;
#[path = "integration_test/misplaced_directive.rs"]
mod misplaced_directive;
#[path = "integration_test/mixed_client_server_barrel.rs"]
mod mixed_client_server_barrel;
#[path = "integration_test/nextjs_route_tree.rs"]
mod nextjs_route_tree;
#[path = "integration_test/node_test_bare_default_patterns.rs"]
mod node_test_bare_default_patterns;
#[path = "integration_test/non_loading_edges.rs"]
mod non_loading_edges;
#[path = "integration_test/override_value_references.rs"]
mod override_value_references;
#[path = "integration_test/pnpm_override_selectors.rs"]
mod pnpm_override_selectors;
#[path = "integration_test/pnpm_package_json_overrides_version.rs"]
mod pnpm_package_json_overrides_version;
#[path = "integration_test/pnpm_workspace_layout_diagnostics.rs"]
mod pnpm_workspace_layout_diagnostics;
#[cfg(unix)]
#[path = "integration_test/pnpm_workspace_link_out_of_project.rs"]
mod pnpm_workspace_link_out_of_project;
#[path = "integration_test/pnpm_workspace_overrides_precedence.rs"]
mod pnpm_workspace_overrides_precedence;
#[path = "integration_test/pnpmfile_hooks.rs"]
mod pnpmfile_hooks;
#[path = "integration_test/policy_violations.rs"]
mod policy_violations;
#[path = "integration_test/private_type_leaks.rs"]
mod private_type_leaks;
#[path = "integration_test/production_mode.rs"]
mod production_mode;
#[path = "integration_test/proof_forging.rs"]
mod proof_forging;
#[path = "integration_test/proof_soundness.rs"]
mod proof_soundness;
#[path = "integration_test/prop_drilling.rs"]
mod prop_drilling;
#[path = "integration_test/re_export_chains.rs"]
mod re_export_chains;
#[path = "integration_test/react_class_statics.rs"]
mod react_class_statics;
#[path = "integration_test/react_component_intel.rs"]
mod react_component_intel;
#[path = "integration_test/react_native_platform_family_re_export.rs"]
mod react_native_platform_family_re_export;
#[path = "integration_test/react_native_platform_self_import.rs"]
mod react_native_platform_self_import;
#[path = "integration_test/render_fan_in.rs"]
mod render_fan_in;
#[path = "integration_test/require_resolve_relative.rs"]
mod require_resolve_relative;
#[path = "integration_test/required_class_members.rs"]
mod required_class_members;
#[path = "integration_test/resolve_call_unlisted.rs"]
mod resolve_call_unlisted;
#[path = "integration_test/security_catalogue_categories.rs"]
mod security_catalogue_categories;
#[path = "integration_test/security_client_leak_runnable_reads.rs"]
mod security_client_leak_runnable_reads;
#[path = "integration_test/security_client_server_leak.rs"]
mod security_client_server_leak;
#[path = "integration_test/security_dangerous_html.rs"]
mod security_dangerous_html;
#[path = "integration_test/security_dead_code_cross_link.rs"]
mod security_dead_code_cross_link;
#[path = "integration_test/security_declarative_validation.rs"]
mod security_declarative_validation;
#[path = "integration_test/security_evasion_shapes.rs"]
mod security_evasion_shapes;
#[path = "integration_test/security_framework_entry_sources.rs"]
mod security_framework_entry_sources;
#[path = "integration_test/security_framework_sinks.rs"]
mod security_framework_sinks;
#[path = "integration_test/security_hardcoded_secret.rs"]
mod security_hardcoded_secret;
#[path = "integration_test/security_imported_callees.rs"]
mod security_imported_callees;
#[path = "integration_test/security_multihop_taint.rs"]
mod security_multihop_taint;
#[path = "integration_test/security_react_router_client_roots.rs"]
mod security_react_router_client_roots;
#[path = "integration_test/security_react_router_open_redirect.rs"]
mod security_react_router_open_redirect;
#[path = "integration_test/security_remix_open_redirect.rs"]
mod security_remix_open_redirect;
#[path = "integration_test/security_request_receivers.rs"]
mod security_request_receivers;
#[path = "integration_test/security_scope_local_bindings.rs"]
mod security_scope_local_bindings;
#[path = "integration_test/security_secret_to_network.rs"]
mod security_secret_to_network;
#[path = "integration_test/security_server_only_load_forms.rs"]
mod security_server_only_load_forms;
#[path = "integration_test/security_shape_matrix.rs"]
mod security_shape_matrix;
#[path = "integration_test/security_ssrf_browser_only.rs"]
mod security_ssrf_browser_only;
#[path = "integration_test/security_taint_confidence.rs"]
mod security_taint_confidence;
#[path = "integration_test/security_template_xss_sinks.rs"]
mod security_template_xss_sinks;
#[path = "integration_test/sfc_template_assets.rs"]
mod sfc_template_assets;
#[path = "integration_test/stale_suppressions.rs"]
mod stale_suppressions;
#[path = "integration_test/suppression_comments.rs"]
mod suppression_comments;
#[path = "integration_test/test_entry_fallbacks.rs"]
mod test_entry_fallbacks;
#[path = "integration_test/test_only_deps.rs"]
mod test_only_deps;
#[path = "integration_test/thin_wrapper.rs"]
mod thin_wrapper;
#[path = "integration_test/type_only_deps.rs"]
mod type_only_deps;
#[path = "integration_test/unprovided_injects.rs"]
mod unprovided_injects;
#[path = "integration_test/unrendered_components.rs"]
mod unrendered_components;
#[path = "integration_test/unrendered_components_namespace.rs"]
mod unrendered_components_namespace;
#[path = "integration_test/unresolved_import_anchor.rs"]
mod unresolved_import_anchor;
#[path = "integration_test/unused_component_emits.rs"]
mod unused_component_emits;
#[path = "integration_test/unused_component_io_angular.rs"]
mod unused_component_io_angular;
#[path = "integration_test/unused_component_props.rs"]
mod unused_component_props;
#[path = "integration_test/unused_enum_members.rs"]
mod unused_enum_members;
#[path = "integration_test/unused_load_data_keys.rs"]
mod unused_load_data_keys;
#[path = "integration_test/unused_namespace_members.rs"]
mod unused_namespace_members;
#[path = "integration_test/unused_protected_class_members.rs"]
mod unused_protected_class_members;
#[path = "integration_test/unused_react_props.rs"]
mod unused_react_props;
#[path = "integration_test/unused_react_props_declared.rs"]
mod unused_react_props_declared;
#[path = "integration_test/unused_server_actions.rs"]
mod unused_server_actions;
#[path = "integration_test/unused_store_members.rs"]
mod unused_store_members;
#[path = "integration_test/web_components.rs"]
mod web_components;
#[path = "integration_test/workspace_cross_imports.rs"]
mod workspace_cross_imports;
#[path = "integration_test/workspace_internal_deps.rs"]
mod workspace_internal_deps;
#[path = "integration_test/workspace_plugin_aliases.rs"]
mod workspace_plugin_aliases;

#[path = "integration_test/ci_action_command_inputs.rs"]
mod ci_action_command_inputs;
#[path = "integration_test/ci_bun_file_runner.rs"]
mod ci_bun_file_runner;
#[path = "integration_test/ci_working_directory.rs"]
mod ci_working_directory;
#[path = "integration_test/command_file_credits.rs"]
mod command_file_credits;
#[path = "integration_test/dockerfile_container_paths.rs"]
mod dockerfile_container_paths;
#[path = "integration_test/in_operator_member_probe.rs"]
mod in_operator_member_probe;
#[path = "integration_test/inheritance_members.rs"]
mod inheritance_members;
#[path = "integration_test/instanceof_guard_positions.rs"]
mod instanceof_guard_positions;
#[path = "integration_test/issue_1441_factory_return_member.rs"]
mod issue_1441_factory_return_member;
#[path = "integration_test/issue_1640_commit_and_tag_version_updater.rs"]
mod issue_1640_commit_and_tag_version_updater;
#[path = "integration_test/issue_1785_typed_property_hop.rs"]
mod issue_1785_typed_property_hop;
#[path = "integration_test/issue_1788_local_class_options.rs"]
mod issue_1788_local_class_options;
#[path = "integration_test/issue_1821_per_class_this_scoping.rs"]
mod issue_1821_per_class_this_scoping;
#[path = "integration_test/issue_1821_private_field_di.rs"]
mod issue_1821_private_field_di;
#[path = "integration_test/issue_1858_object_literal_factory_return.rs"]
mod issue_1858_object_literal_factory_return;
#[path = "integration_test/issue_1863_interface_property_dispatch.rs"]
mod issue_1863_interface_property_dispatch;
#[path = "integration_test/issue_1910_generic_inherited_property.rs"]
mod issue_1910_generic_inherited_property;
#[path = "integration_test/issue_1911_unlisted_alias.rs"]
mod issue_1911_unlisted_alias;
#[path = "integration_test/issue_2005_jsdom_optional_peer_canvas.rs"]
mod issue_2005_jsdom_optional_peer_canvas;
#[path = "integration_test/issue_2006_cli_flag_value_dependency.rs"]
mod issue_2006_cli_flag_value_dependency;
#[path = "integration_test/issue_2213_jest_mock_phantom_package.rs"]
mod issue_2213_jest_mock_phantom_package;
#[path = "integration_test/issue_2225_root_manual_mocks.rs"]
mod issue_2225_root_manual_mocks;
#[path = "integration_test/issue_2348_jsx_namespace_member.rs"]
mod issue_2348_jsx_namespace_member;
#[path = "integration_test/issue_2355_astro_mdx_member_tags.rs"]
mod issue_2355_astro_mdx_member_tags;
#[path = "integration_test/issue_2376_mdx_import_prose.rs"]
mod issue_2376_mdx_import_prose;
#[path = "integration_test/issue_2377_whole_object_use.rs"]
mod issue_2377_whole_object_use;
#[path = "integration_test/issue_2387_convex_custom_functions.rs"]
mod issue_2387_convex_custom_functions;
#[path = "integration_test/issue_2390_trace_consistency.rs"]
mod issue_2390_trace_consistency;
#[path = "integration_test/issue_2391_namespace_credit.rs"]
mod issue_2391_namespace_credit;
#[path = "integration_test/issue_2393_mdx_statements.rs"]
mod issue_2393_mdx_statements;
#[path = "integration_test/issue_2395_css_module_credit.rs"]
mod issue_2395_css_module_credit;
#[path = "integration_test/issue_2397_default_export_credit.rs"]
mod issue_2397_default_export_credit;
#[path = "integration_test/issue_2505_rnstorybook_support.rs"]
mod issue_2505_rnstorybook_support;
#[path = "integration_test/issue_2622_nested_build_ignored.rs"]
mod issue_2622_nested_build_ignored;
#[path = "integration_test/issue_2638_default_ignore_exclusions.rs"]
mod issue_2638_default_ignore_exclusions;
#[path = "integration_test/issue_2698_module_federation.rs"]
mod issue_2698_module_federation;
#[path = "integration_test/issue_2753_bundler_entries.rs"]
mod issue_2753_bundler_entries;
#[path = "integration_test/issue_2757_federation_option_shapes.rs"]
mod issue_2757_federation_option_shapes;
#[path = "integration_test/issue_2940_ignore_pattern_negation.rs"]
mod issue_2940_ignore_pattern_negation;
#[path = "integration_test/issue_2952_package_imports_workspace_dep.rs"]
mod issue_2952_package_imports_workspace_dep;
#[path = "integration_test/issue_2954_lint_targets_not_entries.rs"]
mod issue_2954_lint_targets_not_entries;
#[path = "integration_test/issue_6220_sentry_tanstackstart.rs"]
mod issue_6220_sentry_tanstackstart;
#[path = "integration_test/one_local_name_two_classes.rs"]
mod one_local_name_two_classes;
#[path = "integration_test/orphan_module_declaration_files.rs"]
mod orphan_module_declaration_files;
#[path = "integration_test/workspace_hoisted_package_imports.rs"]
mod workspace_hoisted_package_imports;

#[path = "integration_test/issue_2794_federation_shared.rs"]
mod issue_2794_federation_shared;

#[path = "integration_test/issue_2795_federation_runtime_remotes.rs"]
mod issue_2795_federation_runtime_remotes;
#[path = "integration_test/issue_2831_storybook_stories_base.rs"]
mod issue_2831_storybook_stories_base;
#[path = "integration_test/issue_2842_storybook_cross_workspace.rs"]
mod issue_2842_storybook_cross_workspace;
#[path = "integration_test/issue_2876_federation_follow_ups.rs"]
mod issue_2876_federation_follow_ups;
#[path = "integration_test/issue_346_static_factory_method.rs"]
mod issue_346_static_factory_method;
#[path = "integration_test/issue_3489_import_meta_glob_extglob.rs"]
mod issue_3489_import_meta_glob_extglob;
#[path = "integration_test/issue_3886_shell_helper_scripts.rs"]
mod issue_3886_shell_helper_scripts;
#[path = "integration_test/issue_4532_import_meta_glob_query.rs"]
mod issue_4532_import_meta_glob_query;
#[path = "integration_test/issue_4672_sfc_module_script_imports.rs"]
mod issue_4672_sfc_module_script_imports;
#[path = "integration_test/issue_4714_4715_svelte_template_tags.rs"]
mod issue_4714_4715_svelte_template_tags;
#[path = "integration_test/issue_4716_vite_workspace_rollup_input.rs"]
mod issue_4716_vite_workspace_rollup_input;
#[path = "integration_test/issue_4724_cross_file_holder_prototype_reads.rs"]
mod issue_4724_cross_file_holder_prototype_reads;
#[path = "integration_test/issue_4771_vite_alias_interface_members.rs"]
mod issue_4771_vite_alias_interface_members;
#[path = "integration_test/issue_4942_svelte_markup_dispatch.rs"]
mod issue_4942_svelte_markup_dispatch;
#[path = "integration_test/issue_5233_exported_singleton_instance.rs"]
mod issue_5233_exported_singleton_instance;
#[path = "integration_test/issue_5385_vite_rolldown_options_input.rs"]
mod issue_5385_vite_rolldown_options_input;
#[path = "integration_test/issue_5386_vite_plus_build_inputs.rs"]
mod issue_5386_vite_plus_build_inputs;
#[path = "integration_test/issue_5565_vite_plus_config_exports.rs"]
mod issue_5565_vite_plus_config_exports;
#[path = "integration_test/issue_5566_vitest_projects_conditional_spread.rs"]
mod issue_5566_vitest_projects_conditional_spread;
#[path = "integration_test/issue_5626_nested_manifest_source.rs"]
mod issue_5626_nested_manifest_source;
#[path = "integration_test/issue_604_vite_rollup_path_helpers.rs"]
mod issue_604_vite_rollup_path_helpers;
#[path = "integration_test/issue_605_new_class_member.rs"]
mod issue_605_new_class_member;
#[path = "integration_test/issue_616_browser_extension_manifest.rs"]
mod issue_616_browser_extension_manifest;
#[path = "integration_test/issue_617_obsidian_plugin.rs"]
mod issue_617_obsidian_plugin;
#[path = "integration_test/issue_7436_import_meta_glob_root_alias.rs"]
mod issue_7436_import_meta_glob_root_alias;
#[path = "integration_test/issue_752_svelte_typed_props.rs"]
mod issue_752_svelte_typed_props;
#[path = "integration_test/issue_753_oxlint_cli_tooling.rs"]
mod issue_753_oxlint_cli_tooling;
#[path = "integration_test/issue_758_danger_no_dep.rs"]
mod issue_758_danger_no_dep;
#[path = "integration_test/issue_772_workspace_plugin_merge.rs"]
mod issue_772_workspace_plugin_merge;
#[path = "integration_test/issue_845_instanceof_narrowing.rs"]
mod issue_845_instanceof_narrowing;
#[path = "integration_test/issue_910_structural_class_member_usage.rs"]
mod issue_910_structural_class_member_usage;

#[path = "integration_test/issue_844_usememo_instance.rs"]
mod issue_844_usememo_instance;
#[path = "integration_test/lit_custom_element.rs"]
mod lit_custom_element;
#[path = "integration_test/scoped_used_class_members.rs"]
mod scoped_used_class_members;
#[path = "integration_test/scss_partials.rs"]
mod scss_partials;
#[path = "integration_test/style_load_paths.rs"]
mod style_load_paths;
#[path = "integration_test/super_method_calls.rs"]
mod super_method_calls;
#[path = "integration_test/vite_asset_query_imports.rs"]
mod vite_asset_query_imports;
#[path = "integration_test/vite_sass_crediting.rs"]
mod vite_sass_crediting;

#[path = "integration_test/angular_template_members.rs"]
mod angular_template_members;
#[path = "integration_test/arrow_wrapped_imports.rs"]
mod arrow_wrapped_imports;
#[path = "integration_test/bin_script_deps.rs"]
mod bin_script_deps;
#[path = "integration_test/entry_export_validation.rs"]
mod entry_export_validation;
#[path = "integration_test/issue_1301_bun_catalog.rs"]
mod issue_1301_bun_catalog;
#[path = "integration_test/issue_1648_unused_prop_ignore_pattern.rs"]
mod issue_1648_unused_prop_ignore_pattern;
#[path = "integration_test/issue_195_non_source_entry_points.rs"]
mod issue_195_non_source_entry_points;
#[path = "integration_test/issue_2019_cli_flag_convention_table.rs"]
mod issue_2019_cli_flag_convention_table;
#[path = "integration_test/issue_2069_npm_overrides.rs"]
mod issue_2069_npm_overrides;
#[path = "integration_test/issue_2358_bun_lockb_diagnostic.rs"]
mod issue_2358_bun_lockb_diagnostic;
#[path = "integration_test/issue_2367_bun_resolutions.rs"]
mod issue_2367_bun_resolutions;
#[path = "integration_test/issue_2955_package_cycles.rs"]
mod issue_2955_package_cycles;
#[path = "integration_test/issue_3078_catalog_overrides.rs"]
mod issue_3078_catalog_overrides;
#[path = "integration_test/issue_317_namespace_barrel_ignore_exports.rs"]
mod issue_317_namespace_barrel_ignore_exports;
#[path = "integration_test/issue_329_pnpm_catalog.rs"]
mod issue_329_pnpm_catalog;
#[path = "integration_test/issue_334_unresolved_catalog_ref.rs"]
mod issue_334_unresolved_catalog_ref;
#[path = "integration_test/issue_336_unused_overrides.rs"]
mod issue_336_unused_overrides;
#[path = "integration_test/issue_3525_oxlint_config_names.rs"]
mod issue_3525_oxlint_config_names;
#[path = "integration_test/issue_358_custom_eslint_config.rs"]
mod issue_358_custom_eslint_config;
#[path = "integration_test/issue_359_empty_catalog_group.rs"]
mod issue_359_empty_catalog_group;
#[path = "integration_test/issue_396_397_399_typeof_import_and_new_url.rs"]
mod issue_396_397_399_typeof_import_and_new_url;
#[path = "integration_test/issue_461_hidden_dotdir_diagnostic.rs"]
mod issue_461_hidden_dotdir_diagnostic;
#[path = "integration_test/issue_462_tooling_catalogue.rs"]
mod issue_462_tooling_catalogue;
#[path = "integration_test/issue_463_glob_validation.rs"]
mod issue_463_glob_validation;
#[path = "integration_test/issue_4849_public_package_reachable_surface.rs"]
mod issue_4849_public_package_reachable_surface;
#[path = "integration_test/issue_5101_oxlint_imported_preset.rs"]
mod issue_5101_oxlint_imported_preset;
#[path = "integration_test/issue_515_re_export_cycles.rs"]
mod issue_515_re_export_cycles;
#[path = "integration_test/issue_601_vitest_test_alias.rs"]
mod issue_601_vitest_test_alias;
#[path = "integration_test/issue_607_oxlint_js_plugins.rs"]
mod issue_607_oxlint_js_plugins;
#[path = "integration_test/issue_610_contentlayer_plugin.rs"]
mod issue_610_contentlayer_plugin;
#[path = "integration_test/issue_612_wxt_plugin.rs"]
mod issue_612_wxt_plugin;
#[path = "integration_test/issue_619_vite_react_babel_plugins.rs"]
mod issue_619_vite_react_babel_plugins;
#[path = "integration_test/issue_621_playwright_webserver.rs"]
mod issue_621_playwright_webserver;
#[path = "integration_test/issue_622_varlock_plugin.rs"]
mod issue_622_varlock_plugin;
#[path = "integration_test/issue_624_supabase_edge.rs"]
mod issue_624_supabase_edge;
#[path = "integration_test/issue_625_k6_plugin.rs"]
mod issue_625_k6_plugin;
#[path = "integration_test/issue_629_opencode_plugin.rs"]
mod issue_629_opencode_plugin;
#[path = "integration_test/issue_635_scaffold_template_assets.rs"]
mod issue_635_scaffold_template_assets;
#[path = "integration_test/issue_638_node_script_entrypoints.rs"]
mod issue_638_node_script_entrypoints;
#[path = "integration_test/issue_754_eslint_meta_preset.rs"]
mod issue_754_eslint_meta_preset;
#[path = "integration_test/issue_811_vite_alias_identifier_spread.rs"]
mod issue_811_vite_alias_identifier_spread;
#[path = "integration_test/issue_818_prettier_pkg_json_string.rs"]
mod issue_818_prettier_pkg_json_string;
#[path = "integration_test/issue_820_vercel_ts_config.rs"]
mod issue_820_vercel_ts_config;
#[path = "integration_test/issue_823_pnpm_package_sources.rs"]
mod issue_823_pnpm_package_sources;
#[path = "integration_test/issue_868_ionic_lifecycle.rs"]
mod issue_868_ionic_lifecycle;
#[path = "integration_test/issue_873_firebase_messaging_sw.rs"]
mod issue_873_firebase_messaging_sw;
#[path = "integration_test/issue_956_playwright_pnpm_exec.rs"]
mod issue_956_playwright_pnpm_exec;
#[path = "integration_test/lexical_nodes.rs"]
mod lexical_nodes;
#[path = "integration_test/playwright_bare_package.rs"]
mod playwright_bare_package;
#[path = "integration_test/playwright_fixture_new_receiver.rs"]
mod playwright_fixture_new_receiver;
#[path = "integration_test/playwright_reporter_global_setup.rs"]
mod playwright_reporter_global_setup;
#[path = "integration_test/playwright_test_dir.rs"]
mod playwright_test_dir;
#[path = "integration_test/public_worker_urls.rs"]
mod public_worker_urls;
#[path = "integration_test/script_multiplexers.rs"]
mod script_multiplexers;
#[path = "integration_test/shell_command_substitution.rs"]
mod shell_command_substitution;
#[path = "integration_test/unlisted_binaries.rs"]
mod unlisted_binaries;
#[path = "integration_test/visibility_tags.rs"]
mod visibility_tags;
#[path = "integration_test/vue_options_api_prop_emit.rs"]
mod vue_options_api_prop_emit;

#[path = "integration_test/ember_classic.rs"]
mod ember_classic;

#[path = "integration_test/issue_620_error_subclass_name.rs"]
mod issue_620_error_subclass_name;

#[path = "integration_test/issue_5099_tojson_dispose.rs"]
mod issue_5099_tojson_dispose;

#[path = "integration_test/issue_1638_openlayers_dispatch.rs"]
mod issue_1638_openlayers_dispatch;

#[path = "integration_test/issue_1638_tostring_coercion.rs"]
mod issue_1638_tostring_coercion;

#[path = "integration_test/issue_4649_cloudflare_runtime_handlers.rs"]
mod issue_4649_cloudflare_runtime_handlers;

#[path = "integration_test/issue_1707_vue_vfor_class_member.rs"]
mod issue_1707_vue_vfor_class_member;

#[path = "integration_test/local_subclass_static_class_members.rs"]
mod local_subclass_static_class_members;

#[path = "integration_test/cross_file_factory_class_members.rs"]
mod cross_file_factory_class_members;

#[path = "integration_test/issue_1711_vue_props_vfor.rs"]
mod issue_1711_vue_props_vfor;

#[path = "integration_test/issue_1716_vue_ref_store_vfor.rs"]
mod issue_1716_vue_ref_store_vfor;

#[path = "integration_test/issue_1717_angular_template_url_class_member.rs"]
mod issue_1717_angular_template_url_class_member;

#[path = "integration_test/issue_1718_function_local_iteration.rs"]
mod issue_1718_function_local_iteration;

#[path = "integration_test/iteration_binding_element_types.rs"]
mod iteration_binding_element_types;

#[path = "integration_test/issue_1712_angular_for_class_member.rs"]
mod issue_1712_angular_for_class_member;

#[path = "integration_test/astro_template_map_class_member.rs"]
mod astro_template_map_class_member;

#[path = "integration_test/issue_843_nestjs_lifecycle.rs"]
mod issue_843_nestjs_lifecycle;

#[path = "integration_test/nestjs_trpc_interfaces.rs"]
mod nestjs_trpc_interfaces;

#[path = "integration_test/eleventy_plugin.rs"]
mod eleventy_plugin;
#[path = "integration_test/external_override_class_members.rs"]
mod external_override_class_members;
#[path = "integration_test/flue_plugin.rs"]
mod flue_plugin;
#[path = "integration_test/gitignored_workspace_members.rs"]
mod gitignored_workspace_members;
#[path = "integration_test/import_new_url.rs"]
mod import_new_url;
#[path = "integration_test/issue_2752_nuxt_components_scope.rs"]
mod issue_2752_nuxt_components_scope;
#[path = "integration_test/issue_2752_nuxt_local_layers.rs"]
mod issue_2752_nuxt_local_layers;
#[path = "integration_test/issue_2847_nuxt_content_components.rs"]
mod issue_2847_nuxt_content_components;
#[path = "integration_test/issue_2849_nuxt_og_image_templates.rs"]
mod issue_2849_nuxt_og_image_templates;
#[path = "integration_test/issue_2851_nuxt_package_layer_modules.rs"]
mod issue_2851_nuxt_package_layer_modules;
#[path = "integration_test/issue_2870_workspace_missing_build_entry.rs"]
mod issue_2870_workspace_missing_build_entry;
#[path = "integration_test/issue_3208_lib_output_source.rs"]
mod issue_3208_lib_output_source;
#[path = "integration_test/issue_3311_css_module_global_classes.rs"]
mod issue_3311_css_module_global_classes;
#[path = "integration_test/issue_3324_nested_package.rs"]
mod issue_3324_nested_package;
#[path = "integration_test/issue_3490_entry_glob_star_segment.rs"]
mod issue_3490_entry_glob_star_segment;
#[path = "integration_test/issue_3817_workspace_dist_src_exports.rs"]
mod issue_3817_workspace_dist_src_exports;
#[path = "integration_test/issue_3868_method_return_type_member.rs"]
mod issue_3868_method_return_type_member;
#[path = "integration_test/issue_3960_this_method_return_type_member.rs"]
mod issue_3960_this_method_return_type_member;
#[path = "integration_test/issue_3967_script_argument_entries.rs"]
mod issue_3967_script_argument_entries;
#[path = "integration_test/issue_4033_this_method_result_local_member.rs"]
mod issue_4033_this_method_result_local_member;
#[path = "integration_test/issue_4183_inherited_this_method_result_member.rs"]
mod issue_4183_inherited_this_method_result_member;
#[path = "integration_test/issue_4184_method_call_arguments_chain_member.rs"]
mod issue_4184_method_call_arguments_chain_member;
#[path = "integration_test/issue_4198_shadowed_this_method_result_local.rs"]
mod issue_4198_shadowed_this_method_result_local;
#[path = "integration_test/issue_4199_class_member_unexported_base.rs"]
mod issue_4199_class_member_unexported_base;
#[path = "integration_test/issue_4311_typed_parameter_chain_member.rs"]
mod issue_4311_typed_parameter_chain_member;
#[path = "integration_test/issue_4312_unexported_subclass_this_method_result.rs"]
mod issue_4312_unexported_subclass_this_method_result;
#[path = "integration_test/issue_4313_function_array_return_element_member.rs"]
mod issue_4313_function_array_return_element_member;
#[path = "integration_test/issue_4351_nested_function_this_member.rs"]
mod issue_4351_nested_function_this_member;
#[path = "integration_test/issue_4352_for_of_element_binding_scope.rs"]
mod issue_4352_for_of_element_binding_scope;
#[path = "integration_test/issue_4498_production_excluded_import.rs"]
mod issue_4498_production_excluded_import;
#[path = "integration_test/issue_4552_method_call_result_local.rs"]
mod issue_4552_method_call_result_local;
#[path = "integration_test/issue_4578_enum_member_alias.rs"]
mod issue_4578_enum_member_alias;
#[path = "integration_test/issue_4603_nested_class_binding_shadow.rs"]
mod issue_4603_nested_class_binding_shadow;
#[path = "integration_test/issue_4723_class_value_escape.rs"]
mod issue_4723_class_value_escape;
#[path = "integration_test/issue_4731_base_url_missing_file.rs"]
mod issue_4731_base_url_missing_file;
#[path = "integration_test/issue_4734_ts_import_declaration_file.rs"]
mod issue_4734_ts_import_declaration_file;
#[path = "integration_test/issue_4799_computed_literal_key.rs"]
mod issue_4799_computed_literal_key;
#[path = "integration_test/issue_4812_computed_key_param_member.rs"]
mod issue_4812_computed_key_param_member;
#[path = "integration_test/issue_4824_whole_object_same_name_local.rs"]
mod issue_4824_whole_object_same_name_local;
#[path = "integration_test/issue_4828_svelte_markup_script_attr_gt.rs"]
mod issue_4828_svelte_markup_script_attr_gt;
#[path = "integration_test/issue_4850_inferred_signature_backing.rs"]
mod issue_4850_inferred_signature_backing;
#[path = "integration_test/issue_4986_entry_star_exports.rs"]
mod issue_4986_entry_star_exports;
#[path = "integration_test/issue_4990_entry_file_members.rs"]
mod issue_4990_entry_file_members;
#[path = "integration_test/issue_5019_sveltekit_virtual_module_credit.rs"]
mod issue_5019_sveltekit_virtual_module_credit;
#[path = "integration_test/issue_5053_entry_namespace_reexport.rs"]
mod issue_5053_entry_namespace_reexport;
#[path = "integration_test/issue_5064_shadowed_namespace_import.rs"]
mod issue_5064_shadowed_namespace_import;
#[path = "integration_test/issue_5098_astro_tag_attrs.rs"]
mod issue_5098_astro_tag_attrs;
#[path = "integration_test/issue_5162_css_module_barrel.rs"]
mod issue_5162_css_module_barrel;
#[path = "integration_test/issue_5231_shadowed_namespace_member.rs"]
mod issue_5231_shadowed_namespace_member;
#[path = "integration_test/issue_5261_entry_re_exported_enum_members.rs"]
mod issue_5261_entry_re_exported_enum_members;
#[path = "integration_test/issue_5297_mobx_annotation_members.rs"]
mod issue_5297_mobx_annotation_members;
#[path = "integration_test/issue_5298_proven_receiver_forms.rs"]
mod issue_5298_proven_receiver_forms;
#[path = "integration_test/issue_5299_inherited_interface_contract.rs"]
mod issue_5299_inherited_interface_contract;
#[path = "integration_test/issue_5317_nested_scope_shadow.rs"]
mod issue_5317_nested_scope_shadow;
#[path = "integration_test/issue_5335_public_package_candidate.rs"]
mod issue_5335_public_package_candidate;
#[path = "integration_test/issue_5366_setup_wrapper_receiver.rs"]
mod issue_5366_setup_wrapper_receiver;
#[path = "integration_test/issue_609_velite.rs"]
mod issue_609_velite;
#[path = "integration_test/issue_6247_build_output_entry_unmapped.rs"]
mod issue_6247_build_output_entry_unmapped;
#[path = "integration_test/issue_6547_package_augmentation.rs"]
mod issue_6547_package_augmentation;
#[path = "integration_test/issue_704_auto_import_components.rs"]
mod issue_704_auto_import_components;
#[path = "integration_test/issue_7239_tool_config_files.rs"]
mod issue_7239_tool_config_files;
#[path = "integration_test/issue_7388_tool_config_names.rs"]
mod issue_7388_tool_config_names;
#[path = "integration_test/issue_739_script_auto_imports.rs"]
mod issue_739_script_auto_imports;
#[path = "integration_test/issue_740_pinia_store_auto_imports.rs"]
mod issue_740_pinia_store_auto_imports;
#[path = "integration_test/issue_7433_build_tool_configs.rs"]
mod issue_7433_build_tool_configs;
#[path = "integration_test/issue_744_tsdown_config.rs"]
mod issue_744_tsdown_config;
#[path = "integration_test/jasmine_plugin.rs"]
mod jasmine_plugin;
#[path = "integration_test/less_imports.rs"]
mod less_imports;
#[path = "integration_test/liveblocks_config.rs"]
mod liveblocks_config;
#[path = "integration_test/mise_plugin.rs"]
mod mise_plugin;
#[path = "integration_test/namespace_class_static_member.rs"]
mod namespace_class_static_member;
#[path = "integration_test/namespace_escapes.rs"]
mod namespace_escapes;
#[path = "integration_test/namespace_issue_types.rs"]
mod namespace_issue_types;
#[path = "integration_test/namespace_spy_call_member.rs"]
mod namespace_spy_call_member;
#[path = "integration_test/new_url_node_modules_package.rs"]
mod new_url_node_modules_package;
#[path = "integration_test/new_url_runtime_entry.rs"]
mod new_url_runtime_entry;
#[path = "integration_test/nitro.rs"]
mod nitro;
#[path = "integration_test/node_modules_bin_path.rs"]
mod node_modules_bin_path;
#[path = "integration_test/npm_alias_dependency_binaries.rs"]
mod npm_alias_dependency_binaries;
#[path = "integration_test/osls_plugin.rs"]
mod osls_plugin;
#[path = "integration_test/paraglide_plugin.rs"]
mod paraglide_plugin;
#[path = "integration_test/pkg_utils_plugin.rs"]
mod pkg_utils_plugin;
#[path = "integration_test/pm2_root_config.rs"]
mod pm2_root_config;
#[path = "integration_test/railway_plugin.rs"]
mod railway_plugin;
#[path = "integration_test/rstest_plugin.rs"]
mod rstest_plugin;
#[path = "integration_test/sanity_plugin.rs"]
mod sanity_plugin;
#[path = "integration_test/serverless_framework_plugin.rs"]
mod serverless_framework_plugin;
#[path = "integration_test/steiger_plugin.rs"]
mod steiger_plugin;
#[path = "integration_test/tailwind_config_use.rs"]
mod tailwind_config_use;
#[path = "integration_test/textlint_plugin.rs"]
mod textlint_plugin;
#[path = "integration_test/tombi_plugin.rs"]
mod tombi_plugin;
#[path = "integration_test/tsconfig_import_helpers.rs"]
mod tsconfig_import_helpers;
#[path = "integration_test/tsconfig_shared_config_names.rs"]
mod tsconfig_shared_config_names;
#[path = "integration_test/type_only_namespace.rs"]
mod type_only_namespace;
#[path = "integration_test/typescript_content_mapper_plugin.rs"]
mod typescript_content_mapper_plugin;
#[path = "integration_test/vite_nested_config_entries.rs"]
mod vite_nested_config_entries;
#[path = "integration_test/vite_plus_plugin.rs"]
mod vite_plus_plugin;
#[path = "integration_test/vite_programmatic_config.rs"]
mod vite_programmatic_config;
#[path = "integration_test/vite_public_dir_imports.rs"]
mod vite_public_dir_imports;
#[path = "integration_test/vite_pwa_assets_generator_config.rs"]
mod vite_pwa_assets_generator_config;
#[path = "integration_test/vite_root_entries.rs"]
mod vite_root_entries;
#[path = "integration_test/vite_ruby_plugin.rs"]
mod vite_ruby_plugin;
#[path = "integration_test/vitest_include_scope.rs"]
mod vitest_include_scope;
#[path = "integration_test/vitest_merge_config_setup_files.rs"]
mod vitest_merge_config_setup_files;
#[path = "integration_test/vitest_script_config_arg.rs"]
mod vitest_script_config_arg;
#[path = "integration_test/webpack_alias_replacement.rs"]
mod webpack_alias_replacement;
#[path = "integration_test/webpack_inline_loaders.rs"]
mod webpack_inline_loaders;
#[path = "integration_test/workspace_app_without_private.rs"]
mod workspace_app_without_private;
#[path = "integration_test/workspace_name_registry_shadowing.rs"]
mod workspace_name_registry_shadowing;
#[path = "integration_test/workspace_resolution_without_install.rs"]
mod workspace_resolution_without_install;
#[path = "integration_test/write_outside_transaction.rs"]
mod write_outside_transaction;
#[path = "integration_test/yarn_run_top_level_jest.rs"]
mod yarn_run_top_level_jest;
