//! The string values of a config expression that holds one path or a list
//! of paths.

use std::path::PathBuf;

use fallow_extract::JsText;
use oxc_ast::ast::{Argument, Expression, ObjectPropertyKind};

use super::path_helper::local_helper_call_paths;
use super::{
    ParsedConfigAst, PathScope, expression_to_string, find_property, find_stable_binding_init,
    get_nested_expression, path_string_in, read_last_config,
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
                _ => path_strings_in(e, scope),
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
                        _ => path_strings_in(&p.value, scope),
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
            None => path_strings_in(expr, scope),
        },
        _ => path_strings_in(expr, scope),
    }
}

/// The paths that one path expression can give. A call to a local path helper
/// gives more than one path when the program can assign the helper again.
pub(super) fn path_strings_in(expr: &Expression, scope: PathScope<'_>) -> Vec<String> {
    match expr {
        Expression::ParenthesizedExpression(paren) => path_strings_in(&paren.expression, scope),
        Expression::TSAsExpression(ts_as) => path_strings_in(&ts_as.expression, scope),
        Expression::TSSatisfiesExpression(ts_sat) => path_strings_in(&ts_sat.expression, scope),
        Expression::StaticMemberExpression(member) if member.property.name == "pathname" => {
            path_strings_in(&member.object, scope)
        }
        Expression::CallExpression(call) => {
            let Expression::Identifier(callee) = &call.callee else {
                return path_string_in(expr, scope).into_iter().collect();
            };
            if let PathScope::Program(program) = scope {
                let paths = local_helper_call_paths(program, &callee.name, call);
                if !paths.is_empty() {
                    return paths;
                }
            }
            match call.arguments.first().and_then(Argument::as_expression) {
                Some(url) if callee.name == "fileURLToPath" => path_strings_in(url, scope),
                _ => path_string_in(expr, scope).into_iter().collect(),
            }
        }
        _ => path_string_in(expr, scope).into_iter().collect(),
    }
}

/// The values of a top-level array binding and of its `push`-style calls, or
/// `None` when `name` is not a stable array binding of the program.
fn array_binding_values(name: &str, scope: PathScope<'_>) -> Option<Vec<String>> {
    let PathScope::Program(program) = scope else {
        return None;
    };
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
        .flat_map(|element| path_strings_in(element, scope))
        .collect();
    let mut added = Vec::new();
    collect_added_entries(&program.body, name, &mut added);
    values.extend(
        added
            .into_iter()
            .filter_map(|argument| argument.as_expression())
            .flat_map(|argument| path_strings_in(argument, scope)),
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
