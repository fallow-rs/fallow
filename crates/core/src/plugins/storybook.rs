//! Storybook plugin.
//!
//! Detects Storybook projects and marks story files and config as entry points.
//! Parses web and React Native Storybook main config to extract addons,
//! framework, stories, core.builder, and typescript.reactDocgen as referenced
//! dependencies.

use oxc_ast::ast::{Argument, ArrayExpressionElement, CallExpression, Expression};

use super::config_parser;
use super::{PathRule, Plugin, PluginResult, ProvidedDependencyRule};
use std::path::{Path, PathBuf};

const ENABLERS: &[&str] = &["storybook", "@storybook/"];

const ENTRY_PATTERNS: &[&str] = &[
    "**/*.stories.{ts,tsx,js,jsx,mdx}",
    "**/.storybook/**/*.{ts,tsx,js,jsx}",
    ".rnstorybook/index.{ts,tsx,js,jsx}",
    ".rnstorybook/storybook.requires.{ts,js}",
];

const CONFIG_PATTERNS: &[&str] = &[
    ".storybook/main.{ts,js,mjs,cjs}",
    ".rnstorybook/main.{ts,js,mjs,cjs}",
];

const ALWAYS_USED: &[&str] = &[
    ".storybook/main.{ts,js,mjs,cjs}",
    ".storybook/preview.{ts,tsx,js,jsx}",
    ".storybook/preview-head.html",
    ".storybook/preview-body.html",
    ".storybook/manager.{ts,tsx,js,jsx}",
    ".rnstorybook/main.{ts,js,mjs,cjs}",
];

const DISCOVERY_HIDDEN_DIRS: &[&str] = &[".rnstorybook"];

const TOOLING_DEPENDENCIES: &[&str] = &[
    "storybook",
    "@storybook/react",
    "@storybook/vue3",
    "@storybook/angular",
    "@storybook/svelte",
    "@storybook/web-components",
    "@storybook/html",
    "@storybook/server",
    "@storybook/blocks",
    "@storybook/testing-library",
    "@storybook/test",
    "@storybook/manager-api",
    "@storybook/preview-api",
];

const STORYBOOK_EXPORTS: &[&str] = &["*"];

const MANAGER_EXACT_SPECIFIERS: &[&str] = &[
    "react",
    "react-dom",
    "react-dom/client",
    "@emotion/react",
    "@emotion/styled",
    "@storybook/components",
    "@storybook/theming",
];

const STORYBOOK_RUNTIME_PREFIXES: &[&str] = &["storybook/"];

const STORYBOOK_RUNTIME_FILE_PATTERNS: &[&str] = &[
    "**/.storybook/**",
    "**/.rnstorybook/**",
    "**/*.stories.{ts,tsx,js,jsx,mdx}",
    "**/*.story.{ts,tsx,js,jsx,mdx}",
    "**/stories.{ts,tsx,js,jsx,mdx}",
];

fn storybook_runtime_dependencies() -> Vec<ProvidedDependencyRule> {
    let mut rules = Vec::with_capacity(1 + STORYBOOK_RUNTIME_FILE_PATTERNS.len());
    rules.push(ProvidedDependencyRule::new(
        "**/.storybook/manager.{ts,tsx,js,jsx}",
        MANAGER_EXACT_SPECIFIERS.iter().copied(),
        std::iter::empty::<&str>(),
    ));
    for pattern in STORYBOOK_RUNTIME_FILE_PATTERNS {
        rules.push(ProvidedDependencyRule::new(
            *pattern,
            std::iter::empty::<&str>(),
            STORYBOOK_RUNTIME_PREFIXES.iter().copied(),
        ));
    }
    rules
}

fn normalize_mount(to: Option<&str>) -> String {
    let Some(to) = to else {
        return "/".to_string();
    };
    let trimmed = to.trim();
    if trimmed.is_empty() || trimmed == "/" {
        return "/".to_string();
    }
    let with_slash = if trimmed.starts_with('/') {
        trimmed.to_string()
    } else {
        format!("/{trimmed}")
    };
    with_slash.trim_end_matches('/').to_string()
}

fn resolve_static_dir_from(config_path: &Path, from: &str) -> PathBuf {
    let path = Path::new(from);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        config_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(path)
    }
}

fn add_addon_dependencies(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    property: &str,
) {
    let addon_strings = ast
        .shallow_strings(property)
        .into_iter()
        .chain(ast.property_strings(property))
        .chain(module_calls(ast, &[property]));

    for addon in addon_strings {
        credit_package_once(result, &addon);
    }
}

fn credit_package_once(result: &mut PluginResult, module: &str) {
    let dependency = crate::resolve::extract_package_name(module);
    if !result.referenced_dependencies.contains(&dependency) {
        result.referenced_dependencies.push(dependency);
    }
}

/// Credit the package that `path` names, as a string or in a call, directly
/// or in the `name` of an object.
fn add_named_package(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    path: &[&str],
) {
    let name_path: Vec<&str> = path.iter().copied().chain(["name"]).collect();
    let name = ast.string(path).or_else(|| ast.string(&name_path));
    for module in name.into_iter().chain(module_calls(ast, path)) {
        credit_package_once(result, &module);
    }
}

/// Maximum call nesting that [`called_module`] follows.
const MAX_MODULE_CALL_DEPTH: u8 = 6;

/// The packages that the value at `path` names in a call, such as
/// `getAbsolutePath("@storybook/addon-docs")` and
/// `dirname(require.resolve(join("@storybook/addon-docs", "package.json")))`.
/// Storybook writes these calls into the config of a project that uses a
/// monorepo or Yarn Plug'n'Play. A call that names a local path gives no value.
fn module_calls(ast: &config_parser::ParsedConfigAst<'_, '_>, path: &[&str]) -> Vec<String> {
    ast.read(|program| {
        let (first, rest) = path.split_first()?;
        let config = config_parser::find_config_object(program)?;
        let mut value = config_parser::property_expr(config, first)?;
        for key in rest {
            let object = config_parser::object_expression(value)?;
            value = config_parser::property_expr(object, key)?;
        }
        let mut modules = Vec::new();
        collect_module_calls(value, &mut modules);
        Some(modules)
    })
    .unwrap_or_default()
}

fn collect_module_calls(expr: &Expression<'_>, modules: &mut Vec<String>) {
    match expr.get_inner_expression() {
        Expression::ArrayExpression(array) => {
            for element in &array.elements {
                match element {
                    ArrayExpressionElement::SpreadElement(spread) => {
                        collect_module_calls(&spread.argument, modules);
                    }
                    element => {
                        if let Some(expr) = element.as_expression() {
                            collect_module_calls(expr, modules);
                        }
                    }
                }
            }
        }
        Expression::ObjectExpression(object) => {
            if let Some(name) = config_parser::property_expr(object, "name") {
                collect_module_calls(name, modules);
            }
        }
        Expression::ConditionalExpression(conditional) => {
            collect_module_calls(&conditional.consequent, modules);
            collect_module_calls(&conditional.alternate, modules);
        }
        Expression::LogicalExpression(logical) => collect_module_calls(&logical.right, modules),
        Expression::CallExpression(call) => {
            modules.extend(
                called_module(call, MAX_MODULE_CALL_DEPTH)
                    .filter(|module| config_parser::is_package_specifier(module)),
            );
        }
        _ => {}
    }
}

/// The string that the innermost first argument of `call` holds.
fn called_module(call: &CallExpression<'_>, depth: u8) -> Option<String> {
    let argument = call
        .arguments
        .first()
        .and_then(Argument::as_expression)?
        .get_inner_expression();
    match argument {
        Expression::CallExpression(inner) => called_module(inner, depth.checked_sub(1)?),
        _ => config_parser::expression_to_string(argument),
    }
}

fn is_react_native_config(config_path: &Path) -> bool {
    config_path.parent().and_then(Path::file_name) == Some(std::ffi::OsStr::new(".rnstorybook"))
}

/// The `files` glob Storybook applies under a `stories` specifier object
/// without `files`.
const DEFAULT_SPECIFIER_FILES: &str = "**/*.@(mdx|stories.@(js|jsx|mjs|ts|tsx))";

/// Credit each `stories` entry as an entry pattern.
///
/// Storybook reads each glob relative to the directory of its main config
/// file, and a leading `/` as an absolute filesystem path. A specifier object
/// `{ directory, files }` names the `files` glob under `directory`. A glob that
/// leaves the plugin root but stays inside the project, such as a central docs
/// app that loads stories from a sibling workspace, is parent-relative. A glob
/// that leaves the project matches no file. Storybook supports extglob groups,
/// such as `*.@(js|ts)` and `!(*.dev)`, so each glob becomes an extglob rule.
fn add_story_patterns(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
) {
    let config_path = ast.path;
    let mut globs = ast.string_array(&["stories"]);
    globs.extend(extract_story_specifier_globs(ast));
    for glob in globs {
        let rule = if let Some(pattern) =
            config_parser::normalize_filesystem_config_path(&glob, config_path, root)
        {
            PathRule::from_extglob(&pattern)
        } else if let Some(pattern) =
            config_parser::parent_relative_config_path(&glob, config_path, root)
        {
            let mut rule = PathRule::from_extglob(&pattern);
            rule.parent_relative = true;
            rule
        } else {
            continue;
        };
        result
            .provided_dependencies
            .push(ProvidedDependencyRule::from_path_rule(
                rule.clone(),
                std::iter::empty::<&str>(),
                STORYBOOK_RUNTIME_PREFIXES.iter().copied(),
            ));
        result.entry_patterns.push(rule);
    }
}

/// The globs of each `{ directory, files }` specifier object in `stories`,
/// as `directory/files`, relative to the config file like a string entry.
fn extract_story_specifier_globs(ast: &config_parser::ParsedConfigAst<'_, '_>) -> Vec<String> {
    ast.read(|program| {
        let config = config_parser::find_config_object(program)?;
        let stories =
            config_parser::array_expression(config_parser::property_expr(config, "stories")?)?;
        let mut globs = Vec::new();
        for element in &stories.elements {
            let Some(specifier) = element
                .as_expression()
                .and_then(config_parser::object_expression)
            else {
                continue;
            };
            let Some(directory) = config_parser::property_string(specifier, "directory") else {
                continue;
            };
            let directory = directory.trim_end_matches('/');
            let files = config_parser::property_string(specifier, "files")
                .unwrap_or_else(|| DEFAULT_SPECIFIER_FILES.to_string());
            globs.push(format!("{directory}/{files}"));
        }
        Some(globs)
    })
    .unwrap_or_default()
}

define_plugin! {
    struct StorybookPlugin => "storybook",
    enablers: ENABLERS,
    entry_patterns: ENTRY_PATTERNS,
    config_patterns: CONFIG_PATTERNS,
    always_used: ALWAYS_USED,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    discovery_hidden_dirs: DISCOVERY_HIDDEN_DIRS,
    provided_dependencies: storybook_runtime_dependencies(),
    used_exports: [
        ("**/*.stories.{ts,tsx,js,jsx,mdx}", STORYBOOK_EXPORTS),
        ("**/.storybook/**/*.{ts,tsx,js,jsx}", STORYBOOK_EXPORTS),
        (".rnstorybook/main.{ts,js,mjs,cjs}", STORYBOOK_EXPORTS),
        (".rnstorybook/index.{ts,tsx,js,jsx}", STORYBOOK_EXPORTS),
        (".rnstorybook/storybook.requires.{ts,js}", STORYBOOK_EXPORTS),
    ],
    resolve_config(ast, root) {
        let config_path = ast.path;
        ast.query(|ast| {
            let mut result = PluginResult::default();

            let imports = ast.imports();
            for imp in &imports {
                let dep = crate::resolve::extract_package_name(imp);
                result.referenced_dependencies.push(dep);
            }

            add_addon_dependencies(&mut result, ast, "addons");
            if is_react_native_config(config_path) {
                add_addon_dependencies(&mut result, ast, "deviceAddons");
            }

            add_named_package(&mut result, ast, &["framework"]);

            add_story_patterns(&mut result, ast, root);

            for (from, to) in ast.static_dir_entries(&["staticDirs"]) {
                result.static_dir_mappings.push((
                    resolve_static_dir_from(config_path, &from),
                    normalize_mount(to.as_deref()),
                ));
            }

            add_named_package(&mut result, ast, &["core", "builder"]);

            if let Some(docgen) = ast.string(&["typescript", "reactDocgen"])
                && !matches!(docgen.as_str(), "false" | "none")
            {
                result.referenced_dependencies.push(docgen);
            }

            result
        }).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn react_native_storybook_registers_only_its_canonical_hidden_dir() {
        let plugin = StorybookPlugin;
        assert_eq!(plugin.discovery_hidden_dirs(), [".rnstorybook"]);
    }

    #[test]
    fn resolve_config_device_addons_string_and_object_forms() {
        let source = r#"
            export default {
                deviceAddons: [
                    "@storybook/addon-ondevice-actions",
                    {
                        name: "storybook-addon-deep-controls",
                        options: { enabled: true }
                    }
                ]
            };
        "#;
        let plugin = StorybookPlugin;
        let result = plugin.resolve_fixture(
            Path::new(".rnstorybook/main.ts"),
            source,
            Path::new("/project"),
        );

        assert!(
            result
                .referenced_dependencies
                .contains(&"@storybook/addon-ondevice-actions".to_string())
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"storybook-addon-deep-controls".to_string())
        );
    }

    #[test]
    fn resolver_calls_credit_addons_framework_and_builder() {
        let source = r#"
            import { dirname, join } from "node:path";
            function getAbsolutePath(value: string): any {
                return dirname(require.resolve(join(value, "package.json")));
            }
            const config: StorybookConfig = {
                addons: [
                    getAbsolutePath("@storybook/addon-links"),
                    { name: getAbsolutePath("@storybook/addon-docs"), options: { a: f("option-value") } },
                    dirname(require.resolve(join("@storybook/addon-a11y", "package.json"))),
                    import.meta.resolve("@storybook/addon-themes") as string,
                    ...(process.env.CI ? [] : [require.resolve("storybook-dark-mode/preset")]),
                    require.resolve("./local-addon.js"),
                    path.join(__dirname, "other-addon"),
                ],
                framework: { name: getAbsolutePath("@storybook/react-vite"), options: {} },
                core: { builder: getAbsolutePath("@storybook/builder-vite") },
            };
            export default config;
        "#;
        let result = StorybookPlugin.resolve_fixture(
            Path::new("/project/.storybook/main.ts"),
            source,
            Path::new("/project"),
        );

        assert_eq!(
            result.referenced_dependencies,
            [
                "node:path",
                "@storybook/addon-links",
                "@storybook/addon-docs",
                "@storybook/addon-a11y",
                "@storybook/addon-themes",
                "storybook-dark-mode",
                "@storybook/react-vite",
                "@storybook/builder-vite",
            ]
        );
        let direct = StorybookPlugin.resolve_fixture(
            Path::new("/project/.storybook/main.js"),
            r#"module.exports = { framework: getAbsolutePath("@storybook/nextjs") };"#,
            Path::new("/project"),
        );
        assert_eq!(direct.referenced_dependencies, ["@storybook/nextjs"]);
    }

    #[test]
    fn web_storybook_config_does_not_credit_device_addons() {
        let plugin = StorybookPlugin;
        let result = plugin.resolve_fixture(
            Path::new(".storybook/main.ts"),
            r#"export default { deviceAddons: ["@storybook/addon-ondevice-actions"] };"#,
            Path::new("/project"),
        );

        assert!(result.referenced_dependencies.is_empty());
    }

    #[test]
    fn resolve_react_native_story_patterns_relative_to_config_dir() {
        let plugin = StorybookPlugin;
        let result = plugin.resolve_fixture(
            Path::new("/project/.rnstorybook/main.ts"),
            r#"export default { stories: ["../src/mobile-case.tsx"] };"#,
            Path::new("/project"),
        );

        assert!(
            result
                .entry_patterns
                .iter()
                .any(|pattern| pattern.pattern == "src/mobile-case.tsx")
        );
    }

    #[test]
    fn resolve_web_story_patterns_relative_to_config_dir() {
        // A path without a drive is not absolute on Windows, so the absolute
        // story glob and the config paths need one there.
        let drive = if cfg!(windows) { "C:" } else { "" };
        let source = format!(
            r#"export default {{ stories: ["../src/**/*.mdx", "./local/*.tsx", "../../outside/**", "/src/**/*.docs.tsx", "{drive}/project/abs/*.tsx"] }};"#
        );
        let result = StorybookPlugin.resolve_fixture(
            &PathBuf::from(format!("{drive}/project/.storybook/main.ts")),
            &source,
            &PathBuf::from(format!("{drive}/project")),
        );
        assert_eq!(
            story_patterns(&result),
            [
                ("src/**/*.mdx", false),
                (".storybook/local/*.tsx", false),
                ("../outside/**", true),
                ("abs/*.tsx", false),
            ]
        );
    }

    fn story_patterns(result: &PluginResult) -> Vec<(&str, bool)> {
        result
            .entry_patterns
            .iter()
            .map(|pattern| (pattern.pattern.as_str(), pattern.parent_relative))
            .collect()
    }

    #[test]
    fn story_patterns_into_a_sibling_workspace_are_parent_relative() {
        let result = StorybookPlugin.resolve_fixture(
            Path::new("/repo/apps/docs/.storybook/main.ts"),
            r#"export default { stories: ["../src/**/*.mdx", "../../../packages/ui/src/**/*.docs.@(ts|tsx)"] };"#,
            Path::new("/repo/apps/docs"),
        );
        assert_eq!(
            story_patterns(&result),
            [
                ("src/**/*.mdx", false),
                ("../../packages/ui/src/**/*.docs.{ts,tsx}", true),
            ]
        );
    }

    #[test]
    fn story_specifier_objects_join_directory_and_files() {
        let result = StorybookPlugin.resolve_fixture(
            Path::new("/project/.storybook/main.ts"),
            r#"export default { stories: [
                "../src/**/*.case.tsx",
                { directory: "../src/docs/", files: "**/*.page.@(ts|tsx)", titlePrefix: "Docs" },
                { directory: "../src/ui", titlePrefix: "UI" },
                { files: "**/*.mdx" },
            ] };"#,
            Path::new("/project"),
        );
        assert_eq!(
            story_patterns(&result),
            [
                ("src/**/*.case.tsx", false),
                ("src/docs/**/*.page.{ts,tsx}", false),
                ("src/ui/**/*.{mdx,stories.{js,jsx,mjs,ts,tsx}}", false),
            ]
        );
    }

    #[test]
    fn stories_accept_every_extglob_form() {
        let result = StorybookPlugin.resolve_fixture(
            Path::new("/project/.storybook/main.ts"),
            r#"export default { stories: [
                "../src/neg/**/!(*.dev).stories.@(js|ts)",
                "../src/opt/*.stories.?(m)js",
                "../src/plus/*.+(a|b).stories.js",
                "../src/star/x*(y).stories.js",
                "../src/nested/*.@(mdx|stories.@(js|ts))",
            ] };"#,
            Path::new("/project"),
        );
        let matches = |path: &str| super::super::entry_rules_match(&result, path);

        assert!(matches("src/neg/a.stories.js"));
        assert!(matches("src/neg/deep/a.stories.ts"));
        assert!(!matches("src/neg/a.dev.stories.js"));
        assert!(matches("src/opt/a.stories.js"));
        assert!(matches("src/opt/a.stories.mjs"));
        assert!(matches("src/plus/c.a.stories.js"));
        assert!(matches("src/plus/c.ab.stories.js"));
        assert!(!matches("src/plus/c.stories.js"));
        assert!(matches("src/star/x.stories.js"));
        assert!(matches("src/star/xyy.stories.js"));
        assert!(matches("src/nested/a.mdx"));
        assert!(matches("src/nested/a.stories.ts"));
        assert!(!matches("src/nested/a.stories.css"));
    }

    #[test]
    fn resolve_config_core_builder() {
        let source = r#"
            export default {
                core: { builder: "@storybook/builder-vite" }
            };
        "#;
        let plugin = StorybookPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new(".storybook/main.ts"),
            source,
            std::path::Path::new("/project"),
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"@storybook/builder-vite".to_string())
        );
    }

    #[test]
    fn resolve_config_react_docgen() {
        let source = r#"
            export default {
                typescript: { reactDocgen: "react-docgen-typescript" }
            };
        "#;
        let plugin = StorybookPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new(".storybook/main.ts"),
            source,
            std::path::Path::new("/project"),
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"react-docgen-typescript".to_string())
        );
    }

    #[test]
    fn resolve_config_addons_object_form() {
        let source = r#"
            export default {
                addons: [
                    { name: "@storybook/addon-essentials", options: { docs: false } },
                    "@storybook/addon-a11y"
                ]
            };
        "#;
        let plugin = StorybookPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new(".storybook/main.ts"),
            source,
            std::path::Path::new("/project"),
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"@storybook/addon-essentials".to_string()),
            "should find addon in object form via name property"
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"@storybook/addon-a11y".to_string()),
            "should find addon in string form"
        );
    }

    #[test]
    fn resolve_config_react_docgen_false_ignored() {
        let source = r#"
            export default {
                typescript: { reactDocgen: "false" }
            };
        "#;
        let plugin = StorybookPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new(".storybook/main.ts"),
            source,
            std::path::Path::new("/project"),
        );
        assert!(!result.referenced_dependencies.iter().any(|d| d == "false"));
    }

    #[test]
    fn resolve_config_typed_const_variable_reference() {
        let source = r#"
            import type { StorybookConfig } from '@storybook/react-vite';

            const config: StorybookConfig = {
                "stories": ["../src/**/*.mdx", "../src/**/*.stories.@(js|jsx|mjs|ts|tsx)"],
                "addons": [
                    "@chromatic-com/storybook",
                    "@storybook/addon-vitest",
                    "@storybook/addon-a11y",
                    "@storybook/addon-docs",
                    "@storybook/addon-onboarding"
                ],
                "framework": "@storybook/react-vite"
            };
            export default config;
        "#;
        let plugin = StorybookPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new(".storybook/main.ts"),
            source,
            std::path::Path::new("/project"),
        );
        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"@chromatic-com/storybook".to_string()));
        assert!(deps.contains(&"@storybook/addon-vitest".to_string()));
        assert!(deps.contains(&"@storybook/addon-a11y".to_string()));
        assert!(deps.contains(&"@storybook/addon-docs".to_string()));
        assert!(deps.contains(&"@storybook/addon-onboarding".to_string()));
        assert!(deps.contains(&"@storybook/react-vite".to_string()));
    }

    #[test]
    fn storybook_v9_provided_subpaths_suppressed_in_monorepo_without_node_modules() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical root");

        let write = |rel: &str, content: &str| {
            let path = root.join(rel);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("create parent dirs");
            }
            std::fs::write(path, content).expect("write fixture file");
        };

        write(
            "package.json",
            r#"{
                "name": "monorepo",
                "private": true,
                "workspaces": ["apps/*"],
                "devDependencies": {
                    "@storybook/react": "^9.0.0"
                }
            }"#,
        );
        write(
            "apps/storybook/package.json",
            r#"{ "name": "storybook", "private": true }"#,
        );
        write(
            "apps/storybook/.storybook/manager.ts",
            "import { addons } from 'storybook/manager-api';\nimport { create } from 'storybook/theming';\nexport const cfg = addons.setConfig({ theme: create({ base: 'light' }) });\n",
        );
        write(
            ".storybook/theme.ts",
            "import { create } from 'storybook/theming';\nexport const theme = create({ base: 'dark' });\n",
        );
        write(
            "apps/web/package.json",
            r#"{ "name": "@repo/web", "private": true }"#,
        );
        write(
            "apps/web/modules/ui/components/button/stories.tsx",
            "import { fn } from 'storybook/test';\nimport { useArgs } from 'storybook/preview-api';\nexport default { title: 'Button' };\nexport const Primary = { args: { onClick: fn(), useArgs } };\n",
        );
        write(
            "apps/web/components/Card.stories.tsx",
            "import { expect } from 'storybook/test';\nimport { action } from 'storybook/actions';\nimport './missing-relative-helper';\nexport default { title: 'Card' };\nexport const Default = { args: { expect, action } };\n",
        );
        write(
            "stories/InView.story.tsx",
            "import { action } from 'storybook/actions';\nexport default { title: 'InView' };\nexport const Basic = { args: { onChange: action('change') } };\n",
        );
        write(
            "apps/web/src/broken.ts",
            "import { missing } from './does-not-exist';\nexport const broken = missing;\n",
        );

        let config = fallow_config::FallowConfig::default().resolve(
            root.clone(),
            fallow_config::OutputFormat::Human,
            1,
            true,
            true,
            None,
        );
        let results = crate::test_config::analyze(config);

        let unresolved: Vec<(String, String)> = results
            .unresolved_imports
            .iter()
            .map(|finding| {
                let rel = finding
                    .import
                    .path
                    .strip_prefix(&root)
                    .unwrap_or(&finding.import.path)
                    .to_string_lossy()
                    .replace('\\', "/");
                (rel, finding.import.specifier.clone())
            })
            .collect();

        assert!(
            !unresolved
                .iter()
                .any(|(_, spec)| spec.starts_with("storybook/")),
            "Storybook 9 runtime subpaths should not be flagged as unresolved, found: {unresolved:?}"
        );
        assert!(
            unresolved.iter().any(|(path, spec)| {
                path == "apps/web/components/Card.stories.tsx"
                    && spec == "./missing-relative-helper"
            }),
            "broken relative import in a story must still be reported, found: {unresolved:?}"
        );
        assert!(
            unresolved.iter().any(|(path, spec)| {
                path == "apps/web/src/broken.ts" && spec == "./does-not-exist"
            }),
            "broken relative import outside Storybook must still be reported, found: {unresolved:?}"
        );

        let unlisted_storybook: Vec<_> = results
            .unlisted_dependencies
            .iter()
            .filter(|dep| dep.dep.package_name == "storybook")
            .collect();
        assert!(
            unlisted_storybook.is_empty(),
            "Storybook 9 runtime subpaths should not be flagged as unlisted dependencies, found: {unlisted_storybook:?}"
        );
    }

    #[test]
    fn storybook_v9_provided_subpaths_suppressed_as_unlisted_deps_without_node_modules() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical root");

        let write = |rel: &str, content: &str| {
            let path = root.join(rel);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("create parent dirs");
            }
            std::fs::write(path, content).expect("write fixture file");
        };

        write(
            "package.json",
            r#"{
                "name": "monorepo",
                "private": true,
                "workspaces": ["apps/*"],
                "devDependencies": {
                    "@storybook/react": "^9.0.0"
                }
            }"#,
        );
        write(
            "apps/storybook/package.json",
            r#"{ "name": "@repo/storybook", "private": true }"#,
        );
        write(
            "apps/storybook/.storybook/manager.ts",
            "import { addons } from 'storybook/manager-api';\nexport const cfg = addons;\n",
        );
        write(
            ".storybook/theme.ts",
            "import { create } from 'storybook/theming';\nexport const theme = create({ base: 'dark' });\n",
        );
        write(
            "apps/web/package.json",
            r#"{ "name": "@repo/web", "private": true }"#,
        );
        write(
            "apps/web/modules/ui/components/button/stories.tsx",
            "import { fn } from 'storybook/test';\nimport { useArgs } from 'storybook/preview-api';\nexport default { title: 'Button' };\nexport const Primary = { args: { onClick: fn(), useArgs } };\n",
        );
        write(
            "stories/InView.story.tsx",
            "import { action } from 'storybook/actions';\nexport default { title: 'InView' };\nexport const Basic = { args: { onChange: action('change') } };\n",
        );
        write(
            "apps/web/src/app.ts",
            "import { fn } from 'storybook/test';\nexport const leaked = fn;\n",
        );

        let config = fallow_config::FallowConfig::default().resolve(
            root.clone(),
            fallow_config::OutputFormat::Human,
            1,
            true,
            true,
            None,
        );
        let results = crate::test_config::analyze(config);

        let unlisted_sites: Vec<String> = results
            .unlisted_dependencies
            .iter()
            .filter(|dep| dep.dep.package_name == "storybook")
            .flat_map(|dep| dep.dep.imported_from.iter())
            .map(|site| {
                site.path
                    .strip_prefix(&root)
                    .unwrap_or(&site.path)
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();

        assert_eq!(
            unlisted_sites,
            vec!["apps/web/src/app.ts".to_string()],
            "only non-Storybook files should report unlisted storybook imports"
        );
    }

    #[test]
    fn orphan_stories_file_outside_main_globs_stays_unused() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical root");

        let write = |rel: &str, content: &str| {
            let path = root.join(rel);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("create parent dirs");
            }
            std::fs::write(path, content).expect("write fixture file");
        };

        write(
            "package.json",
            r#"{
                "name": "monorepo",
                "private": true,
                "workspaces": ["apps/*"],
                "devDependencies": {
                    "storybook": "^9.0.0",
                    "@storybook/react": "^9.0.0"
                }
            }"#,
        );
        write(
            "apps/storybook/package.json",
            r#"{ "name": "@repo/storybook", "private": true }"#,
        );
        write(
            "apps/storybook/.storybook/main.ts",
            r#"export default { stories: ["../src/**/*.stories.tsx"] };"#,
        );
        write(
            "apps/storybook/src/Button.stories.tsx",
            "export default { title: 'Button' };\nexport const Primary = {};\n",
        );
        write(
            "apps/web/package.json",
            r#"{ "name": "@repo/web", "private": true }"#,
        );
        write(
            "apps/web/src/orphan/stories.tsx",
            "export default { title: 'Orphan' };\nexport const Unused = {};\n",
        );
        write(
            "apps/web/src/orphan/Button.story.tsx",
            "export default { title: 'OrphanStory' };\nexport const Unused = {};\n",
        );

        let config = fallow_config::FallowConfig::default().resolve(
            root.clone(),
            fallow_config::OutputFormat::Human,
            1,
            true,
            true,
            None,
        );
        let results = crate::test_config::analyze(config);

        let unused_files: Vec<String> = results
            .unused_files
            .iter()
            .map(|f| {
                f.file
                    .path
                    .strip_prefix(&root)
                    .unwrap_or(&f.file.path)
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();

        assert!(
            unused_files.contains(&"apps/web/src/orphan/stories.tsx".to_string()),
            "orphan stories.tsx outside main.ts globs must stay reported as unused: {unused_files:?}"
        );
        assert!(
            unused_files.contains(&"apps/web/src/orphan/Button.story.tsx".to_string()),
            "orphan *.story.tsx outside main.ts globs must stay reported as unused: {unused_files:?}"
        );
        assert!(
            !unused_files.contains(&"apps/storybook/src/Button.stories.tsx".to_string()),
            "story matched by main.ts must stay an entry point: {unused_files:?}"
        );
    }

    #[test]
    fn main_config_stories_globs_build_provided_runtime_rules() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical root");

        let write = |rel: &str, content: &str| {
            let path = root.join(rel);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("create parent dirs");
            }
            std::fs::write(path, content).expect("write fixture file");
        };

        write(
            "package.json",
            r#"{
                "name": "monorepo",
                "private": true,
                "workspaces": ["apps/*"],
                "devDependencies": {
                    "@storybook/react": "^9.0.0"
                }
            }"#,
        );
        write(
            "apps/storybook/package.json",
            r#"{ "name": "storybook", "private": true, "devDependencies": { "@storybook/react": "^9.0.0" } }"#,
        );
        write(
            "apps/storybook/.storybook/main.ts",
            r#"export default {
                stories: [
                    "../../web/src/**/*.docs.@(ts|tsx)",
                    { directory: "../catalog", files: "**/!(*.dev).tsx" }
                ]
            };"#,
        );
        write(
            "apps/web/package.json",
            r#"{ "name": "@repo/web", "private": true }"#,
        );
        write(
            "apps/web/src/Button.docs.tsx",
            "import { fn } from 'storybook/test';\nexport default { title: 'Button' };\nexport const Demo = { args: { onClick: fn() } };\n",
        );
        write(
            "apps/web/src/app.ts",
            "import { fn } from 'storybook/test';\nexport const leaked = fn;\n",
        );
        write(
            "apps/storybook/catalog/Card.tsx",
            "import { action } from 'storybook/actions';\nexport default { title: 'Card' };\nexport const Basic = { args: { onClick: action('click') } };\n",
        );
        write(
            "apps/storybook/catalog/Scratch.dev.tsx",
            "import { action } from 'storybook/actions';\nexport const scratch = action;\n",
        );

        let config = fallow_config::FallowConfig::default().resolve(
            root.clone(),
            fallow_config::OutputFormat::Human,
            1,
            true,
            true,
            None,
        );
        let results = crate::test_config::analyze(config);

        let mut unresolved_storybook: Vec<String> = results
            .unresolved_imports
            .iter()
            .filter(|finding| finding.import.specifier.starts_with("storybook/"))
            .map(|finding| {
                finding
                    .import
                    .path
                    .strip_prefix(&root)
                    .unwrap_or(&finding.import.path)
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        unresolved_storybook.sort();

        assert_eq!(
            unresolved_storybook,
            vec![
                "apps/storybook/catalog/Scratch.dev.tsx".to_string(),
                "apps/web/src/app.ts".to_string(),
            ],
            "stories globs from main.ts must suppress matching files only, found: {unresolved_storybook:?}"
        );
    }
}
