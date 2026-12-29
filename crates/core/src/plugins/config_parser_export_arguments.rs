//! Put the arguments of a config function in the place of its parameters.

use std::cell::Cell;
use std::rc::Rc;

use oxc_allocator::{Allocator, CloneIn, TakeIn};
use oxc_ast::ast::*;
use oxc_ast::builder::AstBuilder;
use oxc_ast_visit::{Visit, VisitMut, walk_mut};
use oxc_span::GetSpan;
use rustc_hash::{FxHashMap, FxHashSet};

use super::super::const_inline::CopySize;
use super::super::visitors::is_object_assign_call;
use super::effects::{Effects, NameUses};
use super::facts::{BoundNames, ChangedNames, Declarations, ReferencedNames, referenced_names};
use super::{MAX_NAME_HOPS, charge, function_statements, splice_literal_spreads};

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
    /// Whether the readers of the result follow a name such as `base.entry`.
    pub(super) follows_names: bool,
    /// The number of properties read so far, with [`MAX_KEY_STEPS`] as limit.
    pub(super) steps: Cell<usize>,
}

impl<'e, 'a> KeyReader<'e, 'a> {
    /// Whether `value` is not `undefined`, so a default value has no use.
    pub(super) fn is_defined(&self, value: &'e Expression<'a>, hops: u8) -> bool {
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
            Expression::StaticMemberExpression(member) => hops.checked_sub(1).is_some_and(|hops| {
                matches!(self.value(&member.object, &member.property.name, hops),
                    KeyValue::Value(value) if self.is_defined(value, hops))
            }),
            _ => false,
        }
    }

    /// The value of `key` in `value`, also through the spreads of the object.
    pub(super) fn value(&self, value: &'e Expression<'a>, key: &str, hops: u8) -> KeyValue<'e, 'a> {
        match self.find(value, None, key, hops, false) {
            Found::Value { value, .. } => KeyValue::Value(value),
            Found::Absent => KeyValue::Absent,
            Found::Unknown => KeyValue::Unknown,
        }
    }

    /// The object that `value` holds, through names and their keys.
    fn object(&self, value: &'e Expression<'a>, hops: u8) -> Option<&'e ObjectExpression<'a>> {
        self.steps.set(self.steps.get() + 1);
        let hops = hops.checked_sub(1)?;
        if self.steps.get() > MAX_KEY_STEPS {
            return None;
        }
        match value.get_inner_expression() {
            Expression::ObjectExpression(object) => Some(object),
            Expression::Identifier(id) if self.stable_names.contains(id.name.as_str()) => {
                self.object(self.declarations.init(self.program, &id.name)?, hops)
            }
            Expression::StaticMemberExpression(member) => {
                match self.value(&member.object, &member.property.name, hops) {
                    KeyValue::Value(value) => self.object(value, hops),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Find `key` in `value`. `holder` is the name or key that holds the object
    /// around `value`. With `needs_proof`, a key of a literal is unknown when a
    /// later spread of a name can replace it, because other code can add a key to
    /// the object of that name.
    fn find(
        &self,
        value: &'e Expression<'a>,
        holder: Option<&'e Expression<'a>>,
        key: &str,
        hops: u8,
        needs_proof: bool,
    ) -> Found<'e, 'a> {
        let (Some(object), Some(hops)) = (self.object(value, hops), hops.checked_sub(1)) else {
            return Found::Unknown;
        };
        let holder = match value.get_inner_expression() {
            Expression::ObjectExpression(_) => holder,
            _ => Some(value),
        };
        for property in object.properties.iter().rev() {
            self.steps.set(self.steps.get() + 1);
            if self.steps.get() > MAX_KEY_STEPS {
                return Found::Unknown;
            }
            if let ObjectPropertyKind::SpreadProperty(spread) = property {
                let is_literal = matches!(
                    spread.argument.get_inner_expression(),
                    Expression::ObjectExpression(_)
                );
                match self.find(&spread.argument, holder, key, hops, needs_proof) {
                    Found::Absent if needs_proof && holder.is_none() && !is_literal => {
                        return Found::Unknown;
                    }
                    Found::Absent => continue,
                    found => return found,
                }
            }
            match (property_name(property), property) {
                (Some(name), _) if name != key => {}
                (Some(_), ObjectPropertyKind::ObjectProperty(property)) => {
                    return Found::Value {
                        value: &property.value,
                        holder,
                    };
                }
                _ => return Found::Unknown,
            }
        }
        Found::Absent
    }

    /// What `object.key` stands for in the place of a parameter. The value of a
    /// literal argument takes that place. The key of a named object stays a key,
    /// as in `base.entry`, because other code can change the object. The readers
    /// then give the result of a config with that key.
    fn read_key(
        &self,
        allocator: &'a Allocator,
        object: &'e Expression<'a>,
        key: &str,
    ) -> KeyValue<'e, 'a> {
        let is_literal = matches!(
            object.get_inner_expression(),
            Expression::ObjectExpression(_)
        );
        let holder = match self.find(object, None, key, MAX_NAME_HOPS, true) {
            Found::Value {
                value,
                holder: None,
            } => return KeyValue::Value(value),
            Found::Absent if is_literal => return KeyValue::Absent,
            Found::Unknown => return KeyValue::Unknown,
            Found::Value {
                holder: Some(holder),
                ..
            } => holder,
            Found::Absent => object,
        };
        if !self.follows_names {
            return KeyValue::Unknown;
        }
        let builder = AstBuilder::new_fresh(allocator);
        let span = holder.span();
        let key = IdentifierName::new(span, allocator.alloc_str(key), &builder);
        let holder = holder.clone_in(allocator);
        let member = Expression::new_static_member_expression(span, holder, key, false, &builder);
        KeyValue::Value(allocator.alloc(member))
    }
}

/// The place of a key.
enum Found<'e, 'a> {
    Value {
        value: &'e Expression<'a>,
        /// The name or key with the object that has the value. `None` for a
        /// literal argument.
        holder: Option<&'e Expression<'a>>,
    },
    Absent,
    Unknown,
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
                Some(key) => self.keys.read_key(self.allocator, argument, &key),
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

    /// Whether an argument is a call or a key such as `base.entry`, with a value
    /// that no reader reads.
    fn is_unread(&self, argument: &Expression<'a>) -> bool {
        let argument = argument.get_inner_expression();
        let keys = &self.keys;
        matches!(argument, Expression::StaticMemberExpression(_))
            || matches!(argument, Expression::CallExpression(call)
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
            (KeyValue::Value(object), Some(key)) => self.keys.read_key(self.allocator, object, key),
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
                // The readers do not read `unknown || './a'`, but they read the
                // object of `unknown && { entry }`.
                if self.copies > copies
                    && matches!(value, Expression::LogicalExpression(logical)
                        if logical.operator != LogicalOperator::And
                            || !matches!(logical.right.get_inner_expression(),
                                Expression::ObjectExpression(_)))
                {
                    self.resolved = self.resolved && !self.argument_has_key();
                }
                return;
            }
        };
        self.copies += 1;
        let is_hidden = self.is_hidden || self.is_unread(argument);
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

/// The names of a function that can hold a literal object of the function or of
/// its call. A copy of a literal in the place of a name has the first value, so
/// it is wrong after a call that changes the object.
pub(super) struct OwnObjects<'r, 'e, 'a> {
    keys: &'r KeyReader<'e, 'a>,
    /// The known values of the parameters and the locals.
    values: FxHashMap<String, &'e Expression<'a>>,
    /// The names that can hold such an object.
    holders: FxHashSet<String>,
    /// Pairs of names that can hold the same object, or a part of it.
    links: Vec<(String, String)>,
}

impl<'r, 'e, 'a> OwnObjects<'r, 'e, 'a> {
    /// Whether a call in `function` can change an object that the function also
    /// uses in another place. One use of each name of the object is safe.
    pub(super) fn can_change(
        binder: &'r ArgumentBinder<'e, 'a>,
        effects: &Effects,
        function: &'e Expression<'a>,
    ) -> bool {
        let keys = &binder.keys;
        let mut names = BoundNames::default();
        names.visit_expression(function);
        let passed = effects.own_uses(keys.program, &keys.declarations, function, &names.0);
        let mut objects = Self {
            keys,
            values: FxHashMap::default(),
            holders: FxHashSet::default(),
            links: Vec::new(),
        };
        // No name in an argument is a name of the function.
        let holders = binder
            .values
            .iter()
            .filter(|(_, value)| objects.can_hold(value, MAX_NAME_HOPS))
            .map(|(name, _)| name.clone())
            .collect();
        objects.holders = holders;
        objects.values.clone_from(&binder.values);
        for statement in function_statements(function).into_iter().flatten() {
            if let Statement::VariableDeclaration(declaration) = statement {
                for declarator in &declaration.declarations {
                    objects.add_local(declarator);
                }
            }
        }

        let mut open = objects.used_by(&passed, MAX_NAME_HOPS);
        // A name without a known value, such as the variable of a loop, can hold
        // each object that the function gives to another name.
        let mut changed = ChangedNames::default();
        changed.visit_expression(function);
        let mut bindings = RepeatedNames::default();
        bindings.visit_expression(function);
        let is_open = |name: &String| {
            name == "arguments"
                || changed.reassigned.contains(name)
                || bindings.repeated.contains(name)
                || (names.0.contains(name)
                    && !objects.values.contains_key(name)
                    && !objects.holders.contains(name)
                    && !binder.omitted.contains(name))
        };
        if passed.names().any(is_open) {
            let mut uses = NameUses::default();
            uses.visit_expression(function);
            open.extend(objects.used_by(&uses, MAX_NAME_HOPS));
        }
        if open.is_empty() {
            return false;
        }
        let mut same: FxHashMap<&str, Vec<&str>> = FxHashMap::default();
        for (name, other) in &objects.links {
            same.entry(name).or_default().push(other);
            same.entry(other).or_default().push(name);
        }
        let mut references = ReferencedNames::default();
        references.visit_expression(function);
        let mut seen = FxHashSet::default();
        while let Some(name) = open.pop() {
            if references.0.get(&name).is_some_and(|count| *count > 1) {
                return true;
            }
            if seen.insert(name.clone()) {
                let others = same.get(name.as_str()).into_iter().flatten();
                open.extend(others.map(|other| (*other).to_owned()));
            }
        }
        false
    }

    /// Add the names that a local declaration binds.
    fn add_local(&mut self, declarator: &'e VariableDeclarator<'a>) {
        let Some(init) = &declarator.init else {
            return;
        };
        let value = match init.get_inner_expression() {
            Expression::Identifier(id) => self.values.get(id.name.as_str()).copied(),
            _ => Some(init),
        };
        let mut others = NameUses::default();
        others.visit_expression(init);
        match (&declarator.id, value) {
            (BindingPattern::BindingIdentifier(id), value) => {
                if self.can_hold(init, MAX_NAME_HOPS) {
                    self.add_holder(&id.name, &others);
                }
                if let Some(value) = value {
                    self.values.insert(id.name.to_string(), value);
                }
            }
            (BindingPattern::ObjectPattern(pattern), Some(object)) if pattern.rest.is_none() => {
                let can_hold = self.can_hold(init, MAX_NAME_HOPS);
                for property in &pattern.properties {
                    let value = static_property_name(&property.key)
                        .map_or(KeyValue::Unknown, |key| {
                            self.keys.value(object, &key, MAX_NAME_HOPS)
                        });
                    let mut names = BoundNames::default();
                    names.visit_binding_pattern(&property.value);
                    let is_plain = match value {
                        KeyValue::Value(value) => !self.can_hold(value, MAX_NAME_HOPS),
                        KeyValue::Absent => true,
                        KeyValue::Unknown => false,
                    };
                    for name in names.0 {
                        if can_hold && !is_plain {
                            self.add_holder(&name, &others);
                        }
                        if let KeyValue::Value(value) = value
                            && matches!(&property.value, BindingPattern::BindingIdentifier(_))
                        {
                            self.values.insert(name, value);
                        }
                    }
                }
            }
            (pattern, _) => {
                if self.can_hold(init, MAX_NAME_HOPS) {
                    let mut names = BoundNames::default();
                    names.visit_binding_pattern(pattern);
                    for name in names.0 {
                        self.add_holder(&name, &others);
                    }
                }
            }
        }
    }

    fn add_holder(&mut self, name: &str, others: &NameUses) {
        let others = self.used_by(others, MAX_NAME_HOPS);
        self.links
            .extend(others.into_iter().map(|other| (name.to_owned(), other)));
        self.holders.insert(name.to_owned());
    }

    /// The names whose object `uses` can reach. A plain value, such as the string
    /// of `o.name`, gives no access to the object.
    fn used_by(&self, uses: &NameUses, hops: u8) -> Vec<String> {
        let whole = uses.whole.iter();
        let spread = uses.spread.iter().filter(|name| {
            let object = self
                .values
                .get(*name)
                .map(|value| value.get_inner_expression());
            !matches!(object, Some(Expression::ObjectExpression(object))
            if object.properties.iter().all(|property| {
                matches!(property, ObjectPropertyKind::ObjectProperty(property)
                    if !self.can_hold(&property.value, hops))
            }))
        });
        let nested = uses.keys.iter().filter_map(|(name, key)| {
            let value = self.values.get(name).map_or(KeyValue::Unknown, |value| {
                self.keys.value(value, key, MAX_NAME_HOPS)
            });
            match value {
                KeyValue::Value(value) if !self.can_hold(value, hops) => None,
                KeyValue::Absent => None,
                _ => Some(name),
            }
        });
        whole
            .chain(spread)
            .chain(nested)
            .filter(|name| self.holders.contains(*name))
            .cloned()
            .collect()
    }

    /// Whether `value` can give a literal object, or an object of a holder. True
    /// after `hops` names, because the values of names can form a cycle.
    fn can_hold(&self, value: &Expression<'a>, hops: u8) -> bool {
        let value = value.get_inner_expression();
        match value {
            Expression::ObjectExpression(_) | Expression::ArrayExpression(_) => true,
            Expression::ConditionalExpression(choice) => {
                self.can_hold(&choice.consequent, hops) || self.can_hold(&choice.alternate, hops)
            }
            Expression::LogicalExpression(choice) => {
                self.can_hold(&choice.left, hops) || self.can_hold(&choice.right, hops)
            }
            Expression::TemplateLiteral(_)
            | Expression::BinaryExpression(_)
            | Expression::UnaryExpression(_) => false,
            Expression::CallExpression(call)
                if self.keys.declarations.gives_string(&call.callee) =>
            {
                false
            }
            _ if is_object_assign_call(value) => true,
            _ if self.holders.is_empty() => false,
            _ => {
                let mut uses = NameUses::default();
                uses.visit_expression(value);
                hops.checked_sub(1)
                    .is_none_or(|hops| !self.used_by(&uses, hops).is_empty())
            }
        }
    }
}

/// The names that more than one binding of a function has.
#[derive(Default)]
struct RepeatedNames {
    seen: FxHashSet<String>,
    repeated: FxHashSet<String>,
}

impl<'a> Visit<'a> for RepeatedNames {
    fn visit_binding_identifier(&mut self, id: &BindingIdentifier<'a>) {
        if !self.seen.insert(id.name.to_string()) {
            self.repeated.insert(id.name.to_string());
        }
    }
}
