//! Route and procedure callback helpers for security source extraction.

use oxc_ast::ast::*;
use oxc_span::GetSpan;
use rustc_hash::FxHashMap;

use super::{unwrap_parens, unwrap_static_expr};
use crate::js_text::JsText;

pub(super) fn is_http_route_handler_name(name: &str) -> bool {
    matches!(
        name,
        "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "OPTIONS" | "HEAD"
    )
}

pub(super) fn is_route_registration_method(method: &str) -> bool {
    matches!(
        method,
        "all" | "delete" | "get" | "head" | "options" | "patch" | "post" | "put" | "use"
    )
}

pub(super) fn is_trpc_procedure_method(method: &str) -> bool {
    matches!(method, "query" | "mutation" | "subscription")
}

/// Tells whether the receiver of `.query`, `.mutation` or `.subscription` is a
/// tRPC procedure: the chain has a `procedure` name, or it calls
/// `.input(schema)`. The second form covers a builder that a project function
/// returns, such as `withPermission("read").input(schema).mutation(...)`.
///
/// The receivers of one chain start at the same offset. The visitor asks for
/// the longest one first, so one answer also covers the shorter receivers.
#[derive(Default)]
pub(in crate::visitor) struct TrpcReceivers {
    /// The end of the procedure in the chain at each offset, or `None` for a
    /// chain without one.
    by_start: FxHashMap<u32, Option<u32>>,
}

impl TrpcReceivers {
    pub(super) fn is_procedure(&mut self, receiver: &Expression<'_>) -> bool {
        let span = receiver.span();
        match self.by_start.get(&span.start) {
            Some(None) => return false,
            Some(Some(end)) if *end <= span.end => return true,
            _ => {}
        }
        let end = trpc_procedure_end(receiver);
        self.by_start.insert(span.start, end);
        end.is_some()
    }
}

/// The end of the outermost part of `expr` that makes it a tRPC procedure.
fn trpc_procedure_end(expr: &Expression<'_>) -> Option<u32> {
    let mut expr = expr;
    loop {
        crate::cost::walk_step();
        let value = unwrap_static_expr(expr);
        let end = value.span().end;
        expr = match value {
            Expression::Identifier(ident) => {
                let is_procedure = ident.name.to_ascii_lowercase().ends_with("procedure");
                return is_procedure.then_some(end);
            }
            Expression::CallExpression(call) => {
                if has_static_name(&call.callee, "input") {
                    return Some(end);
                }
                &call.callee
            }
            value => {
                if has_static_name(value, "procedure") {
                    return Some(end);
                }
                value.as_member_expression()?.object()
            }
        };
    }
}

fn has_static_name(expr: &Expression<'_>, name: &str) -> bool {
    unwrap_static_expr(expr)
        .as_member_expression()
        .and_then(MemberExpression::static_property_name)
        .is_some_and(|property| property.text() == name)
}

pub(super) fn is_framework_route_receiver_path(callee_path: &str, method: &str) -> bool {
    let Some(receiver_path) = callee_path
        .strip_suffix(method)
        .and_then(|prefix| prefix.strip_suffix('.'))
    else {
        return false;
    };
    let Some(receiver) = receiver_path.rsplit('.').next() else {
        return false;
    };
    let receiver = receiver.to_ascii_lowercase();
    matches!(
        receiver.as_str(),
        "app" | "router" | "route" | "routes" | "server" | "fastify"
    ) || receiver.ends_with("app")
        || receiver.ends_with("router")
        || receiver.ends_with("routes")
        || receiver.ends_with("server")
}

pub(in crate::visitor) fn function_body_has_use_server(body: Option<&FunctionBody<'_>>) -> bool {
    body.is_some_and(|body| {
        body.directives
            .iter()
            .any(|directive| directive.directive.as_str() == "use server")
    })
}

pub(super) fn callback_params<'a>(arg: &'a Argument<'a>) -> Option<&'a FormalParameters<'a>> {
    match arg {
        Argument::ArrowFunctionExpression(expr) => Some(&expr.params),
        Argument::FunctionExpression(expr) => Some(&expr.params),
        _ => arg.as_expression().and_then(|expr| match expr {
            Expression::ArrowFunctionExpression(expr) => Some(&*expr.params),
            Expression::FunctionExpression(expr) => Some(&*expr.params),
            _ => None,
        }),
    }
}

pub(super) fn function_like_params<'a>(
    expr: &'a Expression<'a>,
) -> Option<&'a FormalParameters<'a>> {
    match unwrap_parens(expr) {
        Expression::ArrowFunctionExpression(expr) => Some(&expr.params),
        Expression::FunctionExpression(expr) => Some(&expr.params),
        _ => None,
    }
}

pub(super) fn last_callback_params<'a>(
    args: &'a [Argument<'a>],
) -> Option<&'a FormalParameters<'a>> {
    args.iter().rev().find_map(callback_params)
}

pub(super) fn route_callback_params<'a>(
    args: &'a [Argument<'a>],
    method: &str,
) -> Option<&'a FormalParameters<'a>> {
    if method == "use" {
        return last_callback_params(args);
    }
    args.iter().skip(1).find_map(callback_params)
}
