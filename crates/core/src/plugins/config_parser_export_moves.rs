//! Find a value that a rewrite puts under another key, where no reader sees it.
//!
//! `entry: { app: isCi ? ['./a', config.entry.main] : config.entry.main }` uses
//! the path of `main` under `app`. The readers do not read each condition, so
//! the rewritten config can lose a path that the original call shows.

use fallow_extract::JsText;
use oxc_ast::ast::*;
use oxc_ast_visit::Visit;
use oxc_syntax::scope::ScopeFlags;
use rustc_hash::FxHashSet;

use super::super::expression_to_path_string;

/// The keys of a config that hold a path or a package. The value of another key
/// of an argument, such as an option of the config function, is not read before
/// the rewrite.
const READ_KEYS: [&str; 16] = [
    "entry",
    "entryPoints",
    "extends",
    "globalSetup",
    "globalTeardown",
    "include",
    "input",
    "plugins",
    "presets",
    "projects",
    "setupFiles",
    "setupFilesAfterEnv",
    "supportFile",
    "testMatch",
    "transform",
    "use",
];

/// The methods of a list or a string that give a value with the old one in it.
const COPY_METHODS: [&str; 6] = ["concat", "filter", "flat", "flatMap", "map", "slice"];

/// The strings of the configs that the readers find.
#[derive(Default)]
pub(super) struct ConfigStrings {
    visible: FxHashSet<String>,
    hidden: FxHashSet<String>,
}

impl ConfigStrings {
    pub(super) fn of(configs: &[&ObjectExpression<'_>]) -> Self {
        let mut strings = Self::default();
        for config in configs {
            strings.add_object(config, false);
        }
        strings
    }

    /// Whether a string of `value` is only in a part of the new configs that a
    /// reader can skip. `name` is the key of the value, and `is_nested` is true
    /// below the first level of the config.
    pub(super) fn hide(&self, name: &str, value: &Expression<'_>, is_nested: bool) -> bool {
        if !is_nested && !READ_KEYS.contains(&name) {
            return false;
        }
        let mut old = ConfigStrings::default();
        old.add(value, false);
        old.visible
            .iter()
            .any(|text| self.hidden.contains(text) && !self.visible.contains(text))
    }

    fn add(&mut self, value: &Expression<'_>, is_hidden: bool) {
        match value {
            Expression::StringLiteral(text) => {
                let strings = if is_hidden {
                    &mut self.hidden
                } else {
                    &mut self.visible
                };
                strings.insert(text.value.text().into_owned());
            }
            Expression::ObjectExpression(object) => self.add_object(object, is_hidden),
            Expression::ArrayExpression(list) => {
                for element in &list.elements {
                    match element {
                        ArrayExpressionElement::SpreadElement(spread) => {
                            self.add(&spread.argument, true);
                        }
                        _ => {
                            if let Some(element) = element.as_expression() {
                                self.add(element, is_hidden);
                            }
                        }
                    }
                }
            }
            Expression::ConditionalExpression(conditional) => {
                self.add(&conditional.consequent, true);
                self.add(&conditional.alternate, true);
            }
            Expression::LogicalExpression(logical) => {
                self.add(&logical.left, true);
                self.add(&logical.right, true);
            }
            Expression::AwaitExpression(awaited) => self.add(&awaited.argument, true),
            Expression::ArrowFunctionExpression(function) => {
                HiddenStrings(self).visit_arrow_function_expression(function);
            }
            Expression::FunctionExpression(function) => {
                HiddenStrings(self).visit_function(function, ScopeFlags::Function);
            }
            Expression::CallExpression(call) => self.add_call(value, call, is_hidden),
            _ => {
                let inner = value.get_inner_expression();
                if !std::ptr::eq(inner, value) {
                    self.add(inner, true);
                }
            }
        }
    }

    fn add_object(&mut self, object: &ObjectExpression<'_>, is_hidden: bool) {
        for property in &object.properties {
            match property {
                ObjectPropertyKind::ObjectProperty(property) => {
                    self.add(&property.value, is_hidden);
                }
                ObjectPropertyKind::SpreadProperty(spread) => self.add(&spread.argument, true),
                ObjectPropertyKind::MethodProperty(method) => {
                    HiddenStrings(self).visit_function(&method.value, ScopeFlags::Function);
                }
            }
        }
    }

    /// A path helper shows its path. The call of a list method hides its values.
    /// Another call can give a string or a list back, but an object is an option
    /// of the call, such as the template of a plugin.
    fn add_call(&mut self, value: &Expression<'_>, call: &CallExpression<'_>, is_hidden: bool) {
        let list = match &call.callee {
            Expression::StaticMemberExpression(member)
                if COPY_METHODS.contains(&member.property.name.as_str()) =>
            {
                Some(&member.object)
            }
            _ => None,
        };
        if let Some(list) = list {
            self.add(list, true);
        }
        let shows_path = list.is_none() && expression_to_path_string(value).is_some();
        for argument in call.arguments.iter().filter_map(Argument::as_expression) {
            if list.is_some() || !matches!(argument, Expression::ObjectExpression(_)) {
                self.add(argument, is_hidden || !shows_path);
            }
        }
    }
}

/// Adds each string of a function to the hidden strings.
struct HiddenStrings<'s>(&'s mut ConfigStrings);

impl<'a> Visit<'a> for HiddenStrings<'_> {
    fn visit_string_literal(&mut self, text: &StringLiteral<'a>) {
        self.0.hidden.insert(text.value.text().into_owned());
    }
}
