//! A config option that holds a list of directories, with the information
//! whether Fallow can read all of it.

use oxc_ast::ast::{
    Argument, ArrayExpressionElement, Expression, ObjectExpression, ObjectPropertyKind, Program,
};
use oxc_span::GetSpan;
use rustc_hash::FxHashSet;

use super::super::{
    ParsedConfigAst, find_merged_config_objects, find_property, find_stable_binding_init,
    is_dirname_anchor, path_string_in,
};
use super::{PathScope, is_dirname_constant};
use crate::plugins::config_parser_array_pushes::collect_added_entries;

/// The maximum number of constants and nested lists that one option goes
/// through.
const MAX_LIST_DEPTH: usize = 8;

/// The paths of a list option. `"."` is the directory of the config file.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct PathList {
    pub paths: Vec<String>,
    /// Whether the option can hold other paths.
    pub has_unknown: bool,
    /// The constants whose entries are in `paths`. Without it, lists that spread
    /// each other many times take exponential time.
    read_constants: FxHashSet<String>,
}

/// The value of an option in a config object.
enum OptionValue<'a> {
    Absent,
    /// An object on the way to the option is not a literal.
    Unknown,
    Value(&'a Expression<'a>),
}

impl ParsedConfigAst<'_, '_> {
    /// The paths of the option at `prop_path`, from each merged config object.
    pub(crate) fn path_list(&self, prop_path: &[&str]) -> PathList {
        self.read(|program| {
            let mut list = PathList::default();
            for object in find_merged_config_objects(program) {
                match option_value(object, prop_path) {
                    OptionValue::Absent => {}
                    OptionValue::Unknown => list.has_unknown = true,
                    OptionValue::Value(value) => list.add(program, value, 0),
                }
            }
            Some(list)
        })
        .unwrap_or_default()
    }

    /// The number of config objects that set the option at `prop_path`, also with a
    /// value that Fallow cannot read.
    pub(crate) fn option_count(&self, prop_path: &[&str]) -> usize {
        self.read(|program| {
            Some(
                find_merged_config_objects(program)
                    .into_iter()
                    .filter(|object| {
                        matches!(option_value(object, prop_path), OptionValue::Value(_))
                    })
                    .count(),
            )
        })
        .unwrap_or_default()
    }
}

fn option_value<'a>(object: &'a ObjectExpression<'a>, prop_path: &[&str]) -> OptionValue<'a> {
    let mut object = object;
    for (depth, key) in prop_path.iter().enumerate() {
        let Some(property) = find_property(object, key) else {
            // A spread in the config object itself is common and seldom sets
            // the option. A spread closer to the option often does.
            let can_be_spread = depth > 0
                && object
                    .properties
                    .iter()
                    .any(|property| matches!(property, ObjectPropertyKind::SpreadProperty(_)));
            return if can_be_spread {
                OptionValue::Unknown
            } else {
                OptionValue::Absent
            };
        };
        if depth + 1 == prop_path.len() {
            return OptionValue::Value(&property.value);
        }
        let Expression::ObjectExpression(nested) = property.value.get_inner_expression() else {
            return OptionValue::Unknown;
        };
        object = nested;
    }
    OptionValue::Absent
}

impl PathList {
    fn add<'a>(&mut self, program: &'a Program<'a>, value: &'a Expression<'a>, depth: usize) {
        if depth > MAX_LIST_DEPTH {
            self.has_unknown = true;
            return;
        }
        match value.get_inner_expression() {
            Expression::ArrayExpression(list) => {
                for element in &list.elements {
                    match element {
                        ArrayExpressionElement::SpreadElement(spread) => {
                            self.add(program, &spread.argument, depth + 1);
                        }
                        ArrayExpressionElement::Elision(_) => {}
                        element => self.add_path(program, element.as_expression()),
                    }
                }
            }
            Expression::ConditionalExpression(conditional) => {
                self.add(program, &conditional.consequent, depth + 1);
                self.add(program, &conditional.alternate, depth + 1);
            }
            Expression::Identifier(name) => {
                match find_stable_binding_init(program, &name.name, true) {
                    Some(init)
                        if matches!(
                            init.get_inner_expression(),
                            Expression::ArrayExpression(_)
                        ) =>
                    {
                        if !self.read_constants.insert(name.name.to_string()) {
                            return;
                        }
                        self.add(program, init, depth + 1);
                        let mut added = Vec::new();
                        collect_added_entries(&program.body, &name.name, &mut added);
                        self.has_unknown |= has_other_calls(program, &name.name, &added);
                        for argument in added {
                            self.add_path(program, argument.as_expression());
                        }
                    }
                    _ => self.add_path(program, Some(value)),
                }
            }
            value => self.add_path(program, Some(value)),
        }
    }

    fn add_path(&mut self, program: &Program<'_>, value: Option<&Expression<'_>>) {
        let scope = PathScope::Program(program);
        let path = value.and_then(|value| {
            if is_config_dir(value.get_inner_expression(), scope) {
                Some(".".to_owned())
            } else {
                path_string_in(value, scope)
            }
        });
        match path {
            Some(path) => self.paths.push(path),
            None => self.has_unknown = true,
        }
    }
}

/// Whether the source has a call that adds entries to `binding`, but none of
/// `added`. For example, a function body can add entries.
fn has_other_calls(program: &Program<'_>, binding: &str, added: &[&Argument<'_>]) -> bool {
    let mut calls: Vec<usize> = ["push", "unshift", "splice"]
        .iter()
        .flat_map(|method| {
            let call = format!("{binding}.{method}(");
            let starts = program.source_text.match_indices(&call);
            starts.map(|(start, _)| start).collect::<Vec<_>>()
        })
        .collect();
    calls.sort_unstable();
    // The call of an argument is the last call that starts before it.
    let calls_of_added: FxHashSet<usize> = added
        .iter()
        .filter_map(|argument| {
            let start = argument.span().start as usize;
            calls.partition_point(|call| *call < start).checked_sub(1)
        })
        .collect();
    calls_of_added.len() < calls.len()
}

/// Whether `value` is the directory of the config file: an anchor such as
/// `__dirname`, or `path.resolve(__dirname)`.
fn is_config_dir(value: &Expression<'_>, scope: PathScope<'_>) -> bool {
    let is_anchor =
        |value: &Expression<'_>| is_dirname_anchor(value) || is_dirname_constant(value, scope);
    if is_anchor(value) {
        return true;
    }
    let Expression::CallExpression(call) = value else {
        return false;
    };
    let name = match &call.callee {
        Expression::Identifier(name) => name.name.as_str(),
        Expression::StaticMemberExpression(member) => member.property.name.as_str(),
        _ => return false,
    };
    matches!(name, "resolve" | "join")
        && matches!(
            call.arguments.as_slice(),
            [argument] if argument.as_expression().is_some_and(is_anchor)
        )
}
