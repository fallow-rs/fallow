//! Remix framework plugin.
//!
//! Detects Remix projects and marks route files, root layout, and entry points.
//! Recognizes conventional route exports (loader, action, meta, etc.).
//! `appDirectory` in `remix.config.*` or in the Vite plugin call moves `app`.

use super::config_parser_option_paths::option_paths;
use super::source_locations::SourceLocations;
use super::{Plugin, PluginResult};

const ENABLERS: &[&str] = &[
    "@remix-run/node",
    "@remix-run/react",
    "@remix-run/cloudflare",
    "@remix-run/cloudflare-pages",
    "@remix-run/deno",
];

const ENTRY_PATTERNS: &[&str] = &[
    "app/routes/**/*.{ts,tsx,js,jsx}",
    "app/root.{ts,tsx,js,jsx}",
    "app/entry.client.{ts,tsx,js,jsx}",
    "app/entry.server.{ts,tsx,js,jsx}",
];

const CONFIG_PATTERNS: &[&str] = &[
    "remix.config.{ts,js,cjs,mjs}",
    "vite.config.{ts,js,mts,mjs,cts,cjs}",
];

const APP_DIR: &str = "app";
const APP_DIR_OPTION: &[&str] = &["appDirectory"];

const ALWAYS_USED: &[&str] = &["remix.config.{ts,js,cjs,mjs}"];

const CONFIG_FILE_EXPORTS: &[(&str, &[&str])] = &[("remix.config.{ts,js,cjs,mjs}", &["default"])];

const TOOLING_DEPENDENCIES: &[&str] = &[
    "@remix-run/dev",
    "@remix-run/node",
    "@remix-run/react",
    "@remix-run/cloudflare",
    "@remix-run/serve",
];

const BUNDLE_BOUNDARY_DIRS: &[&str] = &[".client", ".server"];
const GENERATED_TYPE_IMPORT_PREFIXES: &[&str] = &["./+types/"];

macro_rules! route_module_exports {
    ($($export:literal),+ $(,)?) => {
        const ROUTE_EXPORTS: &[&str] = &[$($export),+];
        const ROOT_EXPORTS: &[&str] = &[$($export,)+ "Layout"];
    };
}

route_module_exports!(
    "default",
    "loader",
    "clientLoader",
    "action",
    "clientAction",
    "meta",
    "links",
    "headers",
    "handle",
    "ErrorBoundary",
    "HydrateFallback",
    "shouldRevalidate",
);

/// Exports that the Remix server runtime reads from `entry.server` (the
/// `ServerEntryModule` type).
const ENTRY_SERVER_EXPORTS: &[&str] = &[
    "default",
    "handleDataRequest",
    "handleError",
    "streamTimeout",
];

define_plugin! {
    struct RemixPlugin => "remix",
    enablers: ENABLERS,
    entry_patterns: ENTRY_PATTERNS,
    config_patterns: CONFIG_PATTERNS,
    config_file_exports: CONFIG_FILE_EXPORTS,
    always_used: ALWAYS_USED,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    discovery_hidden_dirs: BUNDLE_BOUNDARY_DIRS,
    generated_type_import_prefixes: GENERATED_TYPE_IMPORT_PREFIXES,
    used_exports: [
        ("app/routes/**/*.{ts,tsx,js,jsx}", ROUTE_EXPORTS),
        ("app/root.{ts,tsx,js,jsx}", ROOT_EXPORTS),
        ("app/entry.server.{ts,tsx,js,jsx}", ENTRY_SERVER_EXPORTS),
    ],
    resolve_config(ast, root) {
        let calls = if ast.path.file_stem().is_some_and(|stem| stem == "vite.config") {
            ast.read_each_vite_plugin_call("@remix-run/dev", "vitePlugin", |_, options| {
                Some(option_paths(options?, APP_DIR_OPTION))
            })
            .unwrap_or_default()
        } else {
            vec![ast.option_paths(APP_DIR_OPTION)]
        };
        let mut result = PluginResult::default();
        for values in calls {
            let mut locations = SourceLocations::new(ast.path, root);
            locations.add(APP_DIR, &values);
            locations.apply(&RemixPlugin, &mut result);
        }
        result
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn used_exports_cover_root_client_data_and_layout() {
        let plugin = RemixPlugin;
        let exports = plugin.used_exports();

        assert!(exports.iter().any(|(pattern, names)| {
            pattern == &"app/root.{ts,tsx,js,jsx}"
                && names.contains(&"Layout")
                && names.contains(&"clientLoader")
                && names.contains(&"clientAction")
        }));
        assert!(exports.iter().any(|(pattern, names)| {
            pattern == &"app/routes/**/*.{ts,tsx,js,jsx}"
                && names.contains(&"shouldRevalidate")
                && names.contains(&"clientLoader")
                && names.contains(&"clientAction")
        }));
    }

    #[test]
    fn discovery_hidden_dirs_include_bundle_boundaries() {
        let plugin = RemixPlugin;
        assert_eq!(plugin.discovery_hidden_dirs(), [".client", ".server"]);
    }

    #[test]
    fn app_directory_moves_the_app() {
        let root = std::path::Path::new("/project");
        for (file, source) in [
            (
                "remix.config.js",
                "module.exports = { appDirectory: './web' };",
            ),
            (
                "vite.config.ts",
                "import { vitePlugin as remix } from '@remix-run/dev';
                export default { plugins: [remix({ appDirectory: 'web' })] };",
            ),
        ] {
            let result = RemixPlugin.resolve_fixture(&root.join(file), source, root);
            assert!(result.replace_entry_patterns, "{file}");
            assert_eq!(
                result.entry_patterns[0].pattern,
                "web/routes/**/*.{ts,tsx,js,jsx}"
            );
            assert!(result.used_exports.iter().any(|rule| {
                rule.path.pattern == "web/root.{ts,tsx,js,jsx}"
                    && rule.exports.iter().any(|name| name == "Layout")
            }));
        }
    }
}
