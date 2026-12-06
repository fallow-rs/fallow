//! `SvelteKit` framework plugin.
//!
//! Detects `SvelteKit` projects and marks route files, hooks, and convention files
//! as entry points. Parses svelte.config.js to extract adapter dependencies.

use std::path::Path;

use super::config_parser;
use super::{Plugin, PluginResult};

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
    "src/params/**/*.{ts,js}",
    "src/**/*.remote.{ts,js}",
    // SvelteKit 3 conventions. Each is loaded by the framework rather than
    // imported, and none of them exist in a version 2 project, so both major
    // versions stay covered by the same pattern set.
    "src/params.{ts,js}",
    "src/env.{ts,js}",
    "src/instrumentation.server.{ts,js}",
    "src/service-worker/index.{ts,js}",
    // A remote module is any file with a `remote` segment in its name, so the
    // bare spelling counts alongside `data.remote.ts`.
    "src/**/remote.{ts,js}",
];

const CONFIG_PATTERNS: &[&str] = &["svelte.config.{js,cjs,mjs,ts}"];

const ALWAYS_USED: &[&str] = &[
    "svelte.config.{js,cjs,mjs,ts}",
    "src/app.html",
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

const PAGE_EXPORTS: &[&str] = &["default"];
const PAGE_LOAD_EXPORTS: &[&str] = &[
    "load",
    "prerender",
    "csr",
    "ssr",
    "trailingSlash",
    "entries",
];
const PAGE_SERVER_EXPORTS: &[&str] = &[
    "load",
    "prerender",
    "csr",
    "ssr",
    "trailingSlash",
    "entries",
    "actions",
];
const LAYOUT_EXPORTS: &[&str] = &["default"];
const LAYOUT_LOAD_EXPORTS: &[&str] = &["load", "prerender", "csr", "ssr", "trailingSlash"];
const SERVER_EXPORTS: &[&str] = &[
    "GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "QUERY", "fallback",
];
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
        if static_dir.is_dir() {
            vec![(static_dir, "/".to_string())]
        } else {
            vec![]
        }
    }

    fn used_exports(&self) -> Vec<(&'static str, &'static [&'static str])> {
        vec![
            ("src/routes/**/+page.svelte", PAGE_EXPORTS),
            ("src/routes/**/+page@*.svelte", PAGE_EXPORTS),
            ("src/routes/**/+page.{ts,js}", PAGE_LOAD_EXPORTS),
            ("src/routes/**/+page.server.{ts,js}", PAGE_SERVER_EXPORTS),
            ("src/routes/**/+layout.svelte", LAYOUT_EXPORTS),
            ("src/routes/**/+layout@*.svelte", LAYOUT_EXPORTS),
            ("src/routes/**/+layout.{ts,js}", LAYOUT_LOAD_EXPORTS),
            ("src/routes/**/+layout.server.{ts,js}", LAYOUT_LOAD_EXPORTS),
            ("src/routes/**/+server.{ts,js}", SERVER_EXPORTS),
            ("src/hooks.server.{ts,js}", HOOKS_SERVER_EXPORTS),
            ("src/hooks.client.{ts,js}", HOOKS_CLIENT_EXPORTS),
            ("src/hooks.{ts,js}", HOOKS_SHARED_EXPORTS),
            ("src/params/**/*.{ts,js}", PARAM_MATCHER_EXPORTS),
            ("src/params.{ts,js}", PARAM_FILE_EXPORTS),
            ("src/env.{ts,js}", ENV_EXPORTS),
            ("src/**/*.remote.{ts,js}", REMOTE_EXPORTS),
            ("src/**/remote.{ts,js}", REMOTE_EXPORTS),
        ]
    }

    fn resolve_config(&self, config_path: &Path, source: &str, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();

        let imports = config_parser::extract_imports(source, config_path);
        for imp in &imports {
            let dep = crate::resolve::extract_package_name(imp);
            result.referenced_dependencies.push(dep);
        }

        // `kit.files.lib` moves the directory that `$lib` names. An explicit
        // `kit.alias` entry for `$lib` comes later and wins.
        if let Some(lib) =
            config_parser::extract_config_string(source, config_path, &["kit", "files", "lib"])
            && let Some(normalized) = config_parser::normalize_config_path(&lib, config_path, root)
        {
            result
                .path_aliases
                .push(("$lib/".to_string(), normalized.clone()));
            result.path_aliases.push(("$lib".to_string(), normalized));
        }

        for (find, replacement) in
            config_parser::extract_config_path_aliases(source, config_path, &["kit", "alias"])
        {
            if let Some(normalized) =
                config_parser::normalize_config_path(&replacement, config_path, root)
            {
                result.path_aliases.push((find, normalized));
            }
        }

        let require_deps =
            config_parser::extract_config_require_strings(source, config_path, "adapter");
        for dep in &require_deps {
            result
                .referenced_dependencies
                .push(crate::resolve::extract_package_name(dep));
        }

        let preprocess_deps =
            config_parser::extract_config_require_strings(source, config_path, "preprocess");
        for dep in &preprocess_deps {
            result
                .referenced_dependencies
                .push(crate::resolve::extract_package_name(dep));
        }

        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_config_adapter_import() {
        let source = r"
            import adapter from '@sveltejs/adapter-node';
            export default { kit: { adapter: adapter() } };
        ";
        let plugin = SvelteKitPlugin;
        let result = plugin.resolve_config(
            std::path::Path::new("svelte.config.js"),
            source,
            std::path::Path::new("/project"),
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"@sveltejs/adapter-node".to_string())
        );
    }

    #[test]
    fn resolve_config_preprocess_import() {
        let source = r"
            import adapter from '@sveltejs/adapter-auto';
            import { vitePreprocess } from '@sveltejs/vite-plugin-svelte';
            export default { preprocess: vitePreprocess(), kit: { adapter: adapter() } };
        ";
        let plugin = SvelteKitPlugin;
        let result = plugin.resolve_config(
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
    fn virtual_module_prefixes_includes_sveltekit_builtins() {
        let plugin = SvelteKitPlugin;
        let prefixes = plugin.virtual_module_prefixes();
        assert!(prefixes.contains(&"$app/"));
        assert!(prefixes.contains(&"$env/"));
        assert!(!prefixes.contains(&"$lib/"));
        assert!(prefixes.contains(&"$service-worker"));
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
            .find(|(pat, _)| *pat == "src/params/**/*.{ts,js}")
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
                        $utils: "./src/lib/utils"
                    }
                }
            };
        "#;
        let plugin = SvelteKitPlugin;
        let result = plugin.resolve_config(
            std::path::Path::new("/project/svelte.config.ts"),
            source,
            std::path::Path::new("/project"),
        );

        assert_eq!(
            result.path_aliases,
            vec![("$utils".to_string(), "src/lib/utils".to_string())]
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
        let result = plugin.resolve_config(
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
}
