//! Put the arguments of a config function in the place of its parameters.

use std::cell::Cell;
use std::rc::Rc;

use oxc_allocator::{Allocator, CloneIn, TakeIn};
use oxc_ast::ast::*;
use oxc_ast::builder::AstBuilder;
use oxc_ast_visit::{Visit, VisitMut, walk_mut};
use oxc_span::{GetSpan, Span};
use rustc_hash::{FxHashMap, FxHashSet};

use super::super::const_inline::CopySize;
use super::super::visitors::is_object_assign_call;
use super::facts::{BoundNames, Declarations, referenced_names};
use super::{MAX_NAME_HOPS, charge, splice_literal_spreads};

/// The most objects and properties that one call reads to find the values of its
/// parameters.
const MAX_KEY_STEPS: usize = 16_384;

/// The value of one key of an argument.
pub(super) enum KeyValue<'e, 'a> {
    Value(&'e Expression<'a>),
    /// The object does not have the key.
    Absent,
    /// The file does not show the value.
    Unknown,
}

/// Reads the keys of an object through the constants of the program.
pub(super) struct KeyReader<'e, 'a> {
    pub(super) program: &'e Program<'a>,
    pub(super) declarations: Rc<Declarations>,
    pub(super) stable_names: Rc<FxHashSet<String>>,
    /// The result of [`Effects::exposures`](super::effects::Effects).
    pub(super) exposures: Rc<FxHashMap<String, Vec<Span>>>,
    /// The call that this reader resolves, and the function that it calls.
    pub(super) own: [Span; 2],
    /// The number of properties read so far, with [`MAX_KEY_STEPS`] as limit.
    pub(super) steps: Cell<usize>,
}

impl<'e, 'a> KeyReader<'e, 'a> {
    /// Whether `value` is not `undefined`, so a default value has no use.
    pub(super) fn is_defined(&self, value: &Expression<'a>, hops: u8) -> bool {
        match value.get_inner_expression() {
            Expression::StringLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::RegExpLiteral(_)
            | Expression::TemplateLiteral(_)
            | Expression::BinaryExpression(_)
            | Expression::ObjectExpression(_)
            | Expression::ArrayExpression(_)
            | Expression::ArrowFunctionExpression(_)
            | Expression::FunctionExpression(_)
            | Expression::NewExpression(_) => true,
            Expression::CallExpression(call) => self.declarations.gives_string(&call.callee),
            Expression::Identifier(id) => {
                matches!(id.name.as_str(), "__dirname" | "__filename")
                    || (self.stable_names.contains(id.name.as_str())
                        && hops > 0
                        && self
                            .declarations
                            .init(self.program, &id.name)
                            .is_some_and(|init| self.is_defined(init, hops - 1)))
            }
            _ => false,
        }
    }

    /// Whether a call can change the object in `name` before the own call reads
    /// it. An outer call runs later, and the direct form of a function has the
    /// same calls as the function.
    fn is_exposed(&self, name: &str) -> bool {
        let [call, function] = self.own;
        self.exposures.get(name).is_some_and(|calls| {
            calls
                .iter()
                .any(|other| !encloses(*other, call) && !encloses(function, *other))
        })
    }

    /// The value of `key` in `value`, also through the spreads of the object.
    pub(super) fn value(&self, value: &'e Expression<'a>, key: &str, hops: u8) -> KeyValue<'e, 'a> {
        self.steps.set(self.steps.get() + 1);
        let Some(hops) = hops.checked_sub(1) else {
            return KeyValue::Unknown;
        };
        if self.steps.get() > MAX_KEY_STEPS {
            return KeyValue::Unknown;
        }
        let object = match value.get_inner_expression() {
            Expression::ObjectExpression(object) => object,
            Expression::Identifier(id)
                if self.stable_names.contains(id.name.as_str()) && !self.is_exposed(&id.name) =>
            {
                return match self.declarations.init(self.program, &id.name) {
                    Some(init) => self.value(init, key, hops),
                    None => KeyValue::Unknown,
                };
            }
            _ => return KeyValue::Unknown,
        };
        for property in object.properties.iter().rev() {
            self.steps.set(self.steps.get() + 1);
            if self.steps.get() > MAX_KEY_STEPS {
                return KeyValue::Unknown;
            }
            if let ObjectPropertyKind::SpreadProperty(spread) = property {
                match self.value(&spread.argument, key, hops) {
                    KeyValue::Absent => continue,
                    found => return found,
                }
            }
            match (property_name(property), property) {
                (Some(name), _) if name != key => {}
                (Some(_), ObjectPropertyKind::ObjectProperty(property)) => {
                    return KeyValue::Value(&property.value);
                }
                _ => return KeyValue::Unknown,
            }
        }
        KeyValue::Absent
    }
}

fn encloses(outer: Span, inner: Span) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

/// The static key of a property, or `None` for a spread and a computed key.
pub(super) fn property_name(property: &ObjectPropertyKind<'_>) -> Option<String> {
    match property {
        ObjectPropertyKind::ObjectProperty(property) => static_property_name(&property.key),
        ObjectPropertyKind::MethodProperty(property) => static_property_name(&property.key),
        ObjectPropertyKind::SpreadProperty(_) => None,
    }
}

/// Whether the readers can see each key of `object`. A getter gives a value
/// that they do not read, and a computed key can replace each other key.
pub(super) fn has_known_keys(object: &ObjectExpression<'_>) -> bool {
    object.properties.iter().all(|property| match property {
        ObjectPropertyKind::SpreadProperty(_) => true,
        ObjectPropertyKind::ObjectProperty(property) => {
            static_property_name(&property.key).is_some()
        }
        ObjectPropertyKind::MethodProperty(property) => {
            property.kind == ObjectMethodKind::Method
                && static_property_name(&property.key).is_some()
        }
    })
}

/// Remove each property that a later property with the same key replaces.
pub(super) fn keep_last_keys(object: &mut ObjectExpression<'_>) {
    let mut later_keys = FxHashSet::default();
    let mut keep: Vec<bool> = object
        .properties
        .iter()
        .rev()
        .map(|property| property_name(property).is_none_or(|name| later_keys.insert(name)))
        .collect();
    object.properties.retain(|_| keep.pop().unwrap_or(true));
}

/// The static name of a key. `__proto__` is no key, because it sets the
/// prototype, which can have each other key.
pub(super) fn static_property_name(key: &PropertyKey<'_>) -> Option<String> {
    let name = key.static_name()?;
    name.as_str()
        .filter(|name| *name != "__proto__")
        .map(str::to_owned)
}

/// Puts a copy of the argument in the place of each parameter name, and a copy
/// of the value of `argument.key` in the place of `parameter.key`. The copies
/// take their size from `budget`.
pub(super) struct ArgumentBinder<'e, 'a> {
    pub(super) allocator: &'a Allocator,
    pub(super) keys: KeyReader<'e, 'a>,
    pub(super) values: FxHashMap<String, &'e Expression<'a>>,
    /// The parameters with a value that is not known.
    pub(super) unknown: FxHashSet<String>,
    /// The parameters that are `undefined`, because the call omits them.
    pub(super) omitted: FxHashSet<String>,
    /// Whether each use of an argument has its value, in a place that a reader
    /// can read.
    pub(super) resolved: bool,
    /// The objects that the call passes.
    pub(super) arguments: Vec<&'e Expression<'a>>,
    /// The key of the outer object that has the current value.
    pub(super) outer_key: Option<String>,
    /// Whether an expression such as `[o.entry].flat()` hides the current value.
    pub(super) is_hidden: bool,
    /// The number of argument values in the function so far.
    pub(super) copies: usize,
    pub(super) budget: &'e mut CopySize,
}

impl<'e, 'a> ArgumentBinder<'e, 'a> {
    /// Bind the parameter to its argument, or to its default value.
    pub(super) fn bind_parameter(
        &mut self,
        param: &'e FormalParameter<'a>,
        index: usize,
        parameters: &FxHashSet<String>,
    ) {
        let argument = self.arguments.get(index).copied();
        let default = param.initializer.as_deref();
        let value = match (argument, default) {
            (Some(argument), Some(_)) if !self.keys.is_defined(argument, MAX_NAME_HOPS) => None,
            (Some(argument), _) => Some(argument),
            (None, None) => {
                // A pattern without a value throws.
                if let BindingPattern::BindingIdentifier(id) = &param.pattern {
                    self.omitted.insert(id.name.to_string());
                }
                return;
            }
            (None, Some(default)) => Some(default).filter(|value| reads_no_name(value, parameters)),
        };
        if let Some(value) = value {
            self.bind(&param.pattern, value, parameters);
        } else {
            let mut names = BoundNames::default();
            names.visit_binding_pattern(&param.pattern);
            self.unknown.extend(names.0);
        }
    }

    pub(super) fn bind(
        &mut self,
        pattern: &'e BindingPattern<'a>,
        argument: &'e Expression<'a>,
        parameters: &FxHashSet<String>,
    ) {
        let pattern = match pattern {
            BindingPattern::BindingIdentifier(id) => {
                self.values.insert(id.name.to_string(), argument);
                return;
            }
            BindingPattern::ObjectPattern(pattern) if pattern.rest.is_none() => pattern,
            _ => {
                self.resolved = false;
                return;
            }
        };
        for property in &pattern.properties {
            let (local, default) = match &property.value {
                BindingPattern::AssignmentPattern(value) => (&value.left, Some(&value.right)),
                value => (value, None),
            };
            let value = match static_property_name(&property.key) {
                Some(key) => self.keys.value(argument, &key, MAX_NAME_HOPS),
                None => KeyValue::Unknown,
            };
            let value = match value {
                KeyValue::Value(value)
                    if default.is_none() || self.keys.is_defined(value, MAX_NAME_HOPS) =>
                {
                    Some(value)
                }
                // A default can read another parameter.
                KeyValue::Absent
                    if default.is_none_or(|default| reads_no_name(default, parameters)) =>
                {
                    default
                }
                _ => {
                    self.resolved = false;
                    continue;
                }
            };
            match (local, value) {
                (BindingPattern::BindingIdentifier(id), Some(value)) => {
                    self.values.insert(id.name.to_string(), value);
                }
                (BindingPattern::BindingIdentifier(id), None) => {
                    self.omitted.insert(id.name.to_string());
                }
                _ => self.resolved = false,
            }
        }
    }

    /// What `value` reads from an argument, or `None` when it reads no argument.
    pub(super) fn argument_value(&self, value: &Expression<'a>) -> Option<KeyValue<'e, 'a>> {
        match value.get_inner_expression() {
            Expression::Identifier(id) => {
                let name = id.name.as_str();
                if self.unknown.contains(name) {
                    return Some(KeyValue::Unknown);
                }
                if self.omitted.contains(name) {
                    return Some(KeyValue::Absent);
                }
                self.values.get(name).copied().map(KeyValue::Value)
            }
            Expression::StaticMemberExpression(member) => {
                self.key_of(&member.object, Some(member.property.name.as_str()))
            }
            Expression::ComputedMemberExpression(member) => self.computed_key(member),
            Expression::ChainExpression(chain) => match &chain.expression {
                ChainElement::StaticMemberExpression(member) => {
                    self.key_of(&member.object, Some(member.property.name.as_str()))
                }
                ChainElement::ComputedMemberExpression(member) => self.computed_key(member),
                _ => None,
            },
            _ => None,
        }
    }

    /// Whether an argument has the key of the current value. The readers then find
    /// a value in the argument itself, and must not lose it.
    pub(super) fn argument_has_key(&self) -> bool {
        self.outer_key.as_ref().is_none_or(|key| {
            self.arguments.iter().any(|argument| {
                !matches!(
                    self.keys.value(argument, key, MAX_NAME_HOPS),
                    KeyValue::Absent
                )
            })
        })
    }

    /// Whether an argument is a call with a result that no reader reads.
    fn is_unknown_call(&self, argument: &Expression<'a>) -> bool {
        let argument = argument.get_inner_expression();
        let keys = &self.keys;
        matches!(argument, Expression::CallExpression(call)
            if !is_object_assign_call(argument)
                && !keys.declarations.gives_string(&call.callee))
    }

    pub(super) fn computed_key(
        &self,
        member: &ComputedMemberExpression<'a>,
    ) -> Option<KeyValue<'e, 'a>> {
        let key = match member.expression.get_inner_expression() {
            Expression::StringLiteral(key) => key.value.as_str(),
            _ => None,
        };
        self.key_of(&member.object, key)
    }

    pub(super) fn key_of(
        &self,
        object: &Expression<'a>,
        key: Option<&str>,
    ) -> Option<KeyValue<'e, 'a>> {
        Some(match (self.argument_value(object)?, key) {
            (KeyValue::Value(object), Some(key)) => self.keys.value(object, key, MAX_NAME_HOPS),
            _ => KeyValue::Unknown,
        })
    }
}

pub(super) fn reads_no_name(value: &Expression<'_>, names: &FxHashSet<String>) -> bool {
    referenced_names(value).is_disjoint(names)
}

impl<'a> VisitMut<'a> for ArgumentBinder<'_, 'a> {
    fn visit_expression(&mut self, value: &mut Expression<'a>) {
        let argument = match self.argument_value(value) {
            Some(KeyValue::Value(argument)) => argument,
            found => {
                let is_unknown = matches!(found, Some(KeyValue::Unknown))
                    || matches!(value, Expression::Identifier(id) if id.name == "arguments");
                self.resolved &= !is_unknown;
                if matches!(found, Some(KeyValue::Absent)) {
                    let builder = AstBuilder::new_fresh(self.allocator);
                    *value = Expression::new_identifier(value.span(), "undefined", &builder);
                    return;
                }
                let was_hidden = self.is_hidden;
                self.is_hidden |= hides_values(value);
                let copies = self.copies;
                walk_mut::walk_expression(self, value);
                self.is_hidden = was_hidden;
                fold_choice(self.allocator, value);
                // The readers do not read `unknown || './a'`.
                if self.copies > copies && matches!(value, Expression::LogicalExpression(_)) {
                    self.resolved = self.resolved && !self.argument_has_key();
                }
                return;
            }
        };
        self.copies += 1;
        let is_hidden = self.is_hidden || self.is_unknown_call(argument);
        self.resolved = self.resolved && !(is_hidden && self.argument_has_key());
        if charge(self.budget, argument).is_some() {
            *value = argument.clone_in(self.allocator);
        } else {
            self.resolved = false;
        }
    }

    fn visit_object_expression(&mut self, object: &mut ObjectExpression<'a>) {
        let has_argument = object.properties.iter().any(|property| {
            matches!(property, ObjectPropertyKind::SpreadProperty(spread)
                if matches!(&spread.argument, Expression::Identifier(id)
                    if self.values.contains_key(id.name.as_str())))
        });
        walk_mut::walk_object_expression(self, object);
        if has_argument {
            splice_literal_spreads(self.allocator, object);
        }
    }

    fn visit_object_property(&mut self, property: &mut ObjectProperty<'a>) {
        let is_outer = self.outer_key.is_none();
        if is_outer {
            self.outer_key = static_property_name(&property.key);
        }
        walk_mut::walk_object_property(self, property);
        if is_outer {
            self.outer_key = None;
        }
        property.shorthand &= matches!(property.value, Expression::Identifier(_));
    }
}

/// Whether no reader finds a value inside `value`. A condition does not give
/// its operands as a value, so it hides nothing.
pub(super) fn hides_values(value: &Expression<'_>) -> bool {
    match value.get_inner_expression() {
        Expression::ObjectExpression(_)
        | Expression::ArrayExpression(_)
        | Expression::ArrowFunctionExpression(_)
        | Expression::FunctionExpression(_)
        | Expression::ConditionalExpression(_)
        | Expression::LogicalExpression(_)
        | Expression::UnaryExpression(_) => false,
        Expression::BinaryExpression(binary) => !binary.operator.is_equality(),
        value => !is_object_assign_call(value),
    }
}

/// Reduce `'./a' || './b'` and `'./a' ? './a' : './b'` to the operand that
/// JavaScript selects.
pub(super) fn fold_choice<'a>(allocator: &'a Allocator, value: &mut Expression<'a>) {
    let operand = match value {
        Expression::LogicalExpression(logical) => {
            let Some(condition) = Condition::of(&logical.left) else {
                return;
            };
            let takes_left = match logical.operator {
                LogicalOperator::Or => condition == Condition::Truthy,
                LogicalOperator::And => condition != Condition::Truthy,
                LogicalOperator::Coalesce => condition != Condition::Nullish,
            };
            if takes_left {
                &mut logical.left
            } else {
                &mut logical.right
            }
        }
        Expression::ConditionalExpression(conditional) => match Condition::of(&conditional.test) {
            Some(Condition::Truthy) => &mut conditional.consequent,
            Some(_) => &mut conditional.alternate,
            None => return,
        },
        _ => return,
    };
    *value = operand.take_in(&allocator);
}

/// What a literal is as a condition.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Condition {
    Truthy,
    Falsy,
    Nullish,
}

impl Condition {
    pub(super) fn of(value: &Expression<'_>) -> Option<Self> {
        let is_truthy = match value.get_inner_expression() {
            Expression::ObjectExpression(_) | Expression::ArrayExpression(_) => true,
            Expression::StringLiteral(text) => !text.value.is_empty(),
            Expression::BooleanLiteral(flag) => flag.value,
            Expression::NumericLiteral(number) => number.value != 0.0 && !number.value.is_nan(),
            Expression::NullLiteral(_) => return Some(Self::Nullish),
            Expression::Identifier(id) if id.name == "undefined" => return Some(Self::Nullish),
            _ => return None,
        };
        Some(if is_truthy { Self::Truthy } else { Self::Falsy })
    }
}
