//! The identifiers and the source paths that a sink argument reads.

use oxc_ast::ast::*;

use super::{
    MESSAGE_DATA_PROPERTY, ReadShape, SourceReads, UniqueNames, flatten_member_path, read_shape,
};

/// The distinct names that a sink argument reads, in source order.
pub fn collect_arg_idents(expr: &Expression<'_>) -> Vec<String> {
    let mut out = UniqueNames::default();
    push_arg_idents(expr, &mut out);
    out.into_vec()
}

pub(super) fn push_arg_idents(expr: &Expression<'_>, out: &mut UniqueNames) {
    collect_idents_into(expr, &mut |ident| out.push(&ident.name));
}

/// The distinct source paths that a sink argument reads. `reads` has the
/// sources that a name alone does not show.
pub(super) fn collect_arg_source_paths(expr: &Expression<'_>, reads: &SourceReads) -> Vec<String> {
    let mut out = UniqueNames::default();
    push_arg_source_paths(expr, reads, &mut out);
    out.into_vec()
}

pub(super) fn push_arg_source_paths(
    expr: &Expression<'_>,
    reads: &SourceReads,
    out: &mut UniqueNames,
) {
    if reads.is_empty() {
        collect_source_paths_into(expr, out);
        return;
    }
    let mut paths = UniqueNames::default();
    collect_source_paths_into(expr, &mut paths);
    let mut other_names = Vec::new();
    collect_idents_into(expr, &mut |ident| {
        if let Some(source) = reads.of_name(ident) {
            out.push(source);
        }
        if reads.holds_no_message_event(ident) {
            other_names.push(format!("{}.{MESSAGE_DATA_PROPERTY}", ident.name));
        }
    });
    for path in paths.into_vec() {
        if !other_names.contains(&path) {
            out.push(&path);
        }
    }
}

fn push_member_source_paths(path: &str, out: &mut UniqueNames) {
    // A public env var is build-inlined, not a secret source; record neither the
    // full path nor the `process.env` / `import.meta.env` object prefix (#890).
    if fallow_types::extract::is_public_env_path(path) {
        return;
    }
    out.push(path);
    if let Some((object, _)) = path.rsplit_once('.') {
        out.push(object);
    }
}

/// Collect secret source paths from a member access: flatten the
/// member path and push it (and its source prefixes), then recurse into the
/// object. #890: a public env read (`process.env.NEXT_PUBLIC_*`) contributes no
/// secret source, and returns before recursing so the bare `process.env` /
/// `import.meta.env` object is not re-pushed as a source and defeat the
/// exclusion.
fn collect_member_source_paths(
    expr: &Expression<'_>,
    member: &MemberExpression<'_>,
    out: &mut UniqueNames,
) {
    if let Some(path) = flatten_member_path(expr) {
        if fallow_types::extract::is_public_env_path(&path) {
            return;
        }
        push_member_source_paths(&path, out);
    }
    collect_source_paths_into(member.object(), out);
    if let MemberExpression::ComputedMemberExpression(member) = member {
        collect_source_paths_into(&member.expression, out);
    }
}

fn collect_source_paths_into(expr: &Expression<'_>, out: &mut UniqueNames) {
    let value = match read_shape(expr) {
        ReadShape::Member(member) => return collect_member_source_paths(expr, member, out),
        ReadShape::Call(call) => return collect_call_source_paths(call, out),
        ReadShape::Other(value) => value,
    };
    match value {
        Expression::BinaryExpression(bin) => collect_binary_source_paths(bin, out),
        Expression::LogicalExpression(logical) => collect_logical_source_paths(logical, out),
        Expression::ConditionalExpression(cond) => collect_conditional_source_paths(cond, out),
        Expression::SequenceExpression(seq) => collect_sequence_source_paths(seq, out),
        Expression::TemplateLiteral(tpl) => collect_template_source_paths(tpl, out),
        Expression::AwaitExpression(await_expr) => {
            collect_source_paths_into(&await_expr.argument, out);
        }
        Expression::UnaryExpression(unary) => collect_source_paths_into(&unary.argument, out),
        Expression::ObjectExpression(obj) => collect_object_source_paths(obj, out),
        Expression::ArrayExpression(array) => collect_array_source_paths(array, out),
        _ => {}
    }
}

fn collect_binary_source_paths(bin: &BinaryExpression<'_>, out: &mut UniqueNames) {
    collect_source_paths_into(&bin.left, out);
    collect_source_paths_into(&bin.right, out);
}

fn collect_logical_source_paths(logical: &LogicalExpression<'_>, out: &mut UniqueNames) {
    collect_source_paths_into(&logical.left, out);
    collect_source_paths_into(&logical.right, out);
}

fn collect_conditional_source_paths(cond: &ConditionalExpression<'_>, out: &mut UniqueNames) {
    collect_source_paths_into(&cond.test, out);
    collect_source_paths_into(&cond.consequent, out);
    collect_source_paths_into(&cond.alternate, out);
}

fn collect_sequence_source_paths(seq: &SequenceExpression<'_>, out: &mut UniqueNames) {
    for expr in &seq.expressions {
        collect_source_paths_into(expr, out);
    }
}

fn collect_template_source_paths(tpl: &TemplateLiteral<'_>, out: &mut UniqueNames) {
    for expr in &tpl.expressions {
        collect_source_paths_into(expr, out);
    }
}

fn collect_call_source_paths(call: &CallExpression<'_>, out: &mut UniqueNames) {
    collect_source_paths_into(&call.callee, out);
    for arg in &call.arguments {
        if let Some(arg_expr) = arg.as_expression() {
            collect_source_paths_into(arg_expr, out);
        }
    }
}

fn collect_object_source_paths(obj: &ObjectExpression<'_>, out: &mut UniqueNames) {
    for prop in &obj.properties {
        if let ObjectPropertyKind::ObjectProperty(prop) = prop {
            collect_source_paths_into(&prop.value, out);
        }
    }
}

fn collect_array_source_paths(array: &ArrayExpression<'_>, out: &mut UniqueNames) {
    for element in &array.elements {
        if let Some(element_expr) = element.as_expression() {
            collect_source_paths_into(element_expr, out);
        }
    }
}

/// Collect the bare identifier names referenced anywhere inside a sink argument
/// expression, deduped in source order. Used by the analyze layer to back-trace
/// the argument to a source-tainted local binding. This is a bounded, shallow
/// structural walk over the common taint-carrying shapes (member roots, binary /
/// template / call / paren / conditional / sequence / await / unary), NOT a full
/// expression evaluator: an identifier that never surfaces in these shapes is
/// simply not collected (a conservative miss, never a false source link).
pub(super) fn collect_idents_into(
    expr: &Expression<'_>,
    out: &mut dyn FnMut(&IdentifierReference<'_>),
) {
    let value = match read_shape(expr) {
        ReadShape::Member(member) => {
            // The leading object root carries the taint (`id` in `id.value`,
            // `req` in `req.query.id`); a static property name is a key.
            collect_idents_into(member.object(), out);
            if let MemberExpression::ComputedMemberExpression(member) = member {
                collect_idents_into(&member.expression, out);
            }
            return;
        }
        ReadShape::Call(call) => return collect_call_idents(call, out),
        ReadShape::Other(value) => value,
    };
    match value {
        Expression::Identifier(ident) => out(ident),
        Expression::BinaryExpression(bin) => collect_binary_idents(bin, out),
        Expression::LogicalExpression(logical) => collect_logical_idents(logical, out),
        Expression::ConditionalExpression(cond) => collect_conditional_idents(cond, out),
        Expression::SequenceExpression(seq) => collect_sequence_idents(seq, out),
        Expression::TemplateLiteral(tpl) => collect_template_idents(tpl, out),
        Expression::AwaitExpression(await_expr) => collect_idents_into(&await_expr.argument, out),
        Expression::UnaryExpression(unary) => collect_idents_into(&unary.argument, out),
        Expression::ObjectExpression(obj) => collect_object_idents(obj, out),
        Expression::ArrayExpression(array) => collect_array_idents(array, out),
        _ => {}
    }
}

fn collect_binary_idents(
    bin: &BinaryExpression<'_>,
    out: &mut dyn FnMut(&IdentifierReference<'_>),
) {
    collect_idents_into(&bin.left, out);
    collect_idents_into(&bin.right, out);
}

fn collect_logical_idents(
    logical: &LogicalExpression<'_>,
    out: &mut dyn FnMut(&IdentifierReference<'_>),
) {
    collect_idents_into(&logical.left, out);
    collect_idents_into(&logical.right, out);
}

fn collect_conditional_idents(
    cond: &ConditionalExpression<'_>,
    out: &mut dyn FnMut(&IdentifierReference<'_>),
) {
    collect_idents_into(&cond.test, out);
    collect_idents_into(&cond.consequent, out);
    collect_idents_into(&cond.alternate, out);
}

fn collect_sequence_idents(
    seq: &SequenceExpression<'_>,
    out: &mut dyn FnMut(&IdentifierReference<'_>),
) {
    for expr in &seq.expressions {
        collect_idents_into(expr, out);
    }
}

fn collect_template_idents(
    tpl: &TemplateLiteral<'_>,
    out: &mut dyn FnMut(&IdentifierReference<'_>),
) {
    for expr in &tpl.expressions {
        collect_idents_into(expr, out);
    }
}

fn collect_call_idents(call: &CallExpression<'_>, out: &mut dyn FnMut(&IdentifierReference<'_>)) {
    collect_idents_into(&call.callee, out);
    for arg in &call.arguments {
        if let Some(arg_expr) = arg.as_expression() {
            collect_idents_into(arg_expr, out);
        }
    }
}

fn collect_object_idents(
    obj: &ObjectExpression<'_>,
    out: &mut dyn FnMut(&IdentifierReference<'_>),
) {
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

fn collect_array_idents(
    array: &ArrayExpression<'_>,
    out: &mut dyn FnMut(&IdentifierReference<'_>),
) {
    for element in &array.elements {
        if let Some(element_expr) = element.as_expression() {
            collect_idents_into(element_expr, out);
        }
    }
}
