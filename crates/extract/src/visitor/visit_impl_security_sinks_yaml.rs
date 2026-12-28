use oxc_ast::ast::{Argument, Expression, ObjectPropertyKind};

use fallow_types::extract::{SinkCallOptions, SinkLiteralValue, SinkObjectProperty};

use super::{
    flatten_callee_path, has_duplicate_static_key, object_key_metadata, object_literal_properties,
    unwrap_static_expr,
};

pub(super) fn unknown_call_options() -> SinkCallOptions {
    SinkCallOptions {
        properties: Vec::new(),
        keys: Vec::new(),
        keys_complete: false,
    }
}

pub(super) fn empty_complete_call_options() -> SinkCallOptions {
    SinkCallOptions {
        properties: Vec::new(),
        keys: Vec::new(),
        keys_complete: true,
    }
}

pub(super) fn object_call_options(expr: &Expression<'_>) -> SinkCallOptions {
    let keys = object_key_metadata(expr);
    SinkCallOptions {
        properties: object_literal_properties(expr),
        keys: keys.keys,
        keys_complete: keys.complete && !has_duplicate_static_key(expr),
    }
}

/// Extract options metadata for `js-yaml` `load(text, options?)` and
/// `loadAll(text, iterator?, options?)` only when an object literal specifies a
/// `schema` property. Returning `None` when no `schema` key is present avoids
/// allocating on unrelated `.load()` calls while preserving v3 and v4 analysis
/// behavior.
pub(super) fn yaml_load_call_options_for_callee(
    callee_path: &str,
    arguments: &[Argument<'_>],
) -> Option<Box<SinkCallOptions>> {
    let is_load_all = is_yaml_load_callee(callee_path)?;
    yaml_load_call_options(is_load_all, arguments).map(Box::new)
}

fn is_yaml_load_callee(callee_path: &str) -> Option<bool> {
    match callee_path.rsplit('.').next() {
        Some("load") => Some(false),
        Some("loadAll") => Some(true),
        _ => None,
    }
}

fn static_yaml_schema_name(expr: &Expression<'_>) -> Option<&'static str> {
    let path = flatten_callee_path(unwrap_static_expr(expr))?;
    match path.rsplit('.').next() {
        Some("DEFAULT_SCHEMA") => Some("DEFAULT_SCHEMA"),
        Some("FAILSAFE_SCHEMA") => Some("FAILSAFE_SCHEMA"),
        Some("JSON_SCHEMA") => Some("JSON_SCHEMA"),
        Some("CORE_SCHEMA") => Some("CORE_SCHEMA"),
        Some("SAFE_SCHEMA") => Some("SAFE_SCHEMA"),
        Some("DEFAULT_SAFE_SCHEMA") => Some("DEFAULT_SAFE_SCHEMA"),
        Some("DEFAULT_FULL_SCHEMA") => Some("DEFAULT_FULL_SCHEMA"),
        _ => None,
    }
}

fn yaml_load_options_arg<'a, 'b>(
    is_load_all: bool,
    arguments: &'b [Argument<'a>],
) -> Option<&'b Argument<'a>> {
    if !is_load_all {
        return arguments.get(1);
    }
    match arguments.len() {
        0 | 1 => None,
        2 => arguments.get(1).filter(|arg| {
            !arg.as_expression().is_some_and(|expr| {
                matches!(
                    unwrap_static_expr(expr),
                    Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
                )
            })
        }),
        _ => arguments.get(2),
    }
}

fn yaml_static_schema_property(obj: &oxc_ast::ast::ObjectExpression<'_>) -> Option<&'static str> {
    obj.properties.iter().find_map(|prop| {
        let ObjectPropertyKind::ObjectProperty(prop) = prop else {
            return None;
        };
        if prop.key.is_computed() || prop.key.static_name()? != "schema" {
            return None;
        }
        static_yaml_schema_name(&prop.value)
    })
}

fn yaml_load_call_options(
    is_load_all: bool,
    arguments: &[Argument<'_>],
) -> Option<SinkCallOptions> {
    let expr = yaml_load_options_arg(is_load_all, arguments)?.as_expression()?;
    let Expression::ObjectExpression(obj) = unwrap_static_expr(expr) else {
        return None;
    };
    let mut options = object_call_options(expr);
    if !options.keys.iter().any(|key| key == "schema") {
        return None;
    }
    if !has_duplicate_static_key(expr)
        && !options.properties.iter().any(|prop| prop.key == "schema")
        && let Some(schema_name) = yaml_static_schema_property(obj)
    {
        options.properties.push(SinkObjectProperty {
            key: "schema".to_string(),
            value: SinkLiteralValue::String(schema_name.to_string()),
        });
    }
    Some(options)
}
