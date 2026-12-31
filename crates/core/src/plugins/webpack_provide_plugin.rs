//! The modules that `ProvidePlugin` loads for a free variable, such as
//! `{ $: 'jquery' }`. webpack and Rspack configs take the same argument.

use std::path::Path;

use oxc_ast::ast::{Argument, Expression, NewExpression, ObjectPropertyKind, Program};
use oxc_ast_visit::{Visit, walk};

use super::super::PluginResult;
use super::super::config_parser::{
    ParsedConfigAst, expression_to_string, find_variable_init_expression,
};
use super::super::module_request::is_local_module_specifier;
use super::super::nextjs_modules::credit_module;
use super::super::paraglide::node_modules_package;
use super::super::webpack_rules::{
    array_expressions, request_value, value_branches, without_query,
};

const PROVIDE_PLUGIN: &str = "ProvidePlugin";

/// The number of constants that the definitions can pass through.
const MAX_CONSTANT_HOPS: u8 = 4;

/// Credit each module that a `ProvidePlugin` call of the config names: the
/// package, or the file of a path that starts at `__dirname`. A call is read
/// wherever it sits, because a config can push the plugin under a condition.
///
/// The named export of a file is an entry export credit, not a `used_exports`
/// rule. Such a rule reports the other exports of an entry point, and the file
/// can also be a webpack entry or the public entry of the package.
pub(in crate::plugins) fn add_provided_modules(
    result: &mut PluginResult,
    ast: &ParsedConfigAst<'_, '_>,
    root: &Path,
) {
    let provided = ast
        .read(|program| {
            let mut calls = ProvideCalls {
                program,
                provided: Vec::new(),
            };
            calls.visit_program(program);
            Some(calls.provided)
        })
        .unwrap_or_default();
    let config_dir = ast.path.parent().unwrap_or_else(|| Path::new(""));
    for Provided {
        request,
        export,
        from_config,
    } in &provided
    {
        // A request can name inline loaders: `loader?options!module`.
        let mut parts = request.split('!').rev();
        let module = parts.next().and_then(without_query);
        // The `-!` prefix of a request leaves a `-`, which names no loader.
        let loaders = parts
            .filter(|loader| *loader != "-")
            .filter_map(without_query)
            .map(|loader| (loader, "default"));
        let module = module.map(|module| (module, export.as_str()));
        for (module, export) in loaders.chain(module) {
            match node_modules_package(&module) {
                Some(package) => result.referenced_dependencies.push(package),
                // webpack resolves a relative request from each module that
                // uses the variable, and the config does not name that module.
                None if is_local_module_specifier(&module) && !from_config => {}
                None => credit_module(result, config_dir, root, &module, &[export]),
            }
        }
    }
}

/// One value of a definition.
struct Provided {
    /// The module request as written.
    request: String,
    /// The export that fills the variable, or `*` for the whole module.
    export: String,
    /// The request is a path that the config builds, such as
    /// `path.resolve(__dirname, "a.js")`.
    from_config: bool,
}

/// The `ProvidePlugin` calls of one file.
struct ProvideCalls<'p> {
    program: &'p Program<'p>,
    provided: Vec<Provided>,
}

impl ProvideCalls<'_> {
    /// Read the argument of a call: an object, or a constant of the file that
    /// holds one.
    fn read_definitions(&mut self, definitions: &Expression<'_>, hops: u8) {
        for definitions in value_branches(definitions) {
            match definitions {
                Expression::ObjectExpression(object) => {
                    for property in &object.properties {
                        match property {
                            ObjectPropertyKind::ObjectProperty(property) => {
                                self.read_value(&property.value);
                            }
                            ObjectPropertyKind::SpreadProperty(spread) => {
                                self.read_definitions(&spread.argument, hops);
                            }
                            // A method names no module.
                            ObjectPropertyKind::MethodProperty(_) => {}
                        }
                    }
                }
                Expression::Identifier(name) if hops > 0 => {
                    if let Some(constant) = find_variable_init_expression(self.program, &name.name)
                    {
                        self.read_definitions(constant, hops - 1);
                    }
                }
                _ => {}
            }
        }
    }

    /// Read one value: a request, or an array of a request and the names that
    /// lead to one export of it.
    fn read_value(&mut self, value: &Expression<'_>) {
        for value in value_branches(value) {
            let (request, export) = match value {
                Expression::ArrayExpression(path) => {
                    let mut items = array_expressions(path);
                    (items.next(), items.next().and_then(expression_to_string))
                }
                request => (Some(request), None),
            };
            let export = export.unwrap_or_else(|| "*".to_owned());
            for value in request.into_iter().flat_map(value_branches) {
                if let Some(request) = request_value(value) {
                    self.provided.push(Provided {
                        request,
                        export: export.clone(),
                        from_config: matches!(value, Expression::CallExpression(_)),
                    });
                }
            }
        }
    }
}

impl<'a> Visit<'a> for ProvideCalls<'_> {
    fn visit_new_expression(&mut self, call: &NewExpression<'a>) {
        // `new ProvidePlugin(...)`, also as a member of `webpack` or `rspack`.
        let is_provide_plugin = match call.callee.get_inner_expression() {
            Expression::Identifier(name) => name.name == PROVIDE_PLUGIN,
            Expression::StaticMemberExpression(member) => member.property.name == PROVIDE_PLUGIN,
            _ => false,
        };
        if is_provide_plugin
            && let Some(definitions) = call.arguments.first().and_then(Argument::as_expression)
        {
            self.read_definitions(definitions, MAX_CONSTANT_HOPS);
        }
        walk::walk_new_expression(self, call);
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::super::super::{Plugin, PluginResult, UsedExportRule};
    use super::super::super::{rspack::RspackPlugin, webpack::WebpackPlugin};

    fn read(plugin: &dyn Plugin, source: &str) -> PluginResult {
        plugin.resolve_fixture(
            Path::new("/project/webpack.config.js"),
            source,
            Path::new("/project"),
        )
    }

    fn packages(plugin: &dyn Plugin, source: &str) -> Vec<String> {
        let mut packages = read(plugin, source).referenced_dependencies;
        packages.retain(|package| {
            !["webpack", "webpack-merge", "@rspack/core"].contains(&package.as_str())
        });
        packages.sort_unstable();
        packages.dedup();
        packages
    }

    #[test]
    fn credits_the_package_of_each_provided_module() {
        let source = r#"
            const webpack = require("webpack");
            module.exports = {
                plugins: [
                    new webpack.ProvidePlugin({
                        $: "jquery",
                        "window.jQuery": "jquery",
                        Buffer: ["buffer", "Buffer"],
                        process: "process/browser",
                        Vue: ["vue/dist/vue.esm.js", "default"],
                    }),
                ],
            };
        "#;
        for plugin in [&WebpackPlugin as &dyn Plugin, &RspackPlugin] {
            assert_eq!(
                packages(plugin, source),
                ["buffer", "jquery", "process", "vue"],
                "{}",
                plugin.name()
            );
        }
    }

    #[test]
    fn reads_a_call_wherever_it_sits() {
        for source in [
            r#"const { ProvidePlugin } = require("webpack");
               module.exports = { plugins: [new ProvidePlugin({ $: "jquery" })] };"#,
            r#"import { rspack } from "@rspack/core";
               const { ProvidePlugin } = rspack;
               export default { plugins: [new ProvidePlugin({ $: "jquery" })] };"#,
            r#"const webpack = require("webpack");
               module.exports = (env) => {
                   const config = { plugins: [] };
                   if (env.legacy) {
                       config.plugins.push(new webpack.ProvidePlugin({ $: "jquery" }));
                   }
                   return config;
               };"#,
            r#"const webpack = require("webpack");
               const { merge } = require("webpack-merge");
               module.exports = merge({}, {
                   plugins: [new webpack.ProvidePlugin({ $: "jquery" })],
               });"#,
            r#"const webpack = require("webpack");
               const shims = { $: "jquery" };
               module.exports = { plugins: [new webpack.ProvidePlugin({ ...shims })] };"#,
        ] {
            let found = packages(&WebpackPlugin, source);
            assert!(found.contains(&"jquery".to_string()), "{source}: {found:?}");
        }
    }

    #[test]
    fn reads_a_constant_and_each_branch_of_a_condition() {
        for source in [
            r#"const shims = { $: "jquery", _: "lodash" };
               module.exports = { plugins: [new webpack.ProvidePlugin(shims)] };"#,
            r#"const all = { $: "jquery", _: "lodash" };
               const shims = all;
               module.exports = { plugins: [new webpack.ProvidePlugin(shims)] };"#,
            r#"module.exports = { plugins: [
                   new webpack.ProvidePlugin({ $: small ? "jquery" : "lodash" }),
               ] };"#,
            r#"module.exports = { plugins: [
                   new webpack.ProvidePlugin({ $: [small ? "jquery" : "lodash", "fn"] }),
               ] };"#,
            r#"module.exports = { plugins: [
                   new webpack.ProvidePlugin({ ...(legacy && { $: "jquery", _: "lodash" }) }),
               ] };"#,
            r#"module.exports = { plugins: [
                   new webpack.ProvidePlugin(legacy ? { $: "jquery" } : { _: "lodash" }),
               ] };"#,
        ] {
            assert_eq!(
                packages(&WebpackPlugin, source),
                ["jquery", "lodash"],
                "{source}"
            );
        }
    }

    #[test]
    fn credits_each_inline_loader_and_the_module() {
        let source = r#"
            module.exports = { plugins: [new webpack.ProvidePlugin({
                fetch: "imports-loader?this=>global!exports-loader?global.fetch!whatwg-fetch",
                Promise: "-!exports-loader?Promise!es6-promise",
            })] };
        "#;
        assert_eq!(
            packages(&WebpackPlugin, source),
            [
                "es6-promise",
                "exports-loader",
                "imports-loader",
                "whatwg-fetch"
            ]
        );
    }

    #[test]
    fn a_local_file_gets_an_entry_credit_for_the_export_that_the_value_names() {
        let source = r#"
            const path = require("path");
            module.exports = { plugins: [new webpack.ProvidePlugin({
                a: [path.resolve(__dirname, "src/a.js"), "one", "deep"],
                b: path.resolve(__dirname, "src/b.js"),
            })] };
        "#;
        let result = read(&WebpackPlugin, source);
        let rules = |rules: &[UsedExportRule]| -> Vec<(String, Vec<String>)> {
            rules
                .iter()
                .map(|rule| (rule.path.pattern.clone(), rule.exports.clone()))
                .collect()
        };
        let one = ("src/a.js".to_owned(), vec!["one".to_owned()]);
        let whole = ("src/b.js".to_owned(), vec!["*".to_owned()]);
        assert_eq!(rules(&result.entry_export_credits), [one, whole]);
        // A `used_exports` rule would report the public exports of a file that is
        // also an entry of the package.
        assert!(result.used_exports.is_empty());
    }

    #[test]
    fn a_path_from_dirname_names_a_file_and_a_node_modules_path_names_its_package() {
        let source = r#"
            const path = require("path");
            const webpack = require("webpack");
            module.exports = {
                plugins: [
                    new webpack.ProvidePlugin({
                        a: "./src/shims/a.js",
                        b: [path.resolve(__dirname, "src/shims/b"), "b"],
                        Vue: path.resolve(__dirname, "node_modules/vue/dist/vue.esm.js"),
                    }),
                ],
            };
        "#;
        let result = read(&WebpackPlugin, source);
        assert_eq!(result.setup_files, [PathBuf::from("/project/src/shims/b")]);
        assert_eq!(packages(&WebpackPlugin, source), ["vue"]);
    }

    #[test]
    fn other_plugins_and_unread_values_give_no_credit() {
        let source = r#"
            const webpack = require("webpack");
            module.exports = {
                plugins: [
                    new webpack.DefinePlugin({ NAME: "jquery" }),
                    new OtherPlugin({ $: "zepto" }),
                    new webpack.ProvidePlugin({ $: process.env.LIB, _: ["", "map"] }),
                    new webpack.ProvidePlugin(unknown),
                    new webpack.ProvidePlugin({ $: legacy && process.env.LIB }),
                ],
            };
        "#;
        for plugin in [&WebpackPlugin as &dyn Plugin, &RspackPlugin] {
            let result = read(plugin, source);
            assert!(result.setup_files.is_empty(), "{:?}", result.setup_files);
            let found = packages(plugin, source);
            assert!(found.is_empty(), "{found:?}");
        }
    }
}
