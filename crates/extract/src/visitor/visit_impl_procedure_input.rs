//! The input that a tRPC or oRPC callback receives, by symbol.
//!
//! A callback reads its input from the `input` property of one options object
//! (`({ input }) => ...` or `(opts) => opts.input`). An oRPC middleware gets it
//! as the second parameter. The names `input` and `opts` are common, so a
//! match by name credits unrelated code in the same file. This module resolves
//! each name to its symbol instead.
//!
//! Only a file with a procedure call pays for the symbol table. The pass runs
//! before the visitor walks the program, so a callback that the file declares
//! by name (`t.procedure.mutation(run)`) is known before its body.
//!
//! A local that holds input gets a [`TaintedBinding`] with the key
//! `name#offset`. A sink that reads the local has the same key in
//! `arg_idents`. No identifier contains `#` after its first character, so the
//! key matches no other local.
//!
//! The submodule `writes` tells what a name holds at a position, so a value
//! that replaces the input gives no candidate.

use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{Scoping, SemanticBuilder, SymbolId};
use oxc_span::{GetSpan, Span};
use oxc_syntax::scope::ScopeFlags;
use rustc_hash::{FxHashMap, FxHashSet};

use fallow_types::extract::TaintedBinding;

use self::writes::{Reads, Target, Value, Write, Writes};
use super::super::ModuleInfoExtractor;
use super::visit_sink_argument_walk::{collect_idents_into, collect_source_paths_into};
use super::{
    DIRECT_TAINT_HOP, MAX_TAINT_BINDING_HOPS, ORPC_INPUT_SOURCE, TRPC_INPUT_SOURCE, TrpcReceivers,
    for_each_chained_value, is_trpc_procedure_method, push_ident, push_unique_string,
    unwrap_static_expr,
};
use crate::js_text::JsText;

#[path = "visit_impl_procedure_writes.rs"]
mod writes;

/// The property of the options object that holds the input.
const INPUT_NAME: &str = "input";
/// The property of the options object that continues a middleware chain.
const NEXT_NAME: &str = "next";

type Source = &'static str;

/// The sources of one value. One function can be a callback of both libraries,
/// and the declared dependency selects the source later.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
struct Sources {
    trpc: bool,
    orpc: bool,
}

impl Sources {
    const TRPC: Self = Self {
        trpc: true,
        orpc: false,
    };
    const ORPC: Self = Self {
        trpc: false,
        orpc: true,
    };

    const fn with(self, other: Self) -> Self {
        Self {
            trpc: self.trpc || other.trpc,
            orpc: self.orpc || other.orpc,
        }
    }

    const fn without(self, other: Self) -> Self {
        Self {
            trpc: self.trpc && !other.trpc,
            orpc: self.orpc && !other.orpc,
        }
    }

    fn iter(self) -> impl Iterator<Item = Source> {
        [
            self.trpc.then_some(TRPC_INPUT_SOURCE),
            self.orpc.then_some(ORPC_INPUT_SOURCE),
        ]
        .into_iter()
        .flatten()
    }
}

/// The kind of a procedure callback. The source rows need the declared
/// dependency, so a callback of another library gives no candidate.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum ProcedureCallback {
    /// tRPC `.query`, `.mutation` and `.subscription`.
    TrpcResolver,
    /// oRPC `.handler`. Real projects build their procedures in a shared
    /// module, so the chain root says nothing about the framework.
    OrpcHandler,
    /// `.use` and `.middleware` of both libraries: `({ input, next }) => ...`
    /// in tRPC and `({ next }, input) => ...` in oRPC. Many libraries have a
    /// `use` method, so the callback must also read `next`.
    Middleware,
}

impl ProcedureCallback {
    fn of_call(call: &CallExpression<'_>, receivers: &mut TrpcReceivers) -> Option<Self> {
        let member = unwrap_static_expr(&call.callee).as_member_expression()?;
        match member.static_property_name()?.text().as_ref() {
            "handler" => Some(Self::OrpcHandler),
            "use" | "middleware" => Some(Self::Middleware),
            method
                if is_trpc_procedure_method(method) && receivers.is_procedure(member.object()) =>
            {
                Some(Self::TrpcResolver)
            }
            _ => None,
        }
    }

    /// The source of the `input` property of the first parameter.
    const fn options_sources(self) -> Sources {
        match self {
            Self::TrpcResolver | Self::Middleware => Sources::TRPC,
            Self::OrpcHandler => Sources::ORPC,
        }
    }

    /// The argument that holds the callback. An oRPC `.use` takes a function
    /// that maps the input as its second argument.
    fn argument<'b, 'a>(self, call: &'b CallExpression<'a>) -> Option<&'b Expression<'a>> {
        let mut arguments = call
            .arguments
            .iter()
            .filter_map(|argument| argument.as_expression().map(unwrap_static_expr));
        if self == Self::Middleware {
            return arguments.next();
        }
        arguments
            .clone()
            .rfind(|argument| function_start(argument).is_some())
            .or_else(|| arguments.next_back())
    }
}

fn function_start(expr: &Expression<'_>) -> Option<u32> {
    match unwrap_static_expr(expr) {
        Expression::ArrowFunctionExpression(arrow) => Some(arrow.span.start),
        Expression::FunctionExpression(function) => Some(function.span.start),
        _ => None,
    }
}

/// What an object pattern takes from an options object.
#[derive(Default)]
struct OptionsPattern {
    /// The locals under the `input` key, also in a nested pattern.
    input: Vec<SymbolId>,
    /// The rest object, which still holds `input` when no key takes it.
    rest: Option<SymbolId>,
    reads_next: bool,
}

impl OptionsPattern {
    fn of(pattern: &ObjectPattern<'_>) -> Self {
        let mut out = Self::default();
        let mut takes_input = false;
        for property in &pattern.properties {
            let Some(key) = property.key.static_name() else {
                continue;
            };
            match crate::js_text::static_name_text(key).as_ref() {
                INPUT_NAME => {
                    takes_input = true;
                    out.input.extend(pattern_symbols(&property.value));
                }
                NEXT_NAME => out.reads_next = true,
                _ => {}
            }
        }
        if let Some(rest) = &pattern.rest
            && !takes_input
        {
            out.rest = pattern_symbols(&rest.argument).next();
        }
        out
    }
}

fn pattern_symbols(pattern: &BindingPattern<'_>) -> impl Iterator<Item = SymbolId> {
    pattern
        .get_binding_identifiers()
        .into_iter()
        .filter_map(|id| id.symbol_id.get())
}

/// The parameters of one function.
struct CallbackParameters {
    first: FirstParameter,
    /// The locals of the second parameter.
    second: Vec<SymbolId>,
}

enum FirstParameter {
    Object(SymbolId),
    Pattern(OptionsPattern),
    Other,
}

impl CallbackParameters {
    fn of(params: &FormalParameters<'_>) -> Self {
        let mut patterns = params.items.iter().map(|param| &param.pattern);
        let first = match patterns.next() {
            Some(BindingPattern::ObjectPattern(pattern)) => {
                FirstParameter::Pattern(OptionsPattern::of(pattern))
            }
            Some(BindingPattern::BindingIdentifier(id)) => id
                .symbol_id
                .get()
                .map_or(FirstParameter::Other, FirstParameter::Object),
            _ => FirstParameter::Other,
        };
        Self {
            first,
            second: patterns
                .next()
                .into_iter()
                .flat_map(pattern_symbols)
                .collect(),
        }
    }
}

/// A call that registers a callback.
struct Registration {
    callback: ProcedureCallback,
    /// The value of the callback argument.
    value: Value,
    /// The start of the call.
    position: u32,
    /// The name of the receiver in `<name>.use(...)`.
    receiver: Option<SymbolId>,
}

/// The `<name>.input` reads of a program.
#[derive(Default)]
struct InputReads {
    /// The start of the name in each read.
    starts: FxHashSet<u32>,
    first: FxHashMap<SymbolId, u32>,
}

/// The facts of one program that the callbacks need.
struct ProcedureFacts<'s> {
    scoping: &'s Scoping,
    receivers: TrpcReceivers,
    registrations: Vec<Registration>,
    functions: FxHashMap<u32, CallbackParameters>,
    input_reads: InputReads,
    /// The names with a `next` read: `<name>.next` or `const { next } = <name>`.
    next_reads: FxHashSet<SymbolId>,
    /// The names that `const <alias> = <name>` declares, for each name.
    aliases: FxHashMap<SymbolId, Vec<SymbolId>>,
    writes: Writes,
    /// The end of the statement list around the current statement.
    list_end: u32,
}

fn reference_symbol(scoping: &Scoping, ident: &IdentifierReference<'_>) -> Option<SymbolId> {
    scoping.get_reference(ident.reference_id.get()?).symbol_id()
}

impl<'s> ProcedureFacts<'s> {
    fn of(program: &Program<'_>, scoping: &'s Scoping) -> Self {
        let mut facts = Self {
            scoping,
            receivers: TrpcReceivers::default(),
            registrations: Vec::new(),
            functions: FxHashMap::default(),
            input_reads: InputReads::default(),
            next_reads: FxHashSet::default(),
            aliases: FxHashMap::default(),
            writes: Writes::default(),
            list_end: program.span.end,
        };
        facts.visit_program(program);
        facts
    }

    fn value_of(&self, expr: &Expression<'_>) -> Value {
        match unwrap_static_expr(expr) {
            Expression::Identifier(name) => reference_symbol(self.scoping, name)
                .map_or(Value::Unknown, |symbol| {
                    Value::Name(symbol, name.span.start)
                }),
            Expression::ObjectExpression(object)
                if object
                    .properties
                    .iter()
                    .all(|property| matches!(property, ObjectPropertyKind::ObjectProperty(_))) =>
            {
                Value::Object
            }
            value => function_start(value).map_or(Value::Unknown, Value::Function),
        }
    }

    /// Whether the callback reads `next` from its first parameter, also from a
    /// name that the body gives to it.
    fn reads_next(&self, first: &FirstParameter) -> bool {
        let mut pending = match first {
            FirstParameter::Object(symbol) => vec![*symbol],
            FirstParameter::Pattern(pattern) if pattern.reads_next => return true,
            FirstParameter::Pattern(pattern) => pattern.rest.into_iter().collect(),
            FirstParameter::Other => return false,
        };
        let mut seen = FxHashSet::default();
        while let Some(symbol) = pending.pop() {
            crate::cost::walk_step();
            if self.next_reads.contains(&symbol) {
                return true;
            }
            if seen.insert(symbol) {
                pending.extend(self.aliases.get(&symbol).into_iter().flatten());
            }
        }
        false
    }

    /// Visit a declarator that runs each time its statement list runs.
    fn record_declarator(&mut self, declarator: &VariableDeclarator<'_>, end: u32) {
        let first_read = self.writes.read_count();
        self.visit_variable_declarator(declarator);
        let Some(init) = &declarator.init else {
            return;
        };
        let value = match &declarator.id {
            BindingPattern::BindingIdentifier(_) => self.value_of(init),
            _ => Value::Unknown,
        };
        let reads = self.writes.reads_since(first_read);
        for symbol in pattern_symbols(&declarator.id) {
            self.writes.push(
                Target::Name(symbol),
                Write {
                    active: Span::new(declarator.span.end, end),
                    value,
                    reads,
                },
            );
        }
    }

    /// Visit `<name> = value` or `<name>.input = value` in its own statement.
    fn record_assignment(&mut self, assignment: &AssignmentExpression<'_>) {
        self.visit_assignment_target(&assignment.left);
        let first_read = self.writes.read_count();
        self.visit_expression(&assignment.right);
        let target = match &assignment.left {
            AssignmentTarget::AssignmentTargetIdentifier(name) => {
                reference_symbol(self.scoping, name).map(Target::Name)
            }
            target => target
                .as_member_expression()
                .and_then(|member| self.named_member(member))
                .filter(|(_, property)| *property == NamedProperty::Input)
                .map(|(symbol, _)| Target::Input(symbol)),
        };
        if let Some(target) = target {
            self.writes.push(
                target,
                Write {
                    active: Span::new(assignment.span.end, self.list_end),
                    value: self.value_of(&assignment.right),
                    reads: self.writes.reads_since(first_read),
                },
            );
        }
    }

    /// The name and the property of `<name>.property`.
    fn named_member(&self, member: &MemberExpression<'_>) -> Option<(SymbolId, NamedProperty)> {
        let Expression::Identifier(object) = unwrap_static_expr(member.object()) else {
            return None;
        };
        let property = match member.static_property_name() {
            Some(name) => match name.text().as_ref() {
                INPUT_NAME => NamedProperty::Input,
                NEXT_NAME => NamedProperty::Next,
                _ => NamedProperty::Other,
            },
            None => NamedProperty::Dynamic,
        };
        Some((reference_symbol(self.scoping, object)?, property))
    }

    /// The function that each registration passes, without repeats: a file can
    /// register one function many times.
    fn callbacks(&self) -> Vec<(ProcedureCallback, &CallbackParameters)> {
        let mut seen = FxHashSet::default();
        self.registrations
            .iter()
            .filter(|registration| {
                registration.receiver.is_none_or(|receiver| {
                    self.writes
                        .value_at(self.scoping, receiver, registration.position)
                        != Value::Object
                })
            })
            .filter_map(|registration| {
                let start = self.writes.function_of(self.scoping, registration.value)?;
                seen.insert((registration.callback, start))
                    .then_some(registration.callback)
                    .zip(self.functions.get(&start))
            })
            .filter(|(callback, parameters)| {
                *callback != ProcedureCallback::Middleware || self.reads_next(&parameters.first)
            })
            .collect()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NamedProperty {
    Input,
    Next,
    Other,
    /// A key that the file does not state, so it can be `input`.
    Dynamic,
}

impl<'a> Visit<'a> for ProcedureFacts<'_> {
    fn visit_statements(&mut self, statements: &oxc_allocator::ArenaVec<'a, Statement<'a>>) {
        let Some(last) = statements.last() else {
            return;
        };
        let outer_end = std::mem::replace(&mut self.list_end, last.span().end);
        for statement in statements {
            let declaration = match statement {
                Statement::VariableDeclaration(declaration) => Some(&**declaration),
                Statement::ExportDeclaration(export) => match &export.declaration {
                    Declaration::VariableDeclaration(declaration) => Some(&**declaration),
                    _ => None,
                },
                _ => None,
            };
            if let Some(declaration) = declaration {
                for declarator in &declaration.declarations {
                    self.record_declarator(declarator, self.list_end);
                }
                continue;
            }
            match statement {
                Statement::ExpressionStatement(statement) => match &statement.expression {
                    Expression::AssignmentExpression(assignment)
                        if assignment.operator == AssignmentOperator::Assign =>
                    {
                        self.record_assignment(assignment);
                    }
                    expression => self.visit_expression(expression),
                },
                statement => self.visit_statement(statement),
            }
        }
        self.list_end = outer_end;
    }

    fn visit_for_of_statement(&mut self, statement: &ForOfStatement<'a>) {
        self.visit_for_statement_left(&statement.left);
        let first_read = self.writes.read_count();
        self.visit_expression(&statement.right);
        if let ForStatementLeft::AssignmentTargetIdentifier(name) = &statement.left
            && let Some(symbol) = reference_symbol(self.scoping, name)
        {
            self.writes.push(
                Target::Name(symbol),
                Write {
                    active: statement.body.span(),
                    value: Value::Unknown,
                    reads: self.writes.reads_since(first_read),
                },
            );
        }
        self.visit_statement(&statement.body);
    }

    fn visit_function(&mut self, function: &Function<'a>, flags: ScopeFlags) {
        if function.body.is_some() {
            if function.is_function_declaration()
                && let Some(symbol) = function.id.as_ref().and_then(|id| id.symbol_id.get())
            {
                self.writes.push_hoisted(symbol, function.span.start);
            }
            let parameters = CallbackParameters::of(&function.params);
            self.functions.insert(function.span.start, parameters);
        }
        walk::walk_function(self, function, flags);
    }

    fn visit_arrow_function_expression(&mut self, arrow: &ArrowFunctionExpression<'a>) {
        let parameters = CallbackParameters::of(&arrow.params);
        self.functions.insert(arrow.span.start, parameters);
        walk::walk_arrow_function_expression(self, arrow);
    }

    fn visit_variable_declarator(&mut self, declarator: &VariableDeclarator<'a>) {
        if let Some(Expression::Identifier(name)) = declarator.init.as_ref().map(unwrap_static_expr)
            && let Some(object) = reference_symbol(self.scoping, name)
        {
            match &declarator.id {
                BindingPattern::BindingIdentifier(id) => {
                    self.aliases
                        .entry(object)
                        .or_default()
                        .extend(id.symbol_id.get());
                }
                BindingPattern::ObjectPattern(pattern)
                    if OptionsPattern::of(pattern).reads_next =>
                {
                    self.next_reads.insert(object);
                }
                _ => {}
            }
        }
        walk::walk_variable_declarator(self, declarator);
    }

    fn visit_identifier_reference(&mut self, ident: &IdentifierReference<'a>) {
        if let Some(symbol) = reference_symbol(self.scoping, ident) {
            self.writes.push_read(symbol, true);
        }
    }

    fn visit_member_expression(&mut self, member: &MemberExpression<'a>) {
        let Some((symbol, property)) = self.named_member(member) else {
            walk::walk_member_expression(self, member);
            return;
        };
        match property {
            NamedProperty::Input => {
                let start = unwrap_static_expr(member.object()).span().start;
                self.input_reads.starts.insert(start);
                self.input_reads.first.entry(symbol).or_insert(start);
            }
            NamedProperty::Next => {
                self.next_reads.insert(symbol);
            }
            NamedProperty::Other | NamedProperty::Dynamic => {}
        }
        let can_read_input = matches!(property, NamedProperty::Input | NamedProperty::Dynamic);
        self.writes.push_read(symbol, can_read_input);
        if let MemberExpression::ComputedMemberExpression(member) = member {
            self.visit_expression(&member.expression);
        }
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if let Some(callback) = ProcedureCallback::of_call(call, &mut self.receivers)
            && let Some(argument) = callback.argument(call)
        {
            let receiver = unwrap_static_expr(&call.callee)
                .as_member_expression()
                .and_then(|member| self.named_member(member))
                .map(|(symbol, _)| symbol);
            self.registrations.push(Registration {
                callback,
                value: self.value_of(argument),
                position: call.span.start,
                receiver,
            });
        }
        walk::walk_call_expression(self, call);
    }
}

/// A local that holds procedure input.
#[derive(Clone)]
struct InputLocal {
    /// `name#offset`, unique in the file.
    key: String,
    input: Input,
}

/// Procedure input that a value holds.
#[derive(Clone, Copy)]
struct Input {
    sources: Sources,
    /// The start of the read that gave the value, or `0` for a parameter.
    read_start: u32,
    /// The number of locals between the callback and the value.
    hop: u8,
}

/// The symbols of the current program that hold an options object or input.
struct ResolvedInputs {
    scoping: Scoping,
    options: FxHashMap<SymbolId, Sources>,
    locals: FxHashMap<SymbolId, InputLocal>,
    input_reads: InputReads,
    writes: Writes,
    /// The sources with a binding for a direct `<options>.input` read.
    recorded_reads: Sources,
}

impl ResolvedInputs {
    fn key(&self, symbol: SymbolId) -> String {
        format!(
            "{}#{}",
            self.scoping.symbol_name(symbol),
            self.scoping.symbol_span(symbol).start
        )
    }

    /// Whether a value without procedure input replaced `target` before
    /// `position`.
    fn is_replaced(&self, target: Target, position: u32) -> bool {
        self.writes
            .last_before(target, position)
            .is_some_and(|write| match self.writes.reads_of(write) {
                Reads::Known(reads) => !reads.iter().any(|read| {
                    self.locals.contains_key(&read.symbol)
                        || (read.can_read_input && self.options.contains_key(&read.symbol))
                }),
                Reads::TooMany => false,
            })
    }

    fn local(&self, ident: &IdentifierReference<'_>) -> Option<&InputLocal> {
        let symbol = reference_symbol(&self.scoping, ident)?;
        let local = self.locals.get(&symbol)?;
        (!self.is_replaced(Target::Name(symbol), ident.span.start)).then_some(local)
    }

    fn options_sources(&self, expr: &Expression<'_>) -> Option<Sources> {
        let Expression::Identifier(ident) = unwrap_static_expr(expr) else {
            return None;
        };
        let symbol = reference_symbol(&self.scoping, ident)?;
        let sources = self.options.get(&symbol)?;
        (!self.is_replaced(Target::Name(symbol), ident.span.start)).then_some(*sources)
    }

    /// The sources of a member chain that starts with `<options>.input`.
    fn chain_sources(&self, expr: &Expression<'_>) -> Option<Sources> {
        let mut expr = expr;
        loop {
            crate::cost::walk_step();
            expr = match unwrap_static_expr(expr) {
                Expression::AwaitExpression(awaited) => &awaited.argument,
                Expression::Identifier(ident) => return self.input_read_sources(ident),
                value => value.as_member_expression()?.object(),
            };
        }
    }

    /// The sources of `<options>.input`, when `object` is the name in it.
    fn input_read_sources(&self, object: &IdentifierReference<'_>) -> Option<Sources> {
        let start = object.span.start;
        if !self.input_reads.starts.contains(&start) {
            return None;
        }
        let symbol = reference_symbol(&self.scoping, object)?;
        let sources = self.options.get(&symbol)?;
        let is_replaced = self.is_replaced(Target::Name(symbol), start)
            || self.is_replaced(Target::Input(symbol), start);
        (!is_replaced).then_some(*sources)
    }

    /// The input that a local gets from `value`: a member chain of the options
    /// object, or another local that holds input.
    fn passed_input(&self, value: &Expression<'_>) -> Option<Input> {
        if let Expression::Identifier(ident) = unwrap_static_expr(value) {
            let input = self.local(ident)?.input;
            return (input.hop < MAX_TAINT_BINDING_HOPS).then_some(Input {
                hop: input.hop + 1,
                ..input
            });
        }
        Some(Input {
            sources: self.chain_sources(value)?,
            read_start: value.span().start,
            hop: DIRECT_TAINT_HOP,
        })
    }

    /// The input that `expr` passes on as a value. The shapes are those of the
    /// taint chain of the other sources.
    fn value_input(&self, expr: &Expression<'_>) -> Option<Input> {
        let mut found = None;
        for_each_chained_value(expr, &mut |value: &Expression<'_>| {
            if found.is_none() {
                found = self.passed_input(value);
            }
        });
        found
    }

    /// Whether `callee` is the module-level function of that name, and no code
    /// replaces it.
    fn is_module_function(&self, callee: &IdentifierReference<'_>) -> bool {
        reference_symbol(&self.scoping, callee).is_some_and(|symbol| {
            self.scoping.symbol_scope_id(symbol) == self.scoping.root_scope_id()
                && !self.scoping.symbol_is_mutated(symbol)
                && self.writes.has_one_value(symbol)
        })
    }
}

#[derive(Default)]
pub(in crate::visitor) struct ProcedureInputs {
    /// Whether the current program has a procedure call.
    has_call: bool,
    receivers: TrpcReceivers,
    resolved: Option<ResolvedInputs>,
}

impl ProcedureInputs {
    pub(in crate::visitor) fn record_call(&mut self, call: &CallExpression<'_>) {
        self.has_call = self.has_call
            || ProcedureCallback::of_call(call, &mut self.receivers).is_some_and(|callback| {
                callback.argument(call).is_some_and(|argument| {
                    matches!(argument, Expression::Identifier(_))
                        || function_start(argument).is_some()
                })
            });
    }
}

impl ModuleInfoExtractor {
    /// Resolve the procedure callbacks of `program`. An SFC can visit several
    /// programs with one extractor, so the symbols of the last one go first.
    pub(in crate::visitor) fn resolve_procedure_inputs(&mut self, program: &Program<'_>) {
        self.procedure_inputs.resolved = None;
        self.procedure_inputs.receivers = TrpcReceivers::default();
        if !std::mem::take(&mut self.procedure_inputs.has_call) {
            return;
        }
        let scoping = SemanticBuilder::new()
            .build(program)
            .semantic
            .into_scoping();
        let facts = ProcedureFacts::of(program, &scoping);
        let mut options = Vec::new();
        let mut locals = Vec::new();
        for (callback, parameters) in facts.callbacks() {
            let sources = callback.options_sources();
            match &parameters.first {
                FirstParameter::Object(symbol) => options.push((*symbol, sources)),
                FirstParameter::Pattern(pattern) => {
                    options.extend(pattern.rest.map(|symbol| (symbol, sources)));
                    locals.extend(pattern.input.iter().map(|symbol| (*symbol, sources)));
                }
                FirstParameter::Other => {}
            }
            if callback == ProcedureCallback::Middleware {
                locals.extend(
                    parameters
                        .second
                        .iter()
                        .map(|symbol| (*symbol, Sources::ORPC)),
                );
            }
        }
        let ProcedureFacts {
            input_reads,
            writes,
            ..
        } = facts;
        self.procedure_inputs.resolved = Some(ResolvedInputs {
            scoping,
            options: FxHashMap::default(),
            locals: FxHashMap::default(),
            input_reads,
            writes,
            recorded_reads: Sources::default(),
        });
        for (symbol, sources) in options {
            self.record_options_object(symbol, sources);
        }
        for (symbol, sources) in locals {
            let input = Input {
                sources,
                read_start: 0,
                hop: DIRECT_TAINT_HOP,
            };
            self.record_input_local(symbol, input);
        }
    }

    fn record_options_object(&mut self, symbol: SymbolId, sources: Sources) {
        let Some(resolved) = &mut self.procedure_inputs.resolved else {
            return;
        };
        let known = resolved.options.entry(symbol).or_default();
        *known = known.with(sources);
        // The module reads untrusted input, also when no local holds it. One
        // binding for each source is enough.
        let Some(read_start) = resolved.input_reads.first.get(&symbol).copied() else {
            return;
        };
        let new = sources.without(resolved.recorded_reads);
        resolved.recorded_reads = resolved.recorded_reads.with(new);
        let key = resolved.key(symbol);
        self.push_input_bindings(
            &key,
            Input {
                sources: new,
                read_start,
                hop: DIRECT_TAINT_HOP,
            },
        );
    }

    fn record_input_local(&mut self, symbol: SymbolId, input: Input) {
        let Some(resolved) = &mut self.procedure_inputs.resolved else {
            return;
        };
        let (key, new) = if let Some(local) = resolved.locals.get_mut(&symbol) {
            let new = input.sources.without(local.input.sources);
            local.input.sources = local.input.sources.with(new);
            local.input.hop = local.input.hop.min(input.hop);
            (local.key.clone(), new)
        } else {
            let key = resolved.key(symbol);
            let local = InputLocal {
                key: key.clone(),
                input,
            };
            resolved.locals.insert(symbol, local);
            (key, input.sources)
        };
        self.push_input_bindings(
            &key,
            Input {
                sources: new,
                ..input
            },
        );
    }

    fn push_input_bindings(&mut self, key: &str, input: Input) {
        for source in input.sources.iter() {
            self.push_tainted_binding(
                TaintedBinding {
                    local: key.to_owned(),
                    source_path: source.to_owned(),
                    source_span_start: input.read_start,
                },
                input.hop,
            );
        }
    }

    /// Record the locals of a declarator that take procedure input or the
    /// options object from `init`.
    pub(super) fn record_procedure_input_declarator(
        &mut self,
        pattern: &BindingPattern<'_>,
        init: &Expression<'_>,
    ) {
        let Some(resolved) = &self.procedure_inputs.resolved else {
            return;
        };
        let options_sources = resolved.options_sources(init);
        match pattern {
            BindingPattern::BindingIdentifier(id) => {
                let Some(symbol) = id.symbol_id.get() else {
                    return;
                };
                if let Some(sources) = options_sources {
                    self.record_options_object(symbol, sources);
                } else if let Some(input) = resolved
                    .value_input(init)
                    .or_else(|| self.helper_call_input(init))
                {
                    self.record_input_local(symbol, input);
                }
            }
            BindingPattern::ObjectPattern(object) if options_sources.is_some() => {
                let sources = options_sources.unwrap_or_default();
                let object = OptionsPattern::of(object);
                if let Some(rest) = object.rest {
                    self.record_options_object(rest, sources);
                }
                for symbol in object.input {
                    let input = Input {
                        sources,
                        read_start: init.span().start,
                        hop: DIRECT_TAINT_HOP,
                    };
                    self.record_input_local(symbol, input);
                }
            }
            BindingPattern::ObjectPattern(_) | BindingPattern::ArrayPattern(_) => {
                if let Some(input) = resolved.passed_input(init) {
                    for symbol in pattern_symbols(pattern) {
                        self.record_input_local(symbol, input);
                    }
                }
            }
            BindingPattern::AssignmentPattern(_) => {}
        }
    }

    /// The input that a call returns when it passes the options object, or a
    /// part of its input, to a helper that returns a property of its argument.
    fn helper_call_input(&self, init: &Expression<'_>) -> Option<Input> {
        let resolved = self.procedure_inputs.resolved.as_ref()?;
        let Expression::CallExpression(call) = unwrap_static_expr(init) else {
            return None;
        };
        let Expression::Identifier(callee) = &call.callee else {
            return None;
        };
        let helper = self.source_returning_helpers.get(callee.name.as_str())?;
        if !resolved.is_module_function(callee) {
            return None;
        }
        helper.paths.iter().find_map(|path| {
            let argument = call.arguments.get(path.arg_index)?.as_expression()?;
            resolved.passed_input(argument).or_else(|| {
                let sources = path
                    .suffixes
                    .iter()
                    .any(|suffix| suffix.split('.').next() == Some(INPUT_NAME))
                    .then(|| resolved.options_sources(argument))
                    .flatten()?;
                Some(Input {
                    sources,
                    read_start: argument.span().start,
                    hop: DIRECT_TAINT_HOP,
                })
            })
        })
    }

    /// Add the names in a sink argument, and the key of each local that holds
    /// procedure input.
    pub(super) fn push_arg_idents(&self, expr: &Expression<'_>, out: &mut Vec<String>) {
        let resolved = self.procedure_inputs.resolved.as_ref();
        collect_idents_into(expr, &mut |ident| {
            push_ident(ident.name.as_str(), out);
            if let Some(local) = resolved.and_then(|resolved| resolved.local(ident)) {
                push_ident(&local.key, out);
            }
        });
    }

    pub(super) fn collect_arg_idents(&self, expr: &Expression<'_>) -> Vec<String> {
        let mut out = Vec::new();
        self.push_arg_idents(expr, &mut out);
        out
    }

    /// Add the source paths that a sink argument reads, and the source of each
    /// `<options>.input` read.
    pub(super) fn push_arg_source_paths(&self, expr: &Expression<'_>, out: &mut Vec<String>) {
        collect_source_paths_into(expr, out);
        if let Some(resolved) = &self.procedure_inputs.resolved {
            collect_idents_into(expr, &mut |ident| {
                for source in resolved
                    .input_read_sources(ident)
                    .into_iter()
                    .flat_map(Sources::iter)
                {
                    push_unique_string(out, source.to_owned());
                }
            });
        }
    }

    pub(super) fn collect_arg_source_paths(&self, expr: &Expression<'_>) -> Vec<String> {
        let mut out = Vec::new();
        self.push_arg_source_paths(expr, &mut out);
        out
    }
}
