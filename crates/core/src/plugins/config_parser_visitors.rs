use oxc_ast::ast::{Argument, Expression, ObjectExpression, ObjectPropertyKind, Program};

pub use super::merge_config::find_merged_config_objects;
use super::merge_config::merge_call_objects;
use super::wrapped_config::{
    MAX_CONFIG_WRAPPER_DEPTH, awaited_expression, resolve_config_argument, with_budget,
};
use super::{
    PathScope, find_variable_init_expression, get_nested_expression, get_nested_string_from_object,
    get_nested_string_or_array, is_disabled_expression, read_each_config,
};

impl super::ParsedConfigAst<'_, '_> {
    /// Visits each config object in this program with its program scope.
    pub(crate) fn visit_config_objects(
        &self,
        mut visit: impl FnMut(&ObjectExpression<'_>, &Program<'_>),
    ) {
        let _ = self.read(move |program| {
            let _ = read_each_config(program, |obj| {
                visit(obj, program);
                Option::<Vec<()>>::None
            });
            Some(())
        });
    }

    /// Visits each element of the array at `array_path` across every config
    /// object in this program, with its program scope. The visitor gets the
    /// objects that [`array_element_objects`] gives for the element.
    pub(crate) fn visit_config_array_objects(
        &self,
        array_path: &[&str],
        mut visit: impl FnMut(&[&ObjectExpression<'_>], &Program<'_>),
    ) {
        let _ = self.read(move |program| {
            let _ = read_each_config(program, |obj| {
                let Some(Expression::ArrayExpression(arr)) = get_nested_expression(obj, array_path)
                else {
                    return Option::<Vec<()>>::None;
                };
                for element in arr.elements.iter().filter_map(|e| e.as_expression()) {
                    if let Some((objects, _)) = array_element_objects(program, element) {
                        visit(&objects, program);
                    }
                }
                None
            });
            Some(())
        });
    }
}

/// The config objects of one array element, and whether a call or a variable
/// gives them. An object element gives one object. An element
/// `mergeConfig(a, b)` gives each argument that resolves to an object, in
/// argument order. The Vitest projects guide uses this form to share
/// settings between inline projects. An element that is another call, such as
/// `await defineVitestProject({ .. })`, gives the config that the call gets.
/// `await`, parentheses and TypeScript `as` or `satisfies` around the element
/// do not change the result. `Object.assign(a, b)` gives nothing, because the
/// values of `b` replace the values of `a`.
pub fn array_element_objects<'a>(
    program: &'a Program<'a>,
    element: &'a Expression<'a>,
) -> Option<(Vec<&'a ObjectExpression<'a>>, bool)> {
    if let Expression::ObjectExpression(object) = element.get_inner_expression() {
        return Some((vec![&**object], false));
    }
    if gets_object_assign(program, element) {
        return None;
    }
    let objects = with_budget(|budget| {
        let mut objects = wrapped_merge_objects(program, element, MAX_CONFIG_WRAPPER_DEPTH);
        if objects.is_empty() {
            objects.extend(resolve_config_argument(program, element, budget));
        }
        objects
    });
    (!objects.is_empty()).then_some((objects, true))
}

/// The init of the module-level variable that `expr` names, or `expr`.
fn variable_value<'a>(program: &'a Program<'a>, expr: &'a Expression<'a>) -> &'a Expression<'a> {
    let value = awaited_expression(expr);
    let Expression::Identifier(id) = value else {
        return value;
    };
    find_variable_init_expression(program, id.name.as_str()).map_or(value, awaited_expression)
}

/// Whether `expr` is an `Object.assign(..)` call, or a config helper gets one
/// as its first argument.
fn gets_object_assign<'a>(program: &'a Program<'a>, expr: &'a Expression<'a>) -> bool {
    let mut value = variable_value(program, expr);
    for _ in 0..=MAX_CONFIG_WRAPPER_DEPTH {
        if is_object_assign_call(value) {
            return true;
        }
        let Expression::CallExpression(call) = value else {
            return false;
        };
        let Some(config) = call.arguments.first().and_then(Argument::as_expression) else {
            return false;
        };
        value = variable_value(program, config);
    }
    false
}

pub(super) fn is_object_assign_call(expr: &Expression<'_>) -> bool {
    matches!(expr, Expression::CallExpression(call) if is_object_assign_callee(&call.callee))
}

pub(super) fn is_object_assign_callee(callee: &Expression<'_>) -> bool {
    matches!(callee, Expression::StaticMemberExpression(member)
        if member.property.name == "assign"
            && matches!(&member.object, Expression::Identifier(id) if id.name == "Object"))
}

/// The objects of the `mergeConfig(...)` call that `expr` is, or that a
/// config helper gets as its first argument. A variable can hold the call.
fn wrapped_merge_objects<'a>(
    program: &'a Program<'a>,
    expr: &'a Expression<'a>,
    depth: u8,
) -> Vec<&'a ObjectExpression<'a>> {
    let Expression::CallExpression(call) = variable_value(program, expr) else {
        return Vec::new();
    };
    let objects = merge_call_objects(program, call);
    match call.arguments.first().and_then(Argument::as_expression) {
        Some(config) if objects.is_empty() && depth > 0 => {
            wrapped_merge_objects(program, config, depth - 1)
        }
        _ => objects,
    }
}

/// Whether the object has a spread, which can add or replace any property.
pub fn has_spread(object: &ObjectExpression<'_>) -> bool {
    object
        .properties
        .iter()
        .any(|property| matches!(property, ObjectPropertyKind::SpreadProperty(_)))
}

/// Extract a nested string literal from an object expression.
#[must_use]
pub fn object_nested_string(obj: &ObjectExpression<'_>, path: &[&str]) -> Option<String> {
    get_nested_string_from_object(obj, path)
}

/// Extract nested string or string-array values from an object expression.
#[must_use]
pub fn object_nested_string_or_array(
    obj: &ObjectExpression<'_>,
    path: &[&str],
    program: &Program<'_>,
) -> Vec<String> {
    get_nested_string_or_array(obj, path, PathScope::Program(program)).unwrap_or_default()
}

/// True when the property at `path` inside `obj` is explicitly `false` or `null`.
#[must_use]
pub fn object_nested_is_disabled(obj: &ObjectExpression<'_>, path: &[&str]) -> bool {
    get_nested_expression(obj, path).is_some_and(is_disabled_expression)
}

impl super::ParsedConfigAst<'_, '_> {
    pub(crate) fn array_nested_string_or_array(
        &self,
        array_path: &[&str],
        inner_path: &[&str],
    ) -> Vec<String> {
        self.read(|program| {
            read_each_config(program, |obj| {
                let array_expr = get_nested_expression(obj, array_path)?;
                let Expression::ArrayExpression(arr) = array_expr else {
                    return None;
                };
                let mut results = Vec::new();
                for element in &arr.elements {
                    if let Some(Expression::ObjectExpression(element_obj)) = element.as_expression()
                        && let Some(values) = get_nested_string_or_array(
                            element_obj,
                            inner_path,
                            PathScope::Program(program),
                        )
                    {
                        results.extend(values);
                    }
                }
                if results.is_empty() {
                    None
                } else {
                    Some(results)
                }
            })
        })
        .unwrap_or_default()
    }
}
