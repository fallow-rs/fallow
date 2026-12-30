//! Remix framework plugin.
//!
//! Detects Remix projects and marks route files, root layout, and entry points.
//! Recognizes conventional route exports (loader, action, meta, etc.).
//! `appDirectory` in `remix.config.*` or in the Vite plugin call moves `app`.

use std::path::Path;

use fallow_config::PackageJson;
use oxc_ast::ast::{
    CallExpression, Expression, ImportDeclarationSpecifier, ObjectExpression, ObjectPropertyKind,
    Program, Statement,
};
use oxc_ast_visit::{Visit, walk};

use super::config_parser_option_paths::option_paths;
use super::source_locations::SourceLocations;
use super::{Plugin, PluginResult, config_parser};

const ENABLERS: &[&str] = &[
    "@remix-run/node",
    "@remix-run/react",
    "@remix-run/cloudflare",
    "@remix-run/cloudflare-pages",
    "@remix-run/deno",
];

const ENTRY_PATTERNS: &[&str] = &[
    "app/routes/**/*.{ts,tsx,js,jsx,md,mdx}",
    "app/root.{ts,tsx,js,jsx}",
    "app/entry.client.{ts,tsx,js,jsx}",
    "app/entry.server.{ts,tsx,js,jsx}",
];

const REMIX_CONFIG_FILES: &[&str] = &[
    "remix.config.ts",
    "remix.config.js",
    "remix.config.cjs",
    "remix.config.mjs",
];

const VITE_CONFIG_FILES: &[&str] = &[
    "vite.config.ts",
    "vite.config.js",
    "vite.config.mts",
    "vite.config.mjs",
    "vite.config.cts",
    "vite.config.cjs",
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
            ("app/routes/**/*.{ts,tsx,js,jsx,md,mdx}", ROUTE_EXPORTS),
            ("app/root.{ts,tsx,js,jsx}", ROOT_EXPORTS),
            ("app/entry.server.{ts,tsx,js,jsx}", ENTRY_SERVER_EXPORTS),
        ]
    }

    fn resolve_package_json(&self, pkg: &PackageJson, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        if proves_remix_v2(pkg)
            && !has_any_remix_or_vite_config(root)
            && !has_route_config_file(root, APP_DIR)
        {
            apply_narrow_flat_routes(&mut result, APP_DIR);
        }
        result
    }

    fn resolve_config(
        &self,
        ast: &config_parser::ParsedConfigAst<'_, '_>,
        root: &Path,
    ) -> PluginResult {
        let is_vite = ast
            .path
            .file_stem()
            .is_some_and(|stem| stem == "vite.config");
        let calls = if is_vite {
            ast.read_each_vite_plugin_call("@remix-run/dev", "vitePlugin", |_, options| {
                Some(option_paths(options?, APP_DIR_OPTION))
            })
            .unwrap_or_default()
        } else {
            vec![ast.option_paths(APP_DIR_OPTION)]
        };
        let mut result = PluginResult::default();
        let mut app_dirs = Vec::new();
        for values in calls {
            let mut locations = SourceLocations::new(ast.path, root);
            locations.add(APP_DIR, &values);
            locations.apply(&RemixPlugin, &mut result);
            for dir in locations.paths(APP_DIR) {
                if !app_dirs.iter().any(|existing| existing == dir) {
                    app_dirs.push(dir.to_owned());
                }
            }
        }
        if app_dirs.is_empty() {
            app_dirs.push(APP_DIR.to_owned());
        }
        if remix_config_proves_default_v2(ast, root, is_vite, &app_dirs) {
            for dir in &app_dirs {
                apply_narrow_flat_routes(&mut result, dir);
            }
        }
        result
    }
}

fn narrow_flat_route_patterns(app_dir: &str) -> [String; 3] {
    let escaped = globset::escape(app_dir);
    [
        format!("{escaped}/routes/*.{{ts,tsx,js,jsx,md,mdx}}"),
        format!("{escaped}/routes/*/route.{{ts,tsx,js,jsx,md,mdx}}"),
        format!("{escaped}/routes/*/index.{{ts,tsx,js,jsx,md,mdx}}"),
    ]
}

fn apply_narrow_flat_routes(result: &mut PluginResult, app_dir: &str) {
    let wide = format!("{app_dir}/routes/**/*.{{ts,tsx,js,jsx,md,mdx}}");
    result.entry_patterns.retain(|e| e.pattern != wide);
    result.used_exports.retain(|r| r.path.pattern != wide);
    result.replace_entry_patterns = true;
    result.replace_used_export_rules = true;

    for pattern in narrow_flat_route_patterns(app_dir) {
        result.push_entry_pattern(pattern.clone());
        result.push_used_export_rule(pattern, ROUTE_EXPORTS.iter().copied());
    }
    let root_pattern = format!("{app_dir}/root.{{ts,tsx,js,jsx}}");
    let client_pattern = format!("{app_dir}/entry.client.{{ts,tsx,js,jsx}}");
    let server_pattern = format!("{app_dir}/entry.server.{{ts,tsx,js,jsx}}");
    for pat in [&root_pattern, &client_pattern, &server_pattern] {
        if !result.entry_patterns.iter().any(|e| &e.pattern == pat) {
            result.push_entry_pattern(pat.clone());
        }
    }
    result.push_used_export_rule(root_pattern, ROOT_EXPORTS.iter().copied());
    result.push_used_export_rule(server_pattern, ENTRY_SERVER_EXPORTS.iter().copied());
}

fn has_any_remix_or_vite_config(root: &Path) -> bool {
    REMIX_CONFIG_FILES
        .iter()
        .chain(VITE_CONFIG_FILES.iter())
        .any(|name| crate::discover::project_read::is_probed_file_if_cached(&root.join(name)))
}

/// True only when at least one `@remix-run/*` dependency is present and every
/// present `@remix-run/*` version range strictly requires major version >= 2.
fn proves_remix_v2(pkg: &PackageJson) -> bool {
    let mut found = false;
    for name in [
        "@remix-run/dev",
        "@remix-run/react",
        "@remix-run/node",
        "@remix-run/cloudflare",
        "@remix-run/cloudflare-pages",
        "@remix-run/deno",
    ] {
        let spec = pkg
            .dependencies
            .as_ref()
            .and_then(|deps| deps.get(name))
            .or_else(|| {
                pkg.dev_dependencies
                    .as_ref()
                    .and_then(|deps| deps.get(name))
            });
        let Some(spec) = spec else {
            continue;
        };
        found = true;
        if !version_spec_requires_v2(spec) {
            return false;
        }
    }
    found
}

fn version_spec_requires_v2(spec: &str) -> bool {
    let trimmed = spec.trim();
    if trimmed.is_empty() || trimmed.contains("||") || trimmed.contains('*') {
        return false;
    }
    let first = trimmed.split_whitespace().next().unwrap_or("");
    let rest = first
        .trim_start_matches('^')
        .trim_start_matches('~')
        .trim_start_matches(">=")
        .trim_start_matches('=')
        .trim_start_matches('v');
    let major: u32 = rest
        .split('.')
        .next()
        .and_then(|part| part.parse().ok())
        .unwrap_or(0);
    major >= 2
}

fn has_route_config_file(root: &Path, app_dir: &str) -> bool {
    const ROUTE_CONFIG_NAMES: &[&str] = &[
        "routes.ts",
        "routes.js",
        "routes.mts",
        "routes.mjs",
        "routes.cts",
        "routes.cjs",
    ];
    let dir = root.join(app_dir);
    ROUTE_CONFIG_NAMES
        .iter()
        .any(|name| crate::discover::project_read::is_probed_file_if_cached(&dir.join(name)))
}

fn object_proves_default_remix_routes(obj: &ObjectExpression<'_>) -> bool {
    const DISALLOWED_KEYS: &[&str] = &["routes", "ignoredRouteFiles", "presets", "v3_routeConfig"];
    for prop in &obj.properties {
        let (prop_key, prop_value) = match prop {
            ObjectPropertyKind::ObjectProperty(prop) => (&prop.key, Some(&prop.value)),
            ObjectPropertyKind::MethodProperty(method) => (&method.key, None),
            ObjectPropertyKind::SpreadProperty(_) => return false,
        };
        if prop_key.is_computed() {
            return false;
        }
        let Some(key) = config_parser::property_key_to_string(prop_key) else {
            return false;
        };
        if DISALLOWED_KEYS.contains(&key.as_str()) {
            return false;
        }
        if key == "future" && !prop_value.is_some_and(future_object_proves_no_route_config) {
            return false;
        }
    }
    true
}

fn future_object_proves_no_route_config(expr: &Expression<'_>) -> bool {
    let Some(future) = config_parser::object_expression(expr) else {
        return false;
    };
    for prop in &future.properties {
        let Some(prop_key) = prop.key() else {
            return false;
        };
        if prop_key.is_computed() {
            return false;
        }
        let Some(key) = config_parser::property_key_to_string(prop_key) else {
            return false;
        };
        if key == "v3_routeConfig" {
            return false;
        }
    }
    true
}

fn has_extra_expression_statements(program: &Program<'_>) -> bool {
    let expr_stmt_count = program
        .body
        .iter()
        .filter(|stmt| matches!(stmt, Statement::ExpressionStatement(_)))
        .count();
    let exports_via_default = program
        .body
        .iter()
        .any(|stmt| matches!(stmt, Statement::ExportDefaultDeclaration(_)));
    if exports_via_default {
        expr_stmt_count > 0
    } else {
        expr_stmt_count > 1
    }
}

struct RemixViteCallVisitor {
    callables: Vec<String>,
    namespaces: Vec<String>,
    found: bool,
    all_proven: bool,
}

impl RemixViteCallVisitor {
    fn is_remix_callee(&self, expr: &Expression<'_>) -> bool {
        match expr.get_inner_expression() {
            Expression::Identifier(id) => self.callables.iter().any(|n| n == id.name.as_str()),
            Expression::StaticMemberExpression(member) => {
                member.property.name == "vitePlugin"
                    && matches!(
                        member.object.get_inner_expression(),
                        Expression::Identifier(id)
                            if self.namespaces.iter().any(|ns| ns == id.name.as_str())
                    )
            }
            _ => false,
        }
    }
}

impl<'a> Visit<'a> for RemixViteCallVisitor {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if self.is_remix_callee(&call.callee) {
            self.found = true;
            let proven = match call.arguments.as_slice() {
                [] => true,
                [arg] => arg
                    .as_expression()
                    .and_then(config_parser::object_expression)
                    .is_some_and(object_proves_default_remix_routes),
                _ => false,
            };
            if !proven {
                self.all_proven = false;
            }
        }
        walk::walk_call_expression(self, call);
    }
}

fn vite_config_proves_default_remix_routes(program: &Program<'_>) -> bool {
    let mut visitor = RemixViteCallVisitor {
        callables: Vec::new(),
        namespaces: Vec::new(),
        found: false,
        all_proven: true,
    };
    for stmt in &program.body {
        let Statement::ImportDeclaration(decl) = stmt else {
            continue;
        };
        if decl.source.value != "@remix-run/dev" {
            continue;
        }
        for specifier in decl.specifiers.iter().flatten() {
            match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(named)
                    if named.imported.name().as_ref() == "vitePlugin" =>
                {
                    visitor.callables.push(named.local.name.to_string());
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(ns) => {
                    visitor.namespaces.push(ns.local.name.to_string());
                }
                _ => {}
            }
        }
    }
    if visitor.callables.is_empty() && visitor.namespaces.is_empty() {
        return false;
    }
    visitor.visit_program(program);
    visitor.found && visitor.all_proven
}

fn remix_config_proves_default_v2(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
    is_vite: bool,
    app_dirs: &[String],
) -> bool {
    let Some(pkg) = PackageJson::load(&root.join("package.json")).ok() else {
        return false;
    };
    if !proves_remix_v2(&pkg) {
        return false;
    }
    if app_dirs.iter().any(|dir| has_route_config_file(root, dir)) {
        return false;
    }
    let remix_config_count = REMIX_CONFIG_FILES
        .iter()
        .filter(|name| crate::discover::project_read::is_probed_file_if_cached(&root.join(name)))
        .count();
    let vite_config_count = VITE_CONFIG_FILES
        .iter()
        .filter(|name| crate::discover::project_read::is_probed_file_if_cached(&root.join(name)))
        .count();
    let Some(program) = ast.literal() else {
        return false;
    };
    if is_vite {
        if remix_config_count > 0 || vite_config_count != 1 {
            return false;
        }
        return vite_config_proves_default_remix_routes(program);
    }
    if vite_config_count > 0 || remix_config_count != 1 {
        return false;
    }
    if has_extra_expression_statements(program) {
        return false;
    }
    let Some(exported) = config_parser::find_module_export_expression(program) else {
        return false;
    };
    let Some(config) = config_parser::object_expression(exported) else {
        return false;
    };
    object_proves_default_remix_routes(config)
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
            pattern == &"app/routes/**/*.{ts,tsx,js,jsx,md,mdx}"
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
                "web/routes/**/*.{ts,tsx,js,jsx,md,mdx}"
            );
            assert!(result.used_exports.iter().any(|rule| {
                rule.path.pattern == "web/root.{ts,tsx,js,jsx}"
                    && rule.exports.iter().any(|name| name == "Layout")
            }));
        }
    }
}
