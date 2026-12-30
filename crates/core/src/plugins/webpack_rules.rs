//! The modules that webpack rules load: the loader requests, and the Babel
//! presets and plugins that the `babel-loader` options name. webpack, Rspack
//! and Next.js configs share this format.

use oxc_ast::ast::{
    Argument, ArrayExpression, ArrayExpressionElement, CallExpression, Expression, LogicalOperator,
    ObjectExpression,
};

use super::PluginResult;
use super::config_parser::{
    expression_to_path_string, expression_to_string, find_property, is_dirname_anchor,
    is_package_specifier, object_expression, property_expr,
};
use super::module_request::is_local_module_specifier;

/// The loader whose `options` are Babel options.
const BABEL_LOADER: &str = "babel-loader";

/// Read each rule of a `module.rules` or `oneOf` list.
pub(super) fn collect_rules(rules: &Expression<'_>, loaders: &mut Vec<String>) {
    if let Expression::ArrayExpression(rules) = rules.get_inner_expression() {
        for rule in array_expressions(rules) {
            collect_rule(rule, loaders);
        }
    }
}

/// Read one rule: the `use` and `loader` values, and the nested `oneOf` and
/// `rules` lists.
pub(super) fn collect_rule(rule: &Expression<'_>, loaders: &mut Vec<String>) {
    let Expression::ObjectExpression(rule) = rule.get_inner_expression() else {
        return;
    };
    for key in ["use", "loader"] {
        if let Some(property) = find_property(rule, key) {
            collect_use(&property.value, loaders);
        }
    }
    // webpack reads the `options` of a rule only next to its `loader`.
    if let Some(loader) = find_property(rule, "loader") {
        collect_babel_options(&loader.value, rule, loaders);
    }
    for key in ["oneOf", "rules"] {
        if let Some(property) = find_property(rule, key) {
            collect_rules(&property.value, loaders);
        }
    }
}

/// Read a `use` value: one loader, or a list of loaders.
pub(super) fn collect_use(value: &Expression<'_>, loaders: &mut Vec<String>) {
    match value.get_inner_expression() {
        Expression::ArrayExpression(items) => {
            for item in array_expressions(items) {
                collect_loader(item, loaders);
            }
        }
        item => collect_loader(item, loaders),
    }
}

/// Read one loader: a request, or an object with a `loader` request.
pub(super) fn collect_loader(item: &Expression<'_>, loaders: &mut Vec<String>) {
    let request = match item {
        Expression::ObjectExpression(object) => {
            let Some(loader) = find_property(object, "loader") else {
                return;
            };
            collect_babel_options(&loader.value, object, loaders);
            loader.value.get_inner_expression()
        }
        request => request,
    };
    loaders.extend(module_value(request));
}

/// Read the presets and plugins that Babel loads for the `options` of a
/// `babel-loader`. `owner` is the object that holds both keys.
fn collect_babel_options(
    loader: &Expression<'_>,
    owner: &ObjectExpression<'_>,
    modules: &mut Vec<String>,
) {
    if !is_babel_loader(loader) {
        return;
    }
    // webpack 4 and earlier also take the options from `query`.
    let Some(options) = property_expr(owner, "options").or_else(|| property_expr(owner, "query"))
    else {
        return;
    };
    for options in value_branches(options)
        .into_iter()
        .filter_map(object_expression)
    {
        modules.extend(fallow_extract::collect_babel_options_packages(options));
    }
}

/// The values that `value` can have: both branches of `a ? b : c`, `a || b`
/// and `a ?? b`, the right side of `a && b`, or else `value` itself.
pub(super) fn value_branches<'e, 'a>(value: &'e Expression<'a>) -> Vec<&'e Expression<'a>> {
    match value.get_inner_expression() {
        Expression::ConditionalExpression(conditional) => {
            [&conditional.consequent, &conditional.alternate]
                .into_iter()
                .flat_map(value_branches)
                .collect()
        }
        // A falsy `a` names nothing, so only `b` can.
        Expression::LogicalExpression(logical) if logical.operator == LogicalOperator::And => {
            value_branches(&logical.right)
        }
        Expression::LogicalExpression(logical) => [&logical.left, &logical.right]
            .into_iter()
            .flat_map(value_branches)
            .collect(),
        value => vec![value],
    }
}

/// Whether a `loader` value names `babel-loader`, as a request or as the
/// argument of `require.resolve`.
fn is_babel_loader(loader: &Expression<'_>) -> bool {
    let request = match loader.get_inner_expression() {
        Expression::CallExpression(call) => {
            call.arguments.first().and_then(Argument::as_expression)
        }
        request => Some(request),
    };
    request
        .and_then(expression_to_string)
        .is_some_and(|request| request.split('?').next() == Some(BABEL_LOADER))
}

/// The element expressions of an array, without parentheses and TypeScript
/// casts. A spread element is left out.
pub(super) fn array_expressions<'a>(
    array: &'a ArrayExpression<'a>,
) -> impl Iterator<Item = &'a Expression<'a>> {
    array
        .elements
        .iter()
        .filter_map(ArrayExpressionElement::as_expression)
        .map(Expression::get_inner_expression)
}

/// Credit the package of a loader request. A path names a file, so it gives no
/// package.
pub(super) fn credit_loader_package(result: &mut PluginResult, loader: &str) {
    if is_package_specifier(loader) {
        result
            .referenced_dependencies
            .push(crate::resolve::extract_package_name(loader));
    }
}

/// The module request of a config value, without the `?` options.
pub(super) fn module_value(value: &Expression<'_>) -> Option<String> {
    request_value(value).and_then(|request| without_query(&request))
}

/// A request without its `?` options, unless nothing is left.
pub(super) fn without_query(request: &str) -> Option<String> {
    let request = request.split('?').next().unwrap_or_default();
    (!request.is_empty()).then(|| request.to_owned())
}

/// The request of a config value as written. A `path.resolve(__dirname, ...)`
/// call gives a path relative to the config directory. The graph follows a
/// `require.resolve(...)` call, so that call gives nothing here.
pub(super) fn request_value(value: &Expression<'_>) -> Option<String> {
    match value {
        Expression::CallExpression(call) if is_module_resolve(&call.callee) => {
            expression_to_string(call.arguments.first()?.as_expression()?)
        }
        Expression::CallExpression(call) => {
            if !is_path_call(call) {
                return None;
            }
            let path = expression_to_path_string(value)?;
            Some(if is_local_module_specifier(&path) {
                path
            } else {
                format!("./{path}")
            })
        }
        _ => expression_to_string(value),
    }
}

/// True for `import.meta.resolve` and `createRequire(...).resolve`, which
/// resolve a request as a module.
fn is_module_resolve(callee: &Expression<'_>) -> bool {
    let Expression::StaticMemberExpression(member) = callee else {
        return false;
    };
    member.property.name == "resolve"
        && match &member.object {
            Expression::ImportMeta(_) => true,
            Expression::CallExpression(call) => matches!(
                &call.callee,
                Expression::Identifier(name) if name.name == "createRequire"
            ),
            _ => false,
        }
}

/// Whether a call can join a path: a call of a plain function, a call on
/// `path`, or a call that starts at the directory of the config. Another
/// receiver, such as `require`, resolves something else.
fn is_path_call(call: &CallExpression<'_>) -> bool {
    match &call.callee {
        Expression::Identifier(_) => true,
        Expression::StaticMemberExpression(member) => {
            matches!(&member.object, Expression::Identifier(name) if name.name == "path")
                || call
                    .arguments
                    .first()
                    .and_then(Argument::as_expression)
                    .is_some_and(is_dirname_anchor)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::Plugin;
    use super::super::{rspack::RspackPlugin, webpack::WebpackPlugin};

    fn packages(plugin: &dyn Plugin, rules: &str) -> Vec<String> {
        let source = format!("module.exports = {{ module: {{ rules: [{rules}] }} }};");
        let mut packages = plugin
            .resolve_fixture(
                Path::new("/project/webpack.config.js"),
                &source,
                Path::new("/project"),
            )
            .referenced_dependencies;
        packages.sort_unstable();
        packages.dedup();
        packages
    }

    #[test]
    fn credits_the_presets_and_plugins_of_babel_loader_options() {
        let options = r#"{
            presets: [["@babel/env", { modules: false }], "@babel/preset-react"],
            plugins: ["@babel/transform-runtime", "macros"],
            env: { test: { plugins: ["istanbul"] } },
        }"#;
        for rules in [
            format!(r#"{{ use: {{ loader: "babel-loader", options: {options} }} }}"#),
            format!(
                r#"{{ use: ["thread-loader", {{ loader: "babel-loader", options: {options} }}] }}"#
            ),
            format!(r#"{{ loader: "babel-loader", options: {options} }}"#),
            // webpack 4 and earlier.
            format!(r#"{{ loader: "babel-loader", query: {options} }}"#),
            format!(r#"{{ use: {{ loader: "babel-loader", query: {options} }} }}"#),
            format!(r#"{{ loader: "babel-loader", options: prod ? {options} : {{}} }}"#),
            format!(r#"{{ loader: "babel-loader", options: prod && {options} }}"#),
            format!(r#"{{ loader: "babel-loader", options: custom || {options} }}"#),
            format!(
                r#"{{ oneOf: [{{ loader: require.resolve("babel-loader"), options: {options} }}] }}"#
            ),
        ] {
            for plugin in [&WebpackPlugin as &dyn Plugin, &RspackPlugin] {
                let mut found = packages(plugin, &rules);
                found.retain(|package| !package.ends_with("-loader"));
                assert_eq!(
                    found,
                    [
                        "@babel/plugin-transform-runtime",
                        "@babel/preset-env",
                        "@babel/preset-react",
                        "babel-plugin-istanbul",
                        "babel-plugin-macros",
                    ],
                    "{}: {rules}",
                    plugin.name()
                );
            }
        }
    }

    #[test]
    fn options_of_another_loader_name_no_babel_package() {
        for rules in [
            r#"{ use: { loader: "css-loader", options: { plugins: ["one"], presets: ["two"] } } }"#,
            r#"{ loader: "css-loader", options: { presets: ["two"] } }"#,
            r#"{ use: "babel-loader" }, { loader: "my-babel-loader", options: { presets: ["two"] } }"#,
            r#"{ loader: "babel-loader", options: { presets: ["./preset.js"] } }"#,
        ] {
            let found = packages(&WebpackPlugin, rules);
            assert!(
                found.iter().all(|package| package.ends_with("-loader")),
                "{rules}: {found:?}"
            );
        }
    }
}
