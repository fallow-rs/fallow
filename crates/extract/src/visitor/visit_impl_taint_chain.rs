//! Chained taint identifier collection.

use super::*;

/// Collect bare identifier references from a declarator initializer for the
/// #1146 taint chain step, recursing through the same conservative expression
/// shapes `collect_binding_source_path_candidates` admits (static TS wrappers,
/// await, template substitutions, `+` concat operands, object-literal property
/// values) plus the top-level bare-identifier alias (`const b = a`).
///
/// Deliberately NOT collected (each chained identifier becomes a fresh
/// source-backed binding that can chain further, so every arm here is a
/// false-positive amplifier):
/// - member-expression roots (`const b = a.id`): a property read off a tainted
///   local frequently strips taint in practice (`a.length`,
///   `a.startsWith("/")`); unlike the sink-side `collect_idents_into` member
///   rule (sound because the whole expression flows into a sink), re-tainting
///   the result here would propagate boolean/length/index reads
/// - call expressions (`const b = f(a)`): the call boundary is where
///   sanitizers live; #878 already covers proven helper-return shapes
/// - logical / conditional / sequence expressions (`a || "x"`, `c ? a : b`)
pub(super) fn collect_chained_taint_idents(expr: &Expression<'_>, out: &mut Vec<String>) {
    for_each_chained_value(expr, &mut |value| {
        if let Expression::Identifier(ident) = value {
            push_ident(ident.name.as_str(), out);
        }
    });
}

/// Visit each value that `expr` passes on through the shapes above.
pub(super) fn for_each_chained_value(
    expr: &Expression<'_>,
    visit: &mut dyn FnMut(&Expression<'_>),
) {
    match expr {
        Expression::ParenthesizedExpression(paren) => {
            for_each_chained_value(&paren.expression, visit);
        }
        Expression::TSAsExpression(ts_as) => {
            for_each_chained_value(&ts_as.expression, visit);
        }
        Expression::TSSatisfiesExpression(ts_sat) => {
            for_each_chained_value(&ts_sat.expression, visit);
        }
        Expression::TSNonNullExpression(ts_non_null) => {
            for_each_chained_value(&ts_non_null.expression, visit);
        }
        Expression::AwaitExpression(await_expr) => {
            for_each_chained_value(&await_expr.argument, visit);
        }
        Expression::TemplateLiteral(template) => {
            for expression in &template.expressions {
                for_each_chained_value(expression, visit);
            }
        }
        Expression::BinaryExpression(binary)
            if binary.operator == oxc_ast::ast::BinaryOperator::Addition =>
        {
            for_each_chained_value(&binary.left, visit);
            for_each_chained_value(&binary.right, visit);
        }
        Expression::ObjectExpression(object) => {
            for property in &object.properties {
                let ObjectPropertyKind::ObjectProperty(property) = property else {
                    continue;
                };
                for_each_chained_value(&property.value, visit);
            }
        }
        _ => visit(expr),
    }
}
