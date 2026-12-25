//! The loader requests of webpack rules, which webpack, Rspack and Next.js
//! configs share.

use oxc_ast::ast::{Argument, ArrayExpression, ArrayExpressionElement, CallExpression, Expression};

use super::PluginResult;
use super::config_parser::{
    expression_to_path_string, expression_to_string, find_property, is_dirname_anchor,
    is_package_specifier,
};
use super::module_request::is_local_module_specifier;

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
            loader.value.get_inner_expression()
        }
        request => request,
    };
    loaders.extend(module_value(request));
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

/// The module request of a config value, without the `?` options. A
/// `path.resolve(__dirname, ...)` call gives a path relative to the config
/// directory. The graph follows a `require.resolve(...)` call, so that call
/// gives nothing here.
pub(super) fn module_value(value: &Expression<'_>) -> Option<String> {
    let request = match value {
        Expression::CallExpression(call) if is_module_resolve(&call.callee) => {
            expression_to_string(call.arguments.first()?.as_expression()?)?
        }
        Expression::CallExpression(call) => {
            if !is_path_call(call) {
                return None;
            }
            let path = expression_to_path_string(value)?;
            if is_local_module_specifier(&path) {
                path
            } else {
                format!("./{path}")
            }
        }
        _ => expression_to_string(value)?,
    };
    let request = request.split('?').next().unwrap_or_default();
    (!request.is_empty()).then(|| request.to_owned())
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
