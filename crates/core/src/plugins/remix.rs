//! Remix framework plugin.
//!
//! Detects Remix projects and marks route files, root layout, and entry points.
//! Recognizes conventional route exports (loader, action, meta, etc.).
//! `appDirectory` in `remix.config.*` or in the Vite plugin call moves `app`.
//! In a Remix 2 app with the default route convention, only the route modules
//! of `app/routes` are entry points.

use oxc_ast::ast::{ObjectExpression, ObjectPropertyKind};

use super::config_parser::{self, ParsedConfigAst};
use super::config_parser_option_paths::option_paths;
use super::package_major::package_major;
use super::source_locations::SourceLocations;
use super::{PathRule, Plugin, PluginResult};
use crate::discover::project_read;

const ENABLERS: &[&str] = &[
    "@remix-run/node",
    "@remix-run/react",
    "@remix-run/cloudflare",
    "@remix-run/cloudflare-pages",
    "@remix-run/deno",
];

const ROUTES_PATTERN: &str = "app/routes/**/*.{ts,tsx,js,jsx}";
const MARKDOWN_ROUTES_PATTERN: &str = "app/routes/**/*.{md,mdx}";

/// The route modules of the Remix 2 convention: a file directly in `routes`,
/// or the `route` or `index` file of a folder directly in `routes`. Remix does
/// not read deeper folders.
const FLAT_ROUTE_MODULES: &str = "**/routes/{*,*/{route,index}}.{ts,tsx,js,jsx,md,mdx}";

/// The options that can give Remix another set of routes.
const ROUTE_OPTIONS: &[&str] = &["routes", "presets"];

/// The `future` flags that make Remix read the routes from `app/routes.ts`.
const ROUTE_CONFIG_FLAGS: &[&str] = &["v3_routeConfig", "unstable_routeConfig"];

const VITE_CONFIG_FILES: &[&str] = &[
    "vite.config.ts",
    "vite.config.js",
    "vite.config.mts",
    "vite.config.mjs",
    "vite.config.cts",
    "vite.config.cjs",
];

const ENTRY_PATTERNS: &[&str] = &[
    ROUTES_PATTERN,
    MARKDOWN_ROUTES_PATTERN,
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
        (ROUTES_PATTERN, ROUTE_EXPORTS),
        (MARKDOWN_ROUTES_PATTERN, ROUTE_EXPORTS),
        ("app/root.{ts,tsx,js,jsx}", ROOT_EXPORTS),
        ("app/entry.server.{ts,tsx,js,jsx}", ENTRY_SERVER_EXPORTS),
    ],
    resolve_config(ast, root) {
        let apps = if ast.path.file_stem().is_some_and(|stem| stem == "vite.config") {
            ast.read_each_vite_plugin_call("@remix-run/dev", "vitePlugin", |_, options| {
                Some(AppOptions {
                    directories: options
                        .map(|options| option_paths(options, APP_DIR_OPTION))
                        .unwrap_or_default(),
                    default_routes: options.is_none_or(has_default_routes),
                })
            })
            .unwrap_or_default()
        } else {
            vec![AppOptions {
                directories: ast.option_paths(APP_DIR_OPTION),
                default_routes: remix_config_has_default_routes(ast),
            }]
        };
        let flat_routes = apps.iter().all(|app| app.default_routes)
            && package_major("@remix-run/dev", ast.path.parent().unwrap_or(root), root)
                == Some(2);
        let mut result = PluginResult::default();
        for app in apps {
            let mut locations = SourceLocations::new(ast.path, root);
            locations.add(APP_DIR, &app.directories);
            if flat_routes {
                let mut entries = RemixPlugin.entry_pattern_rules();
                let mut exports = RemixPlugin.used_export_rules();
                entries
                    .iter_mut()
                    .chain(exports.iter_mut().map(|rule| &mut rule.path))
                    .for_each(require_route_module);
                locations.replace(&RemixPlugin, &entries, &exports, &mut result);
            } else {
                locations.apply_to_app(&RemixPlugin, &mut result);
            }
        }
        result
    },
}

/// The options of one Remix app that select its files.
struct AppOptions {
    /// The possible values of `appDirectory`.
    directories: Vec<Option<String>>,
    /// Whether the app certainly has the default routes of its Remix version.
    default_routes: bool,
}

/// Keep only the route modules in a rule for the routes directory.
fn require_route_module(rule: &mut PathRule) {
    if [ROUTES_PATTERN, MARKDOWN_ROUTES_PATTERN].contains(&rule.pattern.as_str()) {
        rule.required_globs.push(FLAT_ROUTE_MODULES.to_owned());
    }
}

/// The Vite plugin does not read `remix.config.*`, so such a file next to a
/// Vite config proves nothing about the routes.
fn remix_config_has_default_routes(ast: &ParsedConfigAst<'_, '_>) -> bool {
    let has_vite_config = VITE_CONFIG_FILES
        .iter()
        .any(|name| project_read::is_probed_file(&ast.path.with_file_name(name)));
    !has_vite_config
        && ast
            .read(|program| config_parser::find_config_object(program).map(has_default_routes))
            .unwrap_or(false)
}

/// Whether no option in `options` can change the routes. An `ignoredRouteFiles`
/// value only removes routes, so it does not count.
fn has_default_routes(options: &ObjectExpression<'_>) -> bool {
    has_none_of(options, ROUTE_OPTIONS)
        && config_parser::property_expr(options, "future").is_none_or(|future| {
            config_parser::object_expression(future)
                .is_some_and(|flags| has_none_of(flags, ROUTE_CONFIG_FLAGS))
        })
}

/// Whether `object` certainly has none of `names`. A spread or a computed key
/// can hold any name.
fn has_none_of(object: &ObjectExpression<'_>, names: &[&str]) -> bool {
    object.properties.iter().all(|property| match property {
        ObjectPropertyKind::ObjectProperty(property) => property
            .key
            .static_name()
            .is_some_and(|name| !names.iter().any(|other| name == *other)),
        ObjectPropertyKind::SpreadProperty(_) => false,
    })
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

    /// A wrong "narrow" answer reports a route module as an unused file, so
    /// each source of other routes must keep the whole directory.
    #[test]
    fn only_a_certain_default_convention_narrows_the_routes() {
        const REMIX_VITE: &str = "import { vitePlugin as remix } from '@remix-run/dev';\n";
        let vite = |call: &str| format!("{REMIX_VITE}export default {{ plugins: [{call}] }};");
        let cases = [
            (
                "^2.0.0",
                "remix.config.js",
                "module.exports = { ignoredRouteFiles: ['**/.*'] };".to_owned(),
                true,
            ),
            ("^2.0.0", "vite.config.ts", vite("remix()"), true),
            (
                "^2.0.0",
                "vite.config.ts",
                vite("remix({ future: { v3_fetcherPersist: true } })"),
                true,
            ),
            (
                "^1.19.0",
                "remix.config.js",
                "module.exports = {};".to_owned(),
                false,
            ),
            (
                "*",
                "remix.config.js",
                "module.exports = {};".to_owned(),
                false,
            ),
            (
                "^2.0.0",
                "remix.config.js",
                "module.exports = { routes: (define) => define(() => {}) };".to_owned(),
                false,
            ),
            (
                "^2.0.0",
                "remix.config.js",
                "module.exports = { ...base };".to_owned(),
                false,
            ),
            (
                "^2.0.0",
                "vite.config.ts",
                vite("remix({ presets: [preset()] })"),
                false,
            ),
            (
                "^2.0.0",
                "vite.config.ts",
                vite("remix({ future: { v3_routeConfig: true } })"),
                false,
            ),
        ];
        for (version, file, source, narrow) in cases {
            let dir = tempfile::tempdir().expect("temp dir");
            std::fs::write(
                dir.path().join("package.json"),
                format!(r#"{{"devDependencies":{{"@remix-run/dev":"{version}"}}}}"#),
            )
            .expect("write manifest");
            let result = RemixPlugin.resolve_fixture(&dir.path().join(file), &source, dir.path());
            assert_eq!(
                result
                    .entry_patterns
                    .iter()
                    .any(|rule| !rule.required_globs.is_empty()),
                narrow,
                "{version} {source}"
            );
        }
    }
}
