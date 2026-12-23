//! Remix framework plugin.
//!
//! Detects Remix projects and marks route files, root layout, and entry points.
//! Recognizes conventional route exports (loader, action, meta, etc.).
//! `appDirectory` in `remix.config.*` or in the Vite plugin call moves `app`.

use std::path::Path;

use oxc_ast::ast::{Expression, ObjectExpression, ObjectPropertyKind};

use super::config_parser::{self, ParsedConfigAst};
use super::config_parser_option_paths::option_paths;
use super::flat_routes::{IGNORED_ROUTE_FILES, mdx_route_modules};
use super::package_major::package_major;
use super::source_locations::{
    SourceLocations, VITE_CONFIG_FILES, has_vite_plugin_call, is_active_config, vite_root_dir,
};
use super::{PathRule, Plugin, PluginResult, UsedExportRule};
use crate::discover::project_read;

const ENABLERS: &[&str] = &[
    "@remix-run/node",
    "@remix-run/react",
    "@remix-run/cloudflare",
    "@remix-run/cloudflare-pages",
    "@remix-run/deno",
];

/// The config files in the search order of Remix. Remix does not load the `.ts`
/// file, so each other file comes before it.
const CONFIG_FILES: &[&str] = &[
    "remix.config.js",
    "remix.config.cjs",
    "remix.config.mjs",
    "remix.config.ts",
];

/// The package of the compiler and its Vite plugin.
const DEV_PACKAGE: &str = "@remix-run/dev";
const VITE_PLUGIN_EXPORT: &str = "vitePlugin";

/// The options that can give Remix another set of routes.
const ROUTE_OPTIONS: &[&str] = &["routes", "presets"];

/// The `future` flags that make Remix read the routes from `app/routes.ts`.
const ROUTE_CONFIG_FLAGS: &[&str] = &["v3_routeConfig", "unstable_routeConfig"];

/// The `future` flag that gives Remix 1 the flat route convention.
const FLAT_ROUTES_FLAG: &str = "v2_routeConvention";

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

pub struct RemixPlugin;

impl Plugin for RemixPlugin {
    fn name(&self) -> &'static str {
        "remix"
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

    fn config_file_exports(&self) -> &'static [(&'static str, &'static [&'static str])] {
        CONFIG_FILE_EXPORTS
    }

    fn always_used(&self) -> &'static [&'static str] {
        ALWAYS_USED
    }

    fn tooling_dependencies(&self) -> &'static [&'static str] {
        TOOLING_DEPENDENCIES
    }

    fn discovery_hidden_dirs(&self) -> &'static [&'static str] {
        BUNDLE_BOUNDARY_DIRS
    }

    fn generated_type_import_prefixes(&self) -> &'static [&'static str] {
        GENERATED_TYPE_IMPORT_PREFIXES
    }

    fn used_exports(&self) -> Vec<(&'static str, &'static [&'static str])> {
        vec![
            ("app/routes/**/*.{ts,tsx,js,jsx}", ROUTE_EXPORTS),
            ("app/root.{ts,tsx,js,jsx}", ROOT_EXPORTS),
            ("app/entry.server.{ts,tsx,js,jsx}", ENTRY_SERVER_EXPORTS),
        ]
    }

    /// Remix needs no config file, so the config hook cannot find the routes of
    /// each app.
    fn resolve_package_json(&self, _pkg: &fallow_config::PackageJson, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        let has_config = CONFIG_FILES
            .iter()
            .any(|name| project_read::is_probed_file(&root.join(name)));
        if !has_config && !is_vite_app(root, root) {
            MdxRoutes::Convention(Vec::new()).add(&mut result, APP_DIR, root, root);
        }
        result
    }

    fn resolve_config(&self, ast: &ParsedConfigAst<'_, '_>, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        let config_dir = ast.path.parent().unwrap_or(root);
        let is_vite_config = ast
            .path
            .file_stem()
            .is_some_and(|stem| stem == "vite.config");
        let vite_root = is_vite_config.then(|| vite_root_dir(ast, root)).flatten();
        let app_root = vite_root.map_or_else(|| config_dir.to_path_buf(), |dir| root.join(dir));
        let apps = if is_vite_config {
            if !is_active_config(ast.path, VITE_CONFIG_FILES) {
                return result;
            }
            ast.read_each_vite_plugin_call(DEV_PACKAGE, VITE_PLUGIN_EXPORT, |_, options| {
                Some(options.map_or_else(AppOptions::default, AppOptions::read))
            })
            .unwrap_or_default()
        } else if is_active_config(ast.path, CONFIG_FILES) && !is_vite_app(config_dir, root) {
            vec![AppOptions {
                directories: ast.option_paths(APP_DIR_OPTION),
                mdx_routes: ast
                    .read(|program| config_parser::find_config_object(program).map(MdxRoutes::read))
                    .unwrap_or(MdxRoutes::Unknown),
            }]
        } else {
            Vec::new()
        };
        // The options are relative to the Vite root, not to the Vite config.
        let base_path = app_root.join(ast.path.file_name().unwrap_or_default());
        for app in apps {
            let mut locations = SourceLocations::new(&base_path, root);
            locations.add(APP_DIR, &app.directories);
            locations.apply(self, &mut result);
            for app_dir in locations.paths(APP_DIR) {
                app.mdx_routes.add(&mut result, app_dir, &app_root, root);
            }
        }
        result
    }
}

/// Whether the Vite config in `app_root` calls the Vite plugin of Remix. Remix
/// then does not read `remix.config.*`.
fn is_vite_app(app_root: &Path, root: &Path) -> bool {
    has_vite_plugin_call(app_root, root, DEV_PACKAGE, VITE_PLUGIN_EXPORT, |_| true)
}

/// The options of one Remix app that select its files.
#[derive(Default)]
struct AppOptions {
    /// The possible values of `appDirectory`.
    directories: Vec<Option<String>>,
    mdx_routes: MdxRoutes,
}

impl AppOptions {
    fn read(options: &ObjectExpression<'_>) -> Self {
        Self {
            directories: option_paths(options, APP_DIR_OPTION),
            mdx_routes: MdxRoutes::read(options),
        }
    }
}

/// The rule that selects the MDX route modules of an app. The globs are the
/// `ignoredRouteFiles` option.
enum MdxRoutes {
    /// The convention of the installed Remix version.
    Convention(Vec<String>),
    /// The flat route convention, which Remix 1 has behind a flag.
    Flat(Vec<String>),
    /// An option can give the app other routes.
    Unknown,
}

impl Default for MdxRoutes {
    fn default() -> Self {
        Self::Convention(Vec::new())
    }
}

impl MdxRoutes {
    fn read(options: &ObjectExpression<'_>) -> Self {
        if !leaves_unset(options, ROUTE_OPTIONS) {
            return Self::Unknown;
        }
        let ignored = config_parser::property_expr(options, IGNORED_ROUTE_FILES)
            .map(config_parser::expression_to_string_or_array)
            .unwrap_or_default();
        let Some(future) = config_parser::property_expr(options, "future") else {
            return Self::Convention(ignored);
        };
        let Some(flags) = config_parser::object_expression(future)
            .filter(|flags| leaves_unset(flags, ROUTE_CONFIG_FLAGS))
        else {
            return Self::Unknown;
        };
        match config_parser::property_expr(flags, FLAT_ROUTES_FLAG) {
            Some(Expression::BooleanLiteral(flag)) if flag.value => Self::Flat(ignored),
            None | Some(Expression::BooleanLiteral(_)) => Self::Convention(ignored),
            Some(_) => Self::Unknown,
        }
    }

    /// Add the MDX route modules of the app in `app_dir`, a directory relative
    /// to `root`. When the convention is not known, each MDX file in the routes
    /// directory is an entry point.
    fn add(&self, result: &mut PluginResult, app_dir: &str, app_root: &Path, root: &Path) {
        let major = package_major(DEV_PACKAGE, app_root, root);
        let routes_dir = if app_dir.is_empty() {
            "routes".to_owned()
        } else {
            format!("{app_dir}/routes")
        };
        let every_file = || {
            PathRule::new(fallow_config::glob_validation::literal_dir_glob(
                &routes_dir,
                "**/*.mdx",
            ))
        };
        let rules: Vec<PathRule> = match (self, major) {
            (Self::Flat(ignored), _) | (Self::Convention(ignored), Some(2)) => {
                mdx_route_modules(root, app_dir, &routes_dir, ignored)
                    .iter()
                    .map(|path| PathRule::new(globset::escape(path)))
                    .collect()
            }
            // Remix 1 reads each folder, and matches a glob below `routes`.
            (Self::Convention(ignored), Some(1)) => {
                vec![
                    every_file().with_excluded_extglobs(ignored.iter().map(|glob| {
                        fallow_config::glob_validation::literal_dir_glob(&routes_dir, glob)
                    })),
                ]
            }
            _ => vec![every_file()],
        };
        for mut path in rules {
            path.parent_relative = app_dir.starts_with("../");
            result.used_exports.push(UsedExportRule {
                path: path.clone(),
                exports: ROUTE_EXPORTS
                    .iter()
                    .map(|name| (*name).to_owned())
                    .collect(),
            });
            result.entry_patterns.push(path);
        }
    }
}

/// Whether `object` certainly sets none of `names`, or sets it to `false` or an
/// empty list. A spread or a computed key can hold any name.
fn leaves_unset(object: &ObjectExpression<'_>, names: &[&str]) -> bool {
    object.properties.iter().all(|property| match property {
        ObjectPropertyKind::ObjectProperty(property) => {
            property.key.static_name().is_some_and(|name| {
                !names.iter().any(|other| name == *other) || is_unset(&property.value)
            })
        }
        ObjectPropertyKind::SpreadProperty(_) => false,
    })
}

fn is_unset(value: &Expression<'_>) -> bool {
    match value {
        Expression::BooleanLiteral(flag) => !flag.value,
        Expression::ArrayExpression(list) => list.elements.is_empty(),
        _ => false,
    }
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

    #[test]
    fn a_vite_config_without_the_remix_plugin_keeps_the_remix_config() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        std::fs::write(
            root.join("vite.config.ts"),
            "// Later: use the Vite plugin of @remix-run/dev.\nexport default { plugins: [] };",
        )
        .expect("write file");
        let result = RemixPlugin.resolve_fixture(
            &root.join("remix.config.js"),
            "module.exports = { appDirectory: 'web' };",
            root,
        );
        assert_eq!(
            result.entry_patterns[0].pattern,
            "web/routes/**/*.{ts,tsx,js,jsx}"
        );
    }

    #[test]
    fn the_vite_root_moves_the_app() {
        let result = RemixPlugin.resolve_fixture(
            Path::new("/project/vite.config.ts"),
            "import { vitePlugin as remix } from '@remix-run/dev';
            export default { root: 'site', plugins: [remix({ appDirectory: 'web' })] };",
            Path::new("/project"),
        );
        assert_eq!(
            result.entry_patterns[0].pattern,
            "site/web/routes/**/*.{ts,tsx,js,jsx}"
        );
    }

    /// The MDX files that `config` and `version` of Remix make entry points.
    fn mdx_entries(version: &str, configs: &[(&str, &str)]) -> Vec<String> {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        let write = |path: &str, source: &str| {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
            std::fs::write(path, source).expect("write file");
        };
        write(
            "package.json",
            &format!(r#"{{"devDependencies":{{"@remix-run/dev":"{version}"}}}}"#),
        );
        write("app/routes/help.mdx", "# Help\n");
        write("app/routes/docs/note.mdx", "# Note\n");
        for (name, source) in configs {
            write(name, source);
        }
        let pkg = fallow_config::PackageJson::default();
        let mut results = vec![RemixPlugin.resolve_package_json(&pkg, root)];
        results.extend(
            configs
                .iter()
                .map(|(name, source)| RemixPlugin.resolve_fixture(&root.join(name), source, root)),
        );
        results
            .iter()
            .flat_map(|result| &result.entry_patterns)
            .filter(|rule| {
                Path::new(&rule.pattern)
                    .extension()
                    .is_some_and(|ext| ext == "mdx")
            })
            .map(|rule| format!("{} -{}", rule.pattern, rule.exclude_globs.join(",")))
            .collect()
    }

    /// A glob for each MDX file is right only when the routes are not known. In
    /// each other case it hides an MDX file that Remix does not load.
    #[test]
    fn mdx_routes_follow_the_config_that_remix_reads() {
        const EACH: &str = "app/routes/**/*.mdx -";
        const HELP: &str = "app/routes/help.mdx -";
        let vite = |call: &str| {
            format!(
                "import {{ vitePlugin as remix }} from '@remix-run/dev';
                export default {{ plugins: [{call}] }};"
            )
        };
        assert_eq!(mdx_entries("^2.0.0", &[]), [HELP]);
        assert_eq!(mdx_entries("*", &[]), [EACH]);
        assert_eq!(
            mdx_entries("^2.0.0", &[("vite.config.ts", &vite("remix()"))]),
            [HELP]
        );
        assert_eq!(
            mdx_entries("^2.0.0", &[("vite.config.ts", &vite("remix({ presets })"))]),
            [EACH]
        );
        assert_eq!(
            mdx_entries(
                "^2.0.0",
                &[
                    ("vite.config.ts", &vite("remix()")),
                    ("remix.config.js", "module.exports = { routes };"),
                ]
            ),
            [HELP],
            "the Vite plugin does not read remix.config.js"
        );
        assert_eq!(
            mdx_entries(
                "^2.0.0",
                &[
                    ("remix.config.js", "module.exports = {};"),
                    ("remix.config.cjs", "module.exports = { routes };"),
                ]
            ),
            [HELP],
            "Remix reads the first config only"
        );
        assert_eq!(
            mdx_entries(
                "^2.0.0",
                &[
                    ("vite.config.js", &vite("remix()")),
                    ("vite.config.ts", &vite("remix({ presets })")),
                ]
            ),
            [HELP],
            "Vite reads the first config only"
        );
        assert_eq!(
            mdx_entries(
                "^2.0.0",
                &[(
                    "vite.config.ts",
                    &vite("remix({ presets: [], future: { v3_routeConfig: false } })")
                )]
            ),
            [HELP],
            "an explicit default changes no route"
        );
        for (options, expected) in [
            (
                "ignoredRouteFiles: ['docs/**']",
                "app/routes/**/*.mdx -app/routes/docs/**",
            ),
            ("future: { v2_routeConvention: true }", HELP),
        ] {
            let source = format!("module.exports = {{ {options} }};");
            assert_eq!(
                mdx_entries("^1.19.0", &[("remix.config.js", &source)]),
                [expected]
            );
        }
    }
}
