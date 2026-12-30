//! Compare what the readers find before and after the rewrite of the exports.
//!
//! A reader can follow a name or a call to a config, but not a spread of the
//! same value. A rewrite that puts such a spread in the config can therefore
//! hide keys that the readers find in the original program.

use std::cell::Cell;

use oxc_ast::ast::*;
use rustc_hash::FxHashMap;

use super::super::multi_config::find_config_objects;
use super::super::wrapped_config::find_function_declaration;
use super::super::{find_variable_init, top_level_variable_declarations};
use super::MAX_NAME_HOPS;
use super::arguments::property_name;
use super::facts::required_module;

/// The most values that one comparison follows. A larger config keeps its
/// original form.
const MAX_STEPS: usize = 100_000;

/// Whether the readers find a key in a config of `original` that a spread in
/// the configs of `rewritten` can hide. A key that the rewritten config
/// certainly does not have is no loss, such as an option of a config function.
pub(super) fn loses_keys(original: &Program<'_>, rewritten: &Program<'_>) -> bool {
    let before = find_config_objects(original);
    let after = find_config_objects(rewritten);
    let sources = SpreadSources {
        program: rewritten,
        steps: Cell::new(MAX_STEPS),
    };
    let has_same_configs = before.len() == after.len();
    before.iter().enumerate().any(|(index, config)| {
        if config.properties.is_empty() {
            return false;
        }
        if has_same_configs {
            return sources.hides_key_of(config, after[index]);
        }
        after
            .iter()
            .all(|rewritten| sources.hides_key_of(config, rewritten))
    })
}

struct SpreadSources<'p> {
    program: &'p Program<'p>,
    steps: Cell<usize>,
}

impl SpreadSources<'_> {
    /// Whether a spread of `rewritten` can give a value to a key of `config`, at
    /// each depth, but the readers do not see that value.
    fn hides_key_of(
        &self,
        config: &ObjectExpression<'_>,
        rewritten: &ObjectExpression<'_>,
    ) -> bool {
        let before = Keys::of(config);
        let after = Keys::of(rewritten);
        before.values.iter().any(|(name, &(index, value))| {
            let found = after.values.get(name);
            let first = found.map_or(0, |(index, _)| index + 1);
            let is_hidden = after.has_spread_with(self, name, first)
                && (found.is_none() || !before.has_spread_with(self, name, index + 1));
            is_hidden
                || matches!(
                    (
                        value.get_inner_expression(),
                        found.map(|(_, value)| value.get_inner_expression()),
                    ),
                    (
                        Expression::ObjectExpression(value),
                        Some(Expression::ObjectExpression(rewritten)),
                    ) if self.hides_key_of(value, rewritten)
                )
        })
    }

    /// Whether an object that `value` gives can have the key `name`.
    fn can_have(&self, value: &Expression<'_>, name: &str, hops: u8) -> bool {
        let Some(steps) = self.steps.get().checked_sub(1) else {
            return true;
        };
        self.steps.set(steps);
        match value.get_inner_expression() {
            Expression::ObjectExpression(object) => {
                object.properties.iter().any(|property| match property {
                    ObjectPropertyKind::SpreadProperty(spread) => {
                        self.can_have(&spread.argument, name, hops)
                    }
                    property => property_name(property).is_none_or(|key| key == name),
                })
            }
            Expression::ConditionalExpression(conditional) => {
                self.can_have(&conditional.consequent, name, hops)
                    || self.can_have(&conditional.alternate, name, hops)
            }
            Expression::LogicalExpression(logical) => {
                self.can_have(&logical.right, name, hops)
                    || (logical.operator != LogicalOperator::And
                        && self.can_have(&logical.left, name, hops))
            }
            Expression::AwaitExpression(awaited) => self.can_have(&awaited.argument, name, hops),
            Expression::CallExpression(call) if required_module(value).is_none() => call
                .arguments
                .iter()
                .filter_map(Argument::as_expression)
                .any(|argument| self.can_have(argument, name, hops)),
            Expression::Identifier(id) => self.can_name_have(&id.name, name, hops),
            Expression::StaticMemberExpression(member) => self.can_member_have(member, name, hops),
            Expression::ComputedMemberExpression(member) => {
                self.can_have(&member.object, name, hops)
            }
            _ => false,
        }
    }

    fn can_name_have(&self, id: &str, name: &str, hops: u8) -> bool {
        if let Some(init) = find_variable_init(self.program, id) {
            return hops > 0 && self.can_have(init, name, hops - 1);
        }
        // A name of a function in the config can hold each value.
        id != "undefined"
            && id != "process"
            && !is_imported(self.program, id)
            && find_function_declaration(self.program, id).is_none()
    }

    /// `base.build` has the keys of that value, when the file shows it.
    fn can_member_have(&self, member: &StaticMemberExpression<'_>, name: &str, hops: u8) -> bool {
        if let Expression::Identifier(id) = member.object.get_inner_expression()
            && let Some(init) = find_variable_init(self.program, &id.name)
        {
            if required_module(init).is_some() {
                return false;
            }
            if let Expression::ObjectExpression(object) = init.get_inner_expression()
                && let Some((_, value)) = Keys::of(object).values.get(member.property.name.as_str())
            {
                return hops > 0 && self.can_have(value, name, hops - 1);
            }
            return true;
        }
        self.can_have(&member.object, name, hops)
    }
}

/// The last value of each key of one object, and its spreads.
struct Keys<'e, 'a> {
    values: FxHashMap<String, (usize, &'e Expression<'a>)>,
    spreads: Vec<(usize, &'e Expression<'a>)>,
}

impl<'e, 'a> Keys<'e, 'a> {
    fn of(object: &'e ObjectExpression<'a>) -> Self {
        let mut keys = Self {
            values: FxHashMap::default(),
            spreads: Vec::new(),
        };
        for (index, property) in object.properties.iter().enumerate() {
            match property {
                ObjectPropertyKind::SpreadProperty(spread) => {
                    keys.spreads.push((index, &spread.argument));
                }
                ObjectPropertyKind::ObjectProperty(value) => {
                    if let Some(name) = property_name(property) {
                        keys.values.insert(name, (index, &value.value));
                    }
                }
                ObjectPropertyKind::MethodProperty(_) => {}
            }
        }
        keys
    }

    /// Whether a spread at `first` or later can have the key `name`.
    fn has_spread_with(&self, sources: &SpreadSources<'_>, name: &str, first: usize) -> bool {
        self.spreads
            .iter()
            .any(|(index, spread)| *index >= first && sources.can_have(spread, name, MAX_NAME_HOPS))
    }
}

/// Whether the file gets `name` from another module.
fn is_imported(program: &Program<'_>, name: &str) -> bool {
    let has_name = |pattern: &BindingPattern<'_>| {
        pattern
            .get_binding_identifiers()
            .iter()
            .any(|id| id.name == name)
    };
    program.body.iter().any(|statement| {
        matches!(statement, Statement::ImportDeclaration(import)
            if import.specifiers.iter().flatten().any(|specifier| specifier.local().name == name))
    }) || top_level_variable_declarations(program)
        .flat_map(|declaration| &declaration.declarations)
        .any(|declarator| {
            has_name(&declarator.id)
                && declarator
                    .init
                    .as_ref()
                    .is_some_and(|init| required_module(init).is_some())
        })
}
