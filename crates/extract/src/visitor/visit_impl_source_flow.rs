//! Finds the reads of untrusted data that a function gets as a parameter.
//!
//! The parameter of a message listener holds the payload in a property
//! (`event.data`). The parameter can have any name, so this pass starts at the
//! registration and follows the value by symbol: to the function that receives
//! it, to an alias or a pattern, and to a function that gets it as an argument.
//! The result is the position of each read.
//!
//! The walk collects the facts in one pass, and [`SourceFlow::resolve`] visits
//! each fact at most once for each source.

use std::collections::VecDeque;

use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{Scoping, SymbolId};
use oxc_span::GetSpan;
use oxc_syntax::scope::ScopeFlags;
use rustc_hash::{FxHashMap, FxHashSet};

use super::super::{ReadShape, member_name, read_name, read_property, read_shape};
use super::visit_source_reads::{SourceProperty, SourceReads};

#[path = "visit_impl_message_events.rs"]
mod message_events;
#[path = "visit_impl_message_names.rs"]
mod message_names;

/// The properties that hold a source. The walk keeps no other property.
const SOURCE_PROPERTIES: [SourceProperty; 1] = [message_events::MESSAGE_DATA];

/// The most arguments that `bind` calls can put before the value. The limit
/// stops the loop of `f = f.bind(null, x)`.
const MAX_PARAMETER_INDEX: usize = 16;

/// The start of the parameter list, which identifies one function.
type FunctionKey = u32;

/// The start of an object literal or a class.
type OwnerKey = u32;

/// A place that holds a value.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Place {
    Symbol(SymbolId),
    /// A member of an object literal or a class.
    Member(OwnerKey, String),
    /// A member of the object that a name holds.
    MemberOf(SymbolId, String),
}

#[derive(Debug, Clone)]
enum Value {
    Function(FunctionKey),
    Object(OwnerKey),
    Place(Place),
    EventSource,
}

/// A value, and the number of arguments that `bind` puts before the others.
#[derive(Debug, Clone)]
struct Bound {
    value: Value,
    arguments: usize,
}

impl Bound {
    fn function(params: &FormalParameters<'_>) -> Self {
        Self {
            value: Value::Function(params.span.start),
            arguments: 0,
        }
    }
}

/// The names that a pattern takes from an object with a source property.
#[derive(Debug)]
enum Pattern {
    Object(SymbolId),
    Properties {
        names: Vec<(SourceProperty, SymbolId)>,
        rest: Option<SymbolId>,
    },
    Other,
}

impl Pattern {
    fn of(pattern: &BindingPattern<'_>) -> Self {
        match pattern {
            BindingPattern::BindingIdentifier(id) => {
                id.symbol_id.get().map_or(Self::Other, Self::Object)
            }
            BindingPattern::ObjectPattern(object) => {
                let mut names = Vec::new();
                for property in &object.properties {
                    let Some(source) = property.key.static_name().and_then(|key| {
                        source_property(crate::js_text::static_name_text(key).as_ref())
                    }) else {
                        continue;
                    };
                    let ids = property.value.get_binding_identifiers();
                    names.extend(
                        ids.into_iter()
                            .filter_map(|id| Some((source, id.symbol_id.get()?))),
                    );
                }
                let rest = object
                    .rest
                    .as_ref()
                    .and_then(|rest| rest.argument.get_binding_identifier())
                    .and_then(|id| id.symbol_id.get());
                Self::Properties { names, rest }
            }
            _ => Self::Other,
        }
    }
}

fn source_property(name: &str) -> Option<SourceProperty> {
    SOURCE_PROPERTIES
        .into_iter()
        .find(|property| property.name == name)
}

/// A read of `<name>.<property>`.
struct PropertyRead {
    object: Option<SymbolId>,
    name: String,
    property: SourceProperty,
    /// The start of the name.
    root: u32,
    start: u32,
}

/// A listener for an event that is a message event only on an `EventSource`.
struct NamedEventListener {
    receiver: Vec<Bound>,
    listener: Vec<Bound>,
}

struct SourceFlow<'s> {
    scoping: &'s Scoping,
    /// The owner of `this` in each open function and class.
    this: Vec<Option<OwnerKey>>,
    /// The owner of `this` in the next function: the object of a method.
    method_owner: Option<OwnerKey>,
    functions: FxHashMap<FunctionKey, Vec<Pattern>>,
    definitions: FxHashMap<Place, Vec<Bound>>,
    /// The places that get the value of a place.
    holders: FxHashMap<Place, Vec<Place>>,
    /// The patterns of `const <pattern> = <name>`.
    aliases: FxHashMap<SymbolId, Vec<Pattern>>,
    /// The functions that get a name as an argument.
    forwards: FxHashMap<SymbolId, Vec<Bound>>,
    property_reads: Vec<PropertyRead>,
    /// Each read of a name, and its start.
    name_reads: Vec<(SymbolId, u32)>,
    /// The places that hold an `EventSource`.
    event_sources: Vec<Place>,
    named_event_listeners: Vec<NamedEventListener>,
    /// The names that hold the string `"message"`.
    message_constants: FxHashSet<SymbolId>,
    constant_registrations: Vec<(SymbolId, Vec<Bound>)>,
    /// The functions that get an object with a source, as the first parameter.
    receivers: Vec<(Bound, SourceProperty)>,
    /// The patterns that hold an object with a source by their type.
    typed: Vec<(Pattern, SourceProperty)>,
    /// Whether the text can read `event.data`.
    reads_event_data: bool,
    names: message_names::MessageNames,
    reads: SourceReads,
}

/// Whether the text of `program` can hold a source read. The test is cheap, so
/// that only a few files pay for the pass.
pub(super) fn can_hold_source(program: &Program<'_>) -> bool {
    let source = program.source_text;
    message_names::can_read_event_data(source) || message_events::can_hold_message_event(source)
}

/// Find the source reads of `program`.
pub fn source_reads(program: &Program<'_>, scoping: &Scoping) -> SourceReads {
    if !can_hold_source(program) {
        return SourceReads::default();
    }
    let reads_event_data = message_names::can_read_event_data(program.source_text);
    let mut flow = SourceFlow::new(scoping, reads_event_data);
    flow.visit_program(program);
    flow.resolve()
}

/// The values that hold an object with a source, until their names are read.
#[derive(Default)]
struct Resolution {
    objects: FxHashMap<SymbolId, SourceProperty>,
    data: FxHashMap<SymbolId, &'static str>,
    pending: VecDeque<(Bound, SourceProperty)>,
    visited: FxHashSet<(Place, usize, &'static str)>,
}

impl<'s> SourceFlow<'s> {
    fn new(scoping: &'s Scoping, reads_event_data: bool) -> Self {
        Self {
            scoping,
            this: Vec::new(),
            method_owner: None,
            functions: FxHashMap::default(),
            definitions: FxHashMap::default(),
            holders: FxHashMap::default(),
            aliases: FxHashMap::default(),
            forwards: FxHashMap::default(),
            property_reads: Vec::new(),
            name_reads: Vec::new(),
            event_sources: Vec::new(),
            named_event_listeners: Vec::new(),
            message_constants: FxHashSet::default(),
            constant_registrations: Vec::new(),
            receivers: Vec::new(),
            typed: Vec::new(),
            reads_event_data,
            names: message_names::MessageNames::default(),
            reads: SourceReads::default(),
        }
    }

    fn symbol(&self, ident: &IdentifierReference<'_>) -> Option<SymbolId> {
        self.scoping
            .get_reference(ident.reference_id.get()?)
            .symbol_id()
    }

    fn name_symbol(&self, expr: &Expression<'_>) -> Option<SymbolId> {
        self.symbol(read_name(expr)?)
    }

    /// The place that `<object>.<name>` reads.
    fn member_place(&self, member: &MemberExpression<'_>) -> Option<Place> {
        let name = member_text(member)?;
        if matches!(
            member.object().get_inner_expression(),
            Expression::ThisExpression(_)
        ) {
            let owner = (*self.this.last()?)?;
            return Some(Place::Member(owner, name));
        }
        Some(Place::MemberOf(self.name_symbol(member.object())?, name))
    }

    /// The values that `expr` can give: a function, an object, or the place
    /// that holds it, also through `f.bind(this)` and through a wrapper such as
    /// `useCallback(f, [])`.
    fn values(&self, expr: &Expression<'_>) -> Vec<Bound> {
        let mut out = Vec::new();
        let mut pending = vec![(expr, 0)];
        while let Some((expr, arguments)) = pending.pop() {
            crate::cost::walk_step();
            let value = match read_shape(expr) {
                ReadShape::Call(call) => {
                    let bound = read_property(&call.callee).filter(|(_, name)| name == "bind");
                    if let Some((function, _)) = bound {
                        let before = call.arguments.len().saturating_sub(1);
                        pending.push((function, arguments + before));
                    } else if let Some(first) =
                        call.arguments.first().and_then(Argument::as_expression)
                    {
                        pending.push((first, arguments));
                    }
                    continue;
                }
                ReadShape::Member(member) => self.member_place(member).map(Value::Place),
                ReadShape::Other(value) => match value {
                    Expression::Identifier(ident) => {
                        self.symbol(ident).map(Place::Symbol).map(Value::Place)
                    }
                    Expression::ArrowFunctionExpression(arrow) => {
                        Some(Value::Function(arrow.params.span.start))
                    }
                    Expression::FunctionExpression(function) => {
                        Some(Value::Function(function.params.span.start))
                    }
                    Expression::ObjectExpression(object) => Some(Value::Object(object.span.start)),
                    Expression::ClassExpression(class) => Some(Value::Object(class.span.start)),
                    Expression::NewExpression(new) => self.instance(new),
                    Expression::ConditionalExpression(conditional) => {
                        pending.push((&conditional.consequent, arguments));
                        pending.push((&conditional.alternate, arguments));
                        continue;
                    }
                    Expression::LogicalExpression(logical) => {
                        pending.push((&logical.left, arguments));
                        pending.push((&logical.right, arguments));
                        continue;
                    }
                    Expression::AssignmentExpression(assignment) => {
                        pending.push((&assignment.right, arguments));
                        continue;
                    }
                    _ => None,
                },
            };
            out.extend(value.map(|value| Bound { value, arguments }));
        }
        out
    }

    /// The value of `new Name(...)`: the members of the class.
    fn instance(&self, new: &NewExpression<'_>) -> Option<Value> {
        let callee = &new.callee;
        let name = match read_shape(callee) {
            ReadShape::Member(member) => member_name(member)?.into_owned(),
            _ => read_name(callee)?.name.to_string(),
        };
        if name.ends_with("EventSource") {
            return Some(Value::EventSource);
        }
        self.name_symbol(callee)
            .map(Place::Symbol)
            .map(Value::Place)
    }

    fn argument_values(&self, call: &CallExpression<'_>, index: usize) -> Vec<Bound> {
        call.arguments
            .get(index)
            .and_then(Argument::as_expression)
            .map(|argument| self.values(argument))
            .unwrap_or_default()
    }

    fn define(&mut self, place: &Place, values: Vec<Bound>) {
        for bound in values {
            match &bound.value {
                Value::EventSource => self.event_sources.push(place.clone()),
                Value::Place(source) => self
                    .holders
                    .entry(source.clone())
                    .or_default()
                    .push(place.clone()),
                Value::Function(_) | Value::Object(_) => {}
            }
            self.definitions
                .entry(place.clone())
                .or_default()
                .push(bound);
        }
    }

    /// Record that `place`, with the property or variable name `name`, gets
    /// `value`.
    fn define_named(&mut self, name: &str, place: Option<Place>, values: Vec<Bound>) {
        if message_events::is_handler_name(name) {
            self.receive(&values, message_events::MESSAGE_DATA);
        }
        if let Some(place) = place {
            self.define(&place, values);
        }
    }

    /// Record that each function of `values` gets an object with `property`.
    fn receive(&mut self, values: &[Bound], property: SourceProperty) {
        self.receivers
            .extend(values.iter().cloned().map(|value| (value, property)));
    }

    fn record_function(&mut self, params: &FormalParameters<'_>) {
        for param in &params.items {
            self.record_parameter(&param.pattern);
            if let Some(annotation) = &param.type_annotation {
                self.record_type(&param.pattern, &annotation.type_annotation);
            }
        }
        let patterns = params.items.iter().map(|param| Pattern::of(&param.pattern));
        self.functions.insert(params.span.start, patterns.collect());
    }

    fn record_type(&mut self, pattern: &BindingPattern<'_>, ty: &TSType<'_>) {
        if self.is_message_event_type(ty) {
            self.typed
                .push((Pattern::of(pattern), message_events::MESSAGE_DATA));
            return;
        }
        let BindingPattern::BindingIdentifier(id) = pattern else {
            return;
        };
        self.record_name_type(id, ty);
        if message_events::is_event_source_type(ty)
            && let Some(symbol) = id.symbol_id.get()
        {
            self.event_sources.push(Place::Symbol(symbol));
        }
    }

    /// Record each name that `call` passes to a function of the file.
    fn record_forwards(&mut self, call: &CallExpression<'_>) {
        let arguments: Vec<_> = call
            .arguments
            .iter()
            .map_while(Argument::as_expression)
            .enumerate()
            .filter_map(|(index, argument)| Some((index, self.name_symbol(argument)?)))
            .collect();
        if arguments.is_empty() {
            return;
        }
        let functions = self.values(&call.callee);
        for (index, symbol) in arguments {
            self.forwards
                .entry(symbol)
                .or_default()
                .extend(functions.iter().cloned().map(|mut function| {
                    function.arguments += index;
                    function
                }));
        }
    }

    fn record_property_read(&mut self, member: &MemberExpression<'_>) {
        let Some(property) = member_name(member).and_then(|name| source_property(&name)) else {
            return;
        };
        let Some(root) = read_name(member.object()) else {
            return;
        };
        let start = member.span().start;
        if property == message_events::MESSAGE_DATA && self.asserts_event(member.object()) {
            self.reads.record(root.span.start, property.source, start);
        } else {
            self.property_reads.push(PropertyRead {
                object: self.symbol(root),
                name: root.name.to_string(),
                property,
                root: root.span.start,
                start,
            });
        }
    }

    /// Follow each value to its reads.
    fn resolve(mut self) -> SourceReads {
        let mut found = Resolution::default();
        found.pending.extend(std::mem::take(&mut self.receivers));
        for (constant, listener) in std::mem::take(&mut self.constant_registrations) {
            if self.message_constants.contains(&constant) {
                let listeners = listener.into_iter();
                found
                    .pending
                    .extend(listeners.map(|listener| (listener, message_events::MESSAGE_DATA)));
            }
        }
        let event_sources = self.event_source_places();
        for NamedEventListener { receiver, listener } in
            std::mem::take(&mut self.named_event_listeners)
        {
            if receiver
                .iter()
                .any(|receiver| self.is_event_source(&receiver.value, &event_sources))
            {
                let listeners = listener.into_iter();
                found
                    .pending
                    .extend(listeners.map(|listener| (listener, message_events::MESSAGE_DATA)));
            }
        }
        for (pattern, property) in std::mem::take(&mut self.typed) {
            self.hold(&pattern, property, &mut found);
        }
        while let Some((bound, property)) = found.pending.pop_front() {
            crate::cost::walk_step();
            self.pass(bound, property, &mut found);
        }
        for read in &self.property_reads {
            let object = read.object.and_then(|object| found.objects.get(&object));
            if object == Some(&read.property) {
                self.reads
                    .record(read.root, read.property.source, read.start);
            }
        }
        for (symbol, start) in &self.name_reads {
            if let Some(source) = found.data.get(symbol) {
                self.reads.record(*start, source, *start);
            } else if let Some(property) = found.objects.get(symbol) {
                self.reads.record_object(*start, *property);
            }
        }
        if self.reads_event_data {
            self.disprove_names(&found);
        }
        self.reads
    }

    /// Pass an object with `property` to a function, at the parameter that
    /// follows its bound arguments.
    fn pass(&self, function: Bound, property: SourceProperty, found: &mut Resolution) {
        let Bound { value, arguments } = function;
        if arguments > MAX_PARAMETER_INDEX {
            return;
        }
        match value {
            Value::Function(key) => {
                if let Some(pattern) = self
                    .functions
                    .get(&key)
                    .and_then(|patterns| patterns.get(arguments))
                {
                    self.hold(pattern, property, found);
                }
            }
            // A listener object: `{ handleEvent(event) {} }`.
            Value::Object(owner) => {
                let place = Place::Member(owner, "handleEvent".to_string());
                self.pass_to_place(place, arguments, property, found);
            }
            Value::Place(place) => self.pass_to_place(place, arguments, property, found),
            Value::EventSource => {}
        }
    }

    fn pass_to_place(
        &self,
        place: Place,
        arguments: usize,
        property: SourceProperty,
        found: &mut Resolution,
    ) {
        let definitions = self.definitions.get(&place).into_iter().flatten().cloned();
        let members = self.member_places(&place).into_iter().map(|member| Bound {
            value: Value::Place(member),
            arguments: 0,
        });
        if found.visited.insert((place, arguments, property.source)) {
            found
                .pending
                .extend(definitions.chain(members).map(|mut function| {
                    function.arguments += arguments;
                    (function, property)
                }));
        }
    }

    /// The members that `<name>.<member>` can read, by the values of the name.
    fn member_places(&self, place: &Place) -> Vec<Place> {
        let Place::MemberOf(object, name) = place else {
            return Vec::new();
        };
        let values = self.definitions.get(&Place::Symbol(*object));
        values
            .into_iter()
            .flatten()
            .filter_map(|bound| match &bound.value {
                Value::Object(owner) => Some(Place::Member(*owner, name.clone())),
                Value::Place(Place::Symbol(symbol)) => Some(Place::MemberOf(*symbol, name.clone())),
                _ => None,
            })
            .collect()
    }

    /// Record the names that `pattern` takes from an object with `property`,
    /// and the names that take it from those.
    fn hold(&self, pattern: &Pattern, property: SourceProperty, found: &mut Resolution) {
        let mut pending = vec![pattern];
        while let Some(pattern) = pending.pop() {
            crate::cost::walk_step();
            let object = match pattern {
                Pattern::Object(symbol) => Some(*symbol),
                Pattern::Properties { names, rest } => {
                    let mut takes_source = false;
                    for (_, symbol) in names.iter().filter(|(name, _)| *name == property) {
                        takes_source = true;
                        found.data.insert(*symbol, property.source);
                    }
                    rest.filter(|_| !takes_source)
                }
                Pattern::Other => None,
            };
            let Some(symbol) = object else {
                continue;
            };
            if found.objects.contains_key(&symbol) {
                continue;
            }
            found.objects.insert(symbol, property);
            pending.extend(self.aliases.get(&symbol).into_iter().flatten());
            let forwards = self.forwards.get(&symbol).into_iter().flatten();
            found
                .pending
                .extend(forwards.map(|function| (function.clone(), property)));
        }
    }

    /// The places that hold an `EventSource`, also through an alias.
    fn event_source_places(&self) -> FxHashSet<Place> {
        let mut found = FxHashSet::default();
        let mut pending = self.event_sources.clone();
        while let Some(place) = pending.pop() {
            crate::cost::walk_step();
            if found.contains(&place) {
                continue;
            }
            pending.extend(self.holders.get(&place).into_iter().flatten().cloned());
            found.insert(place);
        }
        found
    }

    fn is_event_source(&self, value: &Value, event_sources: &FxHashSet<Place>) -> bool {
        match value {
            Value::EventSource => true,
            Value::Place(place) => {
                event_sources.contains(place)
                    || self
                        .member_places(place)
                        .iter()
                        .any(|member| event_sources.contains(member))
            }
            Value::Function(_) | Value::Object(_) => false,
        }
    }
}

/// The text of a member name. `#handle` and `handle` are two names.
fn member_text(member: &MemberExpression<'_>) -> Option<String> {
    match member {
        MemberExpression::PrivateFieldExpression(private) => {
            Some(format!("#{}", private.field.name))
        }
        member => Some(member_name(member)?.into_owned()),
    }
}

fn key_text(key: &PropertyKey<'_>) -> Option<String> {
    match key {
        PropertyKey::PrivateIdentifier(private) => Some(format!("#{}", private.name)),
        key => Some(crate::js_text::static_name_text(key.static_name()?).into_owned()),
    }
}

impl<'a> Visit<'a> for SourceFlow<'_> {
    fn visit_function(&mut self, function: &Function<'a>, flags: ScopeFlags) {
        let owner = self.method_owner.take();
        self.record_function(&function.params);
        if function.is_declaration()
            && let Some(id) = &function.id
        {
            let value = Bound::function(&function.params);
            self.define_named(&id.name, id.symbol_id.get().map(Place::Symbol), vec![value]);
        }
        self.this.push(owner);
        walk::walk_function(self, function, flags);
        self.this.pop();
    }

    fn visit_arrow_function_expression(&mut self, arrow: &ArrowFunctionExpression<'a>) {
        self.record_function(&arrow.params);
        walk::walk_arrow_function_expression(self, arrow);
    }

    fn visit_class(&mut self, class: &Class<'a>) {
        let owner = class.span.start;
        if let Some(symbol) = class.id.as_ref().and_then(|id| id.symbol_id.get()) {
            let value = Bound {
                value: Value::Object(owner),
                arguments: 0,
            };
            self.define(&Place::Symbol(symbol), vec![value]);
        }
        self.this.push(Some(owner));
        walk::walk_class(self, class);
        self.this.pop();
    }

    fn visit_method_definition(&mut self, method: &MethodDefinition<'a>) {
        let owner = self.this.last().copied().flatten();
        if method.kind == MethodDefinitionKind::Method
            && let Some(name) = key_text(&method.key)
        {
            let value = Bound::function(&method.value.params);
            let place = owner.map(|owner| Place::Member(owner, name.clone()));
            self.define_named(&name, place, vec![value]);
        }
        self.visit_decorators(&method.decorators);
        self.visit_property_key(&method.key);
        self.method_owner = owner;
        self.visit_function(&method.value, ScopeFlags::Function);
    }

    fn visit_property_definition(&mut self, property: &PropertyDefinition<'a>) {
        if let Some(owner) = self.this.last().copied().flatten()
            && let Some(name) = key_text(&property.key)
        {
            let place = Place::Member(owner, name.clone());
            if let Some(annotation) = &property.type_annotation
                && message_events::is_event_source_type(&annotation.type_annotation)
            {
                self.event_sources.push(place.clone());
            }
            if let Some(value) = &property.value {
                let values = self.values(value);
                self.define_named(&name, Some(place), values);
            }
        }
        walk::walk_property_definition(self, property);
    }

    fn visit_object_expression(&mut self, object: &ObjectExpression<'a>) {
        let owner = object.span.start;
        for property in &object.properties {
            let ObjectPropertyKind::ObjectProperty(property) = property else {
                self.visit_object_property_kind(property);
                continue;
            };
            if property.kind == PropertyKind::Init
                && let Some(name) = key_text(&property.key)
            {
                let values = self.values(&property.value);
                let place = Place::Member(owner, name.clone());
                self.define_named(&name, Some(place), values);
            }
            self.visit_property_key(&property.key);
            if matches!(property.value, Expression::FunctionExpression(_)) {
                self.method_owner = Some(owner);
            }
            self.visit_expression(&property.value);
        }
    }

    fn visit_variable_declarator(&mut self, declarator: &VariableDeclarator<'a>) {
        if let Some(annotation) = &declarator.type_annotation {
            self.record_type(&declarator.id, &annotation.type_annotation);
        }
        if let Some(init) = &declarator.init {
            self.record_local(&declarator.id, init);
            if self.asserts_event(init) {
                self.typed
                    .push((Pattern::of(&declarator.id), message_events::MESSAGE_DATA));
            }
            if let Some(name) = self.name_symbol(init) {
                self.aliases
                    .entry(name)
                    .or_default()
                    .push(Pattern::of(&declarator.id));
            }
            if let BindingPattern::BindingIdentifier(id) = &declarator.id
                && let Some(symbol) = id.symbol_id.get()
            {
                if message_events::is_event_name(init) {
                    self.message_constants.insert(symbol);
                }
                let values = self.values(init);
                self.define_named(&id.name, Some(Place::Symbol(symbol)), values);
            }
        }
        walk::walk_variable_declarator(self, declarator);
    }

    fn visit_assignment_expression(&mut self, assignment: &AssignmentExpression<'a>) {
        self.record_write(&assignment.left, &assignment.right);
        let target = match &assignment.left {
            AssignmentTarget::AssignmentTargetIdentifier(id) => {
                Some((id.name.to_string(), self.symbol(id).map(Place::Symbol)))
            }
            target => target
                .as_member_expression()
                .and_then(|member| Some((member_text(member)?, self.member_place(member)))),
        };
        if let Some((name, place)) = target {
            let values = self.values(&assignment.right);
            self.define_named(&name, place, values);
        }
        walk::walk_assignment_expression(self, assignment);
    }

    fn visit_jsx_attribute(&mut self, attribute: &JSXAttribute<'a>) {
        if let JSXAttributeName::Identifier(name) = &attribute.name
            && message_events::is_handler_name(&name.name)
            && let Some(JSXAttributeValue::ExpressionContainer(container)) = &attribute.value
            && let Some(value) = container.expression.as_expression()
        {
            let values = self.values(value);
            self.receive(&values, message_events::MESSAGE_DATA);
        }
        walk::walk_jsx_attribute(self, attribute);
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        self.record_message_registration(call);
        self.record_forwards(call);
        self.record_assign_call(call);
        walk::walk_call_expression(self, call);
    }

    fn visit_member_expression(&mut self, member: &MemberExpression<'a>) {
        self.record_property_read(member);
        walk::walk_member_expression(self, member);
    }

    fn visit_import_declaration(&mut self, import: &ImportDeclaration<'a>) {
        self.record_imported_types(import);
    }

    fn visit_identifier_reference(&mut self, ident: &IdentifierReference<'a>) {
        if let Some(symbol) = self.symbol(ident) {
            self.name_reads.push((symbol, ident.span.start));
        }
    }
}
