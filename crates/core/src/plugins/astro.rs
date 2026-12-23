//! Astro framework plugin.
//!
//! Detects Astro projects and marks pages, content, and middleware as entry
//! points. A layout is used only when a file imports or names it. Parses astro.config to extract referenced dependencies,
//! the Vite aliases, and the Starlight `components` overrides and `customCss`
//! entries. Reads the `layout` of Markdown pages and the request handler.
//! `srcDir` moves each source location.

use std::path::Path;

use oxc_ast::ast::{
    Argument, CallExpression, Expression, ImportDeclarationSpecifier, ObjectExpression, Program,
    Statement,
};

use super::source_locations::{SourceLocations, is_active_config};
use super::{PathRule, Plugin, PluginResult, UsedExportRule, config_parser};
use crate::discover::project_read;

#[path = "astro_config_mentions.rs"]
mod config_mentions;
#[path = "astro_frontmatter_layout.rs"]
mod frontmatter_layout;
#[path = "astro_request_handler.rs"]
mod request_handler;

const ENABLERS: &[&str] = &["astro"];

const PAGES_PATTERN: &str = "src/pages/**/*.{astro,ts,tsx,js,jsx,mts,mjs,cts,cjs,md,mdx}";
const LAYOUTS_PATTERN: &str = "src/layouts/**/*.astro";
const COMPONENT_PAGES_PATTERN: &str = "src/pages/**/*.{tsx,jsx}";

/// The files in the pages directory that Astro does not route. An endpoint is
/// a `.ts` or `.js` file. Astro skips each file and directory with a name that
/// starts with `_`. Markdown stays an entry point there, because a content
/// collection can read it.
const UNROUTED_PAGES: &[&str] = &[
    "src/pages/**/*.{tsx,jsx,mts,mjs,cts,cjs}",
    "src/pages/**/_*.{astro,ts,js}",
    "src/pages/**/_*/**/*.{astro,ts,js}",
];

const ENTRY_PATTERNS: &[&str] = &[
    PAGES_PATTERN,
    "src/content/**/*.{ts,js,mts,mjs,cts,cjs,md,mdx}",
    "src/middleware.{js,ts,mjs,mts,cjs,cts}",
    "src/middleware/index.{js,ts,mjs,mts,cjs,cts}",
    "src/actions/index.{js,ts,mjs,mts,cjs,cts}",
    "src/content.config.{js,ts,mjs,mts,cjs,cts}",
    "src/live.config.{js,ts,mjs,mts,cjs,cts}",
];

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

/// Virtual module prefixes provided by Astro at build time.
/// `astro:` provides built-in modules (content, transitions, env, actions, assets,
/// i18n, middleware, container, schema).
const VIRTUAL_MODULE_PREFIXES: &[&str] = &["astro:"];

const PAGE_EXPORTS: &[&str] = &["getStaticPaths", "prerender", "partial"];
const COMPONENT_PAGE_EXPORTS: &[&str] = &["default", "getStaticPaths", "prerender", "partial"];
const ENDPOINT_EXPORTS: &[&str] = &[
    "GET",
    "POST",
    "PUT",
    "PATCH",
    "DELETE",
    "HEAD",
    "OPTIONS",
    "ALL",
    "getStaticPaths",
    "prerender",
];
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

    fn entry_pattern_rules(&self) -> Vec<PathRule> {
        ENTRY_PATTERNS
            .iter()
            .map(|pattern| {
                let rule = PathRule::from_static(pattern);
                if *pattern == PAGES_PATTERN {
                    rule.with_excluded_globs(UNROUTED_PAGES.iter().copied())
                } else {
                    rule
                }
            })
            .collect()
    }

    fn resolve_package_json(&self, pkg: &fallow_config::PackageJson, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        result.set_production_output_bundling(super::production_output::astro_package_bundling(
            pkg, root,
        ));
        // Astro needs no config file, so the config hook does not always run.
        let has_config = CONFIG_FILES
            .iter()
            .any(|name| project_read::is_probed_file(&root.join(name)));
        if !has_config {
            frontmatter_layout::credit_layouts(&mut result, SRC_DIR, root);
            request_handler::credit_default(&mut result, root);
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
        if !source.contains(PASSTHROUGH_IMAGE_SERVICE) {
            result
                .referenced_dependencies
                .push(DEFAULT_IMAGE_SERVICE_PACKAGE.to_string());
        }
        for value in starlight_file_values(ast) {
            add_starlight_file_value(&mut result, &value, config_path, root);
        }
        self.apply_source_locations(&mut result, ast, root);
        super::vite::add_resolve_aliases(&mut result, ast, &["vite", "resolve", "alias"], root);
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
        locations.apply_to_app(self, result);
        let mentions = config_mentions::ConfigMentions::read(ast);
        if mentions.pages {
            locations.add_rules(
                &[PathRule::from_static(PAGES_PATTERN)],
                &[UsedExportRule::from_static(
                    COMPONENT_PAGES_PATTERN,
                    COMPONENT_PAGE_EXPORTS,
                )],
                result,
            );
        }
        if mentions.layouts {
            locations.add_rules(&[PathRule::from_static(LAYOUTS_PATTERN)], &[], result);
        }
        for src in locations.paths(SRC_DIR) {
            frontmatter_layout::credit_layouts(result, src, root);
            request_handler::credit(result, ast, src, root);
        }
    }
}

const STARLIGHT_PACKAGE: &str = "@astrojs/starlight";

/// Read the `components` override values and the `customCss` items of each
/// Starlight integration call in the `integrations` array.
fn starlight_file_values(ast: &config_parser::ParsedConfigAst<'_, '_>) -> Vec<String> {
    ast.read(|program| {
        let callees = starlight_import_names(program);
        if callees.is_empty() {
            return None;
        }
        let config = config_parser::find_config_object(program)?;
        let integrations = config_parser::property_expr(config, "integrations")
            .and_then(config_parser::array_expression)?;
        let mut values = Vec::new();
        for element in &integrations.elements {
            let Some(Expression::CallExpression(call)) = element.as_expression() else {
                continue;
            };
            let Some(options) = starlight_call_options(call, &callees) else {
                continue;
            };
            collect_starlight_option_values(options, &mut values);
        }
        Some(values)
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

fn collect_starlight_option_values(options: &ObjectExpression<'_>, values: &mut Vec<String>) {
    if let Some(components) = config_parser::property_object(options, "components") {
        for property in &components.properties {
            if let Some(value) = property
                .as_property()
                .and_then(|prop| config_parser::expression_to_string(&prop.value))
            {
                values.push(value);
            }
        }
    }
    if let Some(custom_css) =
        config_parser::property_expr(options, "customCss").and_then(config_parser::array_expression)
    {
        values.extend(custom_css.elements.iter().filter_map(|item| {
            item.as_expression()
                .and_then(config_parser::expression_to_string)
        }));
    }
}

/// Credit a Starlight file value: a local path is a used file, and a bare
/// specifier is a used dependency.
fn add_starlight_file_value(
    result: &mut PluginResult,
    value: &str,
    config_path: &Path,
    root: &Path,
) {
    if value.starts_with('.') || value.starts_with('/') {
        if let Some(path) = config_parser::normalize_config_path(value, config_path, root) {
            result.always_used_files.push(path);
        }
    } else if config_parser::is_package_specifier(value) {
        result
            .referenced_dependencies
            .push(crate::resolve::extract_package_name(value));
    }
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
        assert!(patterns.contains(&"www/pages/**/*.{astro,ts,tsx,js,jsx,mts,mjs,cts,cjs,md,mdx}"));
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
