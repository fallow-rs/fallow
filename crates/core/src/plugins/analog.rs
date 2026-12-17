//! AnalogJS framework plugin.
//!
//! AnalogJS loads file-based Angular pages under `src/app/pages/**/*.page.{ts,ag,md}`
//! (plus optional `.server.ts` data loaders), Nitro server routes under
//! `src/server/{routes,api}/**/*.{ts,js}`, and Nitro server middleware and
//! plugins under `src/server/{middleware,plugins}/**/*.{ts,js}`. It also reads
//! `@analogjs/platform` plugin options from `vite.config.*`
//! (`additionalPagesDirs`, `additionalAPIDirs`, `nitro.srcDir`, and
//! `entryServer`).

use std::path::Path;

use oxc_ast::ast::{
    Argument, CallExpression, Expression, ImportDeclaration, ImportDeclarationSpecifier,
    ObjectExpression,
};
use oxc_ast_visit::{Visit, walk};

use super::{PathRule, Plugin, PluginResult, UsedExportRule, config_parser};

const ENABLERS: &[&str] = &["@analogjs/platform", "@analogjs/router"];

const PLATFORM_PACKAGE: &str = "@analogjs/platform";

const CONFIG_PATTERNS: &[&str] = &[
    "vite.config.{ts,js,mts,mjs,cts,cjs}",
    "vite.config.*.{ts,js,mts,mjs,cts,cjs}",
];

const ALWAYS_USED: &[&str] = &[
    "vite.config.{ts,js,mts,mjs,cts,cjs}",
    "vite.config.*.{ts,js,mts,mjs,cts,cjs}",
    "src/main.server.{ts,js}",
];

const TOOLING_DEPENDENCIES: &[&str] = &[
    "@analogjs/platform",
    "@analogjs/router",
    "@analogjs/vite-plugin-angular",
    "@analogjs/vite-plugin-nitro",
    "@analogjs/content",
];

const DEFAULT_PAGES_DIR: &str = "src/app/pages";
const DEFAULT_SERVER_DIR: &str = "src/server";
const DEFAULT_SSR_ENTRY: &str = "src/main.server.{ts,js}";

const PAGE_EXPORTS: &[&str] = &["default", "routeMeta", "load", "action"];
const PAGE_SERVER_EXPORTS: &[&str] = &["load", "action"];
const DEFAULT_EXPORTS: &[&str] = &["default"];

/// Nitro scans these subdirectories of each server directory.
const NITRO_SCAN_DIRS: &str = "{routes,api,middleware,plugins}";

const ENTRY_PATTERNS: &[&str] = &[
    "src/app/pages/**/*.page.{ts,ag,md}",
    "src/app/pages/**/*.server.ts",
    "src/server/{routes,api,middleware,plugins}/**/*.{ts,js}",
    "src/main.server.{ts,js}",
];

pub struct AnalogPlugin;

impl Plugin for AnalogPlugin {
    fn name(&self) -> &'static str {
        "analog"
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    fn entry_patterns(&self) -> &'static [&'static str] {
        ENTRY_PATTERNS
    }

    fn entry_pattern_rules(&self) -> Vec<PathRule> {
        Layout::default().entry_rules()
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

    fn used_export_rules(&self) -> Vec<UsedExportRule> {
        Layout::default().used_export_rules()
    }

    fn resolve_config(&self, config_path: &Path, source: &str, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        let Some(options) = read_options(source, config_path) else {
            return result;
        };

        let mut layout = Layout::default();
        // Nitro scans `nitro.srcDir` in addition to the `src/server` scan
        // directory that Analog always passes.
        if let Some(server_dir) = options
            .nitro_src_dir
            .and_then(|raw| normalize_dir(&raw, config_path, root))
            && !layout.server_dirs.contains(&server_dir)
        {
            layout.server_dirs.push(server_dir);
        }
        if let Some(entry_server) = options
            .entry_server
            .and_then(|raw| normalize_dir(&raw, config_path, root))
        {
            layout.ssr_entry = entry_server;
        }
        // Analog resolves the additional directories against the workspace
        // root, also without a leading `/`.
        for raw in options.additional_pages_dirs {
            if let Some(dir) = normalize_workspace_dir(&raw, config_path, root)
                && !layout.additional_pages_dirs.contains(&dir)
            {
                layout.additional_pages_dirs.push(dir);
            }
        }
        for raw in options.additional_api_dirs {
            if let Some(dir) = normalize_workspace_dir(&raw, config_path, root)
                && !layout.additional_api_dirs.contains(&dir)
            {
                layout.additional_api_dirs.push(dir);
            }
        }

        if layout != Layout::default() {
            result.replace_entry_patterns = true;
            result.replace_used_export_rules = true;
            result.entry_patterns = layout.entry_rules();
            result.used_exports = layout.used_export_rules();
        }
        result
    }
}

fn normalize_dir(raw: &str, config_path: &Path, root: &Path) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches('/').trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    config_parser::normalize_config_path(trimmed, config_path, root)
        .map(|normalized| globset::escape(normalized.trim_end_matches('/')))
}

fn normalize_workspace_dir(raw: &str, config_path: &Path, root: &Path) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches('/').trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    config_parser::normalize_config_path(format!("/{trimmed}"), config_path, root)
        .map(|normalized| globset::escape(normalized.trim_end_matches('/')))
}

#[derive(Debug, PartialEq, Eq)]
struct Layout {
    server_dirs: Vec<String>,
    ssr_entry: String,
    additional_pages_dirs: Vec<String>,
    additional_api_dirs: Vec<String>,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            server_dirs: vec![DEFAULT_SERVER_DIR.to_string()],
            ssr_entry: DEFAULT_SSR_ENTRY.to_string(),
            additional_pages_dirs: Vec::new(),
            additional_api_dirs: Vec::new(),
        }
    }
}

impl Layout {
    fn page_dirs(&self) -> impl Iterator<Item = &str> {
        std::iter::once(DEFAULT_PAGES_DIR)
            .chain(self.additional_pages_dirs.iter().map(String::as_str))
    }

    fn server_route_globs(&self) -> Vec<String> {
        let mut globs: Vec<String> = self
            .server_dirs
            .iter()
            .map(|dir| format!("{dir}/{NITRO_SCAN_DIRS}/**/*.{{ts,js}}"))
            .collect();
        for dir in &self.additional_api_dirs {
            globs.push(format!("{dir}/**/*.{{ts,js}}"));
        }
        globs
    }

    fn entry_rules(&self) -> Vec<PathRule> {
        let mut rules = Vec::new();
        for dir in self.page_dirs() {
            rules.push(PathRule::new(format!("{dir}/**/*.page.{{ts,ag,md}}")));
            rules.push(PathRule::new(format!("{dir}/**/*.server.ts")));
        }
        for glob in self.server_route_globs() {
            rules.push(PathRule::new(glob));
        }
        rules.push(PathRule::new(self.ssr_entry.clone()));
        rules
    }

    fn used_export_rules(&self) -> Vec<UsedExportRule> {
        let mut rules = Vec::new();
        for dir in self.page_dirs() {
            rules.push(UsedExportRule::new(
                format!("{dir}/**/*.page.{{ts,ag,md}}"),
                PAGE_EXPORTS.iter().copied(),
            ));
            rules.push(UsedExportRule::new(
                format!("{dir}/**/*.server.ts"),
                PAGE_SERVER_EXPORTS.iter().copied(),
            ));
        }
        for glob in self.server_route_globs() {
            rules.push(UsedExportRule::new(glob, DEFAULT_EXPORTS.iter().copied()));
        }
        rules.push(UsedExportRule::new(
            self.ssr_entry.clone(),
            DEFAULT_EXPORTS.iter().copied(),
        ));
        rules
    }
}

#[derive(Default)]
struct AnalogOptions {
    additional_pages_dirs: Vec<String>,
    additional_api_dirs: Vec<String>,
    nitro_src_dir: Option<String>,
    entry_server: Option<String>,
}

fn read_options(source: &str, config_path: &Path) -> Option<AnalogOptions> {
    config_parser::extract_from_source(source, config_path, |program| {
        let mut collector = AnalogCallCollector::default();
        collector.visit_program(program);
        collector.options
    })
}

#[derive(Default)]
struct AnalogCallCollector {
    bindings: Vec<String>,
    options: Option<AnalogOptions>,
}

impl<'a> Visit<'a> for AnalogCallCollector {
    fn visit_import_declaration(&mut self, decl: &ImportDeclaration<'a>) {
        if decl.source.value != PLATFORM_PACKAGE {
            return;
        }
        for specifier in decl.specifiers.iter().flatten() {
            match specifier {
                ImportDeclarationSpecifier::ImportDefaultSpecifier(spec) => {
                    self.bindings.push(spec.local.name.to_string());
                }
                ImportDeclarationSpecifier::ImportSpecifier(spec)
                    if spec.imported.name().as_ref() == "analog" =>
                {
                    self.bindings.push(spec.local.name.to_string());
                }
                _ => {}
            }
        }
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if let Expression::Identifier(callee) = &call.callee
            && self
                .bindings
                .iter()
                .any(|name| name == callee.name.as_str())
        {
            let options = call
                .arguments
                .first()
                .and_then(Argument::as_expression)
                .and_then(config_parser::object_expression)
                .map(analog_options)
                .unwrap_or_default();
            self.options = Some(options);
        }
        walk::walk_call_expression(self, call);
    }
}

fn analog_options(obj: &ObjectExpression<'_>) -> AnalogOptions {
    let nitro_obj =
        config_parser::property_expr(obj, "nitro").and_then(config_parser::object_expression);
    let nitro_src_dir = nitro_obj.and_then(|nitro| config_parser::property_string(nitro, "srcDir"));
    AnalogOptions {
        additional_pages_dirs: config_parser::property_expr(obj, "additionalPagesDirs")
            .map(config_parser::expression_to_string_or_array)
            .unwrap_or_default(),
        additional_api_dirs: config_parser::property_expr(obj, "additionalAPIDirs")
            .map(config_parser::expression_to_string_or_array)
            .unwrap_or_default(),
        nitro_src_dir,
        entry_server: config_parser::property_string(obj, "entryServer"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patterns(result: &PluginResult) -> Vec<&str> {
        result
            .entry_patterns
            .iter()
            .map(|rule| rule.pattern.as_str())
            .collect()
    }

    #[test]
    fn default_entry_patterns_and_used_exports_cover_analog_conventions() {
        let plugin = AnalogPlugin;
        let entries = plugin.entry_patterns();
        assert!(entries.contains(&"src/app/pages/**/*.page.{ts,ag,md}"));
        assert!(entries.contains(&"src/app/pages/**/*.server.ts"));
        assert!(entries.contains(&"src/server/{routes,api,middleware,plugins}/**/*.{ts,js}"));

        let rules = plugin.used_export_rules();
        assert!(rules.iter().any(|rule| {
            rule.path.pattern == "src/app/pages/**/*.page.{ts,ag,md}"
                && rule.exports.contains(&"default".to_string())
                && rule.exports.contains(&"routeMeta".to_string())
        }));
        assert!(rules.iter().any(|rule| {
            rule.path.pattern == "src/app/pages/**/*.server.ts"
                && rule.exports.contains(&"load".to_string())
                && rule.exports.contains(&"action".to_string())
        }));
    }

    #[test]
    fn reads_vite_config_analog_plugin_options() {
        let source = r#"
            import { defineConfig } from "vite";
            import analog from "@analogjs/platform";

            export default defineConfig({
                plugins: [
                    analog({
                        additionalPagesDirs: ["/libs/shared/src/pages"],
                        additionalAPIDirs: ["libs/shared/src/api"],
                        nitro: { srcDir: "server" },
                        entryServer: "src/entry.server.ts",
                    }),
                ],
            });
        "#;
        let result = AnalogPlugin.resolve_config(
            Path::new("/project/apps/web/vite.config.ts"),
            source,
            Path::new("/project"),
        );
        assert!(result.replace_entry_patterns);
        assert!(result.replace_used_export_rules);
        assert_eq!(
            patterns(&result),
            vec![
                "src/app/pages/**/*.page.{ts,ag,md}",
                "src/app/pages/**/*.server.ts",
                "libs/shared/src/pages/**/*.page.{ts,ag,md}",
                "libs/shared/src/pages/**/*.server.ts",
                "src/server/{routes,api,middleware,plugins}/**/*.{ts,js}",
                "apps/web/server/{routes,api,middleware,plugins}/**/*.{ts,js}",
                "libs/shared/src/api/**/*.{ts,js}",
                "apps/web/src/entry.server.ts",
            ]
        );
    }

    #[test]
    fn default_analog_call_leaves_static_defaults_in_place() {
        let source = r#"
            import { defineConfig } from "vite";
            import analog from "@analogjs/platform";
            export default defineConfig({ plugins: [analog()] });
        "#;
        let result = AnalogPlugin.resolve_config(
            Path::new("/project/vite.config.ts"),
            source,
            Path::new("/project"),
        );
        assert!(!result.replace_entry_patterns);
        assert!(result.entry_patterns.is_empty());
    }

    #[test]
    fn unrelated_vite_config_without_analog_call_is_ignored() {
        let source = r#"
            import { defineConfig } from "vite";
            export default defineConfig({ plugins: [] });
        "#;
        let result = AnalogPlugin.resolve_config(
            Path::new("/project/vite.config.ts"),
            source,
            Path::new("/project"),
        );
        assert!(result.is_empty());
    }
}
