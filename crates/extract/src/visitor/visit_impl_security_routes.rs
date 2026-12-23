//! Route and procedure callback helpers for security source extraction.

use oxc_ast::ast::*;

use fallow_types::extract::{TRPC_BUILDER_INPUT, TRPC_IMPORTED_BUILDER_INPUT};

use super::visit_security_controls::has_schema_argument;
use super::{ReadShape, member_name, read_property, read_shape, unwrap_parens};
use crate::visitor::{ModuleInfoExtractor, VisitorFlags};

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

/// The parts of a call chain that show a tRPC procedure.
pub(super) enum TrpcChain<'b> {
    /// A name in the chain says it: `t.procedure` or `publicProcedure`.
    Named,
    /// No name says it, so the root must be a procedure builder.
    Rooted {
        root: &'b str,
        /// Whether the chain has an `.input(schema)` call.
        takes_input: bool,
    },
    Other,
}

/// Read the chain before the last method of a procedure:
/// `withPermission("read").input(schema)`.
pub(super) fn trpc_chain<'b>(receiver: &'b Expression<'_>) -> TrpcChain<'b> {
    let mut expr = receiver;
    let mut takes_input = false;
    loop {
        crate::cost::walk_step();
        expr = match read_shape(expr) {
            ReadShape::Other(Expression::Identifier(ident)) => {
                let root = ident.name.as_str();
                return if root.to_ascii_lowercase().ends_with("procedure") {
                    TrpcChain::Named
                } else {
                    TrpcChain::Rooted { root, takes_input }
                };
            }
            ReadShape::Member(member) => {
                if member_name(member).is_some_and(|name| name == "procedure") {
                    return TrpcChain::Named;
                }
                member.object()
            }
            ReadShape::Call(call) => {
                takes_input |= is_schema_input_call(call);
                &call.callee
            }
            ReadShape::Other(_) => return TrpcChain::Other,
        };
    }
}

/// Whether `call` is `.input(schema)`. The builders of SQL drivers take a
/// parameter name and a value: `request.input("id", id)`.
fn is_schema_input_call(call: &CallExpression<'_>) -> bool {
    read_property(&call.callee).is_some_and(|(_, name)| name == "input")
        && has_schema_argument(call)
}

/// Whether a method of a procedure builder returns the next builder.
fn is_trpc_builder_method(method: &str) -> bool {
    matches!(
        method,
        "use" | "input" | "output" | "meta" | "concat" | "unstable_concat"
    )
}

impl ModuleInfoExtractor {
    /// The source path of the `input` of a procedure whose chain starts at
    /// `root`, or `None` when nothing shows that `root` is a builder.
    pub(super) fn trpc_builder_source(&self, root: &str) -> Option<String> {
        if self.nested_scope_shadows(root) {
            return None;
        }
        if let Some(source) = self.trpc_builders.get(root) {
            return Some(source.clone());
        }
        self.imports_for_local(root)
            .any(|import| !import.is_type_only)
            .then(|| format!("{TRPC_IMPORTED_BUILDER_INPUT}{root}"))
    }

    /// Record a module-scope `const` that holds a procedure builder, such as
    /// `const read = protectedProcedure.use(guard)`.
    pub(in crate::visitor) fn record_trpc_builder(&mut self, name: &str, init: &Expression<'_>) {
        if self.flags.contains(VisitorFlags::SKIP_SECURITY) {
            return;
        }
        let is_builder = match read_shape(init) {
            ReadShape::Call(call) => {
                read_property(&call.callee).is_some_and(|(_, name)| is_trpc_builder_method(&name))
            }
            ReadShape::Member(member) => member_name(member).is_some_and(|n| n == "procedure"),
            ReadShape::Other(_) => false,
        };
        if !is_builder {
            return;
        }
        let source = match trpc_chain(init) {
            TrpcChain::Named => Some(TRPC_BUILDER_INPUT.to_string()),
            TrpcChain::Rooted { root, .. } => self.trpc_builder_source(root),
            TrpcChain::Other => None,
        };
        if let Some(source) = source {
            self.trpc_builders.insert(name.to_string(), source);
        }
    }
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
