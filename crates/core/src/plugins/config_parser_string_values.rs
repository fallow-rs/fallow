//! The string values of a config expression that holds one path or a list
//! of paths.

use std::path::{Path, PathBuf};

use fallow_extract::JsText;
use oxc_ast::ast::{
    ArrayExpression, ArrayExpressionElement, Expression, ObjectPropertyKind, Program,
};

use super::{
    ParsedConfigAst, PathScope, expression_to_string, find_property, find_stable_binding_init,
    get_nested_expression, lexical_normalize, path_from_config_string, path_string_in,
    path_to_config_string, read_last_config,
};
use crate::plugins::config_parser_array_pushes::collect_added_entries;

/// The strings of a string, an array, an object with string or array values,
/// or a Webpack 5 entry descriptor (`{ import: "..." }`).
///
/// An array element that is an object literal gives its `input` property, as
/// in the Angular CLI schema for `styles`, `scripts` and `polyfills`:
/// `{ "input": "src/x.scss", "bundleName": "x", "inject": false }`.
///
/// A conditional expression gives the values of both branches, because the
/// build picks one branch at run time: `flag ? ["a.ts"] : ["a.ts", "b.ts"]`.
///
/// In a program scope, an identifier of a top-level array binding gives the
/// array values and the values that top-level `push`, `unshift` and `splice`
/// calls add, also in a condition: `if (ci) setup.push("./ci.ts")`.
pub(super) fn string_or_array_in(expr: &Expression, scope: PathScope<'_>) -> Vec<String> {
    match expr {
        Expression::StringLiteral(s) => vec![s.value.text().into_owned()],
        Expression::TemplateLiteral(t) if t.expressions.is_empty() => t
            .quasis
            .first()
            .map(|q| vec![q.value.raw.to_string()])
            .unwrap_or_default(),
        Expression::ArrayExpression(arr) => arr
            .elements
            .iter()
            .filter_map(|el| el.as_expression())
            .flat_map(|e| match e {
                Expression::ObjectExpression(obj) => find_property(obj, "input")
                    .map(|p| string_or_array_in(&p.value, scope))
                    .unwrap_or_default(),
                _ => path_string_in(e, scope).into_iter().collect(),
            })
            .collect(),
        Expression::ObjectExpression(obj) => obj
            .properties
            .iter()
            .flat_map(|p| {
                if let ObjectPropertyKind::ObjectProperty(p) = p {
                    match &p.value {
                        Expression::ArrayExpression(_) => string_or_array_in(&p.value, scope),
                        Expression::ObjectExpression(value_obj) => {
                            find_property(value_obj, "import")
                                .map(|import_prop| string_or_array_in(&import_prop.value, scope))
                                .unwrap_or_default()
                        }
                        _ => path_string_in(&p.value, scope).into_iter().collect(),
                    }
                } else {
                    Vec::new()
                }
            })
            .collect(),
        Expression::ConditionalExpression(conditional) => {
            let mut values = string_or_array_in(&conditional.consequent, scope);
            values.extend(string_or_array_in(&conditional.alternate, scope));
            values
        }
        Expression::ParenthesizedExpression(paren)
            if matches!(paren.expression, Expression::ConditionalExpression(_)) =>
        {
            string_or_array_in(&paren.expression, scope)
        }
        Expression::Identifier(id) => match array_binding_values(&id.name, scope) {
            Some(values) => values,
            None => path_string_in(expr, scope).into_iter().collect(),
        },
        _ => path_string_in(expr, scope).into_iter().collect(),
    }
}

/// The values of a top-level array binding and of its `push`-style calls, or
/// `None` when `name` is not a stable array binding of the program.
fn array_binding_values(name: &str, scope: PathScope<'_>) -> Option<Vec<String>> {
    let program = scope.program()?;
    let Expression::ArrayExpression(array) =
        find_stable_binding_init(program, name, true)?.get_inner_expression()
    else {
        return None;
    };
    // Each element is read as one path. An element can name the binding
    // again (`const a = [{ input: a }]`), so the full reader would recurse.
    let mut values: Vec<String> = array
        .elements
        .iter()
        .filter_map(|element| element.as_expression())
        .filter_map(|element| path_string_in(element, scope))
        .collect();
    let mut added = Vec::new();
    collect_added_entries(&program.body, name, &mut added);
    values.extend(
        added
            .into_iter()
            .filter_map(|argument| argument.as_expression())
            .filter_map(|argument| path_string_in(argument, scope)),
    );
    Some(values)
}

impl ParsedConfigAst<'_, '_> {
    /// Return the last list only if every element is a static string.
    pub(crate) fn static_string_array(&self, prop_path: &[&str]) -> Option<Vec<String>> {
        self.read(|program| {
            read_last_config(program, prop_path, |obj, key_path| {
                static_string_array(get_nested_expression(obj, key_path)?)
            })
        })
    }
}

fn static_string_array(expr: &Expression) -> Option<Vec<String>> {
    match expr {
        Expression::ArrayExpression(arr) => arr
            .elements
            .iter()
            .map(|el| el.as_expression().and_then(expression_to_string))
            .collect(),
        Expression::ParenthesizedExpression(paren) => static_string_array(&paren.expression),
        Expression::TSAsExpression(ts_as) => static_string_array(&ts_as.expression),
        Expression::TSSatisfiesExpression(ts_sat) => static_string_array(&ts_sat.expression),
        _ => None,
    }
}

/// The argument `segment` of a `path.join` or `path.resolve` call, as a segment
/// for [`join_path_segments`]. `anchored` is true after a directory anchor such
/// as `__dirname`, and `earlier` holds the arguments between the two.
///
/// `join` keeps the earlier arguments before a segment with a leading slash,
/// but it ignores an empty argument. `resolve` starts again at that segment.
/// The result starts with `./`, so it stays a file path: `join(__dirname,
/// "/lodash")` does not name the package `lodash`.
pub(super) fn path_argument(
    callee: &str,
    anchored: bool,
    earlier: &[String],
    segment: String,
) -> String {
    let first = !anchored && earlier.iter().all(String::is_empty);
    if callee != "join" || first || !segment.starts_with(['/', '\\']) {
        return segment;
    }
    format!("./{}", segment.trim_start_matches(['/', '\\']))
}

pub(super) fn join_path_segments(segments: &[String]) -> String {
    let mut joined = PathBuf::new();
    for segment in segments {
        joined.push(segment);
    }
    joined.to_string_lossy().replace('\\', "/")
}

/// Collect only top-level string values from an expression.
///
/// For arrays, extracts direct string elements and the first string element of sub-arrays
/// (to handle `["pkg-name", { options }]` tuples). Does NOT recurse into objects.
pub fn collect_shallow_string_values(expr: &Expression) -> Vec<String> {
    let mut values = Vec::new();
    collect_shallow_values_in(expr, None, &mut values);
    values
}

/// Collect top-level string and statically recoverable path values from an
/// expression.
///
/// Handles the same shapes as [`collect_shallow_string_values`], and also
/// evaluates path expressions such as `path.resolve(__dirname, "./file.ts")`
/// and `fileURLToPath(new URL("./file.ts", import.meta.url))` against the
/// directory of `config_path`.
pub fn collect_shallow_path_values(
    expr: &Expression<'_>,
    program: &Program<'_>,
    config_path: &Path,
) -> Vec<String> {
    let scope = match config_path.parent() {
        Some(dir) if dir.is_absolute() => PathScope::ProgramIn { program, dir },
        _ => PathScope::Program(program),
    };
    let mut values = Vec::new();
    collect_shallow_values_in(expr, Some(scope), &mut values);
    values
}

fn collect_shallow_values_in(
    expr: &Expression<'_>,
    scope: Option<PathScope<'_>>,
    values: &mut Vec<String>,
) {
    let expr = expr.get_inner_expression();
    match expr {
        Expression::StringLiteral(s) => {
            values.push(s.value.text().into_owned());
        }
        Expression::ArrayExpression(arr) => collect_shallow_array_values(arr, scope, values),
        Expression::ObjectExpression(obj) => {
            for prop in &obj.properties {
                if let ObjectPropertyKind::ObjectProperty(p) = prop {
                    match p.value.get_inner_expression() {
                        Expression::StringLiteral(s) => {
                            values.push(s.value.text().into_owned());
                        }
                        Expression::ArrayExpression(sub_arr) => {
                            if let Some(first) = sub_arr.elements.first()
                                && let Some(first_expr) = first.as_expression()
                                && let Some(s) = shallow_leaf_value(first_expr, scope)
                            {
                                values.push(s);
                            }
                        }
                        other => {
                            if scope.is_some()
                                && let Some(s) = shallow_leaf_value(other, scope)
                            {
                                values.push(s);
                            }
                        }
                    }
                }
            }
        }
        other => {
            if scope.is_some()
                && let Some(s) = shallow_leaf_value(other, scope)
            {
                values.push(s);
            }
        }
    }
}

fn shallow_leaf_value(expr: &Expression<'_>, scope: Option<PathScope<'_>>) -> Option<String> {
    let Some(scope) = scope else {
        return expression_to_string(expr);
    };
    let inner = expr.get_inner_expression();
    let value = path_string_in(inner, scope)?;
    if matches!(
        inner,
        Expression::StringLiteral(_) | Expression::TemplateLiteral(_)
    ) {
        return Some(value);
    }
    Some(anchor_computed_path(inner, value, scope))
}

fn anchor_computed_path(expr: &Expression<'_>, value: String, scope: PathScope<'_>) -> String {
    if value.starts_with("<rootDir>") || Path::new(&value).is_absolute() {
        return value;
    }
    let is_relative_specifier = value.starts_with('.');
    if is_module_resolve_call(expr) {
        if !is_relative_specifier {
            return value;
        }
        return match scope.dir() {
            Some(dir) if dir.is_absolute() => {
                let joined = lexical_normalize(&dir.join(path_from_config_string(&value)));
                path_to_config_string(&joined)
            }
            _ => value,
        };
    }
    if is_relative_specifier {
        value
    } else {
        format!("./{value}")
    }
}

fn is_module_resolve_call(expr: &Expression<'_>) -> bool {
    let Expression::CallExpression(call) = expr else {
        return false;
    };
    let Expression::StaticMemberExpression(member) = &call.callee else {
        return false;
    };
    if member.property.name != "resolve" {
        return false;
    }
    matches!(&member.object, Expression::Identifier(id) if id.name == "require")
        || matches!(&member.object, Expression::ImportMeta(_))
}

/// Collect the strings and the first string of each tuple in an array. A
/// spread of an array literal, also behind a condition such as
/// `...(isCI ? ['a'] : [])`, adds the values of each branch.
fn collect_shallow_array_values(
    arr: &ArrayExpression<'_>,
    scope: Option<PathScope<'_>>,
    values: &mut Vec<String>,
) {
    for element in &arr.elements {
        let inner = match element {
            ArrayExpressionElement::SpreadElement(spread) => {
                collect_spread_array_values(&spread.argument, scope, values);
                continue;
            }
            element => match element.as_expression() {
                Some(expr) => expr.get_inner_expression(),
                None => continue,
            },
        };
        match inner {
            Expression::StringLiteral(s) => values.push(s.value.text().into_owned()),
            Expression::ArrayExpression(sub_arr) => {
                if let Some(first) = sub_arr.elements.first()
                    && let Some(first_expr) = first.as_expression()
                    && let Some(s) = shallow_leaf_value(first_expr, scope)
                {
                    values.push(s);
                }
            }
            other => {
                if scope.is_some()
                    && let Some(s) = shallow_leaf_value(other, scope)
                {
                    values.push(s);
                }
            }
        }
    }
}

/// Collect the values of a spread argument that is an array literal or a
/// condition with array literal branches.
fn collect_spread_array_values(
    expr: &Expression<'_>,
    scope: Option<PathScope<'_>>,
    values: &mut Vec<String>,
) {
    match expr.get_inner_expression() {
        Expression::ArrayExpression(arr) => collect_shallow_array_values(arr, scope, values),
        Expression::ConditionalExpression(conditional) => {
            collect_spread_array_values(&conditional.consequent, scope, values);
            collect_spread_array_values(&conditional.alternate, scope, values);
        }
        Expression::LogicalExpression(logical) => {
            collect_spread_array_values(&logical.right, scope, values);
        }
        _ => {}
    }
}
