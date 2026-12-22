//! Every path that one config option can have.
//!
//! A config can select an option value at run time, such as
//! `files: isKit3 ? { params: "src/params.ts" } : undefined`. A reader that
//! moves the default patterns of a plugin needs each possible value, and it
//! needs to know when the default of the tool stays possible.

use oxc_ast::ast::{
    Expression, LogicalOperator, ObjectExpression, ObjectPropertyKind, Program, Statement,
};

use super::config_parser::{
    ParsedConfigAst, expression_to_path_string, find_merged_config_objects, find_property,
};

/// The nesting limit for conditional and logical values.
const MAX_BRANCH_DEPTH: usize = 16;

/// The paths that the option at `path` in `object` can have, in source order.
///
/// `None` in the list means that the tool can use its default: the option can
/// be absent, or its value is not a static path. Both branches of a
/// conditional and both sides of a logical expression are possible.
pub fn option_paths(object: &ObjectExpression<'_>, path: &[&str]) -> Vec<Option<String>> {
    let mut values = Vec::new();
    collect_from_object(object, path, 0, &mut values);
    values
}

impl ParsedConfigAst<'_, '_> {
    /// [`option_paths`] of the exported config object, or of each branch when a
    /// conditional selects the config. The list is empty when the config does
    /// not set the first key of `path`.
    pub(crate) fn option_paths(&self, path: &[&str]) -> Vec<Option<String>> {
        let Some(first) = path.first() else {
            return Vec::new();
        };
        self.read(|program| {
            if let Some(conditional) = exported_conditional(program) {
                let mut values = Vec::new();
                collect_from_expression(conditional, path, 0, &mut values);
                return Some(values);
            }
            find_merged_config_objects(program)
                .into_iter()
                .rev()
                .find(|object| find_property(object, first).is_some())
                .map(|object| option_paths(object, path))
        })
        .unwrap_or_default()
    }
}

/// The conditional that selects the default export, also as the first argument
/// of a wrapper such as `defineConfig(...)`.
fn exported_conditional<'a>(program: &'a Program<'a>) -> Option<&'a Expression<'a>> {
    let mut expression = program.body.iter().find_map(|statement| match statement {
        Statement::ExportDefaultDeclaration(export) => export.declaration.as_expression(),
        _ => None,
    })?;
    loop {
        match expression.get_inner_expression() {
            Expression::CallExpression(call) => {
                expression = call.arguments.first()?.as_expression()?;
            }
            Expression::ConditionalExpression(_) => return Some(expression),
            _ => return None,
        }
    }
}

fn collect_from_object(
    object: &ObjectExpression<'_>,
    path: &[&str],
    depth: usize,
    values: &mut Vec<Option<String>>,
) {
    let Some((key, rest)) = path.split_first() else {
        values.push(None);
        return;
    };
    let Some(property) = find_property(object, key) else {
        values.push(None);
        return;
    };
    collect_from_expression(&property.value, rest, depth, values);
    // A later spread can replace the value with one that is not known.
    let is_replaced = object.properties.iter().any(|entry| {
        matches!(entry, ObjectPropertyKind::SpreadProperty(spread)
            if spread.span.start > property.span.start)
    });
    if is_replaced {
        values.push(None);
    }
}

fn collect_from_expression(
    expression: &Expression<'_>,
    path: &[&str],
    depth: usize,
    values: &mut Vec<Option<String>>,
) {
    if depth >= MAX_BRANCH_DEPTH {
        values.push(None);
        return;
    }
    match expression.get_inner_expression() {
        Expression::ConditionalExpression(conditional) => {
            collect_from_expression(&conditional.consequent, path, depth + 1, values);
            collect_from_expression(&conditional.alternate, path, depth + 1, values);
        }
        Expression::LogicalExpression(logical) => {
            if logical.operator == LogicalOperator::And {
                values.push(None);
            } else {
                collect_from_expression(&logical.left, path, depth + 1, values);
            }
            collect_from_expression(&logical.right, path, depth + 1, values);
        }
        Expression::ObjectExpression(object) => {
            collect_from_object(object, path, depth + 1, values);
        }
        inner => values.push(
            path.is_empty()
                .then(|| expression_to_path_string(inner))
                .flatten(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn params(source: &str) -> Vec<Option<String>> {
        ParsedConfigAst::with(source, Path::new("/project/config.ts"), |ast| {
            ast.option_paths(&["files", "params"])
        })
    }

    #[test]
    fn each_possible_value_is_read() {
        let set = |value: &str| Some(value.to_owned());
        assert_eq!(
            params("export default { files: { params: 'a' } };"),
            [set("a")]
        );
        assert_eq!(
            params("export default { files: flag ? { params: 'a' } : undefined };"),
            [set("a"), None]
        );
        assert_eq!(
            params("export default { files: { params: flag ? 'a' : 'b' } };"),
            [set("a"), set("b")]
        );
        assert_eq!(
            params("export default { files: { params: process.env.PARAMS ?? 'a' } };"),
            [None, set("a")]
        );
        assert_eq!(
            params("export default { files: { params: 'a', ...overrides } };"),
            [set("a"), None]
        );
        assert_eq!(
            params("export default { files: { lib: 'x' } };"),
            [None::<String>]
        );
        assert_eq!(
            params("export default defineConfig(flag ? { files: { params: 'a' } } : {});"),
            [set("a"), None]
        );
        assert!(params("export default { other: true };").is_empty());
    }
}
