//! Compare what the readers find before and after the rewrite of the exports.
//!
//! A reader can follow a name or a call to a config, but not a spread of the
//! same value. A rewrite that puts such a spread in the config can therefore
//! hide keys that the readers find in the original program.

use std::cell::{Cell, OnceCell};

use oxc_ast::ast::*;
use oxc_span::ContentEq;
use rustc_hash::{FxHashMap, FxHashSet};

use super::super::merge_config::MAX_MULTI_CONFIGS;
use super::super::multi_config::{find_config_objects, find_default_export_array};
use super::super::wrapped_config::find_function_declaration;
use super::super::{
    array_element_objects, expression_to_path_string, find_config_merge_arguments,
    find_merged_config_objects, find_variable_init, object_expression,
    top_level_variable_declarations,
};
use super::MAX_NAME_HOPS;
use super::arguments::property_name;
use super::facts::required_module;
use super::moves::ConfigStrings;

/// The most values and keys that one comparison reads. A larger config keeps
/// its original form.
const MAX_STEPS: usize = 1_000_000;

/// The most values of one exported list that the comparison looks up. Each
/// lookup reads the program. A longer list keeps its original form.
const MAX_LIST_LOOKUPS: usize = 256;

/// The keys that select the test files of Playwright. A project takes each key
/// that it does not have from the config.
const SCOPE_KEYS: [&str; 4] = ["projects", "testDir", "testIgnore", "testMatch"];

/// Whether the readers find a key in a config of `original` that the configs of
/// `rewritten` can have, but no longer show. A key that the rewritten config
/// certainly does not have is no loss, such as an option of a config function.
pub(super) fn loses_keys(original: &Program<'_>, rewritten: &Program<'_>) -> bool {
    let before = find_config_objects(original);
    let after = find_config_objects(rewritten);
    let sources = SpreadSources {
        program: rewritten,
        steps: Cell::new(MAX_STEPS),
        strings: ConfigStrings::of(&after),
    };
    let has_loss = sources.hide_key_of(&before, &after);
    let finds_config = before.iter().any(|config| !config.properties.is_empty());
    // The readers take a limited number of configs, so a new one can hide the last.
    if has_loss
        || (finds_config && after.len() >= MAX_MULTI_CONFIGS)
        || (finds_config && unread_elements(rewritten) > unread_elements(original))
        || moves_to_list(original, rewritten)
    {
        return true;
    }
    // Some tools merge each argument of an exported call.
    let arguments = find_config_merge_arguments(original).unwrap_or_default();
    arguments.iter().enumerate().any(|(index, config)| {
        let is_open = arguments[index + 1..].iter().any(Option::is_none);
        let level = if is_open { Level::Merged } else { Level::Top };
        config.is_some_and(|config| {
            !config.properties.is_empty()
                && (after.is_empty()
                    || after
                        .iter()
                        .any(|rewritten| sources.hides_key_of(config, rewritten, level)))
        })
    }) || loses_element(&sources, original)
}

/// Whether the rewrite gives a list with the keys of the one config that the
/// readers found before. Some readers do not read the configs of a list.
fn moves_to_list(original: &Program<'_>, rewritten: &Program<'_>) -> bool {
    let before = find_merged_config_objects(original);
    if before.is_empty() || !find_merged_config_objects(rewritten).is_empty() {
        return false;
    }
    let names = |configs: Vec<&ObjectExpression<'_>>| -> FxHashSet<String> {
        configs
            .into_iter()
            .flat_map(|config| config.properties.iter().filter_map(property_name))
            .collect()
    };
    !names(before).is_disjoint(&names(find_config_objects(rewritten)))
}

/// The number of elements in the exported list that are no object literals.
fn unread_elements(program: &Program<'_>) -> usize {
    find_default_export_array(program).map_or(0, |list| {
        list.elements
            .iter()
            .filter(|element| {
                element
                    .as_expression()
                    .and_then(object_expression)
                    .is_none()
            })
            .count()
    })
}

/// Whether the readers of a list find less in one of its elements. They also
/// follow the arguments of a call that is an element.
fn loses_element(sources: &SpreadSources<'_>, original: &Program<'_>) -> bool {
    let (Some(before), Some(after)) = (
        find_default_export_array(original),
        find_default_export_array(sources.program),
    ) else {
        return false;
    };
    if before.elements.len() != after.elements.len() {
        return false;
    }
    let lookups: usize = [before, after]
        .iter()
        .flat_map(|list| &list.elements)
        .filter_map(ArrayExpressionElement::as_expression)
        .map(|element| match element.get_inner_expression() {
            Expression::ObjectExpression(_) => 0,
            Expression::CallExpression(call) => call.arguments.len(),
            _ => 1,
        })
        .sum();
    lookups > MAX_LIST_LOOKUPS
        || before
            .elements
            .iter()
            .zip(&after.elements)
            .filter_map(|(before, after)| Some((before.as_expression()?, after.as_expression()?)))
            .any(|(before, after)| {
                let configs = array_element_objects(original, before);
                let found = array_element_objects(sources.program, after);
                configs.is_some_and(|(configs, _)| {
                    sources.hide_key_of(&configs, &found.unwrap_or_default().0)
                })
            })
}

/// The place of an object in the config.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Level {
    Top,
    /// An argument of an exported call, when a later argument is not known.
    /// That argument can already replace each key.
    Merged,
    Nested,
}

struct SpreadSources<'p> {
    program: &'p Program<'p>,
    steps: Cell<usize>,
    /// The strings of the configs that the readers find in `program`.
    strings: ConfigStrings,
}

impl SpreadSources<'_> {
    /// Whether `after` hides a key of a config in `before`. The configs match by
    /// position when both have the same number.
    fn hide_key_of(
        &self,
        before: &[&ObjectExpression<'_>],
        after: &[&ObjectExpression<'_>],
    ) -> bool {
        before.iter().enumerate().any(|(index, config)| {
            if config.properties.is_empty() {
                return false;
            }
            if before.len() == after.len() {
                return self.hides_key_of(config, after[index], Level::Top);
            }
            after.is_empty()
                || after
                    .iter()
                    .any(|rewritten| self.hides_key_of(config, rewritten, Level::Top))
        })
    }

    /// Whether `rewritten` can have a key of `config`, at each depth, but does
    /// not show its value like `config`.
    fn hides_key_of(
        &self,
        config: &ObjectExpression<'_>,
        rewritten: &ObjectExpression<'_>,
        level: Level,
    ) -> bool {
        let before = Keys::of(config);
        let after = Keys::of(rewritten);
        if !self.takes(before.values.len() + after.values.len()) {
            return true;
        }
        if opens_scope(&before, &after) {
            return true;
        }
        before.values.iter().any(|(name, &(index, value))| {
            let is_moved = || self.strings.hide(name, value, level == Level::Nested);
            let Some(&(found, rewritten)) = after.values.get(name) else {
                return after
                    .unread
                    .as_ref()
                    .is_none_or(|names| names.contains(name))
                    || after.has_spread_with(self, name)
                    || is_moved();
            };
            // Some readers take no value before a spread that they do not know.
            if level != Level::Merged
                && after.has_spread_after(found)
                && !before.has_spread_after(index)
            {
                return true;
            }
            !self.keeps_value(value, rewritten) || is_moved()
        })
    }

    /// Whether a reader that finds `before` finds the same in `after`, or `after`
    /// is another value that the file fully shows. A reader can skip a condition,
    /// a function or a value in a type annotation, so none of them is enough.
    fn keeps_value(&self, before: &Expression<'_>, after: &Expression<'_>) -> bool {
        if !self.takes(0) {
            return false;
        }
        let value = before.get_inner_expression();
        if before.content_eq(after) || is_plain_value(value) || self.is_complete(after) {
            return true;
        }
        match (value, after) {
            (Expression::ObjectExpression(value), Expression::ObjectExpression(after)) => {
                !self.hides_key_of(value, after, Level::Nested)
            }
            (Expression::ArrayExpression(value), Expression::ArrayExpression(after)) => {
                let configs: Vec<_> = after.elements.iter().map(element_keys).collect();
                value.elements.iter().all(|element| {
                    element
                        .as_expression()
                        .is_none_or(|element| self.has_element(after, &configs, element))
                })
            }
            (Expression::ObjectExpression(_), _) => false,
            (_, Expression::ArrayExpression(after)) => self.has_element(after, &[], value),
            _ => false,
        }
    }

    /// Whether `list` shows `value`, or an object with each key of `value`.
    /// `configs` has the keys of the objects in the list.
    fn has_element(
        &self,
        list: &ArrayExpression<'_>,
        configs: &[Option<Keys<'_, '_>>],
        value: &Expression<'_>,
    ) -> bool {
        if !self.takes(list.elements.len()) {
            return false;
        }
        let is_same = |element: &ArrayExpressionElement<'_>| {
            element
                .as_expression()
                .is_some_and(|element| element.content_eq(value))
        };
        if is_plain_value(value) || list.elements.iter().any(is_same) {
            return true;
        }
        let Some(value) = object_expression(value).map(Keys::of) else {
            return false;
        };
        !value.values.is_empty()
            && configs.iter().flatten().any(|config| {
                config.unread.is_some()
                    && value.values.iter().all(|(name, (_, value))| {
                        config.values.get(name).is_some_and(|(found, element)| {
                            element.content_eq(value) && !config.has_spread_after(*found)
                        })
                    })
            })
    }

    /// Whether the file shows `value` at each depth, in a form that each reader
    /// can read.
    fn is_complete(&self, value: &Expression<'_>) -> bool {
        self.takes(0)
            && match value {
                Expression::ObjectExpression(object) => {
                    object.properties.iter().all(|property| match property {
                        ObjectPropertyKind::ObjectProperty(entry) => {
                            !entry.key.is_computed()
                                && property_name(property).is_some()
                                && self.is_complete(&entry.value)
                        }
                        _ => false,
                    })
                }
                Expression::ArrayExpression(list) => list.elements.iter().all(|element| {
                    element
                        .as_expression()
                        .is_some_and(|element| self.is_complete(element))
                }),
                Expression::StringLiteral(_) | Expression::RegExpLiteral(_) => true,
                Expression::TemplateLiteral(template) => template.expressions.is_empty(),
                _ => is_plain_value(value),
            }
    }

    /// Whether the comparison can still read `count` more values.
    fn takes(&self, count: usize) -> bool {
        let left = self.steps.get().checked_sub(count + 1);
        self.steps.set(left.unwrap_or_default());
        left.is_some()
    }

    /// Add the keys that an object of `value` can have to `keys`. `None` when it
    /// can have each key.
    fn add_keys(
        &self,
        value: &Expression<'_>,
        hops: u8,
        keys: &mut FxHashSet<String>,
    ) -> Option<()> {
        if !self.takes(0) {
            return None;
        }
        match value.get_inner_expression() {
            Expression::ObjectExpression(object) => {
                self.takes(object.properties.len()).then_some(())?;
                for property in &object.properties {
                    if let ObjectPropertyKind::SpreadProperty(spread) = property {
                        self.add_keys(&spread.argument, hops, keys)?;
                    } else {
                        keys.insert(property_name(property)?);
                    }
                }
            }
            Expression::ConditionalExpression(conditional) => {
                self.add_keys(&conditional.consequent, hops, keys)?;
                self.add_keys(&conditional.alternate, hops, keys)?;
            }
            Expression::LogicalExpression(logical) => {
                self.add_keys(&logical.right, hops, keys)?;
                if logical.operator != LogicalOperator::And {
                    self.add_keys(&logical.left, hops, keys)?;
                }
            }
            Expression::AwaitExpression(awaited) => {
                self.add_keys(&awaited.argument, hops, keys)?;
            }
            Expression::CallExpression(call) if required_module(value).is_none() => {
                for argument in call.arguments.iter().filter_map(Argument::as_expression) {
                    self.add_keys(argument, hops, keys)?;
                }
            }
            Expression::Identifier(id) => self.add_name_keys(&id.name, hops, keys)?,
            Expression::StaticMemberExpression(member) => {
                self.add_member_keys(member, hops, keys)?;
            }
            Expression::ComputedMemberExpression(member) => {
                self.add_keys(&member.object, hops, keys)?;
            }
            _ => {}
        }
        Some(())
    }

    fn add_name_keys(&self, id: &str, hops: u8, keys: &mut FxHashSet<String>) -> Option<()> {
        if let Some(init) = find_variable_init(self.program, id) {
            return self.add_keys(init, hops.checked_sub(1)?, keys);
        }
        // A name of a function in the config can hold each value.
        (id == "undefined"
            || id == "process"
            || is_imported(self.program, id)
            || find_function_declaration(self.program, id).is_some())
        .then_some(())
    }

    /// `base.build` has the keys of that value, when the file shows it.
    fn add_member_keys(
        &self,
        member: &StaticMemberExpression<'_>,
        hops: u8,
        keys: &mut FxHashSet<String>,
    ) -> Option<()> {
        if let Expression::Identifier(id) = member.object.get_inner_expression()
            && let Some(init) = find_variable_init(self.program, &id.name)
        {
            if required_module(init).is_some() {
                return Some(());
            }
            let Expression::ObjectExpression(object) = init.get_inner_expression() else {
                return None;
            };
            self.takes(object.properties.len()).then_some(())?;
            let own = Keys::of(object);
            let (_, value) = own.values.get(member.property.name.as_str())?;
            return self.add_keys(value, hops.checked_sub(1)?, keys);
        }
        self.add_keys(&member.object, hops, keys)
    }
}

/// Whether `after` has a new selection of test files that a reader cannot fully
/// read. That selection can hide a pattern of `before` that stays the same.
fn opens_scope(before: &Keys<'_, '_>, after: &Keys<'_, '_>) -> bool {
    let has_scope = SCOPE_KEYS
        .iter()
        .any(|name| before.values.contains_key(*name));
    has_scope
        && SCOPE_KEYS.iter().any(|name| {
            after.values.get(*name).is_some_and(|(_, value)| {
                let is_same = before
                    .values
                    .get(*name)
                    .is_some_and(|(_, old)| old.content_eq(value));
                !is_same && !shows_scope(value)
            })
        })
}

/// Whether a reader sees which test files `value` selects. `value` is a pattern,
/// a directory, a project or a list of them.
fn shows_scope(value: &Expression<'_>) -> bool {
    match value {
        Expression::ArrayExpression(list) => list
            .elements
            .iter()
            .all(|element| element.as_expression().is_some_and(shows_scope)),
        Expression::ObjectExpression(object) => {
            let keys = Keys::of(object);
            keys.spreads.is_empty()
                && keys.unread.is_some()
                && SCOPE_KEYS.iter().all(|name| {
                    keys.values
                        .get(*name)
                        .is_none_or(|(_, value)| shows_scope(value))
                })
        }
        Expression::RegExpLiteral(_) => true,
        _ => expression_to_path_string(value).is_some(),
    }
}

/// Whether `value` holds no path, name or pattern for a reader.
fn is_plain_value(value: &Expression<'_>) -> bool {
    matches!(
        value,
        Expression::NumericLiteral(_) | Expression::BooleanLiteral(_) | Expression::NullLiteral(_)
    ) || matches!(value, Expression::Identifier(id) if id.name == "undefined")
}

/// The keys of a list element that is an object.
fn element_keys<'e, 'a>(element: &'e ArrayExpressionElement<'a>) -> Option<Keys<'e, 'a>> {
    match element.as_expression()? {
        Expression::ObjectExpression(object) => Some(Keys::of(object)),
        _ => None,
    }
}

/// The last value of each key of one object, and its spreads.
struct Keys<'e, 'a> {
    values: FxHashMap<String, (usize, &'e Expression<'a>)>,
    spreads: Vec<(usize, &'e Expression<'a>)>,
    /// The keys whose value is a method. `None` when a key is computed, because
    /// some readers do not take its name.
    unread: Option<FxHashSet<String>>,
    /// The keys that the spreads can have. `None` when they can have each key.
    possible: OnceCell<Option<FxHashSet<String>>>,
}

impl<'e, 'a> Keys<'e, 'a> {
    fn of(object: &'e ObjectExpression<'a>) -> Self {
        let mut keys = Self {
            values: FxHashMap::default(),
            spreads: Vec::new(),
            unread: Some(FxHashSet::default()),
            possible: OnceCell::new(),
        };
        for (index, property) in object.properties.iter().enumerate() {
            match property {
                ObjectPropertyKind::SpreadProperty(spread) => {
                    keys.spreads.push((index, &spread.argument));
                }
                ObjectPropertyKind::ObjectProperty(value) => {
                    if value.key.is_computed() {
                        keys.unread = None;
                    }
                    if let Some(name) = property_name(property) {
                        keys.values.insert(name, (index, &value.value));
                    }
                }
                ObjectPropertyKind::MethodProperty(_) => {
                    let name = property_name(property);
                    keys.unread = keys.unread.zip(name).map(|(mut names, name)| {
                        keys.values.remove(&name);
                        names.insert(name);
                        names
                    });
                }
            }
        }
        keys
    }

    fn has_spread_after(&self, index: usize) -> bool {
        self.spreads.last().is_some_and(|(last, _)| *last > index)
    }

    /// Whether a spread can have the key `name`.
    fn has_spread_with(&self, sources: &SpreadSources<'_>, name: &str) -> bool {
        let keys = self.possible.get_or_init(|| {
            let mut keys = FxHashSet::default();
            for (_, spread) in &self.spreads {
                sources.add_keys(spread, MAX_NAME_HOPS, &mut keys)?;
            }
            Some(keys)
        });
        keys.as_ref().is_none_or(|keys| keys.contains(name))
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
