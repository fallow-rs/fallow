//! The identifiers and the source paths that a sink argument reads.

use oxc_ast::ast::*;

use super::super::flatten_member_path;
use super::super::visit_source_paths::{push_member_source_paths, request_chain_operands};

/// Collect the bare identifier names referenced anywhere inside a sink argument
/// expression, deduped in source order. Used by the analyze layer to back-trace
/// the argument to a source-tainted local binding. This is a bounded, shallow
/// structural walk over the common taint-carrying shapes (member roots, binary /
/// template / call / paren / conditional / sequence / await / unary), NOT a full
/// expression evaluator: an identifier that never surfaces in these shapes is
/// simply not collected (a conservative miss, never a false source link).
pub(super) fn collect_arg_idents(expr: &Expression<'_>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    collect_idents_into(expr, &mut out);
    out
}

pub(super) fn collect_arg_source_paths(expr: &Expression<'_>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    collect_source_paths_into(expr, &mut out);
    out
}

fn push_ident(name: &str, out: &mut Vec<String>) {
    if !out.iter().any(|n| n == name) {
        out.push(name.to_string());
    }
}

/// Collect secret source paths from a `StaticMemberExpression`: flatten the
/// member path and push it (and its source prefixes), then recurse into the
/// object. #890: a public env read (`process.env.NEXT_PUBLIC_*`) contributes no
/// secret source, and returns before recursing so the bare `process.env` /
/// `import.meta.env` object is not re-pushed as a source and defeat the
/// exclusion.
fn collect_static_member_source_path(
    expr: &Expression<'_>,
    member: &StaticMemberExpression<'_>,
    out: &mut Vec<String>,
) {
    if let Some(path) = flatten_member_path(expr) {
        if fallow_types::extract::is_public_env_path(&path) {
            return;
        }
        push_member_source_paths(&path, out);
    }
    collect_source_paths_into(&member.object, out);
}

pub(super) fn collect_source_paths_into(expr: &Expression<'_>, out: &mut Vec<String>) {
    match expr {
        Expression::ParenthesizedExpression(paren) => {
            collect_source_paths_into(&paren.expression, out);
        }
        Expression::TSAsExpression(ts_as) => {
            collect_source_paths_into(&ts_as.expression, out);
        }
        Expression::TSSatisfiesExpression(ts_sat) => {
            collect_source_paths_into(&ts_sat.expression, out);
        }
        Expression::TSNonNullExpression(ts_non_null) => {
            collect_source_paths_into(&ts_non_null.expression, out);
        }
        Expression::StaticMemberExpression(member) => {
            collect_static_member_source_path(expr, member, out);
        }
        Expression::ComputedMemberExpression(member) => {
            collect_source_paths_into(&member.object, out);
            collect_source_paths_into(&member.expression, out);
        }
        Expression::BinaryExpression(bin) => collect_binary_source_paths(bin, out),
        Expression::LogicalExpression(logical) => collect_logical_source_paths(logical, out),
        Expression::ConditionalExpression(cond) => collect_conditional_source_paths(cond, out),
        Expression::SequenceExpression(seq) => collect_sequence_source_paths(seq, out),
        Expression::TemplateLiteral(tpl) => collect_template_source_paths(tpl, out),
        Expression::AwaitExpression(await_expr) => {
            collect_source_paths_into(&await_expr.argument, out);
        }
        Expression::UnaryExpression(unary) => collect_source_paths_into(&unary.argument, out),
        Expression::CallExpression(call) => collect_call_source_paths(call, out),
        Expression::ObjectExpression(obj) => collect_object_source_paths(obj, out),
        Expression::ArrayExpression(array) => collect_array_source_paths(array, out),
        Expression::ChainExpression(chain) => {
            if let Some(path) = flatten_member_path(expr) {
                push_member_source_paths(&path, out);
            }
            for operand in request_chain_operands(chain) {
                collect_source_paths_into(operand, out);
            }
        }
        _ => {}
    }
}

fn collect_binary_source_paths(bin: &BinaryExpression<'_>, out: &mut Vec<String>) {
    collect_source_paths_into(&bin.left, out);
    collect_source_paths_into(&bin.right, out);
}

fn collect_logical_source_paths(logical: &LogicalExpression<'_>, out: &mut Vec<String>) {
    collect_source_paths_into(&logical.left, out);
    collect_source_paths_into(&logical.right, out);
}

fn collect_conditional_source_paths(cond: &ConditionalExpression<'_>, out: &mut Vec<String>) {
    collect_source_paths_into(&cond.test, out);
    collect_source_paths_into(&cond.consequent, out);
    collect_source_paths_into(&cond.alternate, out);
}

fn collect_sequence_source_paths(seq: &SequenceExpression<'_>, out: &mut Vec<String>) {
    for expr in &seq.expressions {
        collect_source_paths_into(expr, out);
    }
}

fn collect_template_source_paths(tpl: &TemplateLiteral<'_>, out: &mut Vec<String>) {
    for expr in &tpl.expressions {
        collect_source_paths_into(expr, out);
    }
}

fn collect_call_source_paths(call: &CallExpression<'_>, out: &mut Vec<String>) {
    collect_source_paths_into(&call.callee, out);
    for arg in &call.arguments {
        if let Some(arg_expr) = arg.as_expression() {
            collect_source_paths_into(arg_expr, out);
        }
    }
}

fn collect_object_source_paths(obj: &ObjectExpression<'_>, out: &mut Vec<String>) {
    for prop in &obj.properties {
        if let ObjectPropertyKind::ObjectProperty(prop) = prop {
            collect_source_paths_into(&prop.value, out);
        }
    }
}

fn collect_array_source_paths(array: &ArrayExpression<'_>, out: &mut Vec<String>) {
    for element in &array.elements {
        if let Some(element_expr) = element.as_expression() {
            collect_source_paths_into(element_expr, out);
        }
    }
}

pub(super) fn collect_idents_into(expr: &Expression<'_>, out: &mut Vec<String>) {
    match expr {
        Expression::Identifier(ident) => push_ident(&ident.name, out),
        Expression::ParenthesizedExpression(paren) => collect_idents_into(&paren.expression, out),
        Expression::TSAsExpression(ts_as) => collect_idents_into(&ts_as.expression, out),
        Expression::TSSatisfiesExpression(ts_sat) => collect_idents_into(&ts_sat.expression, out),
        Expression::TSNonNullExpression(ts_non_null) => {
            collect_idents_into(&ts_non_null.expression, out);
        }
        Expression::StaticMemberExpression(member) => {
            // The leading object root carries the taint (`id` in `id.value`,
            // `req` in `req.query.id`); the property name is a static key.
            collect_idents_into(&member.object, out);
        }
        Expression::ComputedMemberExpression(member) => {
            collect_idents_into(&member.object, out);
            collect_idents_into(&member.expression, out);
        }
        Expression::BinaryExpression(bin) => collect_binary_idents(bin, out),
        Expression::LogicalExpression(logical) => collect_logical_idents(logical, out),
        Expression::ConditionalExpression(cond) => collect_conditional_idents(cond, out),
        Expression::SequenceExpression(seq) => collect_sequence_idents(seq, out),
        Expression::TemplateLiteral(tpl) => collect_template_idents(tpl, out),
        Expression::AwaitExpression(await_expr) => collect_idents_into(&await_expr.argument, out),
        Expression::UnaryExpression(unary) => collect_idents_into(&unary.argument, out),
        Expression::CallExpression(call) => collect_call_idents(call, out),
        Expression::ObjectExpression(obj) => collect_object_idents(obj, out),
        Expression::ArrayExpression(array) => collect_array_idents(array, out),
        Expression::ChainExpression(chain) => {
            for operand in request_chain_operands(chain) {
                collect_idents_into(operand, out);
            }
        }
        _ => {}
    }
}

fn collect_binary_idents(bin: &BinaryExpression<'_>, out: &mut Vec<String>) {
    collect_idents_into(&bin.left, out);
    collect_idents_into(&bin.right, out);
}

fn collect_logical_idents(logical: &LogicalExpression<'_>, out: &mut Vec<String>) {
    collect_idents_into(&logical.left, out);
    collect_idents_into(&logical.right, out);
}

fn collect_conditional_idents(cond: &ConditionalExpression<'_>, out: &mut Vec<String>) {
    collect_idents_into(&cond.test, out);
    collect_idents_into(&cond.consequent, out);
    collect_idents_into(&cond.alternate, out);
}

fn collect_sequence_idents(seq: &SequenceExpression<'_>, out: &mut Vec<String>) {
    for expr in &seq.expressions {
        collect_idents_into(expr, out);
    }
}

fn collect_template_idents(tpl: &TemplateLiteral<'_>, out: &mut Vec<String>) {
    for expr in &tpl.expressions {
        collect_idents_into(expr, out);
    }
}

fn collect_call_idents(call: &CallExpression<'_>, out: &mut Vec<String>) {
    collect_idents_into(&call.callee, out);
    for arg in &call.arguments {
        if let Some(arg_expr) = arg.as_expression() {
            collect_idents_into(arg_expr, out);
        }
    }
}

fn collect_object_idents(obj: &ObjectExpression<'_>, out: &mut Vec<String>) {
    for prop in &obj.properties {
        match prop {
            ObjectPropertyKind::ObjectProperty(prop) => {
                // A computed key carries data too: `{ [name]: value }` writes a
                // header or field whose name comes from `name`.
                if prop.computed
                    && let Some(key) = prop.key.as_expression()
                {
                    collect_idents_into(key, out);
                }
                collect_idents_into(&prop.value, out);
            }
            ObjectPropertyKind::SpreadProperty(spread) => {
                collect_idents_into(&spread.argument, out);
            }
        }
    }
}

fn collect_array_idents(array: &ArrayExpression<'_>, out: &mut Vec<String>) {
    for element in &array.elements {
        if let Some(element_expr) = element.as_expression() {
            collect_idents_into(element_expr, out);
        }
    }
}
