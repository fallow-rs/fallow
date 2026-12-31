//! Astro framework plugin.
//!
//! Detects Astro projects and marks pages, layouts, content, and middleware
//! as entry points. Parses astro.config to extract referenced dependencies,
//! the Vite aliases, and the Starlight options that name a module:
//! `components`, `customCss` and `routeMiddleware`. Reads the `layout` of
//! Markdown pages, the request handler and the packages of `fonts`. `srcDir`
//! moves each source location. Credits `ec.config.mjs` for the packages that
//! load it.

use std::path::Path;

use oxc_ast::ast::{
    Argument, CallExpression, Expression, ImportDeclarationSpecifier, ObjectExpression,
    ObjectPropertyKind, Program, Statement,
};

use fallow_extract::astro::{ENDPOINT_EXPORTS, PAGE_EXPORTS};

use super::source_locations::{SourceLocations, is_active_config};
use super::{Plugin, PluginResult, UsedExportRule, config_parser};
use crate::discover::project_read;

#[path = "astro_fonts.rs"]
mod fonts;
#[path = "astro_frontmatter_layout.rs"]
mod frontmatter_layout;
#[path = "astro_request_handler.rs"]
mod request_handler;

const ENABLERS: &[&str] = &["astro"];

const ENTRY_PATTERNS: &[&str] = &[
    "src/pages/**/*.{astro,ts,tsx,js,jsx,mts,mjs,cts,cjs,md,mdx,markdown,mdown,mkdn,mkd,mdwn}",
    "src/layouts/**/*.astro",
    "src/content/**/*.{ts,js,mts,mjs,cts,cjs,md,mdx,markdown,mdown,mkdn,mkd,mdwn}",
    "src/middleware.{js,ts,mjs,mts,cjs,cts}",
    "src/middleware/index.{js,ts,mjs,mts,cjs,cts}",
    "src/actions/index.{js,ts,mjs,mts,cjs,cts}",
    "src/content.config.{js,ts,mjs,mts,cjs,cts}",
    "src/live.config.{js,ts,mjs,mts,cjs,cts}",
];

/// Pages that Astro loads by default without an integration calling
/// `addPageExtension` (no `.tsx` or `.jsx`).
const NARROW_PAGES_GLOB: &str =
    "pages/**/*.{astro,ts,js,mts,mjs,cts,cjs,md,mdx,markdown,mdown,mkdn,mkd,mdwn}";

const SRC_DIR: &str = "src";

/// The config names that Astro searches, in order.
const CONFIG_FILES: &[&str] = &[
    "astro.config.mjs",
    "astro.config.js",
    "astro.config.ts",
    "astro.config.mts",
    "astro.config.cjs",
    "astro.config.cts",
];

const CONFIG_PATTERNS: &[&str] = &["astro.config.{ts,js,mjs}", "astro.config.{cjs,mts,cts}"];

const ALWAYS_USED: &[&str] = &["astro.config.{ts,js,mjs}", "astro.config.{cjs,mts,cts}"];

const TOOLING_DEPENDENCIES: &[&str] = &["astro", "@astrojs/check", "@astrojs/ts-plugin"];

/// The default image service of `astro:assets`. Astro loads it by name, so
/// no import in the project names it.
const DEFAULT_IMAGE_SERVICE_PACKAGE: &str = "sharp";

/// The `astro/config` helper that replaces the default image service with one
/// that needs no package.
const PASSTHROUGH_IMAGE_SERVICE: &str = "passthroughImageService";

/// The packages that load the optional Expressive Code config.
const EXPRESSIVE_CODE_LOADERS: &[&str] = &["astro-expressive-code", "@astrojs/starlight"];

/// Expressive Code looks for only this name in the Astro project root.
const EXPRESSIVE_CODE_CONFIG: &str = "ec.config.mjs";

/// Virtual module prefixes provided by Astro at build time.
/// `astro:` provides built-in modules (content, transitions, env, actions, assets,
/// i18n, middleware, container, schema).
const VIRTUAL_MODULE_PREFIXES: &[&str] = &["astro:"];

const COMPONENT_PAGE_EXPORTS: &[&str] = &["default", "getStaticPaths", "prerender", "partial"];
const MIDDLEWARE_EXPORTS: &[&str] = &["onRequest"];
const CONTENT_EXPORTS: &[&str] = &["collections"];
const ACTION_EXPORTS: &[&str] = &["server"];
/// Astro reads the exported `Props` type of a component to type
/// `Astro.props`, so no other file needs to import it.
const COMPONENT_EXPORTS: &[&str] = &["Props"];

pub struct AstroPlugin;

impl Plugin for AstroPlugin {
    fn name(&self) -> &'static str {
        "astro"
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

    fn used_exports(&self) -> Vec<(&'static str, &'static [&'static str])> {
        vec![
            ("src/pages/**/*.{astro,md,mdx}", PAGE_EXPORTS),
            ("src/pages/**/*.{tsx,jsx}", COMPONENT_PAGE_EXPORTS),
            ("src/pages/**/*.{ts,js,mts,mjs,cts,cjs}", ENDPOINT_EXPORTS),
            ("src/middleware.{js,ts,mjs,mts,cjs,cts}", MIDDLEWARE_EXPORTS),
            (
                "src/middleware/index.{js,ts,mjs,mts,cjs,cts}",
                MIDDLEWARE_EXPORTS,
            ),
            (
                "src/content/config.{js,ts,mjs,mts,cjs,cts}",
                CONTENT_EXPORTS,
            ),
            (
                "src/content.config.{js,ts,mjs,mts,cjs,cts}",
                CONTENT_EXPORTS,
            ),
            ("src/live.config.{js,ts,mjs,mts,cjs,cts}", CONTENT_EXPORTS),
            ("src/actions/index.{js,ts,mjs,mts,cjs,cts}", ACTION_EXPORTS),
            ("**/*.astro", COMPONENT_EXPORTS),
        ]
    }

    fn resolve_package_json(&self, pkg: &fallow_config::PackageJson, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        result.set_production_output_bundling(super::production_output::astro_package_bundling(
            pkg, root,
        ));
        credit_expressive_code_config(&mut result, pkg);
        // Astro needs no config file, so the config hook does not always run.
        let has_config = CONFIG_FILES
            .iter()
            .any(|name| project_read::is_probed_file(&root.join(name)));
        if !has_config {
            frontmatter_layout::credit_page_layouts(&mut result, SRC_DIR, root);
            request_handler::credit_default(&mut result, root);
            if !package_scripts_pass_astro_config(pkg) {
                apply_narrow_entries(&mut result, &[SRC_DIR.to_string()], root);
            }
        }
        result
    }

    fn resolve_config(
        &self,
        ast: &config_parser::ParsedConfigAst<'_, '_>,
        root: &Path,
    ) -> PluginResult {
        let config_path = ast.path;
        let source = ast.source;
        let mut result = PluginResult::default();
        crate::plugins::add_import_referenced_dependencies(&mut result, ast);
        super::unocss::credit_icon_collection(&mut result, ast);
        if !source.contains(PASSTHROUGH_IMAGE_SERVICE) {
            result
                .referenced_dependencies
                .push(DEFAULT_IMAGE_SERVICE_PACKAGE.to_string());
        }
        fonts::credit(&mut result, ast);
        credit_starlight_options(&mut result, ast, root);
        self.apply_source_locations(&mut result, ast, root);
        credit_image_endpoint(&mut result, ast, root);
        super::vite::add_public_dir(&mut result, ast, root);
        super::vite::add_resolve_aliases(&mut result, ast, &["vite", "resolve", "alias"], root);
        super::style_load_paths::add_style_load_paths(&mut result, ast, root, &["vite"]);
        result.set_config_production_output_bundling(
            config_path,
            root,
            super::production_output::astro_config_bundling(ast),
        );
        result
    }
}

impl AstroPlugin {
    /// Move the static patterns to the directory that `srcDir` names. Then
    /// credit the files that Astro finds in that directory by content.
    fn apply_source_locations(
        &self,
        result: &mut PluginResult,
        ast: &config_parser::ParsedConfigAst<'_, '_>,
        root: &Path,
    ) {
        if !is_active_config(ast.path, CONFIG_FILES) {
            return;
        }
        let mut locations = SourceLocations::new(ast.path, root);
        locations.add(SRC_DIR, &ast.option_paths(&["srcDir"]));
        locations.apply(self, result);
        let src_dirs: Vec<String> = locations.paths(SRC_DIR).to_vec();
        for src in &src_dirs {
            frontmatter_layout::credit_page_layouts(result, src, root);
            request_handler::credit(result, ast, src, root);
        }
        if proves_default_convention(ast, root) {
            apply_narrow_entries(result, &src_dirs, root);
        }
    }
}

/// True when any `package.json` script runs `astro` with `--config` or `-c`.
fn package_scripts_pass_astro_config(pkg: &fallow_config::PackageJson) -> bool {
    let Some(scripts) = pkg.scripts.as_ref() else {
        return false;
    };
    scripts.values().any(|cmd| {
        let mut saw_astro = false;
        for token in cmd.split_whitespace() {
            if token == "astro" || token.ends_with("/astro") {
                saw_astro = true;
            } else if saw_astro
                && (token == "--config"
                    || token == "-c"
                    || token.starts_with("--config=")
                    || token.starts_with("-c="))
            {
                return true;
            }
        }
        false
    })
}

fn credit_expressive_code_config(result: &mut PluginResult, pkg: &fallow_config::PackageJson) {
    if EXPRESSIVE_CODE_LOADERS
        .iter()
        .any(|loader| pkg.has_dependency(loader))
    {
        result
            .always_used_files
            .push(EXPRESSIVE_CODE_CONFIG.to_string());
        result
            .entry_export_credits
            .push(UsedExportRule::new(EXPRESSIVE_CODE_CONFIG, ["default"]));
    }
}

/// Credit a custom `image.endpoint.entrypoint` configured in `astro.config.*`.
fn credit_image_endpoint(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
) {
    let Some(value) = ast.string(&["image", "endpoint", "entrypoint"]) else {
        return;
    };
    let is_local = value.starts_with('.')
        || value.starts_with('/')
        || crate::discover::project_read::is_probed_file_if_cached(&root.join(&value))
        || Path::new(&value).extension().is_some_and(|ext| {
            matches!(
                ext.to_str(),
                Some("ts" | "js" | "mts" | "mjs" | "cts" | "cjs")
            )
        });
    if is_local {
        if let Some(path) = config_parser::normalize_config_path(&value, ast.path, root) {
            let pattern = if Path::new(&path).extension().is_some() {
                globset::escape(&path)
            } else {
                format!("{}.{{js,ts,mjs,mts,cjs,cts}}", globset::escape(&path))
            };
            result.push_entry_pattern(pattern.clone());
            result.push_used_export_rule(pattern, ENDPOINT_EXPORTS.iter().copied());
        }
    } else if config_parser::is_package_specifier(&value) {
        result
            .referenced_dependencies
            .push(crate::resolve::extract_package_name(&value));
    }
}

/// Names bound to `defineConfig` from `"astro/config"` (either named import or
/// namespace import `ns.defineConfig`).
struct AstroConfigImports {
    named: Vec<String>,
    namespaces: Vec<String>,
}

fn astro_define_config_imports(program: &Program<'_>) -> AstroConfigImports {
    let mut imports = AstroConfigImports {
        named: Vec::new(),
        namespaces: Vec::new(),
    };
    for stmt in &program.body {
        let Statement::ImportDeclaration(decl) = stmt else {
            continue;
        };
        if decl.source.value != "astro/config" {
            continue;
        }
        for specifier in decl.specifiers.iter().flatten() {
            match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(named)
                    if named.imported.name().as_ref() == "defineConfig" =>
                {
                    imports.named.push(named.local.name.to_string());
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(ns) => {
                    imports.namespaces.push(ns.local.name.to_string());
                }
                _ => {}
            }
        }
    }
    imports
}

fn strip_ts_wrappers<'a>(expr: &'a Expression<'a>) -> &'a Expression<'a> {
    match expr {
        Expression::ParenthesizedExpression(paren) => strip_ts_wrappers(&paren.expression),
        Expression::TSAsExpression(ts_as) => strip_ts_wrappers(&ts_as.expression),
        Expression::TSSatisfiesExpression(ts_sat) => strip_ts_wrappers(&ts_sat.expression),
        _ => expr,
    }
}

fn is_astro_define_config_call(call: &CallExpression<'_>, imports: &AstroConfigImports) -> bool {
    match strip_ts_wrappers(&call.callee) {
        Expression::Identifier(id) => imports.named.iter().any(|name| name == id.name.as_str()),
        Expression::StaticMemberExpression(member) => {
            member.property.name == "defineConfig"
                && matches!(
                    strip_ts_wrappers(&member.object),
                    Expression::Identifier(id)
                        if imports.namespaces.iter().any(|ns| ns == id.name.as_str())
                )
        }
        _ => false,
    }
}

fn direct_astro_config_object<'a>(program: &'a Program<'a>) -> Option<&'a ObjectExpression<'a>> {
    let expr_stmt_count = program
        .body
        .iter()
        .filter(|stmt| matches!(stmt, Statement::ExpressionStatement(_)))
        .count();
    let exports_via_default = program
        .body
        .iter()
        .any(|stmt| matches!(stmt, Statement::ExportDefaultDeclaration(_)));
    if (exports_via_default && expr_stmt_count > 0) || (!exports_via_default && expr_stmt_count > 1)
    {
        return None;
    }

    let exported = strip_ts_wrappers(config_parser::find_module_export_expression(program)?);
    match exported {
        Expression::ObjectExpression(obj) => Some(obj),
        Expression::CallExpression(call) => {
            let imports = astro_define_config_imports(program);
            if !is_astro_define_config_call(call, &imports) || call.arguments.len() != 1 {
                return None;
            }
            let arg = call.arguments.first()?.as_expression()?;
            match strip_ts_wrappers(arg) {
                Expression::ObjectExpression(obj) => Some(obj),
                _ => None,
            }
        }
        _ => None,
    }
}

fn is_null_or_undefined(expr: &Expression<'_>) -> bool {
    match strip_ts_wrappers(expr) {
        Expression::NullLiteral(_) => true,
        Expression::Identifier(id) => id.name == "undefined",
        _ => false,
    }
}

/// True only when the Astro config is a direct object literal or
/// `defineConfig({...})` imported from `astro/config`, has no spreads, computed
/// properties, post-init assignments, `adapter`, or non-empty `integrations`,
/// and `package.json` scripts do not pass `--config` / `-c`.
fn proves_default_convention(ast: &config_parser::ParsedConfigAst<'_, '_>, root: &Path) -> bool {
    if let Ok(pkg) = fallow_config::PackageJson::load(&root.join("package.json"))
        && package_scripts_pass_astro_config(&pkg)
    {
        return false;
    }
    let Some(program) = ast.literal() else {
        return false;
    };
    let Some(config) = direct_astro_config_object(program) else {
        return false;
    };
    if config.properties.iter().any(|prop| {
        matches!(prop, ObjectPropertyKind::SpreadProperty(_))
            || prop
                .key()
                .is_some_and(oxc_ast::ast::PropertyKey::is_computed)
    }) {
        return false;
    }
    if let Some(adapter) = config_parser::property_expr(config, "adapter")
        && !is_null_or_undefined(adapter)
    {
        return false;
    }
    let Some(integrations) = config_parser::property_expr(config, "integrations") else {
        return true;
    };
    let Some(array) = config_parser::array_expression(integrations) else {
        return false;
    };
    array.elements.is_empty()
}

/// Replace the wide `pages/**` and `layouts/**` entry patterns with the exact
/// non-`_` default-extension pages on disk, leaving layouts to be credited by
/// imports and Markdown frontmatter.
fn apply_narrow_entries(result: &mut PluginResult, src_dirs: &[String], root: &Path) {
    let any_dir_on_disk = src_dirs.iter().any(|src| {
        let base = root.join(src);
        crate::discover::project_read::is_probed_dir(&base.join("pages"))
            || crate::discover::project_read::is_probed_dir(&base.join("layouts"))
    });
    if !any_dir_on_disk {
        return;
    }

    result.replace_entry_patterns = true;
    result.entry_patterns.retain(|entry| {
        !src_dirs.iter().any(|src| {
            entry.pattern.starts_with(&format!("{src}/pages/"))
                || entry.pattern.starts_with(&format!("{src}/layouts/"))
        })
    });

    for src in src_dirs {
        for suffix in [
            "content/**/*.{ts,js,mts,mjs,cts,cjs,md,mdx,markdown,mdown,mkdn,mkd,mdwn}",
            "middleware.{js,ts,mjs,mts,cjs,cts}",
            "middleware/index.{js,ts,mjs,mts,cjs,cts}",
            "actions/index.{js,ts,mjs,mts,cjs,cts}",
            "content.config.{js,ts,mjs,mts,cjs,cts}",
            "live.config.{js,ts,mjs,mts,cjs,cts}",
        ] {
            let pattern = format!("{src}/{suffix}");
            if !result.entry_patterns.iter().any(|e| e.pattern == pattern) {
                result.push_entry_pattern(pattern);
            }
        }

        let src_path = root.join(src);
        let pages_dir = src_path.join("pages");
        if !crate::discover::project_read::is_probed_dir(&pages_dir) {
            continue;
        }
        for page in super::project_glob::expand(&src_path, NARROW_PAGES_GLOB, root).paths {
            if frontmatter_layout::has_ignored_page_segment(&pages_dir, &page) {
                continue;
            }
            if let Ok(rel) = page.strip_prefix(root) {
                let normalized = rel.to_string_lossy().replace('\\', "/");
                result.push_entry_pattern(globset::escape(&normalized));
            }
        }
    }
}

const STARLIGHT_PACKAGE: &str = "@astrojs/starlight";

/// The values of the Starlight options that name a module.
#[derive(Default)]
struct StarlightModules {
    /// `components` and `customCss`.
    files: Vec<String>,
    /// `routeMiddleware`. Starlight imports `onRequest` from each one.
    route_middleware: Vec<String>,
}

/// Credit the modules that Starlight imports for its options. A path is a used
/// file, and a bare specifier is a used dependency.
fn credit_starlight_options(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
) {
    let modules = starlight_modules(ast);
    for value in &modules.files {
        if let Some(path) = starlight_local_path(result, value, ast.path, root) {
            result.always_used_files.push(path);
        }
    }
    for value in &modules.route_middleware {
        if let Some(path) = starlight_local_path(result, value, ast.path, root) {
            credit_route_middleware(result, &path, root);
        }
    }
}

/// Read the module options of each Starlight integration call in the
/// `integrations` array.
fn starlight_modules(ast: &config_parser::ParsedConfigAst<'_, '_>) -> StarlightModules {
    ast.read(|program| {
        let callees = starlight_import_names(program);
        if callees.is_empty() {
            return None;
        }
        let config = config_parser::find_config_object(program)?;
        let integrations = config_parser::property_expr(config, "integrations")
            .and_then(config_parser::array_expression)?;
        let mut modules = StarlightModules::default();
        for element in &integrations.elements {
            let Some(Expression::CallExpression(call)) = element.as_expression() else {
                continue;
            };
            let Some(options) = starlight_call_options(call, &callees) else {
                continue;
            };
            collect_starlight_option_values(options, &mut modules);
        }
        Some(modules)
    })
    .unwrap_or_default()
}

/// The local names bound to the default export of the Starlight package.
fn starlight_import_names(program: &Program<'_>) -> Vec<String> {
    let mut names = Vec::new();
    for stmt in &program.body {
        let Statement::ImportDeclaration(decl) = stmt else {
            continue;
        };
        if decl.source.value != STARLIGHT_PACKAGE {
            continue;
        }
        for specifier in decl.specifiers.iter().flatten() {
            match specifier {
                ImportDeclarationSpecifier::ImportDefaultSpecifier(default) => {
                    names.push(default.local.name.to_string());
                }
                ImportDeclarationSpecifier::ImportSpecifier(named)
                    if named.imported.name().as_ref() == "default" =>
                {
                    names.push(named.local.name.to_string());
                }
                _ => {}
            }
        }
    }
    names
}

fn starlight_call_options<'a>(
    call: &'a CallExpression<'a>,
    callees: &[String],
) -> Option<&'a ObjectExpression<'a>> {
    let Expression::Identifier(callee) = &call.callee else {
        return None;
    };
    if !callees.iter().any(|name| name == callee.name.as_str()) {
        return None;
    }
    call.arguments
        .first()
        .and_then(Argument::as_expression)
        .and_then(config_parser::object_expression)
}

fn collect_starlight_option_values(options: &ObjectExpression<'_>, modules: &mut StarlightModules) {
    if let Some(components) = config_parser::property_object(options, "components") {
        modules
            .files
            .extend(components.properties.iter().filter_map(|property| {
                config_parser::expression_to_string(&property.as_property()?.value)
            }));
    }
    if let Some(custom_css) =
        config_parser::property_expr(options, "customCss").and_then(config_parser::array_expression)
    {
        modules
            .files
            .extend(custom_css.elements.iter().filter_map(|item| {
                item.as_expression()
                    .and_then(config_parser::expression_to_string)
            }));
    }
    if let Some(middleware) = config_parser::property_expr(options, "routeMiddleware") {
        modules
            .route_middleware
            .extend(config_parser::expression_to_string_or_array(middleware));
    }
}

/// The path of a local Starlight module value, relative to the root. A bare
/// specifier gives no path and is credited as a used dependency.
fn starlight_local_path(
    result: &mut PluginResult,
    value: &str,
    config_path: &Path,
    root: &Path,
) -> Option<String> {
    if value.starts_with('.') || value.starts_with('/') {
        return config_parser::normalize_config_path(value, config_path, root);
    }
    if config_parser::is_package_specifier(value) {
        result
            .referenced_dependencies
            .push(crate::resolve::extract_package_name(value));
    }
    None
}

/// Credit one route middleware module as a runtime entry. Vite adds an
/// extension or `/index` to a path that names no file.
fn credit_route_middleware(result: &mut PluginResult, path: &str, root: &Path) {
    let file = super::markdoc::module_file(root.join(path));
    let Ok(relative) = file.strip_prefix(root) else {
        return;
    };
    let pattern = globset::escape(&config_parser::path_to_config_string(relative));
    result.push_entry_pattern(pattern.clone());
    result.push_used_export_rule(pattern, MIDDLEWARE_EXPORTS.iter().copied());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve(source: &str) -> PluginResult {
        let root = Path::new("/project");
        AstroPlugin.resolve_fixture(&root.join("astro.config.mjs"), source, root)
    }

    #[test]
    fn page_layouts_need_no_astro_config() {
        let dir = tempfile::tempdir().expect("temp dir");
        let pages = dir.path().join("src/pages");
        std::fs::create_dir_all(&pages).expect("create pages");
        std::fs::write(
            pages.join("about.md"),
            "---\nlayout: ../ui/Page.astro\n---\n# About\n",
        )
        .expect("write page");
        let result =
            AstroPlugin.resolve_package_json(&fallow_config::PackageJson::default(), dir.path());
        assert_eq!(result.setup_files, [dir.path().join("src/ui/Page.astro")]);
    }

    #[test]
    fn default_image_service_is_credited_unless_the_config_uses_passthrough() {
        let default_service = resolve(
            r#"
            import { defineConfig } from "astro/config";
            export default defineConfig({ site: "https://example.com" });
            "#,
        );
        assert!(
            default_service
                .referenced_dependencies
                .contains(&"sharp".to_string())
        );

        let passthrough = resolve(
            r#"
            import { defineConfig, passthroughImageService } from "astro/config";
            export default defineConfig({ image: { service: passthroughImageService() } });
            "#,
        );
        assert!(
            !passthrough
                .referenced_dependencies
                .contains(&"sharp".to_string())
        );
    }

    #[test]
    fn vite_aliases_of_the_config_are_path_aliases() {
        let result = resolve(
            r#"
            import { defineConfig } from "astro/config";
            export default defineConfig({
                vite: { resolve: { alias: { "@lib": "/src/lib" } } },
            });
            "#,
        );
        assert_eq!(
            result.path_aliases,
            [("@lib".to_string(), "src/lib".to_string())]
        );
    }

    #[test]
    fn starlight_components_and_custom_css_are_credited() {
        let result = resolve(
            r#"
            import { defineConfig } from "astro/config";
            import { default as docs } from "@astrojs/starlight";
            export default defineConfig({
                integrations: [
                    docs({
                        components: { Footer: "./src/overrides/Footer.astro" },
                        customCss: ["./src/theme.css", "@fontsource/inter/400.css"],
                    }),
                ],
            });
            "#,
        );
        assert!(
            result
                .always_used_files
                .contains(&"src/overrides/Footer.astro".to_string())
        );
        assert!(
            result
                .always_used_files
                .contains(&"src/theme.css".to_string())
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"@fontsource/inter".to_string())
        );
    }

    #[test]
    fn starlight_route_middleware_is_credited() {
        let result = resolve(
            r#"
            import starlight from "@astrojs/starlight";
            export default {
                integrations: [
                    starlight({ routeMiddleware: "@acme/docs/middleware" }),
                    starlight({ routeMiddleware: ["./src/routeData.ts"] }),
                ],
            };
            "#,
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"@acme/docs".to_string())
        );
        assert!(entries(&result).contains(&"src/routeData.ts"));
        assert!(result.used_exports.iter().any(|rule| {
            rule.path.pattern == "src/routeData.ts" && rule.exports == ["onRequest"]
        }));
    }

    #[test]
    fn expressive_code_config_needs_a_package_that_loads_it() {
        let resolve_dependency = |name: &str| {
            let pkg = serde_json::from_str(&format!(r#"{{"dependencies":{{"{name}":"*"}}}}"#))
                .expect("package.json");
            AstroPlugin.resolve_package_json(&pkg, Path::new("/project"))
        };
        for loader in EXPRESSIVE_CODE_LOADERS {
            assert_eq!(
                resolve_dependency(loader).always_used_files,
                ["ec.config.mjs"]
            );
        }
        assert!(resolve_dependency("astro").always_used_files.is_empty());
    }

    #[test]
    fn options_of_other_integrations_are_not_credited() {
        let result = resolve(
            r#"
            import other from "some-integration";
            export default {
                integrations: [other({ customCss: ["./src/theme.css"] })],
            };
            "#,
        );
        assert!(result.always_used_files.is_empty());
    }

    #[test]
    fn used_exports_cover_current_astro_conventions() {
        let plugin = AstroPlugin;
        let exports = plugin.used_exports();

        assert!(exports.iter().any(|(pattern, names)| {
            pattern.contains("src/actions/index") && names.contains(&"server")
        }));
        assert!(exports.iter().any(|(pattern, names)| {
            pattern.contains("src/content/config") && names.contains(&"collections")
        }));
        assert!(exports.iter().any(|(pattern, names)| {
            pattern.contains("src/middleware/index") && names.contains(&"onRequest")
        }));
        assert!(exports.iter().any(|(pattern, names)| {
            pattern.contains("src/pages") && names.contains(&"getStaticPaths")
        }));
        assert!(
            exports
                .iter()
                .any(|(pattern, names)| *pattern == "**/*.astro" && names.contains(&"Props"))
        );
    }

    fn entries(result: &PluginResult) -> Vec<&str> {
        result
            .entry_patterns
            .iter()
            .map(|rule| rule.pattern.as_str())
            .collect()
    }

    #[test]
    fn src_dir_moves_each_source_location() {
        let moved = resolve("export default { srcDir: './www', fetchFile: 'server/app' };");
        assert!(moved.replace_entry_patterns && moved.replace_used_export_rules);
        let patterns = entries(&moved);
        assert!(patterns.contains(
            &"www/pages/**/*.{astro,ts,tsx,js,jsx,mts,mjs,cts,cjs,md,mdx,markdown,mdown,mkdn,mkd,mdwn}"
        ));
        assert!(patterns.contains(&"www/content.config.{js,ts,mjs,mts,cjs,cts}"));
        assert!(patterns.contains(&"www/server/app.{js,ts,mjs,mts}"));
        assert!(!patterns.iter().any(|pattern| pattern.starts_with("src/")));
        assert!(moved.used_exports.iter().any(|rule| {
            rule.path.pattern == "www/server/app.{js,ts,mjs,mts}" && rule.exports == ["default"]
        }));

        let project_root = resolve("export default { srcDir: '.' };");
        assert!(entries(&project_root).contains(&"middleware/index.{js,ts,mjs,mts,cjs,cts}"));

        let either = resolve("export default { srcDir: process.env.CI ? 'www' : './src' };");
        let patterns = entries(&either);
        assert!(patterns.contains(&"www/fetch.{js,ts,mjs,mts}"));
        assert!(patterns.contains(&"src/fetch.{js,ts,mjs,mts}"));

        let unchanged = resolve("export default { srcDir: './src' };");
        assert!(!unchanged.replace_entry_patterns);
        assert_eq!(
            entries(&unchanged),
            [
                "src/fetch.{js,ts,mjs,mts}",
                "src/fetch/index.{js,ts,mjs,mts}"
            ]
        );

        let disabled = resolve("export default { fetchFile: null };");
        assert!(disabled.entry_patterns.is_empty());
    }

    #[test]
    fn a_nested_config_keeps_the_root_defaults() {
        let root = Path::new("/project");
        let nested = AstroPlugin.resolve_fixture(
            &root.join("docs/astro.config.mjs"),
            "export default { srcDir: './www' };",
            root,
        );
        assert!(!nested.replace_entry_patterns);
        assert!(entries(&nested).contains(&"docs/www/fetch.{js,ts,mjs,mts}"));
    }
}
