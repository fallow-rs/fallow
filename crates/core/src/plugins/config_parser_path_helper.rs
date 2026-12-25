//! Calls in a path expression: module-level path helpers and `process.cwd()`.

use oxc_ast::ast::*;

use super::wrapped_config::find_function_declaration;
use super::{PathScope, expression_to_string, find_variable_init_expression, path_string_in};

/// Whether `call` is `process.cwd()`.
pub(super) fn is_process_cwd_call(call: &CallExpression<'_>) -> bool {
    matches!(&call.callee, Expression::StaticMemberExpression(member)
        if member.property.name == "cwd"
            && matches!(&member.object, Expression::Identifier(id) if id.name == "process"))
}

#[cfg(test)]
thread_local! {
    /// The number of helper lookups on this thread.
    static HELPER_LOOKUPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The number of helper lookups on this thread since the last call. The count
/// starts again at zero.
#[cfg(test)]
pub fn take_helper_lookups() -> usize {
    HELPER_LOOKUPS.replace(0)
}

/// Evaluate a call to a module-level path helper with one literal argument.
///
/// Configs often declare a small helper such as
/// `const p = (rel) => fileURLToPath(new URL(rel, import.meta.url))` and call
/// it as `p("./src/main.ts")`. The helper body is evaluated with its parameter
/// bound to the literal argument. The body can not call another helper.
pub(super) fn local_helper_call_path(
    program: &Program,
    name: &str,
    call: &CallExpression,
) -> Option<String> {
    let [argument] = call.arguments.as_slice() else {
        return None;
    };
    let value = expression_to_string(argument.as_expression()?)?;
    let (param, body) = find_local_path_helper(program, name)?;
    path_string_in(
        body,
        PathScope::Param {
            name: param,
            value: &value,
        },
    )
}

/// Find a module-level function `name` with one simple parameter and a body
/// that only returns one expression. Return the parameter name and that
/// expression.
fn find_local_path_helper<'a>(
    program: &'a Program<'a>,
    name: &str,
) -> Option<(&'a str, &'a Expression<'a>)> {
    #[cfg(test)]
    HELPER_LOOKUPS.set(HELPER_LOOKUPS.get() + 1);
    if let Some(func) = find_function_declaration(program, name) {
        return function_helper_body(func);
    }
    match find_variable_init_expression(program, name)?.without_parentheses() {
        Expression::ArrowFunctionExpression(arrow) => {
            let param = single_simple_param(&arrow.params)?;
            let body = match &arrow.body {
                ArrowFunctionBody::FunctionBody(body) => single_returned_expression(body)?,
                body => body.as_expression()?,
            };
            Some((param, body))
        }
        Expression::FunctionExpression(func) => function_helper_body(func),
        _ => None,
    }
}

fn function_helper_body<'a>(func: &'a Function<'a>) -> Option<(&'a str, &'a Expression<'a>)> {
    let param = single_simple_param(&func.params)?;
    let body = single_returned_expression(func.body.as_ref()?)?;
    Some((param, body))
}

fn single_simple_param<'a>(params: &'a FormalParameters<'a>) -> Option<&'a str> {
    let [param] = params.items.as_slice() else {
        return None;
    };
    if params.rest.is_some() || param.initializer.is_some() {
        return None;
    }
    match &param.pattern {
        BindingPattern::BindingIdentifier(id) => Some(id.name.as_str()),
        _ => None,
    }
}

fn single_returned_expression<'a>(body: &'a FunctionBody<'a>) -> Option<&'a Expression<'a>> {
    match body.statements.as_slice() {
        [Statement::ReturnStatement(ret)] => ret.argument.as_ref(),
        _ => None,
    }
}
