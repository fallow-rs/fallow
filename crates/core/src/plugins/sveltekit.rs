//! `SvelteKit` framework plugin.
//!
//! Detects `SvelteKit` projects and marks route files, hooks, and convention files
//! as entry points. Parses svelte.config.js to extract adapter dependencies.
//! Reads the `files` locations and the aliases from svelte.config.js and from
//! the `sveltekit(...)` call in the Vite config.

use std::path::Path;

use oxc_ast::ast::{ObjectExpression, ObjectPropertyKind};

use super::config_parser;
use super::config_parser_option_paths::option_paths;
use super::package_major::package_major;
use super::source_locations::{SourceLocations, is_active_config};
use super::{Plugin, PluginResult};
use crate::discover::project_read;

pub struct SvelteKitPlugin;

const ENABLERS: &[&str] = &["@sveltejs/kit"];

const ENTRY_PATTERNS: &[&str] = &[
    "src/routes/**/+page.svelte",
    "src/routes/**/+page.{ts,js}",
    "src/routes/**/+page.server.{ts,js}",
    "src/routes/**/+layout.svelte",
    "src/routes/**/+layout.{ts,js}",
    "src/routes/**/+layout.server.{ts,js}",
    "src/routes/**/+server.{ts,js}",
    "src/routes/**/+error.svelte",
    "src/routes/**/+page@*.svelte",
    "src/routes/**/+layout@*.svelte",
    "src/hooks.server.{ts,js}",
    "src/hooks.client.{ts,js}",
    "src/hooks.{ts,js}",
    "src/service-worker.{ts,js}",
    "src/params/*.{ts,js}",
    "src/**/*.remote.{ts,js}",
    // SvelteKit 3 conventions. Each is loaded by the framework rather than
    // imported, and none of them exist in a version 2 project, so both major
    // versions stay covered by the same pattern set.
    "src/params.{ts,js}",
    "src/env.{ts,js}",
    "src/instrumentation.server.{ts,js}",
    "src/service-worker/index.{ts,js}",
    "src/hooks.server/index.{ts,js}",
    "src/hooks.client/index.{ts,js}",
    "src/hooks/index.{ts,js}",
    "src/env/index.{ts,js}",
    "src/instrumentation.server/index.{ts,js}",
    // A remote module is any file with a `remote` segment in its name, so the
    // bare spelling counts alongside `data.remote.ts`.
    "src/**/remote.{ts,js}",
];

const CONFIG_PATTERNS: &[&str] = &[
    "svelte.config.{js,cjs,mjs,ts}",
    "vite.config.{ts,js,mts,mjs,cts,cjs}",
];

/// The package subpath and the export of the SvelteKit Vite plugin.
const VITE_PLUGIN_PACKAGE: &str = "@sveltejs/kit/vite";
const VITE_PLUGIN_EXPORT: &str = "sveltekit";

const SRC_DIR: &str = "src";
const LIB_DIR: &str = "src/lib";
const ASSETS_DIR: &str = "static";

/// The config names that SvelteKit and Vite search, in order.
const SVELTE_CONFIG_FILES: &[&str] = &["svelte.config.js", "svelte.config.ts"];
const VITE_CONFIG_FILES: &[&str] = &[
    "vite.config.js",
    "vite.config.mjs",
    "vite.config.ts",
    "vite.config.cjs",
    "vite.config.mts",
    "vite.config.cts",
];

/// Each default location and the key path below `files` that moves it. `src`
/// comes first, because it moves each default below it.
const FILES_OPTIONS: &[(&str, &[&str])] = &[
    (SRC_DIR, &["src"]),
    (LIB_DIR, &["lib"]),
    (ASSETS_DIR, &["assets"]),
    ("src/routes", &["routes"]),
    ("src/params", &["params"]),
    ("src/hooks.server", &["hooks", "server"]),
    ("src/hooks.client", &["hooks", "client"]),
    ("src/hooks", &["hooks", "universal"]),
    ("src/service-worker", &["serviceWorker"]),
    ("src/app.html", &["appTemplate"]),
    ("src/error.html", &["errorTemplate"]),
];

const ALWAYS_USED: &[&str] = &[
    "svelte.config.{js,cjs,mjs,ts}",
    "src/app.html",
    "src/error.html",
    "src/app.d.ts",
    "src/app.{css,scss,less}",
];

const TOOLING_DEPENDENCIES: &[&str] = &[
    "svelte",
    "@sveltejs/kit",
    "@sveltejs/package",
    "@sveltejs/adapter-auto",
    "@sveltejs/adapter-node",
    "@sveltejs/adapter-static",
    "@sveltejs/adapter-vercel",
    "@sveltejs/adapter-netlify",
    "@sveltejs/adapter-cloudflare",
    "@sveltejs/vite-plugin-svelte",
    "svelte-check",
    "svelte-preprocess",
];

/// Virtual module prefixes provided by `SvelteKit` at build time.
/// `$app/` provides runtime modules (environment, forms, navigation, paths, server, state).
/// `$env/` provides environment variable access (static/dynamic, public/private).
/// `$service-worker` provides service worker build info.
/// `$lib` is not virtual: `path_aliases` maps it to a real directory, so a
/// missing `$lib` target is an unresolved import.
const VIRTUAL_MODULE_PREFIXES: &[&str] = &["$app/", "$env/", "$service-worker"];

/// Import suffixes for build-time generated relative imports.
/// SvelteKit generates `./$types` (and `./$types.js`/`./$types.ts`) in route files
/// containing type definitions for `PageLoad`, `PageData`, etc.
const GENERATED_IMPORT_PATTERNS: &[&str] = &["/$types"];

// Shared route options for every SvelteKit route module (`+page`, `+layout`,
// and `+server`). One macro keeps every route export table in sync.
macro_rules! route_option_exports {
    ($($export:literal),* $(,)?) => {
        &[
            $($export,)*
            "prerender",
            "trailingSlash",
            "config",
        ]
    };
}

// Page and layout module exports (`+page.{ts,js}`, `+page.server.{ts,js}`,
// `+layout.{ts,js}`, `+layout.server.{ts,js}`). These modules add `load`,
// `csr`, and `ssr` to the shared route options.
macro_rules! page_layout_module_exports {
    ($($export:literal),* $(,)?) => {
        route_option_exports!("load", "csr", "ssr", $($export,)*)
    };
}

const ROUTE_COMPONENT_EXPORTS: &[&str] = &["default", "snapshot"];
const PAGE_LOAD_EXPORTS: &[&str] = page_layout_module_exports!("entries");
const PAGE_SERVER_EXPORTS: &[&str] = page_layout_module_exports!("entries", "actions");
const LAYOUT_LOAD_EXPORTS: &[&str] = page_layout_module_exports!();
// Server endpoints (`+server.{ts,js}`) handle HTTP requests and accept
// `entries` plus the shared route options. They omit `load`, `csr`, `ssr`, and
// `actions` because those exports apply only to page and layout routes.
const SERVER_EXPORTS: &[&str] = route_option_exports!(
    "GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "QUERY", "fallback", "entries",
);
const HOOKS_SERVER_EXPORTS: &[&str] = &["handle", "handleError", "handleFetch", "init"];
const HOOKS_CLIENT_EXPORTS: &[&str] = &["handleError", "init"];
const HOOKS_SHARED_EXPORTS: &[&str] = &["reroute", "transport", "handleError", "init"];
const PARAM_MATCHER_EXPORTS: &[&str] = &["match"];
/// SvelteKit 3 collapses `src/params/<name>.ts`, each exporting `match`, into a
/// single `src/params.ts` carrying every matcher on one `defineParams` object.
const PARAM_FILE_EXPORTS: &[&str] = &["params"];
/// `src/env.ts` declares every environment variable on one `defineEnvVars`
/// object, read by the framework rather than imported.
const ENV_EXPORTS: &[&str] = &["variables"];
const REMOTE_EXPORTS: &[&str] = &["*"];

impl Plugin for SvelteKitPlugin {
    fn name(&self) -> &'static str {
        "sveltekit"
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    fn entry_patterns(&self) -> &'static [&'static str] {
        ENTRY_PATTERNS
    }

    fn config_patterns(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn always_used(&self) -> &'static [&'static str] {
        ALWAYS_USED
    }

    fn tooling_dependencies(&self) -> &'static [&'static str] {
        TOOLING_DEPENDENCIES
    }

    fn virtual_module_prefixes(&self) -> &'static [&'static str] {
        VIRTUAL_MODULE_PREFIXES
    }

    fn generated_import_patterns(&self) -> &'static [&'static str] {
        GENERATED_IMPORT_PATTERNS
    }

    /// `$app/*`, `$env/*`, `$service-worker` and `./$types` resolve inside the
    /// `SvelteKit` build, so an import of one credits `@sveltejs/kit` also in a
    /// project with no `svelte.config.js`.
    fn virtual_module_package(&self) -> Option<&'static str> {
        Some("@sveltejs/kit")
    }

    fn path_aliases(&self, _root: &Path) -> Vec<(&'static str, String)> {
        vec![
            ("$lib/", "src/lib".to_string()),
            ("$lib", "src/lib".to_string()),
        ]
    }

    /// `static/` is served at the site root, so `/theme.css` in `src/app.html`
    /// names `static/theme.css`. Claimed only when the directory exists, so a
    /// project that keeps its assets elsewhere is untouched.
    fn static_dir_mappings(&self, root: &Path) -> Vec<(std::path::PathBuf, String)> {
        let static_dir = root.join("static");
        if crate::discover::project_read::is_probed_dir(&static_dir) {
            vec![(static_dir, "/".to_string())]
        } else {
            vec![]
        }
    }

    fn used_exports(&self) -> Vec<(&'static str, &'static [&'static str])> {
        vec![
            ("src/routes/**/+page.svelte", ROUTE_COMPONENT_EXPORTS),
            ("src/routes/**/+page@*.svelte", ROUTE_COMPONENT_EXPORTS),
            ("src/routes/**/+page.{ts,js}", PAGE_LOAD_EXPORTS),
            ("src/routes/**/+page.server.{ts,js}", PAGE_SERVER_EXPORTS),
            ("src/routes/**/+layout.svelte", ROUTE_COMPONENT_EXPORTS),
            ("src/routes/**/+layout@*.svelte", ROUTE_COMPONENT_EXPORTS),
            ("src/routes/**/+layout.{ts,js}", LAYOUT_LOAD_EXPORTS),
            ("src/routes/**/+layout.server.{ts,js}", LAYOUT_LOAD_EXPORTS),
            ("src/routes/**/+server.{ts,js}", SERVER_EXPORTS),
            ("src/hooks.server.{ts,js}", HOOKS_SERVER_EXPORTS),
            ("src/hooks.client.{ts,js}", HOOKS_CLIENT_EXPORTS),
            ("src/hooks.{ts,js}", HOOKS_SHARED_EXPORTS),
            ("src/hooks.server/index.{ts,js}", HOOKS_SERVER_EXPORTS),
            ("src/hooks.client/index.{ts,js}", HOOKS_CLIENT_EXPORTS),
            ("src/hooks/index.{ts,js}", HOOKS_SHARED_EXPORTS),
            ("src/params/*.{ts,js}", PARAM_MATCHER_EXPORTS),
            ("src/params.{ts,js}", PARAM_FILE_EXPORTS),
            ("src/params/index.{ts,js}", PARAM_FILE_EXPORTS),
            ("src/env.{ts,js}", ENV_EXPORTS),
            ("src/env/index.{ts,js}", ENV_EXPORTS),
            ("src/**/*.remote.{ts,js}", REMOTE_EXPORTS),
            ("src/**/remote.{ts,js}", REMOTE_EXPORTS),
        ]
    }

    fn resolve_package_json(&self, pkg: &fallow_config::PackageJson, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        result.set_production_output_bundling(
            super::production_output::sveltekit_package_bundling(pkg, root),
        );
        result
    }

    fn resolve_config(
        &self,
        ast: &config_parser::ParsedConfigAst<'_, '_>,
        root: &Path,
    ) -> PluginResult {
        let config_path = ast.path;
        if is_vite_config(config_path) {
            return self.resolve_vite_config(ast, root);
        }
        ast.query(|ast| {
            let mut result = PluginResult::default();

            let imports = ast.imports();
            for imp in &imports {
                let dep = crate::resolve::extract_package_name(imp);
                result.referenced_dependencies.push(dep);
            }

            if is_active_config(config_path, SVELTE_CONFIG_FILES)
                && !vite_config_has_options(config_path, root)
            {
                // An explicit `kit.alias` entry for `$lib` comes later and wins.
                let files: Vec<_> = FILES_OPTIONS
                    .iter()
                    .map(|(_, keys)| ast.option_paths(&[&["kit", "files"], *keys].concat()))
                    .collect();
                self.apply_files(&files, config_path, root, &mut result);
                let aliases: Vec<_> = ast
                    .path_aliases(&["kit", "alias"])
                    .into_iter()
                    .map(|(find, target)| (find, config_parser::path_to_config_string(&target)))
                    .collect();
                push_aliases(&mut result, &aliases, config_path, root);
            }

            let require_deps = ast.require_strings("adapter");
            for dep in &require_deps {
                result
                    .referenced_dependencies
                    .push(crate::resolve::extract_package_name(dep));
            }

            let preprocess_deps = ast.require_strings("preprocess");
            for dep in &preprocess_deps {
                result
                    .referenced_dependencies
                    .push(crate::resolve::extract_package_name(dep));
            }

            result
        })
        .unwrap_or_default()
    }
}

/// The path alias prefix of a `kit.alias` key.
///
/// `$content/*` matches each path below the directory and not `$content`
/// itself, so it gives the prefix `$content/`. When the config also has the
/// key without the wildcard, SvelteKit reads that key as an exact match, which
/// the trailing `$` marks.
fn kit_alias_prefix(find: &str, aliases: &[(String, String)]) -> String {
    if let Some(directory) = find.strip_suffix("/*") {
        return format!("{directory}/");
    }
    let has_wildcard_sibling = aliases
        .iter()
        .any(|(other, _)| other.strip_suffix("/*") == Some(find));
    if has_wildcard_sibling {
        format!("{find}$")
    } else {
        find.to_owned()
    }
}

impl SvelteKitPlugin {
    /// Read the options of the `sveltekit({ ... })` call in a Vite config.
    /// SvelteKit 3 has no other config form, and SvelteKit 2 accepts it too.
    fn resolve_vite_config(
        &self,
        ast: &config_parser::ParsedConfigAst<'_, '_>,
        root: &Path,
    ) -> PluginResult {
        let mut result = PluginResult::default();
        if !is_active_config(ast.path, VITE_CONFIG_FILES) {
            return result;
        }
        let calls = ast.read_each_vite_plugin_call(
            VITE_PLUGIN_PACKAGE,
            VITE_PLUGIN_EXPORT,
            |_, options| {
                let options = options?;
                let files: Vec<_> = FILES_OPTIONS
                    .iter()
                    .map(|(_, keys)| option_paths(options, &[&["files"], *keys].concat()))
                    .collect();
                Some((files, alias_entries(options)))
            },
        );
        for (files, aliases) in calls.unwrap_or_default() {
            self.apply_files(&files, ast.path, root, &mut result);
            push_aliases(&mut result, &aliases, ast.path, root);
        }
        result
    }

    /// Move the static patterns, `$lib` and the static asset mount to the
    /// locations that the `files` option sets. `files` has the possible values
    /// for each entry of [`FILES_OPTIONS`].
    fn apply_files(
        &self,
        files: &[Vec<Option<String>>],
        config_path: &Path,
        root: &Path,
        result: &mut PluginResult,
    ) {
        let mut locations = SourceLocations::new(config_path, root);
        for ((default, _), values) in FILES_OPTIONS.iter().zip(files) {
            locations.add(default, values);
        }
        locations.apply(self, result);
        if locations.is_moved(LIB_DIR)
            && let Some(lib) = locations.paths(LIB_DIR).first()
        {
            result.path_aliases.push(("$lib/".to_string(), lib.clone()));
            result.path_aliases.push(("$lib".to_string(), lib.clone()));
        }
        if locations.is_moved(ASSETS_DIR) {
            result.framework_static_dir_mappings.extend(
                locations
                    .paths(ASSETS_DIR)
                    .iter()
                    .map(|assets| (root.join(assets), "/".to_string())),
            );
        }
    }
}

fn is_vite_config(path: &Path) -> bool {
    path.file_stem().is_some_and(|stem| stem == "vite.config")
}

/// Whether the Vite config next to `config_path` passes options to
/// `sveltekit(...)`. SvelteKit then ignores the Svelte config.
fn vite_config_has_options(config_path: &Path, root: &Path) -> bool {
    let Some(vite_config) = VITE_CONFIG_FILES
        .iter()
        .map(|name| config_path.with_file_name(name))
        .find(|path| project_read::is_probed_file(path))
    else {
        return false;
    };
    let scope = fallow_config::project_scope_base(root);
    let Some(source) = project_read::read_project_file(&scope, &vite_config)
        .filter(|source| source.contains(VITE_PLUGIN_PACKAGE))
    else {
        return false;
    };
    config_parser::ParsedConfigAst::with(&source, &vite_config, |ast| {
        ast.read_each_vite_plugin_call(VITE_PLUGIN_PACKAGE, VITE_PLUGIN_EXPORT, |_, options| {
            options.map(|_| ())
        })
        .is_some()
    })
}

/// Add the `alias` entries. `"$ui/*": "shared/*"` maps each path below the alias.
/// An entry replaces the `$lib` alias of the `files` option.
///
/// `SvelteKit` 2 reads the `$lib` of `files.lib` before the entries, so there a
/// `$lib/*` entry has no effect. `SvelteKit` 3 has no `files.lib`.
fn push_aliases(
    result: &mut PluginResult,
    aliases: &[(String, String)],
    config_path: &Path,
    root: &Path,
) {
    let has_no_effect = |find: &str| {
        find == "$lib/*" && {
            let app_dir = config_path.parent().unwrap_or(root);
            let project_root = project_read::config_project_root(root);
            package_major(ENABLERS[0], app_dir, &project_root).is_none_or(|major| major < 3)
        }
    };
    let aliases: Vec<(String, String)> = aliases
        .iter()
        .filter(|(find, _)| !has_no_effect(find))
        .cloned()
        .collect();
    let entries: Vec<(String, String)> = aliases
        .iter()
        .filter_map(|(find, target)| {
            let directory = target.strip_suffix("/*").unwrap_or(target);
            let target = config_parser::normalize_alias_target(directory, config_path, root)?;
            Some((kit_alias_prefix(find, &aliases), target))
        })
        .collect();
    result
        .path_aliases
        .retain(|(prefix, _)| !entries.iter().any(|(entry, _)| entry == prefix));
    result.path_aliases.extend(entries);
}

/// The static `alias` entries of the `sveltekit(...)` options.
fn alias_entries(options: &ObjectExpression<'_>) -> Vec<(String, String)> {
    let Some(alias) = config_parser::property_object(options, "alias") else {
        return Vec::new();
    };
    alias
        .properties
        .iter()
        .filter_map(|property| {
            let ObjectPropertyKind::ObjectProperty(property) = property else {
                return None;
            };
            Some((
                config_parser::property_key_to_string(&property.key)?,
                config_parser::expression_to_path_string(&property.value)?,
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_config_preprocess_import() {
        let source = r"
            import adapter from '@sveltejs/adapter-auto';
            import { vitePreprocess } from '@sveltejs/vite-plugin-svelte';
            export default { preprocess: vitePreprocess(), kit: { adapter: adapter() } };
        ";
        let plugin = SvelteKitPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("svelte.config.js"),
            source,
            std::path::Path::new("/project"),
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"@sveltejs/adapter-auto".to_string())
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"@sveltejs/vite-plugin-svelte".to_string())
        );
    }

    #[test]
    fn generated_import_patterns_includes_types() {
        let plugin = SvelteKitPlugin;
        let patterns = plugin.generated_import_patterns();
        assert!(
            patterns.contains(&"/$types"),
            "should include /$types for SvelteKit generated route types"
        );
    }

    #[test]
    fn used_exports_include_param_matchers() {
        let plugin = SvelteKitPlugin;
        let exports = plugin.used_exports();
        let matcher_entry = exports
            .iter()
            .find(|(pat, _)| *pat == "src/params/*.{ts,js}")
            .expect("param matcher used exports");
        assert!(matcher_entry.1.contains(&"match"));
    }

    #[test]
    fn entry_patterns_include_remote_functions() {
        let plugin = SvelteKitPlugin;
        let patterns = plugin.entry_patterns();
        assert!(
            patterns.contains(&"src/**/*.remote.{ts,js}"),
            "SvelteKit remote-function files should be entry points: {patterns:?}"
        );
    }

    #[test]
    fn used_exports_credit_all_remote_exports() {
        let plugin = SvelteKitPlugin;
        let exports = plugin.used_exports();
        let remote_entry = exports
            .iter()
            .find(|(pat, _)| *pat == "src/**/*.remote.{ts,js}")
            .expect("remote used_exports rule");
        assert!(
            remote_entry.1.contains(&"*"),
            "remote functions carry user-defined names, so all exports must be credited: {:?}",
            remote_entry.1
        );
    }

    #[test]
    fn entry_patterns_include_layout_reset_variants() {
        let plugin = SvelteKitPlugin;
        let patterns = plugin.entry_patterns();
        assert!(
            patterns.contains(&"src/routes/**/+page@*.svelte"),
            "layout-reset page files should be entry points: {patterns:?}"
        );
        assert!(
            patterns.contains(&"src/routes/**/+layout@*.svelte"),
            "layout-reset layout files should be entry points: {patterns:?}"
        );
    }

    #[test]
    fn layout_reset_glob_matches_empty_and_named_forms() {
        let glob = globset::GlobBuilder::new("src/routes/**/+page@*.svelte")
            .literal_separator(true)
            .build()
            .expect("valid glob")
            .compile_matcher();
        assert!(
            glob.is_match("src/routes/marketing/+page@.svelte"),
            "empty layout-reset form (`+page@.svelte`) must match"
        );
        assert!(
            glob.is_match("src/routes/marketing/+page@named.svelte"),
            "named layout-reset form (`+page@named.svelte`) must match"
        );
        assert!(
            !glob.is_match("src/routes/marketing/+page.svelte"),
            "non-reset form should not match the `@` glob"
        );
    }

    #[test]
    fn used_exports_credit_layout_reset_default_export() {
        let plugin = SvelteKitPlugin;
        let exports = plugin.used_exports();
        let page_reset = exports
            .iter()
            .find(|(pat, _)| *pat == "src/routes/**/+page@*.svelte")
            .expect("layout-reset page used_exports rule");
        assert!(page_reset.1.contains(&"default"));
        let layout_reset = exports
            .iter()
            .find(|(pat, _)| *pat == "src/routes/**/+layout@*.svelte")
            .expect("layout-reset layout used_exports rule");
        assert!(layout_reset.1.contains(&"default"));
    }

    #[test]
    fn resolve_config_extracts_aliases() {
        let source = r#"
            export default {
                kit: {
                    alias: {
                        $utils: "./src/lib/utils",
                        "$content": "./content.ts",
                        "$content/*": ".velite/*"
                    }
                }
            };
        "#;
        let plugin = SvelteKitPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("/project/svelte.config.ts"),
            source,
            std::path::Path::new("/project"),
        );

        assert_eq!(
            result.path_aliases,
            vec![
                ("$utils".to_string(), "src/lib/utils".to_string()),
                ("$content$".to_string(), "content.ts".to_string()),
                ("$content/".to_string(), ".velite".to_string()),
            ]
        );
    }

    #[test]
    fn credits_svelte_package_and_extracts_kit_files_lib() {
        let plugin = SvelteKitPlugin;
        // Route and hook entry patterns belong to a Kit app, so
        // `@sveltejs/package` alone does not enable the plugin.
        assert!(!plugin.enablers().contains(&"@sveltejs/package"));
        assert!(plugin.tooling_dependencies().contains(&"@sveltejs/package"));

        let source = r#"
            export default {
                kit: {
                    files: {
                        lib: "src/components"
                    }
                }
            };
        "#;
        let result = plugin.resolve_fixture(
            std::path::Path::new("/project/svelte.config.js"),
            source,
            std::path::Path::new("/project"),
        );
        assert_eq!(
            result.path_aliases,
            vec![
                ("$lib/".to_string(), "src/components".to_string()),
                ("$lib".to_string(), "src/components".to_string()),
            ]
        );
    }

    fn matched_used_exports(path: &str) -> Vec<String> {
        SvelteKitPlugin
            .used_export_rules()
            .into_iter()
            .filter(|rule| {
                super::super::CompiledPathRule::for_used_export_rule(&rule.path, "test")
                    .is_some_and(|compiled| compiled.matches(path))
            })
            .flat_map(|rule| rule.exports)
            .collect()
    }

    #[test]
    fn server_route_option_rules_credit_endpoint_options_only() {
        let expected = [
            "GET",
            "POST",
            "PUT",
            "PATCH",
            "DELETE",
            "HEAD",
            "OPTIONS",
            "QUERY",
            "fallback",
            "prerender",
            "trailingSlash",
            "entries",
            "config",
        ];
        for path in [
            "src/routes/api/items/+server.js",
            "src/routes/api/items/[id]/+server.ts",
        ] {
            let exports = matched_used_exports(path);
            for name in expected {
                assert!(
                    exports.iter().any(|e| e == name),
                    "{path} must credit `{name}`: {exports:?}"
                );
            }
            for disallowed in ["load", "csr", "ssr", "actions"] {
                assert!(
                    exports.iter().all(|e| e != disallowed),
                    "{path} must not credit `{disallowed}`: {exports:?}"
                );
            }
        }
    }

    #[test]
    fn page_layout_and_component_rules_credit_route_options() {
        let cases: &[(&str, &[&str], &[&str])] = &[
            (
                "src/routes/blog/[slug]/+page.ts",
                &[
                    "load",
                    "prerender",
                    "csr",
                    "ssr",
                    "trailingSlash",
                    "entries",
                    "config",
                ],
                &["actions"],
            ),
            (
                "src/routes/blog/[slug]/+page.server.ts",
                &[
                    "load",
                    "prerender",
                    "csr",
                    "ssr",
                    "trailingSlash",
                    "entries",
                    "config",
                    "actions",
                ],
                &[],
            ),
            (
                "src/routes/+layout.ts",
                &["load", "prerender", "csr", "ssr", "trailingSlash", "config"],
                &["entries", "actions"],
            ),
            (
                "src/routes/+layout.server.js",
                &["load", "prerender", "csr", "ssr", "trailingSlash", "config"],
                &["entries", "actions"],
            ),
            ("src/routes/+page.svelte", &["default", "snapshot"], &[]),
            (
                "src/routes/marketing/+page@named.svelte",
                &["default", "snapshot"],
                &[],
            ),
            ("src/routes/+layout.svelte", &["default", "snapshot"], &[]),
            (
                "src/routes/marketing/+layout@.svelte",
                &["default", "snapshot"],
                &[],
            ),
        ];

        for (path, expected, disallowed) in cases {
            let exports = matched_used_exports(path);
            for name in *expected {
                assert!(
                    exports.iter().any(|e| e == name),
                    "{path} must credit `{name}`: {exports:?}"
                );
            }
            for name in *disallowed {
                assert!(
                    exports.iter().all(|e| e != name),
                    "{path} must not credit `{name}`: {exports:?}"
                );
            }
        }
    }

    fn analyze_sveltekit_fixture(files: &[(&str, &str)]) -> Vec<(String, String)> {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical root");
        for (rel_path, source) in files {
            let full_path = root.join(rel_path);
            std::fs::create_dir_all(full_path.parent().expect("parent dir"))
                .expect("create parent dirs");
            std::fs::write(&full_path, source).expect("write fixture file");
        }
        let config = fallow_config::FallowConfig::default().resolve(
            root.clone(),
            fallow_config::OutputFormat::Human,
            2,
            true,
            true,
            None,
        );
        let results = crate::test_config::analyze(config);
        results
            .unused_exports
            .into_iter()
            .map(|item| {
                let rel = item
                    .export
                    .path
                    .strip_prefix(&root)
                    .unwrap_or(&item.export.path)
                    .to_string_lossy()
                    .replace('\\', "/");
                (rel, item.export.export_name)
            })
            .collect()
    }

    #[test]
    fn analysis_credits_sveltekit_route_options_and_reports_unrecognized_exports() {
        let unused = analyze_sveltekit_fixture(&[
            (
                "package.json",
                r#"{"name":"sveltekit-route-options","private":true,"dependencies":{"@sveltejs/kit":"^2.0.0","svelte":"^5.0.0"}}"#,
            ),
            (
                "src/routes/api/feed/+server.js",
                r#"export const prerender = true;
                   export const trailingSlash = "never";
                   export const config = { runtime: "nodejs22.x" };
                   export function entries() { return [{ slug: "a" }]; }
                   export function GET() { return new Response("ok"); }"#,
            ),
            (
                "src/routes/api/strict/+server.ts",
                r#"export const csr = false;
                   export const actions = {};
                   export const unusedServerHelper = 1;
                   export function GET() { return new Response("ok"); }"#,
            ),
            (
                "src/routes/blog/[slug]/+page.server.ts",
                r#"export const config = { runtime: "edge" };
                   export const entries = () => [{ slug: "hello" }];
                   export const actions = { default: async () => ({ ok: true }) };
                   export const load = () => ({ title: "hello" });
                   export const unusedPageHelper = 2;"#,
            ),
            (
                "src/routes/+layout.ts",
                "export const config = { maxDuration: 30 };\nexport const load = () => ({});",
            ),
        ]);

        for (path, name) in [
            ("src/routes/api/feed/+server.js", "prerender"),
            ("src/routes/api/feed/+server.js", "trailingSlash"),
            ("src/routes/api/feed/+server.js", "entries"),
            ("src/routes/api/feed/+server.js", "config"),
            ("src/routes/blog/[slug]/+page.server.ts", "config"),
            ("src/routes/+layout.ts", "config"),
        ] {
            assert!(
                !unused.iter().any(|(p, e)| p == path && e == name),
                "expected {path}#{name} to be credited, got unused: {unused:?}"
            );
        }

        for (path, name) in [
            ("src/routes/api/strict/+server.ts", "csr"),
            ("src/routes/api/strict/+server.ts", "actions"),
            ("src/routes/api/strict/+server.ts", "unusedServerHelper"),
            ("src/routes/blog/[slug]/+page.server.ts", "unusedPageHelper"),
        ] {
            assert!(
                unused.iter().any(|(p, e)| p == path && e == name),
                "expected {path}#{name} to report as unused, got unused: {unused:?}"
            );
        }
    }

    fn resolve_root_config(file: &str, source: &str) -> PluginResult {
        let root = std::path::Path::new("/project");
        SvelteKitPlugin.resolve_fixture(&root.join(file), source, root)
    }

    fn has_entry(result: &PluginResult, pattern: &str) -> bool {
        result
            .entry_patterns
            .iter()
            .any(|rule| rule.pattern == pattern)
    }

    fn exports<'a>(result: &'a PluginResult, pattern: &str) -> &'a [String] {
        result
            .used_exports
            .iter()
            .find(|rule| rule.path.pattern == pattern)
            .map_or(&[], |rule| rule.exports.as_slice())
    }

    #[test]
    fn each_files_option_moves_its_location() {
        let result = resolve_root_config(
            "svelte.config.js",
            "export default { kit: { files: {
                src: 'app',
                routes: 'app/pages',
                params: 'matchers',
                hooks: { server: 'app/server-hooks' },
                serviceWorker: 'app/worker.ts',
                appTemplate: 'app/shell.html',
            } } };",
        );
        assert!(result.replace_entry_patterns && result.replace_used_export_rules);
        assert!(
            !result
                .entry_patterns
                .iter()
                .any(|rule| rule.pattern.starts_with("src/"))
        );
        for pattern in [
            "app/pages/**/+page.svelte",
            "matchers/*.{ts,js}",
            "app/server-hooks.{ts,js}",
            "app/hooks.client.{ts,js}",
            "app/worker.ts",
        ] {
            assert!(has_entry(&result, pattern), "{pattern}");
        }
        assert_eq!(exports(&result, "matchers/*.{ts,js}"), ["match"]);
        for file in ["app/shell.html", "app/error.html"] {
            assert!(result.always_used_files.iter().any(|used| used == file));
        }
        assert!(
            result
                .path_aliases
                .contains(&("$lib".into(), "app/lib".into()))
        );
    }

    #[test]
    fn the_vite_plugin_call_sets_files_and_aliases() {
        let result = resolve_root_config(
            "vite.config.ts",
            "import { sveltekit } from '@sveltejs/kit/vite';
            const plugins = [sveltekit({
                files: old ? undefined : { params: 'src/matchers.ts' },
                alias: { $ui: 'src/ui' },
            }) as PluginOption];
            export default { plugins };",
        );
        assert_eq!(exports(&result, "src/matchers.ts"), ["params"]);
        assert!(has_entry(&result, "src/params/*.{ts,js}"));
        assert!(
            result
                .path_aliases
                .contains(&("$ui".into(), "src/ui".into()))
        );

        let other_plugin = resolve_root_config(
            "vite.config.ts",
            "import { other as sveltekit } from 'other';
            export default { plugins: [sveltekit({ files: { params: 'src/matchers.ts' } })] };",
        );
        assert!(other_plugin.entry_patterns.is_empty());
        assert!(!other_plugin.replace_entry_patterns);
    }

    const LIB_ALIAS_CONFIG: &str =
        "export default { kit: { files: { lib: 'library' }, alias: { '$lib/*': 'ui/*' } } };";

    fn lib_targets(result: &PluginResult) -> Vec<&str> {
        result
            .path_aliases
            .iter()
            .filter(|(prefix, _)| prefix == "$lib/")
            .map(|(_, target)| target.as_str())
            .collect()
    }

    /// `SvelteKit` 2 reads the `$lib` of `files.lib` before the `alias` entries,
    /// so a `$lib/*` entry has no effect. `SvelteKit` 3 has no `files.lib`.
    #[test]
    fn a_lib_wildcard_alias_applies_only_to_sveltekit_3() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        for (range, expected) in [
            ("^2.0.0", "library"),
            ("latest", "library"),
            ("^3.0.0", "ui"),
        ] {
            let manifest = format!(r#"{{"devDependencies":{{"@sveltejs/kit":"{range}"}}}}"#);
            std::fs::write(root.join("package.json"), manifest).expect("package.json");
            let result = SvelteKitPlugin.resolve_fixture(
                &root.join("svelte.config.js"),
                LIB_ALIAS_CONFIG,
                root,
            );
            assert_eq!(lib_targets(&result), [expected], "{range}");
        }
    }

    /// A workspace installs `SvelteKit` in the `node_modules` of the project root.
    #[test]
    fn a_lib_wildcard_alias_reads_the_version_of_the_project_root() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        let app = root.join("apps/web");
        let installed = root.join("node_modules/@sveltejs/kit");
        std::fs::create_dir_all(&app).expect("app");
        std::fs::create_dir_all(&installed).expect("installed package");
        for (range, version, expected) in [
            ("^2.0.0 || ^3.0.0", "2.15.0", "library"),
            ("catalog:", "3.7.0", "ui"),
        ] {
            let manifest = format!(r#"{{"devDependencies":{{"@sveltejs/kit":"{range}"}}}}"#);
            std::fs::write(app.join("package.json"), manifest).expect("package.json");
            let manifest = format!(r#"{{"version":"{version}"}}"#);
            std::fs::write(installed.join("package.json"), manifest).expect("installed manifest");
            let result = project_read::with_project_root(root, || {
                SvelteKitPlugin.resolve_fixture(
                    &app.join("svelte.config.js"),
                    LIB_ALIAS_CONFIG,
                    &app,
                )
            });
            assert_eq!(lib_targets(&result), [expected], "{range} with {version}");
        }
    }
}
