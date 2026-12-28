//! Mutant site collection.
//!
//! A site is one expression that the instrumentation wraps in a switch. Each
//! site holds the candidate mutants for that expression. The walk skips the
//! positions where a mutant is invalid or useless: type positions, enum
//! members, decorators, module syntax, directives, assignment targets,
//! property keys, the arguments of logging calls and of compile-time calls
//! (see `compile_time`), a `case` label whose
//! literal mutant is equivalent because its body is the `default` body, and
//! the `!=` mutant of a counted `for` loop test (see `counted_loop_test`),
//! the equivalent mutant of a zero comparison on the length of a known
//! array (see `ArrayBindings`), and the `true` mutant of a conditional
//! lookup in an array before `.filter(Boolean)` (see `FilteredLookups`).
//! A candidate that `equivalent` proves equivalent stays in its site with a
//! mark, and the selection drops it after the ids are assigned.
//!
//! The logging rule is broad: a `console.*` or `debug(...)` call gives no
//! mutant at all. This covers each expression in its arguments (strings,
//! arithmetic, updates, callbacks), and the call statement itself. An `if`
//! statement with a pure test and only logging calls in its branches gives
//! no mutant either (see `logging_only`).

use std::collections::{BTreeMap, BTreeSet};

use oxc_ast::ast::{
    AccessorProperty, ArrayExpression, ArrowFunctionBody, ArrowFunctionExpression,
    AssignmentExpression, AssignmentTarget, AssignmentTargetPropertyIdentifier, BinaryExpression,
    BindingIdentifier, BindingPattern, BlockStatement, BooleanLiteral, CallExpression,
    ChainElement, ChainExpression, Class, ConditionalExpression, Decorator, Directive,
    DoWhileStatement, ExportAllDeclaration, ExportDefaultDeclaration, ExportFromDeclaration,
    ExportNamedDeclaration, Expression, ExpressionStatement, ForStatement, ForStatementInit,
    ForStatementLeft, FormalParameter, FormalParameterRest, Function, IfStatement,
    ImportDeclaration, ImportExpression, JSXAttributeValue, LogicalExpression, MemberExpression,
    MethodDefinition, MethodDefinitionKind, NewExpression, ObjectExpression, ObjectProperty,
    Program, PropertyDefinition, PropertyKey, RegExpLiteral, ReturnStatement,
    SimpleAssignmentTarget, Statement, StringLiteral, SwitchCase, SwitchStatement,
    TSEnumDeclaration, TSExportAssignment, TSExternalModuleDeclaration, TSGlobalDeclaration,
    TSImportEqualsDeclaration, TSInterfaceDeclaration, TSNamespaceDeclaration,
    TSNamespaceExportDeclaration, TSType, TSTypeAliasDeclaration, TSTypeAnnotation, TSTypeName,
    TSTypeOperatorOperator, TSTypeParameterDeclaration, TSTypeParameterInstantiation,
    TaggedTemplateExpression, TemplateLiteral, ThrowStatement, UnaryExpression, UpdateExpression,
    VariableDeclaration, VariableDeclarationKind, VariableDeclarator, WhileStatement,
    WithStatement,
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::{
    AssignmentOperator, BinaryOperator, LogicalOperator, UnaryOperator, UpdateOperator,
};
use oxc_syntax::reference::ReferenceId;
use oxc_syntax::scope::ScopeFlags;

use crate::logging_only::callee_without_wrappers;
use crate::owner::{MemberKind, OwnerPathId, OwnerSegment, Owners};
use crate::replacements::{
    arithmetic_replacement, assignment_replacement, equivalent_zero_replacement, is_boolean_valued,
    is_comparison_level, is_relational, is_text_operand, lowers_precedence, mirrored,
    relational_replacements,
};
use crate::{FunctionRef, MutantChange, Operator, is_identifier_byte};

mod compile_time;
mod edit;
#[cfg(test)]
mod edit_tests;
mod equivalent;
mod filtered_lookups;
mod opt_in;
pub mod server_fn;

use compile_time::CompileTimeCalls;
pub use equivalent::{SkipReason, TruthFlip};
use filtered_lookups::{FILTER_BOOLEAN, FilteredLookups};
use server_fn::ServerFnImports;

/// One part of a mutation before token padding and statement guards.
pub enum EditPart {
    /// An operator, a constant or a derived literal such as a mutated regex.
    Text(std::borrow::Cow<'static, str>),
    /// A byte range in the original text.
    Source((u32, u32)),
}

/// The ordered parts of a mutation.
pub struct Edit(pub Vec<EditPart>);

/// One candidate mutant: replace `region` with `replacement`.
pub struct Candidate {
    pub operator: Operator,
    pub region: (u32, u32),
    pub edit: Edit,
    pub replacement: String,
    pub change: MutantChange,
    /// True for a string literal inside a structured logger call or a pure
    /// structured logger call removal.
    pub in_logger_call: bool,
    /// Why the candidate gives no mutant. See `equivalent`.
    pub skip: Option<SkipReason>,
    /// The `negate-condition` mutant that gives the same program. When the
    /// selection keeps that mutant, this candidate gives no mutant.
    pub repeats: Option<TruthFlip>,
}

/// One expression or statement range that the instrumentation wraps.
pub struct Site {
    pub span: (u32, u32),
    /// True for a range of statements, which the emitter wraps in an `if`
    /// statement. See `opt_in`.
    pub statement: bool,
    pub candidates: Vec<Candidate>,
    /// The innermost function, member initializer or top-level statement
    /// that anchors the token range of this site.
    pub anchor: (u32, u32),
    pub owner: OwnerPathId,
    pub function: Option<FunctionRef>,
}

/// The collector output.
pub struct Collected {
    pub owners: Owners,
    /// The sites, ordered by start, then by end descending (outer first).
    pub sites: Vec<Site>,
    /// The start offsets of expression statements. A wrapper that starts a
    /// statement needs a guard against automatic semicolon insertion.
    pub statement_starts: BTreeSet<u32>,
}

impl Collected {
    /// Adds a candidate that the collector did not find, at a site of
    /// `function`. The site anchors its ids on the function, as the sites of
    /// the collector in the same function do. A site with the same span and
    /// kind gets the candidate; otherwise a new site keeps the site order.
    pub fn add_external(
        &mut self,
        span: (u32, u32),
        statement: bool,
        function: FunctionRef,
        owner: OwnerPathId,
        candidate: Candidate,
    ) {
        if let Some(site) = self
            .sites
            .iter_mut()
            .find(|site| site.span == span && site.statement == statement)
        {
            site.candidates.push(candidate);
            return;
        }
        let key = |site: &Site| (site.span.0, std::cmp::Reverse(site.span.1), !site.statement);
        let site = Site {
            span,
            statement,
            candidates: vec![candidate],
            anchor: function.span,
            owner,
            function: Some(function),
        };
        let index = self.sites.partition_point(|other| key(other) < key(&site));
        self.sites.insert(index, site);
    }
}

struct Frame {
    owner: OwnerPathId,
    reference: FunctionRef,
    constructor: bool,
    generator: bool,
    /// True for an arrow function, which has the `this` and `super` of the
    /// frame around it.
    arrow: bool,
}

struct PendingFunction {
    name: Option<String>,
    constructor: bool,
}

pub fn collect(program: &Program<'_>, source: &str, imports: &ServerFnImports) -> Collected {
    let arrays = ArrayBindings::scan(program);
    let lookups = source.contains(FILTER_BOOLEAN);
    let semantic =
        (arrays.is_some() || lookups).then(|| SemanticBuilder::new().build(program).semantic);
    let (known_arrays, filtered_lookups) = match &semantic {
        Some(semantic) => (
            arrays.map_or_else(BTreeSet::new, |arrays| arrays.references(semantic)),
            if lookups {
                FilteredLookups::tests(program, semantic)
            } else {
                BTreeSet::new()
            },
        ),
        None => (BTreeSet::new(), BTreeSet::new()),
    };
    let mut collector = Collector {
        source,
        sites: BTreeMap::new(),
        statement_starts: BTreeSet::new(),
        frames: Vec::new(),
        owners: Owners::default(),
        member: None,
        top_statement: (0, 0),
        pending: None,
        no_wrap: BTreeSet::new(),
        logical_operands: BTreeSet::new(),
        relational_operands: BTreeSet::new(),
        expression_starts: BTreeSet::new(),
        equivalent_labels: BTreeSet::new(),
        counted_loop_tests: BTreeSet::new(),
        covered_calls: BTreeSet::new(),
        loop_tests: BTreeSet::new(),
        known_arrays,
        filtered_lookups,
        logging_globals: crate::logging_only::LoggingGlobals::scan(program, source),
        compile_time_calls: CompileTimeCalls::scan(program),
        server_fn_calls: server_fn::calls(program, imports),
        const_declaration: false,
        const_initializer: false,
        logger_call_depth: 0,
    };
    collector.visit_program(program);
    let mut sites: Vec<Site> = collector.sites.into_values().collect();
    // A statement site goes outside an expression site with the same span:
    // a statement can hold an expression, not the reverse.
    sites.sort_by_key(|site| (site.span.0, std::cmp::Reverse(site.span.1), !site.statement));
    equivalent::mark(program, &mut sites);
    Collected {
        owners: collector.owners,
        sites,
        statement_starts: collector.statement_starts,
    }
}

struct Collector<'s> {
    source: &'s str,
    sites: BTreeMap<((u32, u32), bool), Site>,
    statement_starts: BTreeSet<u32>,
    frames: Vec<Frame>,
    owners: Owners,
    member: Option<(u32, u32)>,
    top_statement: (u32, u32),
    pending: Option<PendingFunction>,
    /// Chain expressions that must keep their reference semantics, for
    /// example `(a?.b)()`, where a wrapper would lose the `this` value.
    no_wrap: BTreeSet<(u32, u32)>,
    /// Logical expressions that are a direct operand of another logical
    /// expression. Their replacement needs parentheses: `a ?? b ?? c` with
    /// the inner `??` replaced must become `(a && b) ?? c`.
    logical_operands: BTreeSet<(u32, u32)>,
    /// Binary expressions that are a direct operand of a relational or
    /// equality expression. A swap from `<` to `!=` lowers the precedence:
    /// `c == a < b` with the `<` replaced must become `c == (a != b)`.
    relational_operands: BTreeSet<(u32, u32)>,
    /// The starts of `export default` expressions and concise arrow bodies.
    /// At these positions a leading `function`, `class` or `{` changes the
    /// parse, as at the start of a statement.
    expression_starts: BTreeSet<u32>,
    /// String and boolean case labels whose literal mutant is equivalent:
    /// the clause runs the same body as `default`. See
    /// `equivalent_case_labels`.
    equivalent_labels: BTreeSet<(u32, u32)>,
    /// Counted `for` loop tests whose `!=` mutant is equivalent. See
    /// `counted_loop_test`.
    counted_loop_tests: BTreeSet<(u32, u32)>,
    /// The calls of call statements, returns and concise arrow bodies. Their
    /// `removed-call` or `return-value` mutant gives the result of the
    /// `call-expression` mutant.
    covered_calls: BTreeSet<(u32, u32)>,
    /// The spans of `while`, `do` and `for` tests, without parentheses. An
    /// equality there gets no `true` constant, which gives an endless loop.
    /// The `true` constant of `!=` and `!==` predates this rule and stays.
    loop_tests: BTreeSet<(u32, u32)>,
    /// The identifier references that resolve to a binding that holds an
    /// array. See `ArrayBindings`.
    known_arrays: BTreeSet<ReferenceId>,
    /// Conditional tests whose `true` mutant is equivalent. See
    /// `FilteredLookups`.
    filtered_lookups: BTreeSet<(u32, u32)>,
    /// Which logging names are the globals. See `logging_only`.
    logging_globals: crate::logging_only::LoggingGlobals,
    /// The calls whose arguments must stay as written. See `compile_time`.
    compile_time_calls: CompileTimeCalls,
    /// Calls that the TanStack Start compiler needs in their original chain.
    server_fn_calls: BTreeSet<(u32, u32)>,
    /// True while the visitor is in the declarators of a `const`
    /// declaration.
    const_declaration: bool,
    /// True while the visitor is in the initializer of a `const` declarator.
    /// With no function frame open, a fluent chain link there gives a
    /// `removed-chain-link` mutant. See `chain_link`.
    const_initializer: bool,
    /// Nesting depth of active structured logger call argument lists.
    logger_call_depth: usize,
}

const fn pair(span: Span) -> (u32, u32) {
    (span.start, span.end)
}

fn is_function_like(expression: &Expression<'_>) -> bool {
    matches!(
        expression.without_parentheses(),
        Expression::FunctionExpression(_) | Expression::ArrowFunctionExpression(_)
    )
}

/// The value of a literal case label, compared with JS strict equality.
#[derive(PartialEq)]
enum LabelValue<'a> {
    String(&'a str),
    Boolean(bool),
    /// A number or `null`. No string or boolean mutant can take its value.
    Other,
}

fn label_value<'a>(test: &Expression<'a>) -> Option<LabelValue<'a>> {
    match test {
        // A label with a lone surrogate equals no string that a mutant gives.
        Expression::StringLiteral(it) => Some(
            it.value
                .as_str()
                .map_or(LabelValue::Other, LabelValue::String),
        ),
        Expression::BooleanLiteral(it) => Some(LabelValue::Boolean(it.value)),
        Expression::NumericLiteral(_) | Expression::NullLiteral(_) => Some(LabelValue::Other),
        _ => None,
    }
}

/// The value that the `string-literal` or `boolean-literal` mutant gives.
fn mutated_value(value: &LabelValue<'_>) -> Option<LabelValue<'static>> {
    match value {
        LabelValue::String("") => Some(LabelValue::String("fallow")),
        LabelValue::String(_) => Some(LabelValue::String("")),
        LabelValue::Boolean(flag) => Some(LabelValue::Boolean(!flag)),
        LabelValue::Other => None,
    }
}

/// True when the statement always leaves the clause, so control never falls
/// through into the next clause.
fn is_exit(statement: &Statement<'_>) -> bool {
    match statement {
        Statement::ReturnStatement(_) | Statement::ThrowStatement(_) => true,
        Statement::BreakStatement(it) => it.label.is_none(),
        Statement::ContinueStatement(it) => it.label.is_none(),
        _ => false,
    }
}

/// The source text of a clause body that ends in an exit.
fn exiting_body<'s>(source: &'s str, case: &SwitchCase<'_>) -> Option<&'s str> {
    let first = case.consequent.first()?;
    let last = case.consequent.last()?;
    if !is_exit(last) {
        return None;
    }
    source.get(first.span().start as usize..last.span().end as usize)
}

/// The spans of the case labels whose literal mutant cannot change the
/// result (#3639). For such a label, the original and the mutated switch
/// both run the `default` body for each input that the label matched, and
/// the mutated value selects no other clause. The rule needs all of these:
///
/// - every label is a string, number, boolean or `null` literal, so a label
///   has no side effect and the evaluation order does not matter;
/// - the clause body and the `default` body are the same text and both end
///   in an unconditional exit, so neither falls through;
/// - no other label has the original or the mutated value.
fn equivalent_case_labels(source: &str, switch: &SwitchStatement<'_>) -> Vec<(u32, u32)> {
    let Some(default_body) = switch
        .cases
        .iter()
        .find(|case| case.test.is_none())
        .and_then(|case| exiting_body(source, case))
    else {
        return Vec::new();
    };
    let mut labels = Vec::with_capacity(switch.cases.len());
    for case in &switch.cases {
        let Some(test) = &case.test else { continue };
        let Some(value) = label_value(test) else {
            return Vec::new();
        };
        labels.push((case, test.span(), value));
    }
    labels
        .iter()
        .enumerate()
        .filter(|(index, (case, _, value))| {
            let Some(mutated) = mutated_value(value) else {
                return false;
            };
            exiting_body(source, case) == Some(default_body)
                && labels
                    .iter()
                    .enumerate()
                    .all(|(other, (_, _, other_value))| {
                        other == *index || (other_value != value && *other_value != mutated)
                    })
        })
        .map(|(_, (_, span, _))| pair(*span))
        .collect()
}

/// The largest integer that a `number` holds without a loss of precision.
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// The value of a non-negative safe integer literal.
fn safe_integer(expression: &Expression<'_>) -> Option<f64> {
    let Expression::NumericLiteral(literal) = expression else {
        return None;
    };
    let value = literal.value;
    (value.fract() == 0.0 && (0.0..=MAX_SAFE_INTEGER).contains(&value)).then_some(value)
}

/// True when `update` moves the counter `name` one step: up for `<`, down
/// for `>`.
fn is_unit_step(update: &Expression<'_>, name: &str, up: bool) -> bool {
    match update {
        Expression::UpdateExpression(update) => {
            let operator = if up {
                UpdateOperator::Increment
            } else {
                UpdateOperator::Decrement
            };
            update.operator == operator
                && matches!(&update.argument, SimpleAssignmentTarget::AssignmentTargetIdentifier(id) if id.name == name)
        }
        Expression::AssignmentExpression(assignment) => {
            let operator = if up {
                AssignmentOperator::Addition
            } else {
                AssignmentOperator::Subtraction
            };
            assignment.operator == operator
                && matches!(&assignment.left, AssignmentTarget::AssignmentTargetIdentifier(id) if id.name == name)
                && matches!(&assignment.right, Expression::NumericLiteral(one) if one.value.total_cmp(&1.0).is_eq())
        }
        _ => false,
    }
}

/// The test of a counted `for` loop, where `i < N` and `i != N` select the
/// same iterations, so the `!=` mutant is equivalent. The rule needs all of
/// these:
///
/// - the init declares one `let` counter with a safe integer start `s`;
///   a `var` counter can have a write outside the loop;
/// - the test is `i < N` with `s <= N`, or `i > N` with `s >= N`, where `N`
///   is a safe integer literal, so the counter reaches the bound exactly;
/// - the update is `i++`, `++i` or `i += 1` for `<`, and the decrement for
///   `>`;
/// - the body has no write to a variable with the counter name, also in a
///   nested function, and no `eval` call.
fn counted_loop_test(it: &ForStatement<'_>) -> Option<(u32, u32)> {
    let Some(ForStatementInit::VariableDeclaration(init)) = &it.init else {
        return None;
    };
    let [declarator] = init.declarations.as_slice() else {
        return None;
    };
    if init.kind != VariableDeclarationKind::Let {
        return None;
    }
    let BindingPattern::BindingIdentifier(counter) = &declarator.id else {
        return None;
    };
    let name = counter.name.as_str();
    let start = safe_integer(declarator.init.as_ref()?)?;
    let Some(Expression::BinaryExpression(test)) = &it.test else {
        return None;
    };
    if !test.left.is_specific_id(name) {
        return None;
    }
    let bound = safe_integer(&test.right)?;
    let up = match test.operator {
        BinaryOperator::LessThan if start <= bound => true,
        BinaryOperator::GreaterThan if start >= bound => false,
        _ => return None,
    };
    if !is_unit_step(it.update.as_ref()?, name, up) {
        return None;
    }
    let mut writes = CounterWrites { name, found: false };
    writes.visit_statement(&it.body);
    (!writes.found).then_some(pair(test.span))
}

/// Finds a write to a variable by name, or an `eval` call that can make one.
/// The check uses the name only, so a shadowed variable also counts.
struct CounterWrites<'n> {
    name: &'n str,
    found: bool,
}

impl<'a> Visit<'a> for CounterWrites<'_> {
    fn visit_simple_assignment_target(&mut self, it: &SimpleAssignmentTarget<'a>) {
        let target = match it {
            SimpleAssignmentTarget::AssignmentTargetIdentifier(identifier) => {
                identifier.name == self.name
            }
            _ => it
                .get_expression()
                .is_some_and(|inner| callee_without_wrappers(inner).is_specific_id(self.name)),
        };
        self.found |= target;
        walk::walk_simple_assignment_target(self, it);
    }

    fn visit_assignment_target_property_identifier(
        &mut self,
        it: &AssignmentTargetPropertyIdentifier<'a>,
    ) {
        self.found |= it.binding.name == self.name;
        walk::walk_assignment_target_property_identifier(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        self.found |= callee_without_wrappers(&it.callee).is_specific_id("eval");
        walk::walk_call_expression(self, it);
    }
}

/// The global names that a known-array proof by constructor or type depends
/// on. A file that binds one of these names gets no known-array proof.
const ARRAY_GLOBALS: [&str; 2] = ["Array", "ReadonlyArray"];

/// How a binding proves that it holds an array.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ArrayProof {
    /// A `const` array value or a TypeScript array type. Each value that
    /// the binding can hold is an array.
    Fixed,
    /// A rest parameter without a type annotation. It starts as an array,
    /// so it qualifies only when no write to it exists.
    Unwritten,
}

/// Finds the identifier references that resolve to a binding that holds an
/// array, so that `name.length` is a non-negative integer. A binding
/// qualifies when it is:
///
/// - a `const` declarator with an array literal, `Array.from(...)` or
///   `Array.of(...)` initializer;
/// - a declarator or parameter with a TypeScript array type annotation:
///   `T[]`, `readonly T[]`, `Array<T>`, `ReadonlyArray<T>` or a tuple;
/// - a rest parameter, when no write to it exists or it has an array type.
///
/// Scope resolution decides which binding a reference uses, so a global or
/// a different binding with the same name gets no proof. A binding with a
/// redeclaration is not proven. A `with` statement or a direct `eval` call
/// can bind a name at run time, so they cancel every proof. A type
/// annotation is a type-level proof only: a cast such as `as any` can pass
/// another value. The rule accepts this, as the type checker does.
#[derive(Default)]
struct ArrayBindings {
    qualifying: BTreeMap<(u32, u32), ArrayProof>,
    array_globals_bound: bool,
    dynamic_scope: bool,
}

impl ArrayBindings {
    /// The syntactic pass. It returns `None` when no binding can qualify,
    /// so that the caller can skip the semantic build.
    fn scan(program: &Program<'_>) -> Option<Self> {
        let mut bindings = Self::default();
        bindings.visit_program(program);
        let usable = !bindings.qualifying.is_empty()
            && !bindings.dynamic_scope
            && !bindings.array_globals_bound;
        usable.then_some(bindings)
    }

    fn references(&self, semantic: &Semantic<'_>) -> BTreeSet<ReferenceId> {
        let scoping = semantic.scoping();
        let mut references = BTreeSet::new();
        for symbol in scoping.symbol_ids() {
            let Some(proof) = self.qualifying.get(&pair(scoping.symbol_span(symbol))) else {
                continue;
            };
            if !scoping.symbol_redeclarations(symbol).is_empty() {
                continue;
            }
            if *proof == ArrayProof::Unwritten
                && scoping
                    .get_resolved_references(symbol)
                    .any(|reference| reference.is_write())
            {
                continue;
            }
            references.extend(scoping.get_resolved_reference_ids(symbol).iter().copied());
        }
        references
    }
}

fn is_array_type(annotation: Option<&TSTypeAnnotation<'_>>) -> bool {
    let Some(annotation) = annotation else {
        return false;
    };
    match &annotation.type_annotation {
        TSType::TSArrayType(_) | TSType::TSTupleType(_) => true,
        TSType::TSTypeOperatorType(operator) => {
            operator.operator == TSTypeOperatorOperator::Readonly
                && matches!(
                    operator.type_annotation,
                    TSType::TSArrayType(_) | TSType::TSTupleType(_)
                )
        }
        TSType::TSTypeReference(reference) => {
            reference.type_arguments.is_some()
                && matches!(&reference.type_name, TSTypeName::IdentifierReference(name) if ARRAY_GLOBALS.contains(&name.name.as_str()))
        }
        _ => false,
    }
}

/// True for an array literal, `Array.from(...)` or `Array.of(...)`.
fn is_array_value(init: &Expression<'_>) -> bool {
    match init {
        Expression::ArrayExpression(_) => true,
        Expression::CallExpression(call) => matches!(
            &call.callee,
            Expression::StaticMemberExpression(member)
                if member.object.is_specific_id("Array")
                    && matches!(member.property.name.as_str(), "from" | "of")
        ),
        _ => false,
    }
}

impl<'a> Visit<'a> for ArrayBindings {
    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        for declarator in &it.declarations {
            let BindingPattern::BindingIdentifier(id) = &declarator.id else {
                continue;
            };
            let constant = it.kind == VariableDeclarationKind::Const
                && declarator.init.as_ref().is_some_and(is_array_value);
            if constant || is_array_type(declarator.type_annotation.as_deref()) {
                self.qualifying.insert(pair(id.span), ArrayProof::Fixed);
            }
        }
        walk::walk_variable_declaration(self, it);
    }

    fn visit_formal_parameter(&mut self, it: &FormalParameter<'a>) {
        if let BindingPattern::BindingIdentifier(id) = &it.pattern
            && is_array_type(it.type_annotation.as_deref())
        {
            self.qualifying.insert(pair(id.span), ArrayProof::Fixed);
        }
        walk::walk_formal_parameter(self, it);
    }

    fn visit_formal_parameter_rest(&mut self, it: &FormalParameterRest<'a>) {
        if let BindingPattern::BindingIdentifier(id) = &it.rest.argument {
            let proof = if is_array_type(it.type_annotation.as_deref()) {
                ArrayProof::Fixed
            } else {
                ArrayProof::Unwritten
            };
            self.qualifying.insert(pair(id.span), proof);
        }
        walk::walk_formal_parameter_rest(self, it);
    }

    fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
        self.array_globals_bound |= ARRAY_GLOBALS.contains(&it.name.as_str());
    }

    fn visit_with_statement(&mut self, it: &WithStatement<'a>) {
        self.dynamic_scope = true;
        walk::walk_with_statement(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        self.dynamic_scope |= callee_without_wrappers(&it.callee).is_specific_id("eval");
        walk::walk_call_expression(self, it);
    }
}

fn is_zero(expression: &Expression<'_>) -> bool {
    matches!(
        callee_without_wrappers(expression),
        Expression::NumericLiteral(literal) if literal.value == 0.0
    )
}

fn key_name(key: &PropertyKey<'_>) -> Option<String> {
    key.static_name()
        .and_then(|name| name.as_js_str().as_str().map(str::to_owned))
}

/// `console.*` and `debug(...)` calls. The collector skips the full call:
/// it gives no mutant for any expression in the arguments, not only for the
/// strings. Logic in a logging argument is therefore not tested.
///
/// The check reads the callee through parentheses and TypeScript wrappers,
/// so `(console.log as any)(x)` is a logging call too.
fn is_logging_callee(callee: &Expression<'_>) -> bool {
    let callee = callee_without_wrappers(callee);
    if callee.is_specific_id("debug") {
        return true;
    }
    callee
        .as_member_expression()
        .is_some_and(|member| callee_without_wrappers(member.object()).is_specific_id("console"))
}

/// A `require(...)` call, also behind parentheses and TypeScript wrappers.
fn is_require_callee(callee: &Expression<'_>) -> bool {
    callee_without_wrappers(callee).is_specific_id("require")
}

/// True when `expression` is part of an optional chain that has an optional
/// link at this level or below. A wrapper around such a receiver would end
/// the short circuit: `a?.b().c()` and `(a?.b()).c()` differ when `a` is
/// nullish.
fn has_optional_link(expression: &Expression<'_>) -> bool {
    match expression {
        Expression::CallExpression(call) => call.optional || has_optional_link(&call.callee),
        Expression::TSNonNullExpression(inner) => has_optional_link(&inner.expression),
        _ => expression
            .as_member_expression()
            .is_some_and(|member| member.optional() || has_optional_link(member.object())),
    }
}

/// The member expression behind a callee, unwrapping parentheses, TypeScript
/// wrappers and optional chains.
fn member_of_callee<'e, 'a>(callee: &'e Expression<'a>) -> Option<&'e MemberExpression<'a>> {
    match callee_without_wrappers(callee) {
        Expression::ChainExpression(chain) => chain.expression.as_member_expression(),
        other => other.as_member_expression(),
    }
}

/// True when `object` names a structured logger receiver (`logger`, `log`,
/// `*.logger`, `*.log`, `*.#logger`, `*.#log`).
fn is_logger_receiver(object: &Expression<'_>) -> bool {
    let object = callee_without_wrappers(object);
    if object.is_specific_id("logger") || object.is_specific_id("log") {
        return true;
    }
    member_of_callee(object).is_some_and(|member| match member {
        MemberExpression::PrivateFieldExpression(private) => {
            matches!(private.field.name.as_str(), "logger" | "log")
        }
        _ => member
            .static_property_name()
            .and_then(|name| name.as_str())
            .is_some_and(|name| matches!(name, "logger" | "log")),
    })
}

/// True for a structured logger call (`*.debug`, `*.trace`, `logger.*`,
/// `log.*`, including receiver properties such as `this.logger.info` and
/// `req.log.warn`). The collector keeps mutants in these calls and marks
/// message-only mutants as lower priority instead of skipping them.
fn is_structured_logger_callee(callee: &Expression<'_>) -> bool {
    let Some(member) = member_of_callee(callee) else {
        return false;
    };
    let debug_or_trace = member
        .static_property_name()
        .and_then(|name| name.as_str())
        .is_some_and(|name| matches!(name, "debug" | "trace"));
    debug_or_trace || is_logger_receiver(member.object())
}

fn is_skipped_call(call: &CallExpression<'_>) -> bool {
    matches!(call.callee, Expression::Super(_))
        || is_logging_callee(&call.callee)
        || is_require_callee(&call.callee)
}

/// The byte length of the `//` comment at the start of `rest`. The comment
/// ends before the first line terminator: `\n`, `\r`, U+2028 or U+2029.
fn line_comment_len(rest: &[u8]) -> usize {
    const LINE_SEPARATOR: &[u8] = "\u{2028}".as_bytes();
    const PARAGRAPH_SEPARATOR: &[u8] = "\u{2029}".as_bytes();
    (0..rest.len())
        .find(|&index| {
            let tail = &rest[index..];
            matches!(tail, [b'\n' | b'\r', ..])
                || tail.starts_with(LINE_SEPARATOR)
                || tail.starts_with(PARAGRAPH_SEPARATOR)
        })
        .unwrap_or(rest.len())
}

impl Collector<'_> {
    fn text(&self, start: u32, end: u32) -> &str {
        self.source
            .get(start as usize..end as usize)
            .unwrap_or_default()
    }

    fn byte(&self, offset: u32) -> Option<u8> {
        self.source.as_bytes().get(offset as usize).copied()
    }

    /// Finds `token` in `from..to`, after whitespace and comments only.
    ///
    /// The comment check comes first: a comment starts with `/`, the same
    /// byte as the division token.
    fn find_token(&self, from: u32, to: u32, token: &str) -> Option<u32> {
        let bytes = self.source.as_bytes();
        let end = (to as usize).min(bytes.len());
        let mut index = from as usize;
        while index < end {
            let rest = bytes.get(index..end)?;
            let comment = matches!(rest, [b'/', b'/' | b'*', ..]);
            if !comment && rest.starts_with(token.as_bytes()) {
                return u32::try_from(index).ok();
            }
            match rest {
                [b'/', b'/', ..] => {
                    index += line_comment_len(rest);
                }
                [b'/', b'*', ..] => {
                    let close = rest.windows(2).position(|w| w == b"*/")?;
                    index += close + 2;
                }
                [byte, ..] if byte.is_ascii_whitespace() => index += 1,
                [first, ..] if *first >= 0x80 => {
                    // Unicode whitespace such as NBSP or line separators.
                    let ch = self.source.get(index..)?.chars().next()?;
                    if !ch.is_whitespace() {
                        return None;
                    }
                    index += ch.len_utf8();
                }
                _ => return None,
            }
        }
        None
    }

    /// Adds spaces where the replacement would join an identifier next to
    /// the region, for example `void 0` after the `do` keyword in `do(f)()`.
    fn separate(&self, region: (u32, u32), replacement: String) -> String {
        let bytes = replacement.as_bytes();
        let before = region.0.checked_sub(1).and_then(|offset| self.byte(offset));
        let joins_before = bytes.first().copied().is_some_and(is_identifier_byte)
            && before.is_some_and(is_identifier_byte);
        let joins_after = bytes.last().copied().is_some_and(is_identifier_byte)
            && self.byte(region.1).is_some_and(is_identifier_byte);
        match (joins_before, joins_after) {
            (false, false) => replacement,
            (true, false) => format!(" {replacement}"),
            (false, true) => format!("{replacement} "),
            (true, true) => format!(" {replacement} "),
        }
    }

    fn add(
        &mut self,
        site: Span,
        operator: Operator,
        region: (u32, u32),
        edit: impl Into<Edit>,
        change: MutantChange,
    ) {
        let candidate = Candidate::new(self.source, operator, region, edit, change);
        self.add_site(site, false, candidate);
    }

    fn add_site(&mut self, site: Span, statement: bool, mut candidate: Candidate) {
        candidate.replacement = self.separate(candidate.region, candidate.replacement);
        let owner = self.owners.current();
        let anchor = match (self.frames.last(), self.member) {
            (Some(frame), Some(member))
                if frame.owner != owner && member.0 > frame.reference.span.0 =>
            {
                member
            }
            (Some(frame), _) => frame.reference.span,
            (None, member) => member.unwrap_or(self.top_statement),
        };
        let function = self.frames.last().map(|frame| frame.reference.clone());
        self.sites
            .entry((pair(site), statement))
            .or_insert_with(|| Site {
                span: pair(site),
                statement,
                candidates: Vec::new(),
                anchor,
                owner,
                function,
            })
            .candidates
            .push(candidate);
    }

    /// Adds the `true` and `false` mutants of a branch or loop test.
    ///
    /// A comparison or logical test uses the span without parentheses, so
    /// that a constant that the relational operator already gives at that
    /// span is one mutant. In a loop test, such a test gets `false` only:
    /// `true` gives an endless loop, and only the Vitest adapter stops one
    /// before the watchdog. A plain loop test keeps both mutants.
    fn negate(&mut self, test: &Expression<'_>, loop_test: bool) {
        let inner = test.without_parentheses();
        let compound = match inner {
            Expression::BinaryExpression(binary) => is_relational(binary.operator),
            Expression::LogicalExpression(_) => true,
            Expression::ImportMeta(_) | Expression::NewTarget(_) => return,
            _ => false,
        };
        let span = if compound { inner.span() } else { test.span() };
        let region = pair(span);
        let skip_true = self.filtered_lookups.contains(&region) || (compound && loop_test);
        let equivalent = self.equivalent_constant(inner);
        for value in ["true", "false"] {
            if (skip_true && value == "true") || equivalent == Some(value) {
                continue;
            }
            self.add(
                span,
                Operator::NegateCondition,
                region,
                value,
                MutantChange::new(MutantChange::CONDITION, value),
            );
        }
    }

    /// Adds the constant mutant of each boolean operand of `&&` or `||`:
    /// `true` for an operand of `&&`, `false` for an operand of `||`. The
    /// other constant gives the same result as a constant for the whole
    /// expression.
    fn negate_operands(&mut self, it: &LogicalExpression<'_>) {
        let value = match it.operator {
            LogicalOperator::And => "true",
            LogicalOperator::Or => "false",
            LogicalOperator::Coalesce => return,
        };
        for operand in [&it.left, &it.right] {
            let inner = operand.without_parentheses();
            if is_boolean_valued(inner) && self.equivalent_constant(inner) != Some(value) {
                self.add(
                    inner.span(),
                    Operator::NegateCondition,
                    pair(inner.span()),
                    value,
                    MutantChange::new(MutantChange::CONDITION, value),
                );
            }
        }
    }

    /// The constant that gives the same result as `expression`, when
    /// `expression` is a comparison with a provable result. See
    /// `equivalent_replacement`.
    fn equivalent_constant(&self, expression: &Expression<'_>) -> Option<&'static str> {
        match expression {
            Expression::BinaryExpression(binary) => self
                .equivalent_replacement(binary)
                .filter(|replacement| matches!(*replacement, "true" | "false")),
            Expression::UnaryExpression(unary) if unary.operator == UnaryOperator::LogicalNot => {
                match self.equivalent_constant(unary.argument.without_parentheses())? {
                    "true" => Some("false"),
                    _ => Some("true"),
                }
            }
            _ => None,
        }
    }

    /// Records the call of a call statement or a returned value. See
    /// `covered_calls`.
    fn cover_call(&mut self, expression: &Expression<'_>) {
        let inner = match expression.without_parentheses() {
            Expression::AwaitExpression(await_expression) => {
                await_expression.argument.without_parentheses()
            }
            other => other,
        };
        if matches!(inner, Expression::CallExpression(_)) {
            self.covered_calls.insert(pair(inner.span()));
        }
    }

    fn mark_loop_test(&mut self, test: &Expression<'_>) {
        self.loop_tests
            .insert(pair(test.without_parentheses().span()));
    }

    /// Adds the `false` mutant of the missing test of `for (init;; update)`.
    /// The mutant is an insertion at the test position, so its original
    /// text is empty. The emitter gives the empty site the value `true`.
    fn negate_missing_test(&mut self, it: &ForStatement<'_>) {
        let test_start = match &it.init {
            Some(init) => self.find_token(init.span().end, it.body.span().start, ";"),
            None => self
                .find_token(it.span.start + 3, it.body.span().start, "(")
                .and_then(|open| self.find_token(open + 1, it.body.span().start, ";")),
        };
        let Some(semicolon) = test_start else {
            return;
        };
        let offset = semicolon + 1;
        self.add(
            Span::new(offset, offset),
            Operator::NegateCondition,
            (offset, offset),
            "false",
            MutantChange::new(MutantChange::CONDITION, "false"),
        );
    }

    fn call_of_statement<'e, 'a>(expression: &'e Expression<'a>) -> Option<&'e CallExpression<'a>> {
        match expression.without_parentheses() {
            Expression::CallExpression(call) => Some(call),
            Expression::AwaitExpression(await_expression) => {
                Self::call_of_statement(&await_expression.argument)
            }
            Expression::ChainExpression(chain) => match &chain.expression {
                ChainElement::CallExpression(call) => Some(call),
                _ => None,
            },
            _ => None,
        }
    }

    fn removable_call(expression: &Expression<'_>) -> bool {
        Self::call_of_statement(expression).is_some_and(|call| !is_skipped_call(call))
    }

    /// True when `expression` is a non-awaited statement call to a structured
    /// logger whose callee expression and arguments are pure. Removing such a
    /// call drops no receiver call, computed-key call, or `await`
    /// synchronization.
    fn is_pure_structured_logger_statement(expression: &Expression<'_>) -> bool {
        let call = match expression.without_parentheses() {
            Expression::CallExpression(call) => call,
            Expression::ChainExpression(chain) => match &chain.expression {
                ChainElement::CallExpression(call) => call,
                _ => return false,
            },
            _ => return false,
        };
        is_structured_logger_callee(&call.callee)
            && crate::logging_only::is_pure(&call.callee)
            && call
                .arguments
                .iter()
                .all(crate::logging_only::is_pure_argument)
    }

    fn returns_value(&self, argument: &Expression<'_>) -> bool {
        if self
            .frames
            .last()
            .is_some_and(|frame| frame.constructor || frame.generator)
        {
            return false;
        }
        match argument.without_parentheses() {
            Expression::Identifier(identifier) => identifier.name != "undefined",
            Expression::UnaryExpression(unary) => unary.operator != UnaryOperator::Void,
            Expression::BooleanLiteral(_)
            | Expression::ImportMeta(_)
            | Expression::NewTarget(_) => false,
            _ => true,
        }
    }

    fn push_frame(&mut self, span: Span, name: Option<String>, generator: bool, arrow: bool) {
        let pending = self.pending.take();
        let constructor = pending.as_ref().is_some_and(|pending| pending.constructor);
        let name = name.or_else(|| pending.and_then(|pending| pending.name));
        let owner = self.owners.current();
        self.frames.push(Frame {
            owner,
            reference: FunctionRef {
                name,
                span: pair(span),
            },
            constructor,
            generator,
            arrow,
        });
    }

    fn member_value(
        &mut self,
        span: Span,
        key: &PropertyKey<'_>,
        segment: Option<OwnerSegment>,
        value: &Expression<'_>,
    ) {
        let outer = self.member;
        if segment.is_some() {
            self.member = Some(pair(span));
        }
        self.owners.push(segment);
        self.set_pending(value, key_name(key), false);
        self.visit_expression(value);
        self.owners.pop();
        self.member = outer;
    }

    fn set_pending(&mut self, value: &Expression<'_>, name: Option<String>, constructor: bool) {
        self.pending = is_function_like(value).then_some(PendingFunction { name, constructor });
    }

    fn chain_links(&self, element: &ChainElement<'_>, links: &mut Vec<(u32, &'static str)>) {
        match element {
            ChainElement::CallExpression(call) => {
                self.call_link(call.optional, &call.callee, links);
            }
            ChainElement::TSNonNullExpression(non_null) => {
                self.expression_links(&non_null.expression, links);
            }
            _ => {
                if let Some(member) = element.as_member_expression() {
                    self.member_link(member, links);
                }
            }
        }
    }

    fn expression_links(&self, expression: &Expression<'_>, links: &mut Vec<(u32, &'static str)>) {
        match expression {
            Expression::CallExpression(call) => self.call_link(call.optional, &call.callee, links),
            Expression::TSNonNullExpression(non_null) => {
                self.expression_links(&non_null.expression, links);
            }
            _ => {
                if let Some(member) = expression.as_member_expression() {
                    self.member_link(member, links);
                }
            }
        }
    }

    fn call_link(
        &self,
        optional: bool,
        callee: &Expression<'_>,
        links: &mut Vec<(u32, &'static str)>,
    ) {
        if optional && let Some(offset) = self.find_token(callee.span().end, u32::MAX, "?.") {
            links.push((offset, ""));
        }
        self.expression_links(callee, links);
    }

    fn member_link(&self, member: &MemberExpression<'_>, links: &mut Vec<(u32, &'static str)>) {
        let object = member.object();
        if member.optional()
            && let Some(offset) = self.find_token(object.span().end, u32::MAX, "?.")
        {
            // `1?.x` to `1.x` would lex the dot as a decimal point.
            let number_before =
                matches!(object, Expression::NumericLiteral(_)) && offset == object.span().end;
            let replacement = match member {
                MemberExpression::ComputedMemberExpression(_) => "",
                _ if number_before => " .",
                _ => ".",
            };
            links.push((offset, replacement));
        }
        self.expression_links(object, links);
    }

    /// True when `expression` is always a non-negative integer. Only the
    /// `length` of an array literal or of a known array qualifies, never an
    /// arbitrary object with a `length` property, which can be negative.
    fn is_non_negative_integer(&self, expression: &Expression<'_>) -> bool {
        let Expression::StaticMemberExpression(member) = callee_without_wrappers(expression) else {
            return false;
        };
        if member.optional || member.property.name != "length" {
            return false;
        }
        match callee_without_wrappers(&member.object) {
            Expression::ArrayExpression(_) => true,
            Expression::Identifier(id) => id
                .reference_id
                .get()
                .is_some_and(|reference| self.known_arrays.contains(&reference)),
            _ => false,
        }
    }

    /// The relational replacement that gives the same result as `it`, if
    /// one is provable. The collector does not emit it.
    fn equivalent_replacement(&self, it: &BinaryExpression<'_>) -> Option<&'static str> {
        if self.counted_loop_tests.contains(&pair(it.span)) {
            return Some("!=");
        }
        if is_zero(&it.right) && self.is_non_negative_integer(&it.left) {
            return equivalent_zero_replacement(it.operator);
        }
        if is_zero(&it.left) && self.is_non_negative_integer(&it.right) {
            return equivalent_zero_replacement(mirrored(it.operator));
        }
        None
    }

    /// Adds a `removed-chain-link` candidate when `call` is a link of a
    /// fluent chain: `r.m(args)` with a static member `.m` and a receiver `r`
    /// that is a call. The mutant removes `.m(args)`, so `z.number().int()`
    /// becomes `z.number()`. The root call of a chain is not a link.
    ///
    /// The callee must be the member itself, without parentheses or a type
    /// wrapper: the removed region ends at the end of the call, and a wrapper
    /// around the member would lose its closing parenthesis.
    fn chain_link(&mut self, call: &CallExpression<'_>) {
        if call.optional {
            return;
        }
        let Expression::StaticMemberExpression(member) = &call.callee else {
            return;
        };
        if member.optional || has_optional_link(&member.object) {
            return;
        }
        let Expression::CallExpression(receiver) = callee_without_wrappers(&member.object) else {
            return;
        };
        if is_skipped_call(receiver) {
            return;
        }
        // The region starts at the dot, so whitespace and comments before
        // the link stay and the mutant line is the line of the link.
        let receiver_end = member.object.span().end;
        let start = self
            .find_token(receiver_end, member.property.span.start, ".")
            .unwrap_or(receiver_end);
        self.add(
            call.span,
            Operator::RemovedChainLink,
            (start, call.span.end),
            Edit::keep((call.span.start, start)),
            MutantChange::new(MutantChange::CALL, ""),
        );
    }

    /// Adds the mutant that swaps the sign operator of `it` for `swap`. A
    /// space keeps the swap from joining a neighbor sign into `++` or `--`:
    /// `a+-b` becomes `a+ +b`.
    fn swap_sign(&mut self, it: &UnaryExpression<'_>, swap: &'static str) {
        let region = (it.span.start, it.span.start + 1);
        let mut candidate = Candidate::new(
            self.source,
            Operator::UnaryOperator,
            region,
            swap,
            MutantChange::new(it.operator.as_str(), swap),
        );
        let sign = swap.as_bytes()[0];
        let before = region.0.checked_sub(1).and_then(|offset| self.byte(offset));
        if before == Some(sign) {
            candidate.replacement.insert(0, ' ');
        }
        if self.byte(region.1) == Some(sign) {
            candidate.replacement.push(' ');
        }
        self.add_site(it.span, false, candidate);
    }
}

impl<'a> Visit<'a> for Collector<'_> {
    fn visit_program(&mut self, it: &Program<'a>) {
        for statement in &it.body {
            self.top_statement = pair(statement.span());
            self.visit_statement(statement);
        }
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        if it.declare || it.body.is_none() {
            self.pending = None;
            return;
        }
        let saved_logger_depth = std::mem::replace(&mut self.logger_call_depth, 0);
        let name = it.id.as_ref().map(|id| id.name.as_str().to_owned());
        self.owners.push(
            name.as_deref()
                .map(|name| OwnerSegment::Binding(name.into())),
        );
        self.push_frame(it.span, name, it.generator, false);
        if let Some(body) = &it.body {
            self.empty_function_body(body);
        }
        walk::walk_function(self, it, flags);
        self.frames.pop();
        self.owners.pop();
        self.logger_call_depth = saved_logger_depth;
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        let saved_logger_depth = std::mem::replace(&mut self.logger_call_depth, 0);
        let body = it.get_expression();
        if let Some(body) = body {
            self.expression_starts.insert(body.span().start);
        }
        self.push_frame(it.span, None, false, true);
        if let ArrowFunctionBody::FunctionBody(body) = &it.body {
            self.empty_function_body(body);
        }
        // A concise body is an expression, not a statement, so a call body
        // gets no `removed-call` mutant. This mutant covers it.
        if let Some(body) = body
            && self.returns_value(body)
        {
            self.cover_call(body);
            let span = body.span();
            self.add(
                span,
                Operator::ReturnValue,
                pair(span),
                "undefined",
                MutantChange::new(MutantChange::EXPRESSION, "undefined"),
            );
        }
        walk::walk_arrow_function_expression(self, it);
        self.frames.pop();
        self.logger_call_depth = saved_logger_depth;
    }

    fn visit_method_definition(&mut self, it: &MethodDefinition<'a>) {
        if it.value.body.is_none() {
            return;
        }
        let constructor = it.kind == MethodDefinitionKind::Constructor;
        self.pending = Some(PendingFunction {
            name: key_name(&it.key),
            constructor,
        });
        self.owners.push(OwnerSegment::member(
            &it.key,
            it.key.is_computed(),
            it.kind.into(),
            it.r#static,
        ));
        self.visit_function(&it.value, ScopeFlags::Function);
        self.owners.pop();
    }

    fn visit_property_definition(&mut self, it: &PropertyDefinition<'a>) {
        if it.declare {
            return;
        }
        if let Some(value) = &it.value {
            self.member_value(
                it.span,
                &it.key,
                OwnerSegment::member(
                    &it.key,
                    it.key.is_computed(),
                    MemberKind::Field,
                    it.r#static,
                ),
                value,
            );
        }
    }

    fn visit_accessor_property(&mut self, it: &AccessorProperty<'a>) {
        if let Some(value) = &it.value {
            self.member_value(
                it.span,
                &it.key,
                OwnerSegment::member(
                    &it.key,
                    it.key.is_computed(),
                    MemberKind::Field,
                    it.r#static,
                ),
                value,
            );
        }
    }

    fn visit_object_property(&mut self, it: &ObjectProperty<'a>) {
        self.member_value(
            it.span,
            &it.key,
            OwnerSegment::member(&it.key, it.key.is_computed(), MemberKind::Field, false),
            &it.value,
        );
    }

    fn visit_object_method_property(&mut self, it: &oxc_ast::ast::ObjectMethodProperty<'a>) {
        let segment = OwnerSegment::member(&it.key, it.key.is_computed(), it.kind.into(), false);
        let outer = self.member;
        if segment.is_some() {
            self.member = Some(pair(it.span));
        }
        self.owners.push(segment);
        self.pending = Some(PendingFunction {
            name: key_name(&it.key),
            constructor: false,
        });
        self.visit_function(&it.value, ScopeFlags::Function);
        self.owners.pop();
        self.member = outer;
    }

    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        if !it.declare {
            let outer = self.const_declaration;
            self.const_declaration = it.kind == VariableDeclarationKind::Const;
            walk::walk_variable_declaration(self, it);
            self.const_declaration = outer;
        }
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        self.visit_binding_pattern(&it.id);
        if let Some(init) = &it.init {
            let name = it
                .id
                .get_binding_identifier()
                .map(|id| id.name.as_str().to_owned());
            self.owners
                .push(OwnerSegment::binding(name.as_deref(), init));
            self.set_pending(init, name, false);
            let outer = self.const_initializer;
            self.const_initializer = self.const_declaration;
            self.visit_expression(init);
            self.const_initializer = outer;
            self.owners.pop();
        }
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        if !it.declare {
            self.owners.push(
                it.id
                    .as_ref()
                    .map(|id| OwnerSegment::Binding(id.name.as_str().into())),
            );
            walk::walk_class(self, it);
            self.owners.pop();
        }
    }

    fn visit_expression_statement(&mut self, it: &ExpressionStatement<'a>) {
        let expression = &it.expression;
        self.statement_starts.insert(expression.span().start);
        self.cover_call(expression);
        if Self::removable_call(expression) {
            let span = expression.span();
            let mut candidate = Candidate::new(
                self.source,
                Operator::RemovedCall,
                pair(span),
                "void 0",
                MutantChange::new(MutantChange::CALL, "void 0"),
            );
            candidate.in_logger_call = Self::is_pure_structured_logger_statement(expression);
            self.add_site(span, false, candidate);
        }
        self.visit_expression(expression);
    }

    fn visit_export_default_declaration(&mut self, it: &ExportDefaultDeclaration<'a>) {
        if let Some(expression) = it.declaration.as_expression() {
            self.expression_starts.insert(expression.span().start);
        }
        self.owners
            .push(OwnerSegment::default_export(&it.declaration));
        walk::walk_export_default_declaration(self, it);
        self.owners.pop();
    }

    fn visit_return_statement(&mut self, it: &ReturnStatement<'a>) {
        if let Some(argument) = &it.argument {
            self.cover_call(argument);
            if self.returns_value(argument) {
                let span = argument.span();
                self.add(
                    span,
                    Operator::ReturnValue,
                    pair(span),
                    "undefined",
                    MutantChange::new(MutantChange::EXPRESSION, "undefined"),
                );
            }
            self.visit_expression(argument);
        }
    }

    fn visit_if_statement(&mut self, it: &IfStatement<'a>) {
        if crate::logging_only::is_logging_only_if(it, self.logging_globals) {
            return;
        }
        walk::walk_if_statement(self, it);
        self.negate(&it.test, false);
    }

    fn visit_while_statement(&mut self, it: &WhileStatement<'a>) {
        self.mark_loop_test(&it.test);
        walk::walk_while_statement(self, it);
        self.negate(&it.test, true);
    }

    fn visit_do_while_statement(&mut self, it: &DoWhileStatement<'a>) {
        self.mark_loop_test(&it.test);
        walk::walk_do_while_statement(self, it);
        self.negate(&it.test, true);
    }

    fn visit_for_statement(&mut self, it: &ForStatement<'a>) {
        if let Some(test) = counted_loop_test(it) {
            self.counted_loop_tests.insert(test);
        }
        if let Some(test) = &it.test {
            self.mark_loop_test(test);
        }
        walk::walk_for_statement(self, it);
        match &it.test {
            Some(test) => self.negate(test, true),
            None => self.negate_missing_test(it),
        }
    }

    fn visit_conditional_expression(&mut self, it: &ConditionalExpression<'a>) {
        walk::walk_conditional_expression(self, it);
        self.negate(&it.test, false);
    }

    fn visit_binary_expression(&mut self, it: &BinaryExpression<'a>) {
        let operator = it.operator;
        let found = self.find_token(it.left.span().end, it.right.span().start, operator.as_str());
        if let Some(start) = found {
            let end = start + operator.as_str().len() as u32;
            if let Some(replacement) = arithmetic_replacement(operator)
                && !is_text_operand(&it.left)
                && !is_text_operand(&it.right)
            {
                let mut candidate = Candidate::new(
                    self.source,
                    Operator::ArithmeticOperator,
                    (start, end),
                    replacement,
                    MutantChange::new(operator.as_str(), replacement),
                );
                // A space keeps the next token separate in `a+-b` to `a- -b`.
                if matches!(self.byte(end), Some(b'+' | b'-' | b'/' | b'*')) {
                    candidate.replacement.push(' ');
                }
                self.add_site(it.span, false, candidate);
            }
            if let Some((operators, constants)) = relational_replacements(operator) {
                let equivalent = self.equivalent_replacement(it);
                let equality_loop_test = matches!(
                    operator,
                    BinaryOperator::Equality | BinaryOperator::StrictEquality
                ) && self.loop_tests.contains(&pair(it.span));
                for constant in constants {
                    if equivalent == Some(*constant) || (equality_loop_test && *constant == "true")
                    {
                        continue;
                    }
                    self.add(
                        it.span,
                        Operator::RelationalOperator,
                        pair(it.span),
                        *constant,
                        MutantChange::new(MutantChange::EXPRESSION, constant),
                    );
                }
                let operand = self.relational_operands.contains(&pair(it.span));
                for replacement in operators {
                    if equivalent == Some(*replacement) {
                        continue;
                    }
                    let change = MutantChange::new(operator.as_str(), replacement);
                    if operand && lowers_precedence(operator, replacement) {
                        let edit = Edit(vec![
                            EditPart::Text("(".into()),
                            EditPart::Source((it.span.start, start)),
                            EditPart::Text((*replacement).into()),
                            EditPart::Source((end, it.span.end)),
                            EditPart::Text(")".into()),
                        ]);
                        self.add(
                            it.span,
                            Operator::RelationalOperator,
                            pair(it.span),
                            edit,
                            change,
                        );
                    } else {
                        self.add(
                            it.span,
                            Operator::RelationalOperator,
                            (start, end),
                            *replacement,
                            change,
                        );
                    }
                }
            }
        }
        if is_comparison_level(operator) {
            for operand in [&it.left, &it.right] {
                if matches!(operand, Expression::BinaryExpression(_)) {
                    self.relational_operands.insert(pair(operand.span()));
                }
            }
        }
        walk::walk_binary_expression(self, it);
    }

    fn visit_logical_expression(&mut self, it: &LogicalExpression<'a>) {
        let operator = it.operator;
        let found = self.find_token(it.left.span().end, it.right.span().start, operator.as_str());
        if let Some(start) = found {
            let end = start + operator.as_str().len() as u32;
            let replacement = match operator {
                LogicalOperator::And => "||",
                LogicalOperator::Or | LogicalOperator::Coalesce => "&&",
            };
            let change = MutantChange::new(operator.as_str(), replacement);
            let left_nested = matches!(it.left, Expression::LogicalExpression(_));
            let right_nested = matches!(it.right, Expression::LogicalExpression(_));
            if left_nested {
                self.logical_operands.insert(pair(it.left.span()));
            }
            if right_nested {
                self.logical_operands.insert(pair(it.right.span()));
            }
            let operand = self.logical_operands.contains(&pair(it.span));
            if left_nested || right_nested || operand {
                let edit = Edit::logical(it, (start, end), replacement, operand);
                self.add(
                    it.span,
                    Operator::LogicalOperator,
                    pair(it.span),
                    edit,
                    change,
                );
            } else {
                self.add(
                    it.span,
                    Operator::LogicalOperator,
                    (start, end),
                    replacement,
                    change,
                );
            }
            if operator == LogicalOperator::Coalesce {
                self.nullish_fallback(it, start);
            }
        }
        walk::walk_logical_expression(self, it);
        self.negate_operands(it);
    }

    fn visit_unary_expression(&mut self, it: &UnaryExpression<'a>) {
        let numeric = matches!(
            it.argument.without_parentheses(),
            Expression::NumericLiteral(_) | Expression::BigIntLiteral(_)
        );
        let (mutable, swap) = match it.operator {
            UnaryOperator::Delete => return,
            UnaryOperator::LogicalNot => (
                !matches!(
                    it.argument.without_parentheses(),
                    Expression::UnaryExpression(inner) if inner.operator == UnaryOperator::LogicalNot
                ),
                None,
            ),
            // `+1` is `1`, the value of the removal mutant.
            UnaryOperator::UnaryNegation => (true, (!numeric).then_some("+")),
            UnaryOperator::UnaryPlus => (false, Some("-")),
            UnaryOperator::BitwiseNot => (true, None),
            _ => (false, None),
        };
        if let Some(swap) = swap
            && self.text(it.span.start, it.span.start + 1) == it.operator.as_str()
        {
            self.swap_sign(it, swap);
        }
        if mutable && self.text(it.span.start, it.span.start + 1) == it.operator.as_str() {
            let change = MutantChange::new(it.operator.as_str(), "");
            if self.statement_starts.contains(&it.span.start)
                || self.expression_starts.contains(&it.span.start)
            {
                // Without the operator, `!function () {}()` would start with
                // `function` and parse as a declaration.
                let edit = Edit(vec![
                    EditPart::Text("(".into()),
                    EditPart::Source(pair(it.argument.span())),
                    EditPart::Text(")".into()),
                ]);
                self.add(
                    it.span,
                    Operator::UnaryOperator,
                    pair(it.span),
                    edit,
                    change,
                );
            } else {
                let region = (it.span.start, it.span.start + 1);
                let mut candidate = Candidate::new(
                    self.source,
                    Operator::UnaryOperator,
                    region,
                    Edit::keep((region.1, it.span.end)),
                    change,
                );
                // Keep the keyword separate from the operand in `return!a`.
                let before = region.0.checked_sub(1).and_then(|offset| self.byte(offset));
                if before.is_some_and(is_identifier_byte)
                    && self.byte(region.1).is_some_and(is_identifier_byte)
                {
                    candidate.replacement.push(' ');
                }
                self.add_site(it.span, false, candidate);
            }
        }
        walk::walk_unary_expression(self, it);
    }

    fn visit_update_expression(&mut self, it: &UpdateExpression<'a>) {
        let (text, replacement) = match it.operator {
            UpdateOperator::Increment => ("++", "--"),
            UpdateOperator::Decrement => ("--", "++"),
        };
        let region = if it.prefix {
            (it.span.start, it.span.start + 2)
        } else {
            (it.span.end.saturating_sub(2), it.span.end)
        };
        if self.text(region.0, region.1) != text {
            return;
        }
        let before = region.0.checked_sub(1).and_then(|offset| self.byte(offset));
        let change = MutantChange::new(text, replacement);
        let mut candidate = Candidate::new(
            self.source,
            Operator::UpdateOperator,
            region,
            replacement,
            change,
        );
        if it.prefix && matches!(before, Some(b'+' | b'-')) {
            candidate.replacement.insert(0, ' ');
        }
        self.add_site(it.span, false, candidate);
    }

    fn visit_assignment_expression(&mut self, it: &AssignmentExpression<'a>) {
        let token = it.operator.as_str();
        let text_skip = !matches!(
            it.operator,
            AssignmentOperator::Addition
                | AssignmentOperator::Subtraction
                | AssignmentOperator::LogicalAnd
                | AssignmentOperator::LogicalOr
                | AssignmentOperator::LogicalNullish
        ) && is_text_operand(&it.right);
        if let Some((operator, replacement)) = assignment_replacement(it.operator)
            && !text_skip
            && let Some(start) = self.find_token(it.left.span().end, it.right.span().start, token)
        {
            let region = (start, start + token.len() as u32);
            self.add(
                it.span,
                operator,
                region,
                replacement,
                MutantChange::new(token, replacement),
            );
        }
        self.visit_expression(&it.right);
    }

    fn visit_chain_expression(&mut self, it: &ChainExpression<'a>) {
        if let ChainElement::CallExpression(call) = &it.expression
            && is_logging_callee(&call.callee)
        {
            return;
        }
        if !self.no_wrap.contains(&pair(it.span)) {
            let mut links = Vec::new();
            self.chain_links(&it.expression, &mut links);
            links.sort_unstable();
            for (offset, replacement) in links {
                let region = (offset, offset + 2);
                let token = replacement.trim_start();
                let mut candidate = Candidate::new(
                    self.source,
                    Operator::OptionalChaining,
                    region,
                    token,
                    MutantChange::new("?.", token),
                );
                if replacement.starts_with(' ') {
                    candidate.replacement.insert(0, ' ');
                }
                self.add_site(it.span, false, candidate);
            }
        }
        walk::walk_chain_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if is_logging_callee(&it.callee) || is_require_callee(&it.callee) {
            return;
        }
        if let Expression::ChainExpression(chain) = callee_without_wrappers(&it.callee) {
            self.no_wrap.insert(pair(chain.span));
        }
        if !self.server_fn_calls.contains(&pair(it.span)) {
            if self.const_initializer && self.frames.is_empty() {
                self.chain_link(it);
            }
            self.call_candidates(it);
        }
        if self.compile_time_calls.contains(it) {
            self.visit_expression(&it.callee);
            return;
        }
        self.regex_constructor(&it.callee, &it.arguments);
        let saved_logger_depth = std::mem::replace(&mut self.logger_call_depth, 0);
        if is_structured_logger_callee(&it.callee) {
            self.visit_expression(&it.callee);
            self.logger_call_depth = saved_logger_depth + 1;
            for argument in &it.arguments {
                self.visit_argument(argument);
            }
        } else {
            walk::walk_call_expression(self, it);
        }
        self.logger_call_depth = saved_logger_depth;
    }

    fn visit_new_expression(&mut self, it: &NewExpression<'a>) {
        self.regex_constructor(&it.callee, &it.arguments);
        let saved_logger_depth = std::mem::replace(&mut self.logger_call_depth, 0);
        walk::walk_new_expression(self, it);
        self.logger_call_depth = saved_logger_depth;
    }

    fn visit_array_expression(&mut self, it: &ArrayExpression<'a>) {
        self.array_literal(it);
        walk::walk_array_expression(self, it);
    }

    fn visit_object_expression(&mut self, it: &ObjectExpression<'a>) {
        self.object_literal(it);
        walk::walk_object_expression(self, it);
    }

    fn visit_block_statement(&mut self, it: &BlockStatement<'a>) {
        self.empty_block(it);
        walk::walk_block_statement(self, it);
    }

    fn visit_switch_case(&mut self, it: &SwitchCase<'a>) {
        self.empty_case(it);
        walk::walk_switch_case(self, it);
    }

    fn visit_throw_statement(&mut self, it: &ThrowStatement<'a>) {
        self.remove_throw(it);
        walk::walk_throw_statement(self, it);
    }

    fn visit_switch_statement(&mut self, it: &SwitchStatement<'a>) {
        let labels = equivalent_case_labels(self.source, it);
        self.equivalent_labels.extend(labels);
        walk::walk_switch_statement(self, it);
    }

    fn visit_boolean_literal(&mut self, it: &BooleanLiteral) {
        if self.equivalent_labels.contains(&pair(it.span)) {
            return;
        }
        let (original, replacement) = if it.value {
            ("true", "false")
        } else {
            ("false", "true")
        };
        self.add(
            it.span,
            Operator::BooleanLiteral,
            pair(it.span),
            replacement,
            MutantChange::new(original, replacement),
        );
    }

    fn visit_string_literal(&mut self, it: &StringLiteral<'a>) {
        if self.equivalent_labels.contains(&pair(it.span)) {
            return;
        }
        let (empty, filled) = match self.text(it.span.start, it.span.start + 1) {
            "\"" => ("\"\"", "\"fallow\""),
            "'" => ("''", "'fallow'"),
            _ => return,
        };
        let (replacement, change) = if it.value.is_empty() {
            (filled, MutantChange::new(empty, filled))
        } else {
            (empty, MutantChange::new(MutantChange::STRING, empty))
        };
        let mut candidate = Candidate::new(
            self.source,
            Operator::StringLiteral,
            pair(it.span),
            replacement,
            change,
        );
        candidate.in_logger_call = self.logger_call_depth > 0;
        self.add_site(it.span, false, candidate);
    }

    fn visit_reg_exp_literal(&mut self, it: &RegExpLiteral<'a>) {
        let raw = self.text(it.span.start, it.span.end).to_owned();
        for (replacement, change, kind) in crate::regex::mutations(&raw) {
            let operator = match kind {
                crate::regex::EditKind::Token => Operator::RegexLiteral,
                crate::regex::EditKind::Assertion => Operator::RegexAssertion,
            };
            self.add(it.span, operator, pair(it.span), replacement, change);
        }
    }

    fn visit_template_literal(&mut self, it: &TemplateLiteral<'a>) {
        let empty = it.expressions.is_empty() && it.quasis.iter().all(|q| q.value.raw.is_empty());
        let (replacement, change) = if empty {
            ("`fallow`", MutantChange::new("``", "`fallow`"))
        } else {
            ("``", MutantChange::new(MutantChange::TEMPLATE, "``"))
        };
        let mut candidate = Candidate::new(
            self.source,
            Operator::StringLiteral,
            pair(it.span),
            replacement,
            change,
        );
        candidate.in_logger_call = self.logger_call_depth > 0;
        self.add_site(it.span, false, candidate);
        walk::walk_template_literal(self, it);
    }

    /// The template of a tagged template gives no mutant: the tag reads the
    /// raw parts. Its expressions still give mutants.
    fn visit_tagged_template_expression(&mut self, it: &TaggedTemplateExpression<'a>) {
        for expression in &it.quasi.expressions {
            self.visit_expression(expression);
        }
    }

    fn visit_jsx_attribute_value(&mut self, it: &JSXAttributeValue<'a>) {
        if !matches!(it, JSXAttributeValue::StringLiteral(_)) {
            walk::walk_jsx_attribute_value(self, it);
        }
    }

    fn visit_ts_namespace_declaration(&mut self, it: &TSNamespaceDeclaration<'a>) {
        if !it.declare {
            walk::walk_ts_namespace_declaration(self, it);
        }
    }

    // Positions that never produce a mutant.
    fn visit_property_key(&mut self, _it: &PropertyKey<'a>) {}
    fn visit_directive(&mut self, _it: &Directive<'a>) {}
    fn visit_decorator(&mut self, _it: &Decorator<'a>) {}
    fn visit_assignment_target(&mut self, _it: &AssignmentTarget<'a>) {}
    fn visit_simple_assignment_target(&mut self, _it: &SimpleAssignmentTarget<'a>) {}
    fn visit_for_statement_left(&mut self, _it: &ForStatementLeft<'a>) {}
    fn visit_import_expression(&mut self, _it: &ImportExpression<'a>) {}
    fn visit_import_declaration(&mut self, _it: &ImportDeclaration<'a>) {}
    fn visit_export_named_declaration(&mut self, _it: &ExportNamedDeclaration<'a>) {}
    fn visit_export_from_declaration(&mut self, _it: &ExportFromDeclaration<'a>) {}
    fn visit_export_all_declaration(&mut self, _it: &ExportAllDeclaration<'a>) {}
    fn visit_ts_export_assignment(&mut self, _it: &TSExportAssignment<'a>) {}
    fn visit_ts_namespace_export_declaration(&mut self, _it: &TSNamespaceExportDeclaration<'a>) {}
    fn visit_ts_import_equals_declaration(&mut self, _it: &TSImportEqualsDeclaration<'a>) {}
    fn visit_ts_external_module_declaration(&mut self, _it: &TSExternalModuleDeclaration<'a>) {}
    fn visit_ts_global_declaration(&mut self, _it: &TSGlobalDeclaration<'a>) {}
    fn visit_ts_enum_declaration(&mut self, _it: &TSEnumDeclaration<'a>) {}
    fn visit_ts_type_alias_declaration(&mut self, _it: &TSTypeAliasDeclaration<'a>) {}
    fn visit_ts_interface_declaration(&mut self, _it: &TSInterfaceDeclaration<'a>) {}
    fn visit_ts_type(&mut self, _it: &TSType<'a>) {}
    fn visit_ts_type_annotation(&mut self, _it: &TSTypeAnnotation<'a>) {}
    fn visit_ts_type_parameter_declaration(&mut self, _it: &TSTypeParameterDeclaration<'a>) {}
    fn visit_ts_type_parameter_instantiation(&mut self, _it: &TSTypeParameterInstantiation<'a>) {}
}
