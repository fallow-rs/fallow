use std::path::Path;

use oxc_ast::ast::{Expression, ObjectExpression, Program};

pub use super::merge_config::find_merged_config_objects;
use super::merge_config::merge_call_objects;
use super::{
    PathScope, get_nested_expression, get_nested_string_from_object, get_nested_string_or_array,
    is_disabled_expression, read_each_config,
};

impl super::ParsedConfigAst<'_, '_> {
    /// Visits each config object in this program with its program scope.
    pub fn visit_config_objects(&self, mut visit: impl FnMut(&ObjectExpression<'_>, &Program<'_>)) {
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
    pub fn visit_config_array_objects(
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
/// The config objects of one array element, and whether they come from a
/// `mergeConfig(...)` call. An object element gives one object. An element
/// `mergeConfig(a, b)` gives each argument that resolves to an object, in
/// argument order. The Vitest projects guide uses this form to share
/// settings between inline projects. Parentheses and TypeScript `as` or
/// `satisfies` around the element do not change the result.
pub fn array_element_objects<'a>(
    program: &'a Program<'a>,
    element: &'a Expression<'a>,
) -> Option<(Vec<&'a ObjectExpression<'a>>, bool)> {
    match element.get_inner_expression() {
        Expression::ObjectExpression(object) => Some((vec![&**object], false)),
        Expression::CallExpression(call) => {
            let objects = merge_call_objects(program, call);
            (!objects.is_empty()).then_some((objects, true))
        }
        _ => None,
    }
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

/// Extract string values from a property path, also searching inside array elements.
#[must_use]
pub fn extract_config_array_nested_string_or_array(
    source: &str,
    path: &Path,
    array_path: &[&str],
    inner_path: &[&str],
) -> Vec<String> {
    super::with_config_ast(source, path, |ast| {
        ast.array_nested_string_or_array(array_path, inner_path)
    })
    .unwrap_or_default()
}

impl super::ParsedConfigAst<'_, '_> {
    pub fn array_nested_string_or_array(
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
