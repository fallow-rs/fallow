//! The modules that a Jest transformer loads for its own options.
//!
//! A `transform` value can be a `[transformer, options]` pair, and the older
//! `globals["ts-jest"]` object holds the same options for `ts-jest`.
//! `babel-jest` gets Babel options, `ts-jest` gets `babelConfig` and
//! `astTransformers`, and `@swc/jest` gets the options of a `.swcrc` file.

use std::path::{Path, PathBuf};

use oxc_ast::ast::{Argument, Expression, ObjectExpression, ObjectPropertyKind, Program};

use super::super::super::PluginResult;
use super::super::super::config_modules::credit_module;
use super::super::super::config_parser::{
    array_expression, collect_shallow_path_values, config_string_package_name,
    expression_to_string, get_nested_expression, object_expression, property_expr, property_object,
};
use super::super::super::module_request::{push_local_module, resolve_local_module};
use super::super::super::webpack_rules::{array_expressions, value_branches};
use super::ROOT_DIR_TOKEN;

/// `jest-preset-angular` passes its options on to `ts-jest`.
const TS_JEST_TRANSFORMERS: &[&str] = &["ts-jest", "jest-preset-angular"];

/// The lists of custom TypeScript transformers in the `ts-jest` options.
const AST_TRANSFORMER_LISTS: &[&str] = &["before", "after", "afterDeclarations"];

/// The config that holds the options, and the directories of its paths.
pub(super) struct Site<'a> {
    pub(super) program: &'a Program<'a>,
    pub(super) config_path: &'a Path,
    /// `ts-jest` resolves a relative path against the working directory, not
    /// against `<rootDir>`.
    pub(super) cwd: &'a Path,
    pub(super) root_dirs: &'a [PathBuf],
}

/// Credit the modules that the transformer options of `config` name.
pub(super) fn credit(config: &ObjectExpression<'_>, site: &Site<'_>, result: &mut PluginResult) {
    if let Some(options) =
        property_object(config, "globals").and_then(|globals| property_object(globals, "ts-jest"))
    {
        credit_ts_jest_options(options, site, result);
    }
    let Some(transform) = property_object(config, "transform") else {
        return;
    };
    for property in &transform.properties {
        if let ObjectPropertyKind::ObjectProperty(property) = property {
            for pair in value_branches(&property.value) {
                credit_pair(pair, site, result);
            }
        }
    }
}

/// Read one `[transformer, options]` pair.
fn credit_pair(pair: &Expression<'_>, site: &Site<'_>, result: &mut PluginResult) {
    let Some(pair) = array_expression(pair) else {
        return;
    };
    let mut items = array_expressions(pair);
    let (Some(transformer), Some(options)) = (items.next(), items.next()) else {
        return;
    };
    let Some(transformer) = transformer_package(transformer) else {
        return;
    };
    for options in value_branches(options)
        .into_iter()
        .filter_map(object_expression)
    {
        if transformer == "babel-jest" {
            credit_babel_options(options, result);
        } else if transformer == "@swc/jest" {
            credit_swc_options(options, result);
        } else if TS_JEST_TRANSFORMERS.contains(&transformer.as_str()) {
            credit_ts_jest_options(options, site, result);
        }
    }
}

/// The package of a transformer, also as the argument of `require.resolve`.
fn transformer_package(transformer: &Expression<'_>) -> Option<String> {
    let request = match transformer {
        Expression::CallExpression(call) => {
            expression_to_string(call.arguments.first().and_then(Argument::as_expression)?)?
        }
        request => expression_to_string(request)?,
    };
    let specifier = installed_specifier(&request).unwrap_or(&request);
    Some(crate::resolve::extract_package_name(specifier))
}

/// The specifier in a path into `node_modules`, such as
/// `<rootDir>/node_modules/babel-jest`.
fn installed_specifier(path: &str) -> Option<&str> {
    path.rsplit_once("node_modules/")
        .map(|(_, specifier)| specifier)
}

fn credit_babel_options(options: &ObjectExpression<'_>, result: &mut PluginResult) {
    result
        .referenced_dependencies
        .extend(fallow_extract::collect_babel_options_packages(options));
}

fn credit_ts_jest_options(
    options: &ObjectExpression<'_>,
    site: &Site<'_>,
    result: &mut PluginResult,
) {
    if let Some(babel) = property_object(options, "babelConfig") {
        credit_babel_options(babel, result);
    }
    let Some(transformers) = property_object(options, "astTransformers") else {
        return;
    };
    for list in AST_TRANSFORMER_LISTS {
        let Some(list) = property_expr(transformers, list) else {
            continue;
        };
        for entry in list_items(list) {
            // An entry is a module, or an object with the module as its `path`.
            let module =
                object_expression(entry).map_or(Some(entry), |entry| property_expr(entry, "path"));
            let Some(module) = module else {
                continue;
            };
            for module in collect_shallow_path_values(module, site.program, site.config_path) {
                credit_ast_transformer(&module, site, result);
            }
        }
    }
}

/// `ts-jest` looks for a package first, and then for a file in `cwd`.
fn credit_ast_transformer(module: &str, site: &Site<'_>, result: &mut PluginResult) {
    let module = installed_specifier(module).unwrap_or(module);
    if let Some(relative) = module.strip_prefix(ROOT_DIR_TOKEN) {
        for dir in site.root_dirs {
            push_local_module(result, dir, relative.trim_start_matches(['/', '\\']));
        }
        return;
    }
    credit_module(result, site.cwd, module);
    let path = resolve_local_module(site.cwd, module);
    if crate::discover::project_read::is_probed_file_if_cached(&path) {
        push_local_module(result, site.cwd, module);
    }
}

/// SWC loads the package at the head of each `[name, options]` plugin pair,
/// and its output imports `@swc/helpers` with `externalHelpers`.
fn credit_swc_options(options: &ObjectExpression<'_>, result: &mut PluginResult) {
    if let Some(plugins) = get_nested_expression(options, &["jsc", "experimental", "plugins"]) {
        for plugin in list_items(plugins) {
            let package = array_expression(plugin)
                .and_then(|pair| array_expressions(pair).next())
                .and_then(expression_to_string)
                .and_then(|name| config_string_package_name(&name));
            result.referenced_dependencies.extend(package);
        }
    }
    if let Some(Expression::BooleanLiteral(helpers)) =
        get_nested_expression(options, &["jsc", "externalHelpers"])
        && helpers.value
    {
        result
            .referenced_dependencies
            .push("@swc/helpers".to_owned());
    }
}

/// The items of a list. A condition can select the list or one item.
fn list_items<'a>(list: &'a Expression<'a>) -> Vec<&'a Expression<'a>> {
    value_branches(list)
        .into_iter()
        .filter_map(array_expression)
        .flat_map(array_expressions)
        .flat_map(value_branches)
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::super::JestPlugin;
    use crate::plugins::{Plugin, PluginResult};

    fn resolve_in(root: &Path, file: &str, source: &str) -> PluginResult {
        JestPlugin.resolve_fixture(&root.join(file), source, root)
    }

    fn resolve(file: &str, source: &str) -> PluginResult {
        resolve_in(Path::new("/project"), file, source)
    }

    fn packages(config: &str) -> Vec<String> {
        resolve("jest.config.js", &format!("module.exports = {config};")).referenced_dependencies
    }

    #[test]
    fn babel_jest_options_name_presets_and_plugins() {
        let options = r#"{
            presets: [["@babel/env", { targets: { node: "current" } }]],
            plugins: ["@babel/plugin-transform-modules-commonjs"],
            env: { test: { plugins: ["istanbul"] } },
        }"#;
        for transform in [
            format!(r#"["babel-jest", {options}]"#),
            format!(r#"[require.resolve("babel-jest"), {options}]"#),
            format!(r#"["<rootDir>/node_modules/babel-jest", {options}]"#),
            format!(r#"["babel-jest", ci ? {options} : {{}}]"#),
            format!(r#"ci ? ["babel-jest", {options}] : "babel-jest""#),
        ] {
            for config in [
                format!(r#"{{ transform: {{ "\\.js$": {transform} }} }}"#),
                format!(r#"{{ projects: [{{ transform: {{ "\\.js$": {transform} }} }}] }}"#),
            ] {
                let mut found = packages(&config);
                found.retain(|package| package != "babel-jest");
                assert_eq!(
                    found,
                    [
                        "@babel/preset-env",
                        "@babel/plugin-transform-modules-commonjs",
                        "babel-plugin-istanbul",
                    ],
                    "{config}"
                );
            }
        }
    }

    #[test]
    fn options_can_come_from_a_constant_or_from_package_json() {
        let constant = resolve(
            "jest.config.js",
            r#"const babel = { presets: ["@babel/preset-env"] };
            module.exports = { transform: { "\\.js$": ["babel-jest", babel] } };"#,
        );
        let manifest = resolve(
            "package.json",
            r#"{ "jest": { "transform": { "\\.js$": ["babel-jest", { "presets": ["@babel/preset-env"] }] } } }"#,
        );
        for result in [constant, manifest] {
            assert_eq!(
                result.referenced_dependencies,
                ["babel-jest", "@babel/preset-env"]
            );
        }
    }

    #[test]
    fn ts_jest_options_name_babel_packages_and_ast_transformers() {
        let options = r#"{
            babelConfig: { presets: ["@babel/preset-react"] },
            astTransformers: {
                before: [
                    "ts-jest-keys-transformer",
                    { path: "node_modules/ts-jest-mock-import-meta", options: {} },
                    "<rootDir>/node_modules/@scope/path/index.js",
                ],
                after: ci ? [ci && "ts-jest-ci"] : [],
                afterDeclarations: ["@scope/declarations/transformer"],
            },
        }"#;
        for config in [
            format!(r#"{{ transform: {{ "\\.ts$": ["ts-jest", {options}] }} }}"#),
            format!(r#"{{ transform: {{ "\\.ts$": ["jest-preset-angular", {options}] }} }}"#),
            format!(r#"{{ globals: {{ "ts-jest": {options} }} }}"#),
        ] {
            let mut found = packages(&config);
            found.retain(|package| package != "ts-jest" && package != "jest-preset-angular");
            assert_eq!(
                found,
                [
                    "@babel/preset-react",
                    "ts-jest-keys-transformer",
                    "ts-jest-mock-import-meta",
                    "@scope/path",
                    "ts-jest-ci",
                    "@scope/declarations",
                ],
                "{config}"
            );
        }
    }

    /// `ts-jest` resolves a relative path against the working directory and
    /// replaces only the `<rootDir>` token with the root directory.
    #[test]
    fn local_ast_transformers_are_used_files() {
        // An absolute path on each platform, as `/project` is not on Windows.
        let root = std::env::temp_dir().join("fallow-jest-transform-options");
        let transform = r#"transform: { "\\.ts$": ["ts-jest", { astTransformers: {
            before: ["./jest/relative.js", { path: "<rootDir>/token.js" }],
            after: [path.join(__dirname, "joined.js")],
        } }] }"#;
        for config in [
            format!(r#"{{ rootDir: "../src", {transform} }}"#),
            format!(r#"{{ projects: [{{ rootDir: "../src", {transform} }}] }}"#),
        ] {
            let result = resolve_in(
                &root,
                "config/jest.config.js",
                &format!(r#"const path = require("node:path"); module.exports = {config};"#),
            );
            assert_eq!(
                result.setup_files,
                ["jest/relative.js", "src/token.js", "config/joined.js"]
                    .map(|file| root.join(file)),
                "{config}"
            );
        }
    }

    #[test]
    fn swc_jest_options_name_the_swc_plugins_and_helpers() {
        assert_eq!(
            packages(
                r#"{ transform: { "\\.ts$": ["@swc/jest", { jsc: {
                    externalHelpers: true,
                    experimental: { plugins: [["@swc-contrib/mut-cjs-exports", { a: "option" }]] },
                } }] } }"#
            ),
            ["@swc/jest", "@swc-contrib/mut-cjs-exports", "@swc/helpers"]
        );
    }

    #[test]
    fn options_of_another_transformer_name_no_package() {
        assert_eq!(
            packages(
                r#"{
                    transform: {
                        "\\.vue$": ["@vue/vue3-jest", { presets: ["one"], plugins: ["two"] }],
                        "\\.js$": ["babel-jest", { sourceMaps: "inline", presets: ["./preset.js"] }],
                    },
                    globals: { "other": { astTransformers: { before: ["three"] } } },
                }"#
            ),
            ["@vue/vue3-jest", "babel-jest"]
        );
    }
}
