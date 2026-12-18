//! AnalogJS framework plugin.
//!
//! AnalogJS loads file-based Angular pages under `src/app/pages/**/*.page.ts`
//! (plus optional `.server.ts` data loaders) and the SSR entry
//! `src/main.server.ts`. Nitro scans the `routes`, `api`, `middleware`,
//! `plugins`, `modules` and `tasks` subdirectories of each scan directory;
//! Analog passes `src/server` as a scan directory. The plugin reads the
//! options of `analog()` from `@analogjs/platform` and of `nitro()` from
//! `@analogjs/vite-plugin-nitro` in `vite.config.*`: `additionalPagesDirs`,
//! `additionalAPIDirs`, `entryServer` and the Nitro `srcDir`.

use std::path::Path;

use oxc_ast::ast::{
    Argument, CallExpression, Expression, ImportDeclaration, ImportDeclarationSpecifier,
    ObjectExpression,
};
use oxc_ast_visit::{Visit, walk};

use super::{PathRule, Plugin, PluginResult, UsedExportRule, config_parser};

const ENABLERS: &[&str] = &["@analogjs/platform", "@analogjs/router"];

const PLATFORM_PACKAGE: &str = "@analogjs/platform";
const NITRO_PACKAGE: &str = "@analogjs/vite-plugin-nitro";

const CONFIG_PATTERNS: &[&str] = &[
    "vite.config.{ts,js,mts,mjs,cts,cjs}",
    "vite.config.*.{ts,js,mts,mjs,cts,cjs}",
];

const ALWAYS_USED: &[&str] = CONFIG_PATTERNS;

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

/// The router reads the component and `routeMeta` of a page. `load` and
/// `action` belong to the `.server.ts` file next to the page.
const PAGE_EXPORTS: &[&str] = &["default", "routeMeta"];
const PAGE_SERVER_EXPORTS: &[&str] = &["load", "action"];
const DEFAULT_EXPORTS: &[&str] = &["default"];

/// The files that Nitro loads below one scan directory.
const NITRO_SCAN_GLOB: &str =
    "{routes,api,middleware,plugins,modules,tasks}/**/*.{js,mjs,cjs,ts,mts,cts,tsx,jsx}";

const ENTRY_PATTERNS: &[&str] = &[
    "src/app/pages/**/*.page.{ts,ag,md}",
    "src/app/pages/**/*.server.ts",
    "src/server/{routes,api,middleware,plugins,modules,tasks}/**/*.{js,mjs,cjs,ts,mts,cts,tsx,jsx}",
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
        self.resolve_config_in_project(config_path, source, root, root)
    }

    fn resolve_config_in_project(
        &self,
        config_path: &Path,
        source: &str,
        root: &Path,
        project_root: &Path,
    ) -> PluginResult {
        let mut result = PluginResult::default();
        let Some(options) = read_options(source, config_path) else {
            return result;
        };

        let mut layout = Layout::default();
        // Nitro scans its `srcDir` and resolves the relative `src/server` scan
        // directory of Analog against that `srcDir`.
        if let Some(src_dir) = options
            .nitro_src_dir
            .and_then(|raw| normalize_app_path(&raw, config_path, root))
        {
            layout.server_dirs = vec![format!("{src_dir}/{DEFAULT_SERVER_DIR}"), src_dir];
        }
        if let Some(entry_server) = options
            .entry_server
            .and_then(|raw| normalize_app_path(&raw, config_path, root))
        {
            layout.ssr_entry = entry_server;
        }
        for raw in options.additional_pages_dirs {
            if let Some(dir) = normalize_workspace_dir(&raw, root, project_root)
                && !layout.additional_pages_dirs.contains(&dir)
            {
                layout.additional_pages_dirs.push(dir);
            }
        }
        for raw in options.additional_api_dirs {
            if let Some(dir) = normalize_workspace_dir(&raw, root, project_root)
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

/// A path that Analog or Nitro resolves against the app root, the directory
/// of `vite.config.*`. A leading `/` is a filesystem path.
fn normalize_app_path(raw: &str, config_path: &Path, root: &Path) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    config_parser::normalize_filesystem_config_path(trimmed, config_path, root)
        .map(|normalized| globset::escape(&normalized))
}

/// Analog resolves `additionalPagesDirs` and `additionalAPIDirs` against the
/// workspace root, with or without a leading `/`. Fallow uses the project root
/// as the workspace root. A directory outside the package root is dropped,
/// because entry patterns are relative to the package root.
fn normalize_workspace_dir(raw: &str, root: &Path, project_root: &Path) -> Option<String> {
    let trimmed = raw.trim().trim_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let relative = config_parser::normalize_config_path(
        format!("/{trimmed}"),
        &project_root.join("vite.config.ts"),
        project_root,
    )?;
    let absolute = project_root.join(relative);
    let in_package = absolute.strip_prefix(root).ok()?;
    if in_package.as_os_str().is_empty() {
        return None;
    }
    Some(globset::escape(&config_parser::path_to_config_string(
        in_package,
    )))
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
        self.server_dirs
            .iter()
            .chain(&self.additional_api_dirs)
            .map(|dir| format!("{dir}/{NITRO_SCAN_GLOB}"))
            .collect()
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

impl AnalogOptions {
    /// Merge options where `other` wins, as `nitro({ analog })` overrides
    /// `analog()`.
    fn merge(&mut self, other: Self) {
        self.additional_pages_dirs
            .extend(other.additional_pages_dirs);
        self.additional_api_dirs.extend(other.additional_api_dirs);
        if other.nitro_src_dir.is_some() {
            self.nitro_src_dir = other.nitro_src_dir;
        }
        if other.entry_server.is_some() {
            self.entry_server = other.entry_server;
        }
    }
}

fn read_options(source: &str, config_path: &Path) -> Option<AnalogOptions> {
    config_parser::extract_from_source(source, config_path, |program| {
        let mut collector = AnalogCallCollector::default();
        collector.visit_program(program);
        collector.found.then_some(collector.options)
    })
}

#[derive(Default)]
struct AnalogCallCollector {
    platform_bindings: Vec<String>,
    nitro_bindings: Vec<String>,
    found: bool,
    options: AnalogOptions,
}

impl<'a> Visit<'a> for AnalogCallCollector {
    fn visit_import_declaration(&mut self, decl: &ImportDeclaration<'a>) {
        let (bindings, named) = if decl.source.value == PLATFORM_PACKAGE {
            (&mut self.platform_bindings, "analog")
        } else if decl.source.value == NITRO_PACKAGE {
            (&mut self.nitro_bindings, "nitro")
        } else {
            return;
        };
        for specifier in decl.specifiers.iter().flatten() {
            match specifier {
                ImportDeclarationSpecifier::ImportDefaultSpecifier(spec) => {
                    bindings.push(spec.local.name.to_string());
                }
                ImportDeclarationSpecifier::ImportSpecifier(spec)
                    if spec.imported.name().as_ref() == named =>
                {
                    bindings.push(spec.local.name.to_string());
                }
                _ => {}
            }
        }
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if let Expression::Identifier(callee) = &call.callee {
            let name = callee.name.as_str();
            let first_object = call
                .arguments
                .first()
                .and_then(Argument::as_expression)
                .and_then(config_parser::object_expression);
            if self.platform_bindings.iter().any(|b| b == name) {
                self.found = true;
                if let Some(obj) = first_object {
                    self.options.merge(analog_options(obj));
                }
            } else if self.nitro_bindings.iter().any(|b| b == name) {
                self.found = true;
                if let Some(obj) = first_object {
                    self.options.merge(nitro_plugin_options(obj));
                }
            }
        }
        walk::walk_call_expression(self, call);
    }
}

/// Options of `analog()` from `@analogjs/platform`.
fn analog_options(obj: &ObjectExpression<'_>) -> AnalogOptions {
    let nitro_src_dir = config_parser::property_expr(obj, "nitro")
        .and_then(config_parser::object_expression)
        .and_then(|nitro| config_parser::property_string(nitro, "srcDir"));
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

/// Options of `nitro()` from `@analogjs/vite-plugin-nitro`: Nitro options at
/// the top level and Analog options under `analog`.
fn nitro_plugin_options(obj: &ObjectExpression<'_>) -> AnalogOptions {
    let mut options = config_parser::property_expr(obj, "analog")
        .and_then(config_parser::object_expression)
        .map(analog_options)
        .unwrap_or_default();
    if let Some(src_dir) = config_parser::property_string(obj, "srcDir") {
        options.nitro_src_dir = Some(src_dir);
    }
    options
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

    fn resolve(config: &str, source: &str, root: &str, project_root: &str) -> PluginResult {
        AnalogPlugin.resolve_config_in_project(
            Path::new(config),
            source,
            Path::new(root),
            Path::new(project_root),
        )
    }

    #[test]
    fn static_entry_patterns_match_the_default_layout() {
        let rules = Layout::default().entry_rules();
        let layout: Vec<&str> = rules.iter().map(|rule| rule.pattern.as_str()).collect();
        assert_eq!(layout, ENTRY_PATTERNS);
    }

    #[test]
    fn reads_analog_plugin_options() {
        let source = r#"
            import { defineConfig } from "vite";
            import analog from "@analogjs/platform";

            export default defineConfig({
                plugins: [
                    analog({
                        additionalPagesDirs: ["/libs/shared/src/pages"],
                        additionalAPIDirs: ["libs/shared/src/api"],
                        nitro: { srcDir: "backend" },
                        entryServer: "src/entry.server.ts",
                    }),
                ],
            });
        "#;
        let result = resolve("/project/vite.config.ts", source, "/project", "/project");
        assert!(result.replace_entry_patterns);
        assert!(result.replace_used_export_rules);
        assert_eq!(
            patterns(&result),
            vec![
                "src/app/pages/**/*.page.{ts,ag,md}",
                "src/app/pages/**/*.server.ts",
                "libs/shared/src/pages/**/*.page.{ts,ag,md}",
                "libs/shared/src/pages/**/*.server.ts",
                "backend/src/server/{routes,api,middleware,plugins,modules,tasks}/**/*.{js,mjs,cjs,ts,mts,cts,tsx,jsx}",
                "backend/{routes,api,middleware,plugins,modules,tasks}/**/*.{js,mjs,cjs,ts,mts,cts,tsx,jsx}",
                "libs/shared/src/api/{routes,api,middleware,plugins,modules,tasks}/**/*.{js,mjs,cjs,ts,mts,cts,tsx,jsx}",
                "src/entry.server.ts",
            ]
        );
    }

    #[test]
    fn reads_nitro_plugin_options() {
        // `/project` has no drive letter, so Windows does not read it as absolute.
        let root = if cfg!(windows) {
            "C:/project"
        } else {
            "/project"
        };
        let source = format!(
            r#"
            import analog from "@analogjs/platform";
            import {{ nitro }} from "@analogjs/vite-plugin-nitro";
            export default {{
                plugins: [
                    analog(),
                    nitro({{ srcDir: "backend", analog: {{ entryServer: "{root}/custom/ssr.ts" }} }}),
                ],
            }};
        "#
        );
        let result = resolve(&format!("{root}/vite.config.ts"), &source, root, root);
        let entries = patterns(&result);
        assert!(entries.contains(
            &"backend/{routes,api,middleware,plugins,modules,tasks}/**/*.{js,mjs,cjs,ts,mts,cts,tsx,jsx}"
        ));
        assert_eq!(entries.last(), Some(&"custom/ssr.ts"));
    }

    #[test]
    fn workspace_dirs_resolve_against_the_project_root() {
        let source = r#"
            import analog from "@analogjs/platform";
            export default {
                plugins: [analog({ additionalPagesDirs: ["/apps/web/shared", "/libs/blog/pages"] })],
            };
        "#;
        let result = resolve(
            "/repo/apps/web/vite.config.ts",
            source,
            "/repo/apps/web",
            "/repo",
        );
        let entries = patterns(&result);
        assert!(entries.contains(&"shared/**/*.page.{ts,ag,md}"));
        assert!(
            !entries.iter().any(|entry| entry.contains("libs")),
            "a directory outside the package is dropped: {entries:?}"
        );
    }

    #[test]
    fn default_analog_call_leaves_static_defaults_in_place() {
        let source = r#"
            import { defineConfig } from "vite";
            import analog from "@analogjs/platform";
            export default defineConfig({ plugins: [analog()] });
        "#;
        let result = resolve("/project/vite.config.ts", source, "/project", "/project");
        assert!(!result.replace_entry_patterns);
        assert!(result.entry_patterns.is_empty());
    }

    #[test]
    fn unrelated_vite_config_without_analog_call_is_ignored() {
        let source = r#"
            import { defineConfig } from "vite";
            export default defineConfig({ plugins: [] });
        "#;
        let result = resolve("/project/vite.config.ts", source, "/project", "/project");
        assert!(result.is_empty());
    }
}
