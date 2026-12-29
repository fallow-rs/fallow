//! Resolution of the config object behind a wrapper call, a conditional or a
//! top-level variable, as in `export default withSentryConfig(nextConfig, {})`.

use std::cell::Cell;

use oxc_ast::ast::{Declaration, Expression, Function, ObjectExpression, Program, Statement};

use super::{extract_object_from_arrow_function, extract_object_from_function, find_variable_init};

/// Unwrap TS annotations and return the identifier name if the expression resolves to one.
///
/// Handles `config`, `config satisfies Type`, `config as Type`.
pub(super) fn unwrap_to_identifier_name<'a>(expr: &'a Expression<'a>) -> Option<&'a str> {
    match expr {
        Expression::Identifier(id) => Some(&id.name),
        Expression::TSSatisfiesExpression(ts_sat) => unwrap_to_identifier_name(&ts_sat.expression),
        Expression::TSAsExpression(ts_as) => unwrap_to_identifier_name(&ts_as.expression),
        _ => None,
    }
}

/// Remove parentheses, TypeScript annotations and `await` around a value. A
/// config helper such as `defineVitestProject` returns a promise, and
/// `await` gives the config of that promise.
pub(super) fn awaited_expression<'a>(expr: &'a Expression<'a>) -> &'a Expression<'a> {
    let mut inner = expr.get_inner_expression();
    while let Expression::AwaitExpression(awaited) = inner {
        inner = awaited.argument.get_inner_expression();
    }
    inner
}

/// Resolve the init of the top-level variable `name` to the config object it
/// stands for, with the same chain as a wrapper argument.
///
/// Handles `const config = { ... }`, `const config = defineConfig({ ... })`,
/// `const config = withSentryConfig(nextConfig, { ... })` and
/// `const config = isDev ? nextConfig : withPlugin(nextConfig)`. The init
/// resolves as a direct export does, because its nesting does not depend on
/// where the variable is used. The name of a function declaration resolves to
/// the object that the function returns. Each name that is found spends one hop of
/// `budget`, so `const a = b; const b = a` stops.
pub(super) fn find_variable_init_object<'a>(
    program: &'a Program,
    name: &str,
    budget: WrapperBudget,
) -> Option<&'a ObjectExpression<'a>> {
    // Each search reads the program, so none starts without a hop.
    if budget.hops.get() == 0 {
        return None;
    }
    let init = find_variable_init(program, name);
    let function = match init {
        Some(_) => None,
        None => Some(find_function_declaration(program, name)?),
    };
    budget.hops.set(budget.hops.get().saturating_sub(1));
    let Some(init) = init else {
        return function.and_then(extract_object_from_function);
    };
    let budget = WrapperBudget {
        depth: MAX_CONFIG_WRAPPER_DEPTH,
        ..budget
    };
    if matches!(awaited_expression(init), Expression::CallExpression(_)) {
        resolve_call_config_object(program, init, budget)
    } else {
        resolve_config_argument(program, init, budget)
    }
}

/// Find the top-level `function name() {}` declaration, exported or not.
pub(super) fn find_function_declaration<'e, 'a>(
    program: &'e Program<'a>,
    name: &str,
) -> Option<&'e Function<'a>> {
    program.body.iter().find_map(|stmt| {
        let func = match stmt {
            Statement::FunctionDeclaration(func) => func,
            Statement::ExportDeclaration(export) => match &export.declaration {
                Declaration::FunctionDeclaration(func) => func,
                _ => return None,
            },
            _ => return None,
        };
        func.id
            .as_ref()
            .is_some_and(|id| id.name == name)
            .then_some(&**func)
    })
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
    budget: WrapperBudget,
) -> Option<&'a ObjectExpression<'a>> {
    let Expression::CallExpression(call) = expr.get_inner_expression() else {
        return None;
    };
    for arg in &call.arguments {
        let Some(arg_expr) = arg.as_expression() else {
            continue;
        };
        if let Some(name) = unwrap_to_identifier_name(arg_expr)
            && let Some(obj) = find_variable_init_object(program, name, budget)
        {
            return Some(obj);
        }
        if let Some(obj) = resolve_wrapped_config_object(program, arg_expr, budget) {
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

/// Maximum number of top-level variables that one config resolution looks up.
/// Every branch of a conditional takes from the same count, so a cycle or a
/// wide fan-out stops after a fixed number of lookups.
const MAX_CONFIG_VARIABLE_HOPS: u8 = 8;

/// The limits of one config resolution: the wrapper nesting `depth` that the
/// current path has left, and the variable lookups that all paths share.
/// When `branches` is false, a conditional resolves to no object.
#[derive(Clone, Copy)]
pub(super) struct WrapperBudget<'h> {
    depth: u8,
    hops: &'h Cell<u8>,
    branches: bool,
}

impl WrapperBudget<'_> {
    /// The same limits, but a conditional resolves to no object. A caller that
    /// needs the whole value uses it, because one branch can omit any key.
    pub(super) const fn without_branches(self) -> Self {
        Self {
            branches: false,
            ..self
        }
    }
}

/// Run `resolve` with a fresh [`WrapperBudget`] at the maximum limits.
pub(super) fn with_budget<R>(resolve: impl FnOnce(WrapperBudget) -> R) -> R {
    let hops = Cell::new(MAX_CONFIG_VARIABLE_HOPS);
    resolve(WrapperBudget {
        depth: MAX_CONFIG_WRAPPER_DEPTH,
        hops: &hops,
        branches: true,
    })
}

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
    budget: WrapperBudget,
) -> Option<&'a ObjectExpression<'a>> {
    if budget.depth == 0 {
        return None;
    }
    let call = match awaited_expression(expr) {
        Expression::CallExpression(call) => call,
        Expression::ConditionalExpression(_) => {
            return resolve_config_argument(program, expr, budget);
        }
        _ => return None,
    };

    call.arguments
        .iter()
        .filter_map(oxc_ast::ast::Argument::as_expression)
        .find_map(|arg| resolve_config_argument(program, arg, budget))
}

/// Resolve one wrapper argument to the object it stands for.
///
/// A conditional such as `isDev ? nextConfig : withSentryConfig(nextConfig)`
/// resolves to its first branch that gives an object, in source order, as a
/// config callback with a `return` in each branch does.
pub(super) fn resolve_config_argument<'a>(
    program: &'a Program,
    expr: &'a Expression<'a>,
    budget: WrapperBudget,
) -> Option<&'a ObjectExpression<'a>> {
    match awaited_expression(expr) {
        Expression::ObjectExpression(obj) => Some(obj),
        Expression::ArrowFunctionExpression(arrow) => extract_object_from_arrow_function(arrow),
        Expression::FunctionExpression(func) => extract_object_from_function(func),
        Expression::ConditionalExpression(_) if !budget.branches => None,
        Expression::ConditionalExpression(conditional) => {
            resolve_config_argument(program, &conditional.consequent, budget)
                .or_else(|| resolve_config_argument(program, &conditional.alternate, budget))
        }
        Expression::CallExpression(_) => {
            let depth = budget.depth.saturating_sub(1);
            resolve_call_config_object(program, expr, WrapperBudget { depth, ..budget })
        }
        inner => unwrap_to_identifier_name(inner)
            .and_then(|name| find_variable_init_object(program, name, budget)),
    }
}
