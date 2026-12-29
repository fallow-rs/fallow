//! `TanStack` Router plugin.
//!
//! Detects `TanStack` Router projects and marks route files as entry points.
//! Parses `tsr.config.json` to support custom route directories, generated
//! route-tree locations, and virtual route config.

use std::path::{Path, PathBuf};

use super::config_parser::ParsedConfigAst;
use super::registry::path_in_package;
use super::{PathRule, Plugin, PluginResult, UsedExportRule, config_parser};
use fallow_config::glob_validation::literal_dir_glob;
use fallow_extract::JsText;
use oxc_ast::ast::{
    Argument, BindingPattern, CallExpression, Expression, ImportDeclaration, ObjectExpression,
    Program, Statement, VariableDeclaration,
};
use oxc_ast_visit::{Visit, walk};

const ENABLERS: &[&str] = &[
    "@tanstack/react-router",
    "@tanstack/solid-router",
    "@tanstack/start",
    "@tanstack/react-start",
    "@tanstack/solid-start",
    "@tanstack/virtual-file-routes",
];

const DEFAULT_ROUTE_DIRS: &[&str] = &["src/routes", "app/routes"];
const SUPPORTING_ENTRY_PATTERNS: &[&str] = &[
    "src/server.{ts,tsx,js,jsx}",
    "src/client.{ts,tsx,js,jsx}",
    "src/router.{ts,tsx,js,jsx}",
];
const DEFAULT_GENERATED_ROUTE_TREE_PATTERNS: &[&str] =
    &["src/routeTree.gen.ts", "src/routeTree.gen.js"];
const GENERATED_IMPORT_PATTERNS: &[&str] = &["/routeTree.gen"];
const VIRTUAL_MODULE_PREFIXES: &[&str] = &[
    "tanstack-start-manifest:",
    "tanstack-start-injected-head-scripts:",
];
const ENTRY_PATTERNS: &[&str] = &[
    "src/routes/**/*.{ts,tsx,js,jsx}",
    "app/routes/**/*.{ts,tsx,js,jsx}",
    "src/server.{ts,tsx,js,jsx}",
    "src/client.{ts,tsx,js,jsx}",
    "src/router.{ts,tsx,js,jsx}",
    "src/routeTree.gen.ts",
    "src/routeTree.gen.js",
];

const CONFIG_PATTERNS: &[&str] = &[
    "tsr.config.json",
    "vite.config.{ts,js,mts,mjs}",
    "rsbuild.config.{ts,js,mts,mjs}",
    "rspack.config.{ts,js,mts,mjs}",
    "webpack.config.{ts,js,mts,mjs,cjs}",
];
const ROUTER_PLUGIN_IMPORTS: &[&str] = &[
    "@tanstack/router-plugin/vite",
    "@tanstack/router-plugin/rspack",
    "@tanstack/router-plugin/webpack",
    "@tanstack/router-plugin/esbuild",
    "@tanstack/router-vite-plugin",
];
/// Named exports of the router bundler plugin that accept flat route options.
/// Both the current `tanstackRouter` factory and the legacy `TanStackRouterVite`
/// alias take `routesDirectory`, `routeFileIgnorePrefix`, and friends directly.
const ROUTER_PLUGIN_CALL_NAMES: &[&str] = &["tanstackRouter", "TanStackRouterVite"];
/// Import sources of the TanStack Start framework plugin. Its `tanstackStart`
/// factory nests the router config (including `routeFileIgnorePrefix`) under a
/// `router` option, so a custom ignore prefix set here would otherwise be
/// silently ignored. The legacy pre-rename `@tanstack/start/plugin/*` subpaths
/// are included because `@tanstack/start` remains an enabler and tooling
/// dependency; projects pinned to the old package must still resolve the nested
/// prefix. No `esbuild` adapter is listed because TanStack Start does not ship
/// one (unlike `@tanstack/router-plugin/esbuild`); add it here if that changes.
const START_PLUGIN_IMPORTS: &[&str] = &[
    "@tanstack/react-start/plugin/vite",
    "@tanstack/react-start/plugin/rsbuild",
    "@tanstack/react-start/plugin/rspack",
    "@tanstack/react-start/plugin/webpack",
    "@tanstack/solid-start/plugin/vite",
    "@tanstack/solid-start/plugin/rsbuild",
    "@tanstack/solid-start/plugin/rspack",
    "@tanstack/solid-start/plugin/webpack",
    "@tanstack/start/plugin/vite",
    "@tanstack/start/plugin/rsbuild",
    "@tanstack/start/plugin/rspack",
    "@tanstack/start/plugin/webpack",
];
const START_PLUGIN_CALL_NAME: &str = "tanstackStart";
/// Key under which `tanstackStart` nests the router (tsr) configuration.
const START_ROUTER_OPTION_KEY: &str = "router";

const ALWAYS_USED: &[&str] = &["tsr.config.json", "app.config.{ts,js}"];

const TOOLING_DEPENDENCIES: &[&str] = &[
    "@tanstack/react-router",
    "@tanstack/react-router-devtools",
    "@tanstack/solid-router",
    "@tanstack/solid-router-devtools",
    "@tanstack/start",
    "@tanstack/react-start",
    "@tanstack/solid-start",
    "@tanstack/router-cli",
    "@tanstack/router-plugin",
    "@tanstack/router-vite-plugin",
    "@tanstack/virtual-file-routes",
];

const ROUTE_EXPORTS: &[&str] = &[
    "default",
    "Route",
    "loader",
    "action",
    "component",
    "errorComponent",
    "pendingComponent",
    "notFoundComponent",
    "beforeLoad",
    "ServerRoute",
];
const LAZY_ROUTE_EXPORTS: &[&str] = &[
    "Route",
    "component",
    "errorComponent",
    "pendingComponent",
    "notFoundComponent",
];
const DEFAULT_ROUTE_FILE_IGNORE_PREFIX: &str = "-";
const ROUTE_FILE_EXTENSIONS: &str = "{ts,tsx,js,jsx}";
const START_ENTRY_EXTENSIONS: &str = "{ts,tsx,js,jsx,mts,mjs}";
const START_KNOWN_EXTENSIONS: &[&str] =
    &[".ts", ".tsx", ".js", ".jsx", ".mts", ".mjs", ".cts", ".cjs"];

pub struct TanstackRouterPlugin;

impl Plugin for TanstackRouterPlugin {
    fn name(&self) -> &'static str {
        "tanstack-router"
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    fn entry_patterns(&self) -> &'static [&'static str] {
        ENTRY_PATTERNS
    }

    fn entry_pattern_rules(&self) -> Vec<PathRule> {
        let mut rules = DEFAULT_ROUTE_DIRS
            .iter()
            .flat_map(|route_dir| {
                [
                    route_dir_rule(
                        route_dir,
                        "",
                        DEFAULT_ROUTE_FILE_IGNORE_PREFIX,
                        None,
                        RouteFileKind::Standard,
                    ),
                    route_dir_rule(
                        route_dir,
                        "",
                        DEFAULT_ROUTE_FILE_IGNORE_PREFIX,
                        None,
                        RouteFileKind::Lazy,
                    ),
                ]
            })
            .collect::<Vec<_>>();
        rules.extend(
            DEFAULT_GENERATED_ROUTE_TREE_PATTERNS
                .iter()
                .chain(SUPPORTING_ENTRY_PATTERNS.iter())
                .map(|pattern| PathRule::from_static(pattern)),
        );
        rules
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

    fn generated_import_patterns(&self) -> &'static [&'static str] {
        GENERATED_IMPORT_PATTERNS
    }

    fn virtual_module_prefixes(&self) -> &'static [&'static str] {
        VIRTUAL_MODULE_PREFIXES
    }

    fn used_exports(&self) -> Vec<(&'static str, &'static [&'static str])> {
        vec![
            ("src/routes/**/*.{ts,tsx,js,jsx}", ROUTE_EXPORTS),
            ("app/routes/**/*.{ts,tsx,js,jsx}", ROUTE_EXPORTS),
            ("src/routes/**/*.lazy.{ts,tsx,js,jsx}", LAZY_ROUTE_EXPORTS),
            ("app/routes/**/*.lazy.{ts,tsx,js,jsx}", LAZY_ROUTE_EXPORTS),
        ]
    }

    fn used_export_rules(&self) -> Vec<UsedExportRule> {
        DEFAULT_ROUTE_DIRS
            .iter()
            .flat_map(|route_dir| {
                [
                    route_dir_used_export_rule(
                        route_dir,
                        "",
                        DEFAULT_ROUTE_FILE_IGNORE_PREFIX,
                        None,
                    ),
                    lazy_route_rule(route_dir, "", DEFAULT_ROUTE_FILE_IGNORE_PREFIX, None),
                ]
            })
            .collect()
    }

    fn resolve_config(&self, ast: &ParsedConfigAst<'_, '_>, root: &Path) -> PluginResult {
        if !is_tsr_config(ast.path) {
            return resolve_bundler_config(ast, root).unwrap_or_default();
        }

        resolve_tsr_config(ast, root)
    }
}

fn resolve_tsr_config(ast: &ParsedConfigAst<'_, '_>, root: &Path) -> PluginResult {
    let config_path = ast.path;
    let route_dir = ast
        .string(&["routesDirectory"])
        .as_deref()
        .and_then(|raw| config_parser::normalize_config_path(raw, config_path, root))
        .unwrap_or_else(|| path_in_package("src/routes", config_path, root));
    let disable_types = ast.truthy_bool_or_object(&["disableTypes"]);

    let options = RouteOptions {
        route_dir: route_dir.clone(),
        route_file_prefix: ast.string(&["routeFilePrefix"]).unwrap_or_default(),
        route_file_ignore_prefix: ast
            .string(&["routeFileIgnorePrefix"])
            .unwrap_or_else(|| DEFAULT_ROUTE_FILE_IGNORE_PREFIX.to_string()),
        route_file_ignore_pattern: ast.string(&["routeFileIgnorePattern"]),
        generated_route_tree: ast
            .string(&["generatedRouteTree"])
            .as_deref()
            .and_then(|raw| config_parser::normalize_config_path(raw, config_path, root))
            .map(|path| apply_disable_types_extension(path, disable_types)),
        default_generated_route_trees: patterns_in_package(
            DEFAULT_GENERATED_ROUTE_TREE_PATTERNS,
            config_path,
            root,
        ),
        supporting_entry_patterns: patterns_in_package(
            SUPPORTING_ENTRY_PATTERNS,
            config_path,
            root,
        ),
        virtual_route_config: resolve_virtual_route_config(ast, root, &route_dir),
    };
    resolve_route_options(vec![options], is_config_at_root(config_path, root))
}

fn resolve_bundler_config(ast: &ParsedConfigAst<'_, '_>, root: &Path) -> Option<PluginResult> {
    let options =
        ast.read(|program| Some(collect_router_plugin_route_options(program, ast.path, root)))?;
    (!options.is_empty()).then(|| resolve_route_options(options, is_config_at_root(ast.path, root)))
}

fn is_config_at_root(config_path: &Path, root: &Path) -> bool {
    let config_dir = config_path.parent().unwrap_or(root);
    config_parser::lexical_normalize(config_dir) == config_parser::lexical_normalize(root)
}

#[derive(Debug, Default)]
struct RouteOptions {
    route_dir: String,
    route_file_prefix: String,
    route_file_ignore_prefix: String,
    route_file_ignore_pattern: Option<String>,
    generated_route_tree: Option<String>,
    default_generated_route_trees: Vec<String>,
    supporting_entry_patterns: Vec<String>,
    virtual_route_config: VirtualRouteConfig,
}

fn resolve_route_options(options_list: Vec<RouteOptions>, is_root_config: bool) -> PluginResult {
    let mut result = PluginResult {
        replace_entry_patterns: is_root_config,
        replace_used_export_rules: is_root_config,
        accumulate_config_entry_patterns: true,
        ..PluginResult::default()
    };

    for options in options_list {
        apply_route_options(&mut result, options);
    }

    result
}

fn apply_route_options(result: &mut PluginResult, options: RouteOptions) {
    if options.virtual_route_config.is_empty() {
        add_route_dir_patterns(
            result,
            &options.route_dir,
            &options.route_file_prefix,
            &options.route_file_ignore_prefix,
            options.route_file_ignore_pattern.as_deref(),
        );
    } else {
        apply_virtual_route_config(
            result,
            options.virtual_route_config,
            &options.route_file_prefix,
            &options.route_file_ignore_prefix,
            options.route_file_ignore_pattern.as_deref(),
        );
    }

    if let Some(route_tree) = options.generated_route_tree {
        result.push_entry_pattern(route_tree);
    } else {
        result.extend_entry_patterns(options.default_generated_route_trees);
    }
    result.extend_entry_patterns(options.supporting_entry_patterns);
}

/// The default `patterns` for the package that owns `config_path`.
fn patterns_in_package(patterns: &[&str], config_path: &Path, root: &Path) -> Vec<String> {
    patterns
        .iter()
        .map(|pattern| path_in_package(pattern, config_path, root))
        .collect()
}

fn is_tsr_config(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|file_name| file_name == "tsr.config.json")
}

#[derive(Debug, Default)]
struct VirtualRouteConfig {
    config_files: Vec<String>,
    route_files: Vec<String>,
    physical_dirs: Vec<String>,
}

impl VirtualRouteConfig {
    fn is_empty(&self) -> bool {
        self.config_files.is_empty() && self.route_files.is_empty() && self.physical_dirs.is_empty()
    }
}

fn resolve_virtual_route_config(
    ast: &ParsedConfigAst<'_, '_>,
    root: &Path,
    route_dir: &str,
) -> VirtualRouteConfig {
    let config_path = ast.path;
    let mut config = VirtualRouteConfig::default();

    if let Some(config_file) = ast
        .string(&["virtualRouteConfig"])
        .as_deref()
        .and_then(|raw| config_parser::normalize_config_path(raw, config_path, root))
    {
        add_virtual_route_config_file(&mut config, root, &config_file, None);
    }

    for file in collect_inline_virtual_route_files(ast.source) {
        if let Some(path) = normalize_project_relative(route_dir, &file) {
            push_unique(&mut config.route_files, path);
        }
    }

    config
}

fn resolve_bundler_route_options(
    program: &Program,
    options: &ObjectExpression,
    config_path: &Path,
    root: &Path,
) -> RouteOptions {
    let route_dir = extract_option_string(options, "routesDirectory")
        .as_deref()
        .and_then(|raw| config_parser::normalize_config_path(raw, config_path, root))
        .unwrap_or_else(|| path_in_package("src/routes", config_path, root));
    let disable_types = extract_option_bool(options, "disableTypes").unwrap_or(false);

    RouteOptions {
        route_dir: route_dir.clone(),
        route_file_prefix: extract_option_string(options, "routeFilePrefix").unwrap_or_default(),
        route_file_ignore_prefix: extract_option_string(options, "routeFileIgnorePrefix")
            .unwrap_or_else(|| DEFAULT_ROUTE_FILE_IGNORE_PREFIX.to_string()),
        route_file_ignore_pattern: extract_option_string(options, "routeFileIgnorePattern"),
        generated_route_tree: extract_option_string(options, "generatedRouteTree")
            .as_deref()
            .and_then(|raw| config_parser::normalize_config_path(raw, config_path, root))
            .map(|path| apply_disable_types_extension(path, disable_types)),
        default_generated_route_trees: patterns_in_package(
            DEFAULT_GENERATED_ROUTE_TREE_PATTERNS,
            config_path,
            root,
        ),
        supporting_entry_patterns: patterns_in_package(
            SUPPORTING_ENTRY_PATTERNS,
            config_path,
            root,
        ),
        virtual_route_config: resolve_bundler_virtual_route_config(
            program,
            options,
            &route_dir,
            None,
            config_path,
            root,
        ),
    }
}

/// Resolve options for a `tanstackStart({ ... })` bundler plugin call.
///
/// Mirrors `@tanstack/start-plugin-core`: `srcDirectory` defaults to `"src"`,
/// `router.routesDirectory` and `router.generatedRouteTree` resolve relative
/// to `srcDirectory`, and the Start entry points (`server`, `client`, `router`,
/// `start`) resolve relative to `srcDirectory` with optional `*.entry` overrides.
fn resolve_start_route_options(
    program: &Program,
    start_options: &ObjectExpression,
    config_path: &Path,
    root: &Path,
) -> Option<RouteOptions> {
    let src_dir_prop = config_parser::find_property(start_options, "srcDirectory");
    let raw_src_dir =
        src_dir_prop.and_then(|prop| config_parser::expression_to_string(&prop.value));
    if src_dir_prop.is_some() && raw_src_dir.is_none() {
        return None;
    }

    let router_options = config_parser::property_object(start_options, START_ROUTER_OPTION_KEY);
    let server_entry = extract_nested_entry(start_options, "server");
    let client_entry = extract_nested_entry(start_options, "client");
    let router_entry = router_options
        .and_then(|opts| extract_option_string(opts, "entry"))
        .filter(|s| !s.is_empty());
    let start_entry = extract_nested_entry(start_options, "start");

    let has_relevant_option = raw_src_dir.is_some()
        || router_options.is_some()
        || server_entry.is_some()
        || client_entry.is_some()
        || start_entry.is_some();
    if !has_relevant_option {
        return None;
    }

    let config_dir = config_path.parent().unwrap_or(root);
    let (src_dir_abs, src_dir_rel) =
        resolve_path_within_root(raw_src_dir.as_deref().unwrap_or("src"), config_dir, root)?;

    let default_route_dir = join_relative(&src_dir_rel, "routes");
    let route_dir = router_options
        .and_then(|opts| extract_option_string(opts, "routesDirectory"))
        .as_deref()
        .and_then(|raw| resolve_path_within_root(raw, &src_dir_abs, root))
        .map_or(default_route_dir, |(_, rel)| rel);

    let disable_types = router_options
        .and_then(|opts| extract_option_bool(opts, "disableTypes"))
        .unwrap_or(false);
    let generated_route_tree = router_options
        .and_then(|opts| extract_option_string(opts, "generatedRouteTree"))
        .as_deref()
        .and_then(|raw| resolve_file_within_root(raw, &src_dir_abs, root))
        .map(|rel| globset::escape(&apply_disable_types_extension(rel, disable_types)));

    let default_generated_route_trees = vec![
        literal_dir_glob(&src_dir_rel, "routeTree.gen.ts"),
        literal_dir_glob(&src_dir_rel, "routeTree.gen.js"),
    ];

    let supporting_entry_patterns = build_start_supporting_entries(
        &src_dir_abs,
        &src_dir_rel,
        root,
        [
            ("server", server_entry.as_deref()),
            ("client", client_entry.as_deref()),
            ("router", router_entry.as_deref()),
            ("start", start_entry.as_deref()),
        ],
    );

    let (
        route_file_prefix,
        route_file_ignore_prefix,
        route_file_ignore_pattern,
        virtual_route_config,
    ) = if let Some(opts) = router_options {
        (
            extract_option_string(opts, "routeFilePrefix").unwrap_or_default(),
            extract_option_string(opts, "routeFileIgnorePrefix")
                .unwrap_or_else(|| DEFAULT_ROUTE_FILE_IGNORE_PREFIX.to_string()),
            extract_option_string(opts, "routeFileIgnorePattern"),
            resolve_bundler_virtual_route_config(
                program,
                opts,
                &route_dir,
                Some(&route_dir),
                config_path,
                root,
            ),
        )
    } else {
        (
            String::new(),
            DEFAULT_ROUTE_FILE_IGNORE_PREFIX.to_string(),
            None,
            VirtualRouteConfig::default(),
        )
    };

    Some(RouteOptions {
        route_dir,
        route_file_prefix,
        route_file_ignore_prefix,
        route_file_ignore_pattern,
        generated_route_tree,
        default_generated_route_trees,
        supporting_entry_patterns,
        virtual_route_config,
    })
}

fn extract_nested_entry(options: &ObjectExpression, section: &str) -> Option<String> {
    config_parser::property_object(options, section)
        .and_then(|obj| extract_option_string(obj, "entry"))
        .filter(|s| !s.is_empty())
}

fn extract_option_bool(options: &ObjectExpression, key: &str) -> Option<bool> {
    let prop = config_parser::find_property(options, key)?;
    match prop.value.get_inner_expression() {
        Expression::BooleanLiteral(boolean) => Some(boolean.value),
        _ => None,
    }
}

fn apply_disable_types_extension(path: String, disable_types: bool) -> String {
    if !disable_types {
        return path;
    }
    if let Some(stem) = path
        .strip_suffix(".tsx")
        .or_else(|| path.strip_suffix(".ts"))
    {
        format!("{stem}.js")
    } else {
        path
    }
}

fn build_start_supporting_entries(
    src_dir_abs: &Path,
    src_dir_rel: &str,
    root: &Path,
    entries: [(&str, Option<&str>); 4],
) -> Vec<String> {
    let mut patterns = Vec::with_capacity(entries.len());
    for (default_name, custom_entry) in entries {
        if let Some(raw_entry) = custom_entry {
            if let Some(rel) = resolve_start_entry_within_root(raw_entry, src_dir_abs, root) {
                patterns.push(start_entry_pattern(&rel));
            }
        } else {
            patterns.push(literal_dir_glob(
                src_dir_rel,
                &format!("{default_name}.{START_ENTRY_EXTENSIONS}"),
            ));
        }
    }
    patterns
}

fn start_entry_pattern(rel: &str) -> String {
    let escaped = globset::escape(rel);
    if START_KNOWN_EXTENSIONS.iter().any(|ext| rel.ends_with(ext)) {
        escaped
    } else {
        format!("{escaped}.{START_ENTRY_EXTENSIONS}")
    }
}

/// Resolve a TanStack Start `*.entry` value relative to `src_dir_abs` inside `root`.
///
/// Mirrors `@tanstack/start-plugin-core`'s `resolveModule`, which prepends `./`
/// before calling `exsolve`, so a leading `/` resolves under `srcDirectory`
/// instead of the filesystem root.
fn resolve_start_entry_within_root(raw: &str, src_dir_abs: &Path, root: &Path) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains("://") || trimmed.contains('\0') {
        return None;
    }

    let normalized_raw = trimmed.replace('\\', "/");
    if has_windows_drive_prefix(&normalized_raw) {
        return None;
    }

    let relative_spec = if normalized_raw.starts_with("./") {
        normalized_raw
    } else {
        format!("./{normalized_raw}")
    };
    let candidate = config_parser::lexical_normalize(&src_dir_abs.join(&relative_spec));
    let normalized_root = config_parser::lexical_normalize(root);
    let relative = candidate.strip_prefix(&normalized_root).ok()?;
    let rel_str = config_parser::path_to_config_string(relative);
    (!rel_str.is_empty()).then_some(rel_str)
}

fn join_relative(dir: &str, child: &str) -> String {
    let dir = dir.trim_end_matches('/');
    if dir.is_empty() {
        child.to_string()
    } else {
        format!("{dir}/{child}")
    }
}

fn resolve_path_within_root(raw: &str, base: &Path, root: &Path) -> Option<(PathBuf, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains("://") || trimmed.contains('\0') {
        return None;
    }

    let normalized_raw = trimmed.replace('\\', "/");
    let raw_path = Path::new(&normalized_raw);
    let candidate = if raw_path.is_absolute()
        || normalized_raw.starts_with('/')
        || has_windows_drive_prefix(&normalized_raw)
    {
        config_parser::lexical_normalize(raw_path)
    } else {
        config_parser::lexical_normalize(&base.join(raw_path))
    };

    let normalized_root = config_parser::lexical_normalize(root);
    let relative = candidate.strip_prefix(&normalized_root).ok()?;
    let rel_str = config_parser::path_to_config_string(relative);
    Some((candidate, rel_str))
}

fn resolve_file_within_root(raw: &str, base: &Path, root: &Path) -> Option<String> {
    let (_, rel) = resolve_path_within_root(raw, base, root)?;
    (!rel.is_empty()).then_some(rel)
}

fn has_windows_drive_prefix(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn resolve_bundler_virtual_route_config(
    program: &Program,
    options: &ObjectExpression,
    route_dir: &str,
    virtual_file_base_dir: Option<&str>,
    config_path: &Path,
    root: &Path,
) -> VirtualRouteConfig {
    let mut config = VirtualRouteConfig::default();
    let Some(prop) = config_parser::find_property(options, "virtualRouteConfig") else {
        return config;
    };

    if let Some(config_file) = config_parser::expression_to_string(&prop.value)
        .as_deref()
        .and_then(|raw| {
            if virtual_file_base_dir.is_some() {
                let config_dir = config_path.parent().unwrap_or(root);
                resolve_file_within_root(raw, config_dir, root)
            } else {
                config_parser::normalize_config_path(raw, config_path, root)
            }
        })
    {
        add_virtual_route_config_file(&mut config, root, &config_file, virtual_file_base_dir);
        return config;
    }

    let refs = if let Expression::Identifier(identifier) = &prop.value {
        find_variable_init_expression(program, identifier.name.as_str())
            .map_or_default(|expr| collect_virtual_route_expression_refs(program, expr))
    } else {
        collect_virtual_route_expression_refs(program, &prop.value)
    };
    add_virtual_route_refs(&mut config, refs, route_dir);
    config
}

fn add_virtual_route_config_file(
    config: &mut VirtualRouteConfig,
    root: &Path,
    config_file: &str,
    route_base_dir: Option<&str>,
) {
    push_unique(&mut config.config_files, config_file.to_string());

    let file_path = root.join(config_file);
    let Some(source) = crate::discover::project_read::read_project_file(root, &file_path) else {
        return;
    };
    let config_parent;
    let base_dir = if let Some(dir) = route_base_dir {
        dir
    } else {
        config_parent = Path::new(config_file)
            .parent()
            .map_or_else(String::new, |parent| {
                parent.to_string_lossy().replace('\\', "/")
            });
        &config_parent
    };
    let refs = ParsedConfigAst::with(&source, &file_path, collect_virtual_route_call_refs);
    add_virtual_route_refs(config, refs, base_dir);
}

fn add_virtual_route_refs(config: &mut VirtualRouteConfig, refs: VirtualRouteRefs, base_dir: &str) {
    for file in refs.route_files {
        if let Some(path) = normalize_project_relative(base_dir, &file) {
            push_unique(&mut config.route_files, path);
        }
    }
    for dir in refs.physical_dirs {
        if let Some(path) = normalize_project_relative(base_dir, &dir) {
            push_unique(&mut config.physical_dirs, path);
        }
    }
}

fn apply_virtual_route_config(
    result: &mut PluginResult,
    config: VirtualRouteConfig,
    route_file_prefix: &str,
    route_file_ignore_prefix: &str,
    route_file_ignore_pattern: Option<&str>,
) {
    for config_file in config.config_files {
        result.push_entry_pattern(globset::escape(&config_file));
    }
    for route_file in config.route_files {
        let escaped = globset::escape(&route_file);
        result.push_entry_pattern(escaped.clone());
        result
            .used_exports
            .push(virtual_route_used_export_rule(&route_file, escaped));
    }
    for dir in config.physical_dirs {
        result.entry_patterns.push(route_dir_rule(
            &dir,
            route_file_prefix,
            route_file_ignore_prefix,
            route_file_ignore_pattern,
            RouteFileKind::Standard,
        ));
        result.entry_patterns.push(route_dir_rule(
            &dir,
            route_file_prefix,
            route_file_ignore_prefix,
            route_file_ignore_pattern,
            RouteFileKind::Lazy,
        ));
        result.used_exports.push(route_dir_used_export_rule(
            &dir,
            route_file_prefix,
            route_file_ignore_prefix,
            route_file_ignore_pattern,
        ));
        result.used_exports.push(lazy_route_rule(
            &dir,
            route_file_prefix,
            route_file_ignore_prefix,
            route_file_ignore_pattern,
        ));
    }
}

fn virtual_route_used_export_rule(raw_path: &str, escaped_pattern: String) -> UsedExportRule {
    let exports = if raw_path.contains(".lazy.") {
        LAZY_ROUTE_EXPORTS
    } else {
        ROUTE_EXPORTS
    };
    UsedExportRule::new(escaped_pattern, exports.iter().copied())
}

fn collect_inline_virtual_route_files(source: &str) -> Vec<String> {
    let Ok(json) = serde_json::from_str::<serde_json::Value>(source) else {
        return Vec::new();
    };
    let Some(virtual_config) = json.get("virtualRouteConfig") else {
        return Vec::new();
    };

    let mut files = Vec::new();
    collect_json_file_properties(virtual_config, &mut files);
    files
}

fn collect_json_file_properties(value: &serde_json::Value, files: &mut Vec<String>) {
    match value {
        serde_json::Value::Object(object) => {
            if let Some(serde_json::Value::String(file)) = object.get("file") {
                push_unique(files, file.clone());
            }
            for child in object.values() {
                collect_json_file_properties(child, files);
            }
        }
        serde_json::Value::Array(array) => {
            for child in array {
                collect_json_file_properties(child, files);
            }
        }
        _ => {}
    }
}

#[derive(Debug, Default)]
struct VirtualRouteRefs {
    route_files: Vec<String>,
    physical_dirs: Vec<String>,
}

fn collect_virtual_route_call_refs(ast: &ParsedConfigAst<'_, '_>) -> VirtualRouteRefs {
    let mut collector = VirtualRouteCallCollector::default();
    if let Some(program) = ast.literal() {
        collector.visit_program(program);
    }
    collector.refs
}

fn collect_virtual_route_expression_refs(program: &Program, expr: &Expression) -> VirtualRouteRefs {
    let mut collector = VirtualRouteCallCollector::from_imports(program);
    collector.visit_expression(expr);
    collector.refs
}

fn collect_router_plugin_route_options(
    program: &Program,
    config_path: &Path,
    root: &Path,
) -> Vec<RouteOptions> {
    let mut collector = RouterPluginCallCollector {
        route_options: Vec::new(),
        local_names: Vec::new(),
        namespaces: Vec::new(),
        program,
        config_path,
        root,
    };
    collector.visit_program(program);
    collector.route_options
}

fn extract_option_string(options: &ObjectExpression, key: &str) -> Option<String> {
    config_parser::find_property(options, key)
        .and_then(|prop| config_parser::expression_to_string(&prop.value))
}

fn find_variable_init_expression<'a>(
    program: &'a Program<'a>,
    name: &str,
) -> Option<&'a Expression<'a>> {
    for stmt in &program.body {
        let Statement::VariableDeclaration(decl) = stmt else {
            continue;
        };
        for declarator in &decl.declarations {
            if let BindingPattern::BindingIdentifier(identifier) = &declarator.id
                && identifier.name == name
                && let Some(init) = &declarator.init
            {
                return Some(init);
            }
        }
    }
    None
}

/// Which TanStack bundler plugin produced a route-options call.
///
/// `Router` calls (`tanstackRouter` / `TanStackRouterVite`) accept flat route
/// options. `Start` calls (`tanstackStart`) nest the same options under a
/// `router` key.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PluginKind {
    Router,
    Start,
}

fn router_plugin_call_name(kind: PluginKind, name: &str) -> bool {
    match kind {
        PluginKind::Router => ROUTER_PLUGIN_CALL_NAMES.contains(&name),
        PluginKind::Start => name == START_PLUGIN_CALL_NAME,
    }
}

struct RouterPluginCallCollector<'a> {
    route_options: Vec<RouteOptions>,
    /// Local bindings of a plugin factory, paired with which plugin they are.
    local_names: Vec<(String, PluginKind)>,
    /// Namespace import bindings, paired with which plugin they re-export.
    namespaces: Vec<(String, PluginKind)>,
    program: &'a Program<'a>,
    config_path: &'a Path,
    root: &'a Path,
}

impl<'a> Visit<'a> for RouterPluginCallCollector<'a> {
    fn visit_import_declaration(&mut self, decl: &ImportDeclaration<'a>) {
        let Some(kind) = import_plugin_kind(&decl.source.value.text()) else {
            return;
        };

        if let Some(specifiers) = &decl.specifiers {
            for specifier in specifiers {
                match specifier {
                    oxc_ast::ast::ImportDeclarationSpecifier::ImportSpecifier(specifier)
                        if router_plugin_call_name(kind, specifier.imported.name().as_str()) =>
                    {
                        push_unique_kind(
                            &mut self.local_names,
                            specifier.local.name.to_string(),
                            kind,
                        );
                    }
                    oxc_ast::ast::ImportDeclarationSpecifier::ImportNamespaceSpecifier(
                        specifier,
                    ) => {
                        push_unique_kind(
                            &mut self.namespaces,
                            specifier.local.name.to_string(),
                            kind,
                        );
                    }
                    _ => {}
                }
            }
        }
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if let Some(kind) = self.router_plugin_call_kind(call)
            && let Some(options) = call_options_object(call)
        {
            let resolved = match kind {
                PluginKind::Router => Some(resolve_bundler_route_options(
                    self.program,
                    options,
                    self.config_path,
                    self.root,
                )),
                PluginKind::Start => {
                    resolve_start_route_options(self.program, options, self.config_path, self.root)
                }
            };
            if let Some(route_options) = resolved {
                self.route_options.push(route_options);
            }
        }

        walk::walk_call_expression(self, call);
    }

    fn visit_variable_declaration(&mut self, decl: &VariableDeclaration<'a>) {
        for declarator in &decl.declarations {
            let Some(init) = &declarator.init else {
                continue;
            };
            let Some(source) = require_source(init) else {
                continue;
            };
            let Some(kind) = import_plugin_kind(&source) else {
                continue;
            };

            match &declarator.id {
                BindingPattern::BindingIdentifier(identifier) => {
                    push_unique_kind(&mut self.namespaces, identifier.name.to_string(), kind);
                }
                BindingPattern::ObjectPattern(object) => {
                    for prop in &object.properties {
                        if prop
                            .key
                            .static_name()
                            .is_some_and(|name| router_plugin_call_name(kind, &name.text()))
                            && let BindingPattern::BindingIdentifier(identifier) = &prop.value
                        {
                            push_unique_kind(
                                &mut self.local_names,
                                identifier.name.to_string(),
                                kind,
                            );
                        }
                    }
                }
                _ => {}
            }
        }

        walk::walk_variable_declaration(self, decl);
    }
}

impl RouterPluginCallCollector<'_> {
    fn router_plugin_call_kind(&self, call: &CallExpression<'_>) -> Option<PluginKind> {
        match &call.callee {
            Expression::Identifier(identifier) => self
                .local_names
                .iter()
                .find_map(|(name, kind)| (name == identifier.name.as_str()).then_some(*kind)),
            Expression::StaticMemberExpression(member) => {
                let Expression::Identifier(object) = &member.object else {
                    return None;
                };
                self.namespaces.iter().find_map(|(name, kind)| {
                    (name == object.name.as_str()
                        && router_plugin_call_name(*kind, member.property.name.as_str()))
                    .then_some(*kind)
                })
            }
            _ => None,
        }
    }
}

/// Extract the top-level options object argument of a plugin call.
///
/// Stable same-file `const` bindings are already expanded by `ParsedConfigAst::read`.
fn call_options_object<'a>(call: &'a CallExpression<'a>) -> Option<&'a ObjectExpression<'a>> {
    call.arguments
        .first()
        .and_then(Argument::as_expression)
        .and_then(config_parser::object_expression)
}

fn import_plugin_kind(source: &str) -> Option<PluginKind> {
    if ROUTER_PLUGIN_IMPORTS.contains(&source) {
        Some(PluginKind::Router)
    } else if START_PLUGIN_IMPORTS.contains(&source) {
        Some(PluginKind::Start)
    } else {
        None
    }
}

/// Deduplicate by binding name only, keeping the first kind seen.
///
/// A local binding name resolves to a single value per module, so the same name
/// cannot legitimately denote both a Router and a Start factory in one file. In
/// the pathological case where a name is imported from both a Router and a Start
/// package, first-wins silently drops the later kind; this mirrors the original
/// `push_unique` design and is acceptable because such a collision cannot occur
/// in valid JavaScript scope.
fn push_unique_kind(values: &mut Vec<(String, PluginKind)>, name: String, kind: PluginKind) {
    if !values.iter().any(|(existing, _)| existing == &name) {
        values.push((name, kind));
    }
}

#[derive(Default)]
struct VirtualRouteCallCollector {
    refs: VirtualRouteRefs,
    helper_bindings: Vec<(String, String)>,
    namespaces: Vec<String>,
}

impl VirtualRouteCallCollector {
    fn from_imports(program: &Program) -> Self {
        let mut collector = Self::default();
        for stmt in &program.body {
            if let Statement::ImportDeclaration(decl) = stmt {
                collector.visit_import_declaration(decl);
            }
        }
        collector
    }
}

impl<'a> Visit<'a> for VirtualRouteCallCollector {
    fn visit_import_declaration(&mut self, decl: &ImportDeclaration<'a>) {
        if decl.source.value != "@tanstack/virtual-file-routes" {
            return;
        }

        if let Some(specifiers) = &decl.specifiers {
            for specifier in specifiers {
                match specifier {
                    oxc_ast::ast::ImportDeclarationSpecifier::ImportSpecifier(specifier) => {
                        let helper = specifier.imported.name().to_string();
                        if is_virtual_route_helper(&helper) {
                            push_unique_pair(
                                &mut self.helper_bindings,
                                specifier.local.name.to_string(),
                                helper,
                            );
                        }
                    }
                    oxc_ast::ast::ImportDeclarationSpecifier::ImportNamespaceSpecifier(
                        specifier,
                    ) => {
                        push_unique(&mut self.namespaces, specifier.local.name.to_string());
                    }
                    oxc_ast::ast::ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => {}
                }
            }
        }
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if let Some(callee) = self.virtual_route_helper(call) {
            match callee {
                "rootRoute" | "index" => {
                    if let Some(file) = string_arg(call, 0) {
                        push_unique(&mut self.refs.route_files, file);
                    }
                }
                "route" => {
                    if let Some(file) = string_arg(call, 1) {
                        push_unique(&mut self.refs.route_files, file);
                    }
                }
                "layout" => {
                    if let Some(file) = string_arg(call, 1).or_else(|| string_arg(call, 0)) {
                        push_unique(&mut self.refs.route_files, file);
                    }
                }
                "physical" => {
                    if let Some(dir) = string_arg(call, 1).or_else(|| string_arg(call, 0)) {
                        push_unique(&mut self.refs.physical_dirs, dir);
                    }
                }
                _ => {}
            }
        }

        walk::walk_call_expression(self, call);
    }

    fn visit_variable_declaration(&mut self, decl: &VariableDeclaration<'a>) {
        for declarator in &decl.declarations {
            let Some(init) = &declarator.init else {
                continue;
            };
            let Some(source) = require_source(init) else {
                continue;
            };
            if source != "@tanstack/virtual-file-routes" {
                continue;
            }

            match &declarator.id {
                BindingPattern::BindingIdentifier(identifier) => {
                    push_unique(&mut self.namespaces, identifier.name.to_string());
                }
                BindingPattern::ObjectPattern(object) => {
                    for prop in &object.properties {
                        let Some(helper) = prop.key.static_name() else {
                            continue;
                        };
                        if is_virtual_route_helper(&helper.text())
                            && let BindingPattern::BindingIdentifier(identifier) = &prop.value
                        {
                            push_unique_pair(
                                &mut self.helper_bindings,
                                identifier.name.to_string(),
                                helper.text().into_owned(),
                            );
                        }
                    }
                }
                _ => {}
            }
        }

        walk::walk_variable_declaration(self, decl);
    }
}

impl VirtualRouteCallCollector {
    fn virtual_route_helper<'a>(&'a self, call: &'a CallExpression<'a>) -> Option<&'a str> {
        match &call.callee {
            Expression::Identifier(identifier) => {
                self.helper_bindings.iter().find_map(|(local, helper)| {
                    (local == identifier.name.as_str()).then_some(helper.as_str())
                })
            }
            Expression::StaticMemberExpression(member) if matches!(&member.object, Expression::Identifier(object) if self.namespaces.iter().any(|name| name == object.name.as_str())) =>
            {
                let helper = member.property.name.as_str();
                is_virtual_route_helper(helper).then_some(helper)
            }
            _ => None,
        }
    }
}

fn is_virtual_route_helper(name: &str) -> bool {
    matches!(
        name,
        "rootRoute" | "index" | "route" | "layout" | "physical"
    )
}

fn push_unique_pair(values: &mut Vec<(String, String)>, local: String, helper: String) {
    if !values.iter().any(|(existing, _)| existing == &local) {
        values.push((local, helper));
    }
}

fn string_arg(call: &CallExpression<'_>, index: usize) -> Option<String> {
    call.arguments
        .get(index)
        .and_then(|argument| match argument {
            Argument::StringLiteral(value) => Some(value.value.text().into_owned()),
            Argument::TemplateLiteral(value) if value.expressions.is_empty() => value
                .quasis
                .first()
                .map(|quasi| quasi.value.raw.to_string()),
            _ => None,
        })
}

fn require_source(expr: &Expression<'_>) -> Option<String> {
    let Expression::CallExpression(call) = expr else {
        return None;
    };
    if !matches!(&call.callee, Expression::Identifier(identifier) if identifier.name == "require") {
        return None;
    }
    string_arg(call, 0)
}

fn normalize_project_relative(base_dir: &str, raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty()
        || raw.starts_with('/')
        || raw.contains("://")
        || raw.contains('\0')
        || has_windows_drive_prefix(raw)
    {
        return None;
    }

    let normalized_raw = raw.replace('\\', "/");
    let raw_path = Path::new(&normalized_raw);
    if raw_path.is_absolute() {
        return None;
    }

    let joined = if base_dir.is_empty() {
        raw_path.to_path_buf()
    } else {
        Path::new(base_dir).join(raw_path)
    };

    let mut segments = Vec::new();
    for component in joined.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                segments.pop()?;
            }
            std::path::Component::Normal(segment) => segments.push(segment),
            _ => return None,
        }
    }

    if segments.is_empty() {
        return None;
    }
    let normalized = segments.into_iter().collect::<PathBuf>();
    Some(config_parser::path_to_config_string(&normalized))
}

fn push_unique(values: &mut Vec<String>, value: String) {
    if !values.contains(&value) {
        values.push(value);
    }
}

fn add_route_dir_patterns(
    result: &mut PluginResult,
    route_dir: &str,
    route_file_prefix: &str,
    route_file_ignore_prefix: &str,
    route_file_ignore_pattern: Option<&str>,
) {
    result.entry_patterns.push(route_dir_rule(
        route_dir,
        route_file_prefix,
        route_file_ignore_prefix,
        route_file_ignore_pattern,
        RouteFileKind::Standard,
    ));
    result.entry_patterns.push(route_dir_rule(
        route_dir,
        route_file_prefix,
        route_file_ignore_prefix,
        route_file_ignore_pattern,
        RouteFileKind::Lazy,
    ));
    result.used_exports.push(route_dir_used_export_rule(
        route_dir,
        route_file_prefix,
        route_file_ignore_prefix,
        route_file_ignore_pattern,
    ));
    result.used_exports.push(lazy_route_rule(
        route_dir,
        route_file_prefix,
        route_file_ignore_prefix,
        route_file_ignore_pattern,
    ));
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RouteFileKind {
    Standard,
    Lazy,
}

#[derive(Default)]
struct RouteDirExclusions {
    globs: Vec<String>,
    segment_regexes: Vec<String>,
}

fn route_dir_rule(
    route_dir: &str,
    route_file_prefix: &str,
    route_file_ignore_prefix: &str,
    route_file_ignore_pattern: Option<&str>,
    file_kind: RouteFileKind,
) -> PathRule {
    let mut exclusions = route_dir_exclusions(
        route_dir,
        route_file_ignore_prefix,
        route_file_ignore_pattern,
    );
    if file_kind == RouteFileKind::Standard {
        exclusions.globs.push(route_file_pattern(
            route_dir,
            route_file_prefix,
            RouteFileKind::Lazy,
        ));
    }

    PathRule::new(route_file_pattern(route_dir, route_file_prefix, file_kind))
        .with_excluded_globs(exclusions.globs)
        .with_excluded_segment_regexes(exclusions.segment_regexes)
}

fn route_dir_used_export_rule(
    route_dir: &str,
    route_file_prefix: &str,
    route_file_ignore_prefix: &str,
    route_file_ignore_pattern: Option<&str>,
) -> UsedExportRule {
    used_export_rule_from_path_rule(
        route_dir_rule(
            route_dir,
            route_file_prefix,
            route_file_ignore_prefix,
            route_file_ignore_pattern,
            RouteFileKind::Standard,
        ),
        ROUTE_EXPORTS,
    )
}

fn lazy_route_rule(
    route_dir: &str,
    route_file_prefix: &str,
    route_file_ignore_prefix: &str,
    route_file_ignore_pattern: Option<&str>,
) -> UsedExportRule {
    used_export_rule_from_path_rule(
        route_dir_rule(
            route_dir,
            route_file_prefix,
            route_file_ignore_prefix,
            route_file_ignore_pattern,
            RouteFileKind::Lazy,
        ),
        LAZY_ROUTE_EXPORTS,
    )
}

fn route_dir_exclusions(
    route_dir: &str,
    route_file_ignore_prefix: &str,
    route_file_ignore_pattern: Option<&str>,
) -> RouteDirExclusions {
    let mut exclusions = RouteDirExclusions::default();

    if !route_file_ignore_prefix.is_empty() {
        let escaped_ignore = globset::escape(route_file_ignore_prefix);
        exclusions.globs.push(literal_dir_glob(
            route_dir,
            &format!("**/{escaped_ignore}*"),
        ));
        exclusions.globs.push(literal_dir_glob(
            route_dir,
            &format!("**/{escaped_ignore}*/**/*"),
        ));
    }

    if let Some(pattern) = route_file_ignore_pattern {
        exclusions.segment_regexes.push(pattern.to_string());
    }

    exclusions
}

fn route_file_pattern(
    route_dir: &str,
    route_file_prefix: &str,
    file_kind: RouteFileKind,
) -> String {
    let escaped_prefix = globset::escape(route_file_prefix);
    match file_kind {
        RouteFileKind::Standard => literal_dir_glob(
            route_dir,
            &format!("**/{escaped_prefix}*.{ROUTE_FILE_EXTENSIONS}"),
        ),
        RouteFileKind::Lazy => literal_dir_glob(
            route_dir,
            &format!("**/{escaped_prefix}*.lazy.{ROUTE_FILE_EXTENSIONS}"),
        ),
    }
}

fn used_export_rule_from_path_rule(
    rule: PathRule,
    exports: &'static [&'static str],
) -> UsedExportRule {
    UsedExportRule::new(rule.pattern, exports.iter().copied())
        .with_excluded_globs(rule.exclude_globs)
        .with_excluded_regexes(rule.exclude_regexes)
        .with_excluded_segment_regexes(rule.exclude_segment_regexes)
}

#[cfg(test)]
#[path = "tanstack_router_config_file_tests.rs"]
mod config_file_tests;

#[cfg(test)]
#[path = "tanstack_router_tests.rs"]
mod tests;
