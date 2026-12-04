//! Resolution of the config object behind a wrapper call, a conditional or a
//! top-level variable, as in `export default withSentryConfig(nextConfig, {})`.

use oxc_ast::ast::{BindingPattern, Expression, ObjectExpression, Program};

use super::{
    extract_object_from_arrow_function, extract_object_from_expression,
    extract_object_from_function, top_level_variable_declarations, unwrap_to_identifier_name,
};

/// Find a top-level variable declaration by name and extract its init as an object expression.
///
/// Handles `const config = { ... }`, `const config: Type = { ... }`,
/// and `const config = defineConfig({ ... })`.
pub(super) fn find_variable_init_object<'a>(
    program: &'a Program,
    name: &str,
) -> Option<&'a ObjectExpression<'a>> {
    for decl in top_level_variable_declarations(program) {
        for declarator in &decl.declarations {
            if let BindingPattern::BindingIdentifier(id) = &declarator.id
                && id.name == name
                && let Some(init) = &declarator.init
            {
                return extract_object_from_expression(init);
            }
        }
    }
    None
}

/// Resolve a config object that is passed as a NAMED CONST to a wrapper call:
/// `export default withMDX(nextConfig)`, `module.exports = createJestConfig(cfg)`,
/// nested `withMDX(withFoo(nextConfig))`, and curried `compose(...)(nextConfig)`.
/// This is the call-argument analog of the bare `export default config` identifier
/// resolution already done via [`unwrap_to_identifier_name`] +
/// [`find_variable_init_object`]; it lets the official `@next/mdx` /
/// `withSentry(nextConfig)` / `next-compose-plugins` idioms resolve so their
/// `pageExtensions` / plugin config is extracted instead of silently dropped.
///
/// Returns the first argument (scanning nested wrapper calls) that resolves to a
/// local `const NAME = { ... }`. Inline object and callback arguments are handled
/// by [`resolve_call_config_object`], which the caller tries first.
pub(super) fn resolve_wrapped_config_object<'a>(
    program: &'a Program,
    expr: &'a Expression<'a>,
) -> Option<&'a ObjectExpression<'a>> {
    let Expression::CallExpression(call) = expr.get_inner_expression() else {
        return None;
    };
    for arg in &call.arguments {
        let Some(arg_expr) = arg.as_expression() else {
            continue;
        };
        if let Some(name) = unwrap_to_identifier_name(arg_expr)
            && let Some(obj) = find_variable_init_object(program, name)
        {
            return Some(obj);
        }
        if let Some(obj) = resolve_wrapped_config_object(program, arg_expr) {
            return Some(obj);
        }
    }
    None
}

/// Maximum wrapper nesting resolved by [`resolve_call_config_object`].
///
/// Covers the shapes seen in the wild (`defineConfig(mergeConfig(base, defineConfig({..})))`)
/// while keeping a hand-written config from driving unbounded recursion.
pub(super) const MAX_CONFIG_WRAPPER_DEPTH: u8 = 3;

/// Resolve the config object carried by a wrapper call, giving each argument the
/// full resolution chain in source order.
///
/// Config wrappers take the config first and their own options after it, as in
/// `withSentryConfig(nextConfig, { org, project })` or
/// `mergeConfig(viteConfig, defineConfig({ test }))`. Scanning the whole argument
/// list for the first object literal therefore picks up the wrapper's options
/// object whenever the config itself arrives as an identifier or a nested call,
/// silently reading the wrong object. Resolving argument by argument, chain-first,
/// keeps the config's own position winning.
pub(super) fn resolve_call_config_object<'a>(
    program: &'a Program,
    expr: &'a Expression<'a>,
    depth: u8,
) -> Option<&'a ObjectExpression<'a>> {
    if depth == 0 {
        return None;
    }
    let call = match expr.get_inner_expression() {
        Expression::CallExpression(call) => call,
        Expression::ConditionalExpression(_) => {
            return resolve_config_argument(program, expr, depth);
        }
        _ => return None,
    };

    call.arguments
        .iter()
        .filter_map(oxc_ast::ast::Argument::as_expression)
        .find_map(|arg| resolve_config_argument(program, arg, depth))
}

/// Resolve one wrapper argument to the object it stands for.
///
/// A conditional such as `isDev ? nextConfig : withSentryConfig(nextConfig)`
/// resolves to its first branch that gives an object, in source order, as a
/// config callback with a `return` in each branch does.
pub(super) fn resolve_config_argument<'a>(
    program: &'a Program,
    expr: &'a Expression<'a>,
    depth: u8,
) -> Option<&'a ObjectExpression<'a>> {
    match expr.get_inner_expression() {
        Expression::ObjectExpression(obj) => Some(obj),
        Expression::ArrowFunctionExpression(arrow) => extract_object_from_arrow_function(arrow),
        Expression::FunctionExpression(func) => extract_object_from_function(func),
        Expression::ConditionalExpression(conditional) => {
            resolve_config_argument(program, &conditional.consequent, depth)
                .or_else(|| resolve_config_argument(program, &conditional.alternate, depth))
        }
        Expression::CallExpression(_) => resolve_call_config_object(program, expr, depth - 1),
        inner => unwrap_to_identifier_name(inner)
            .and_then(|name| find_variable_init_object(program, name)),
    }
}
