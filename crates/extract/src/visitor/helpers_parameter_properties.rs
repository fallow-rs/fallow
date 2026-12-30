//! Instance bindings of constructor parameter properties, such as
//! `constructor(readonly repo: Repo)`.

use oxc_ast::ast::{
    BindingPattern, Expression, FormalParameter, FormalParameters, IdentifierReference,
    MethodDefinition, TSAccessibility, TSType,
};
use oxc_span::Span;
use rustc_hash::FxHashMap;

use super::{extract_type_annotation_name, is_builtin_constructor, push_array_element_binding};

/// Whether a constructor parameter gives a binding to code outside the class.
///
/// A `private` parameter does not. An `override` parameter without an
/// accessibility keyword also does not: its type can be a name that the
/// analysis cannot resolve, such as a type alias, and an own binding then
/// hides the inherited binding of the base property.
pub(super) fn is_exposed_parameter_property(param: &FormalParameter<'_>) -> bool {
    match param.accessibility {
        Some(accessibility) => accessibility != TSAccessibility::Private,
        None => param.readonly && !param.r#override,
    }
}

/// The class that types a parameter without an annotation through its default
/// value: `Repo` for `repo = new Repo()`. A parameter named `Repo` hides the
/// class, so the default value then gives no type.
pub(in crate::visitor) fn parameter_default_class<'a, 'b>(
    param: &'b FormalParameter<'a>,
    params: &FormalParameters<'a>,
) -> Option<&'b IdentifierReference<'a>> {
    if param.type_annotation.is_some() {
        return None;
    }
    let Expression::NewExpression(new_expr) = param.initializer.as_deref()? else {
        return None;
    };
    match &new_expr.callee {
        Expression::Identifier(callee)
            if !is_builtin_constructor(callee.name.as_str())
                && !params.items.iter().any(|other| {
                    other
                        .pattern
                        .get_binding_identifiers()
                        .iter()
                        .any(|id| id.name == callee.name)
                }) =>
        {
            Some(callee)
        }
        _ => None,
    }
}

/// Push instance bindings for each non-private constructor parameter property
/// with a declared type or a `new Class()` default value.
pub(super) fn collect_constructor_param_bindings(
    method: &MethodDefinition<'_>,
    resolve: &impl Fn(String) -> Option<String>,
    resolve_origin: &impl Fn(&TSType<'_>) -> Option<Span>,
    bindings: &mut Vec<(String, String)>,
    origins: &mut FxHashMap<String, Span>,
) {
    for param in &method.value.params.items {
        if !is_exposed_parameter_property(param) {
            continue;
        }
        let BindingPattern::BindingIdentifier(id) = &param.pattern else {
            continue;
        };
        let Some(type_annotation) = param.type_annotation.as_deref() else {
            if let Some(callee) = parameter_default_class(param, &method.value.params) {
                origins.insert(id.name.to_string(), callee.span);
                bindings.push((id.name.to_string(), callee.name.to_string()));
            }
            continue;
        };
        push_array_element_binding(id.name.as_str(), type_annotation, resolve, bindings);
        let Some(type_name) = extract_type_annotation_name(type_annotation) else {
            continue;
        };
        let Some(resolved) = resolve(type_name) else {
            continue;
        };
        if let Some(origin) = resolve_origin(&type_annotation.type_annotation) {
            origins.insert(id.name.to_string(), origin);
        }
        bindings.push((id.name.to_string(), resolved));
    }
}
