//! Proofs that a candidate cannot change the behavior of the program.
//!
//! One pass over the syntax tree finds the positions where a rule applies,
//! and [`mark`] sets [`Candidate::skip`] on each candidate at such a
//! position. A marked candidate stays in its site until the mutant ids are
//! assigned: the occurrence counter of an id then counts it, so each other
//! mutant keeps its id.
//!
//! Each rule reads syntax only. It never assumes the type or the value of a
//! name, a call or a property, and it never drops a side effect. See
//! [`SkipReason`] for the rules.

use std::cmp::Ordering;

use oxc_ast::ast::{
    ArrowFunctionExpression, AssignmentExpression, AwaitExpression, BinaryExpression,
    ConditionalExpression, DoWhileStatement, Expression, ExpressionStatement, ForStatement,
    Function, IfStatement, ImportMeta, LogicalExpression, Program, Statement, TemplateLiteral,
    UnaryExpression, WhileStatement,
};
use oxc_ast_visit::{Visit, walk};
use oxc_span::GetSpan;
use oxc_syntax::operator::{AssignmentOperator, BinaryOperator, LogicalOperator, UnaryOperator};
use oxc_syntax::scope::ScopeFlags;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Serialize;

use super::{Candidate, Site, pair};
use crate::Operator;
use crate::logging_only::callee_without_wrappers;
use crate::replacements::is_relational;

/// Why a candidate gives no mutant: a syntactic proof that no test can
/// detect it, or that another mutant gives the same program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SkipReason {
    /// `*` and `/` swap before a right operand `1` or `-1` (or `1n`,
    /// `-1n`), also in `*=` and `/=`, and `<<=` and `>>=` swap before `0`
    /// or `0n`. Both operators give the same value and the same coercion.
    IdentityOperand,
    /// In a position that reads only the truth of a constant, the edit keeps
    /// that truth, or it flips it as a kept `negate-condition` mutant of the
    /// same test does. A run with one operator keeps these mutants.
    LiteralTruth,
    /// The edit changes only the literal operand of `void`.
    VoidOperand,
    /// The edit changes a string statement whose value nothing reads.
    BareString,
    /// Both operands of a comparison are primitive literals of one type, and
    /// the edit keeps the result.
    ProvenComparison,
    /// `nullish-fallback` removes a fallback that never runs, because the
    /// syntax of the left operand never gives `null` or `undefined`. The edit
    /// makes no directive and does not change how the module loads.
    NeverNullish,
}

impl SkipReason {
    /// The stable reason id, kebab-case.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::IdentityOperand => "identity-operand",
            Self::LiteralTruth => "literal-truth",
            Self::VoidOperand => "void-operand",
            Self::BareString => "bare-string",
            Self::ProvenComparison => "proven-comparison",
            Self::NeverNullish => "never-nullish",
        }
    }
}

type Range = (u32, u32);

/// The `negate-condition` mutant that a literal edit repeats: the region of
/// that mutant and its constant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TruthFlip {
    pub region: Range,
    pub value: &'static str,
}

/// The value of a primitive literal.
#[derive(Debug, Clone, PartialEq)]
enum Primitive<'a> {
    Number(f64),
    /// The decimal digits. A literal has no sign.
    BigInt(&'a str),
    Text(&'a str),
    Boolean(bool),
    Null,
}

impl<'a> Primitive<'a> {
    /// The value of `expression`, without its parentheses. A string with a
    /// lone surrogate and a template with an expression give `None`.
    fn of(expression: &Expression<'a>) -> Option<Self> {
        match expression.without_parentheses() {
            Expression::NumericLiteral(it) => Some(Self::Number(it.value)),
            Expression::BigIntLiteral(it) => Some(Self::BigInt(it.value.as_str())),
            Expression::StringLiteral(it) => it.value.as_str().map(Self::Text),
            Expression::TemplateLiteral(it) => plain_template(it).map(Self::Text),
            Expression::BooleanLiteral(it) => Some(Self::Boolean(it.value)),
            Expression::NullLiteral(_) => Some(Self::Null),
            _ => None,
        }
    }

    /// The value that the `string-literal` or `boolean-literal` mutant of
    /// this literal gives.
    fn mutated(&self) -> Option<Self> {
        match self {
            Self::Text("") => Some(Self::Text("fallow")),
            Self::Text(_) => Some(Self::Text("")),
            Self::Boolean(value) => Some(Self::Boolean(!value)),
            Self::Number(_) | Self::BigInt(_) | Self::Null => None,
        }
    }

    fn truth(&self) -> bool {
        match self {
            Self::Number(value) => *value != 0.0,
            Self::BigInt(digits) => *digits != "0",
            Self::Text(text) => !text.is_empty(),
            Self::Boolean(value) => *value,
            Self::Null => false,
        }
    }

    /// The order of two values of one type, as `<` and `===` see it. Two
    /// types give `None`, so that no rule depends on a coercion.
    fn order(&self, other: &Self) -> Option<Ordering> {
        match (self, other) {
            (Self::Number(left), Self::Number(right)) => left.partial_cmp(right),
            (Self::BigInt(left), Self::BigInt(right)) => {
                Some(left.len().cmp(&right.len()).then_with(|| left.cmp(right)))
            }
            // JavaScript orders strings by UTF-16 code unit.
            (Self::Text(left), Self::Text(right)) => {
                Some(left.encode_utf16().cmp(right.encode_utf16()))
            }
            (Self::Boolean(left), Self::Boolean(right)) => Some(left.cmp(right)),
            (Self::Null, Self::Null) => Some(Ordering::Equal),
            _ => None,
        }
    }
}

/// The text of a template without an expression.
fn plain_template<'a>(template: &TemplateLiteral<'a>) -> Option<&'a str> {
    match template.quasis.as_slice() {
        [quasi] if template.expressions.is_empty() => quasi.value.cooked.as_ref()?.as_str(),
        _ => None,
    }
}

/// The result of `left <operator> right` for operands in `order`. `operator`
/// is a comparison token, or the constant that replaces the comparison.
fn result(operator: &str, order: Ordering) -> Option<bool> {
    Some(match operator {
        "<" => order.is_lt(),
        "<=" => order.is_le(),
        ">" => order.is_gt(),
        ">=" => order.is_ge(),
        "==" | "===" => order.is_eq(),
        "!=" | "!==" => order.is_ne(),
        "true" => true,
        "false" => false,
        _ => return None,
    })
}

/// A comparison of two primitive literals of one type.
struct Comparison<'a> {
    operator: BinaryOperator,
    left: (Range, Primitive<'a>),
    right: (Range, Primitive<'a>),
}

impl<'a> Comparison<'a> {
    fn of(it: &BinaryExpression<'a>) -> Option<Self> {
        if !is_relational(it.operator) {
            return None;
        }
        let operand = |expression: &Expression<'a>| {
            let span = pair(expression.without_parentheses().span());
            Primitive::of(expression).map(|value| (span, value))
        };
        let (left, right) = (operand(&it.left)?, operand(&it.right)?);
        left.1.order(&right.1)?;
        Some(Self {
            operator: it.operator,
            left,
            right,
        })
    }

    /// True when the comparison keeps its result with `replacement` in place
    /// of its operator, or of the whole comparison for a constant.
    fn keeps_operator(&self, replacement: &str) -> bool {
        let Some(order) = self.left.1.order(&self.right.1) else {
            return false;
        };
        let original = result(self.operator.as_str(), order);
        original.is_some() && original == result(replacement, order)
    }

    /// True when the comparison keeps its result with the mutated value of
    /// the literal at `operand`.
    fn keeps_operand(&self, operand: Range) -> bool {
        let (left, right) = (&self.left.1, &self.right.1);
        let mutated = if operand == self.left.0 {
            left.mutated().and_then(|left| left.order(right))
        } else {
            right.mutated().and_then(|right| left.order(&right))
        };
        let operator = self.operator.as_str();
        let (Some(original), Some(mutated)) = (left.order(right), mutated) else {
            return false;
        };
        result(operator, original) == result(operator, mutated)
    }
}

/// True for `1`, `-1`, `1n` and `-1n`.
fn is_unit(expression: &Expression<'_>) -> bool {
    let inner = expression.without_parentheses();
    let magnitude = match inner {
        Expression::UnaryExpression(unary) if unary.operator == UnaryOperator::UnaryNegation => {
            &unary.argument
        }
        _ => inner,
    };
    match Primitive::of(magnitude) {
        Some(Primitive::Number(value)) => value.total_cmp(&1.0).is_eq(),
        Some(Primitive::BigInt(digits)) => digits == "1",
        _ => false,
    }
}

/// True for `0` and `0n`.
fn is_zero_shift(expression: &Expression<'_>) -> bool {
    match Primitive::of(expression) {
        Some(Primitive::Number(value)) => value == 0.0,
        Some(Primitive::BigInt(digits)) => digits == "0",
        _ => false,
    }
}

/// True when the syntax of `expression` never gives `null` or `undefined`:
/// the value is an object, or a primitive of another type.
///
/// An anonymous function or class gives false. Without the fallback, a
/// binding or a property can give it a name (`IsAnonymousFunctionDefinition`
/// in ECMA-262): `const f = (() => {}) ?? 0` has the name `""`, and
/// `const f = (() => {})` has the name `"f"`.
fn is_never_nullish(expression: &Expression<'_>) -> bool {
    match callee_without_wrappers(expression) {
        Expression::NumericLiteral(_)
        | Expression::BigIntLiteral(_)
        | Expression::StringLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::RegExpLiteral(_)
        | Expression::TemplateLiteral(_)
        | Expression::ObjectExpression(_)
        | Expression::ArrayExpression(_)
        | Expression::NewExpression(_)
        | Expression::BinaryExpression(_)
        | Expression::UpdateExpression(_) => true,
        Expression::FunctionExpression(function) => function.id.is_some(),
        Expression::ClassExpression(class) => class.id.is_some(),
        Expression::UnaryExpression(unary) => unary.operator != UnaryOperator::Void,
        Expression::ConditionalExpression(conditional) => {
            is_never_nullish(&conditional.consequent) && is_never_nullish(&conditional.alternate)
        }
        _ => false,
    }
}

/// True when `fallback` changes how the engine loads the file, also when it
/// never runs. An `await` outside each function makes the module asynchronous,
/// so its importers run later. `import.meta` makes the file a module.
fn sets_module_mode(fallback: &Expression<'_>, in_function: bool) -> bool {
    let mut scan = ModuleModeScan {
        functions: usize::from(in_function),
        found: false,
    };
    scan.visit_expression(fallback);
    scan.found
}

struct ModuleModeScan {
    functions: usize,
    found: bool,
}

impl<'a> Visit<'a> for ModuleModeScan {
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        self.functions += 1;
        walk::walk_function(self, it, flags);
        self.functions -= 1;
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        self.functions += 1;
        walk::walk_arrow_function_expression(self, it);
        self.functions -= 1;
    }

    fn visit_await_expression(&mut self, it: &AwaitExpression<'a>) {
        self.found |= self.functions == 0;
        walk::walk_await_expression(self, it);
    }

    fn visit_import_meta(&mut self, _: &ImportMeta) {
        self.found = true;
    }
}

/// True when `program` has an `import` or `export` statement. The syntax
/// proves that the file is a module, so no caller reads the completion value
/// of its last statement.
fn has_module_syntax(program: &Program<'_>) -> bool {
    program.body.iter().any(Statement::is_module_declaration)
}

/// The positions where a rule applies, by the span of the expression.
struct Facts<'a> {
    module: bool,
    /// The number of functions around the current node.
    functions: usize,
    identities: FxHashSet<Range>,
    /// The literal operands of `void`.
    discarded: FxHashSet<Range>,
    bare_strings: FxHashSet<Range>,
    comparisons: FxHashMap<Range, Comparison<'a>>,
    /// The comparison of each literal operand.
    operands: FxHashMap<Range, Range>,
    /// The truth of each constant test, by the region of its
    /// `negate-condition` mutants.
    constants: FxHashMap<Range, bool>,
    /// The flip that an edit of a literal, or the removal of a `!`, in a
    /// constant test gives.
    flips: FxHashMap<Range, TruthFlip>,
    never_nullish: FxHashSet<Range>,
}

impl<'a> Facts<'a> {
    /// Records `expression`, whose value only decides a branch. `region` is
    /// the region of its `negate-condition` mutants.
    fn truth_position(&mut self, expression: &Expression<'a>, region: Range) {
        let mut parts = Vec::new();
        if let Some(truth) = constant_truth(expression, &mut parts) {
            self.constants.entry(region).or_insert(truth);
            let value = if truth { "false" } else { "true" };
            for part in parts {
                // The outer position comes first: `if (!"a")` keeps the
                // flip of the test, not of the operand of `!`.
                self.flips
                    .entry(part)
                    .or_insert(TruthFlip { region, value });
            }
            return;
        }
        if let Expression::LogicalExpression(logical) = expression.without_parentheses()
            && logical.operator != LogicalOperator::Coalesce
        {
            for operand in [&logical.left, &logical.right] {
                self.truth_position(operand, pair(operand.without_parentheses().span()));
            }
        }
    }

    fn test(&mut self, test: &Expression<'a>) {
        self.truth_position(test, pair(test.span()));
    }

    fn reason(&self, site: Range, candidate: &Candidate) -> Option<SkipReason> {
        let region = candidate.region;
        let to = candidate.change.to;
        match candidate.operator {
            Operator::ArithmeticOperator => self
                .identities
                .contains(&site)
                .then_some(SkipReason::IdentityOperand),
            Operator::RelationalOperator => self.comparison(site, to),
            Operator::NegateCondition => self.comparison(region, to).or_else(|| {
                let truth = *self.constants.get(&region)?;
                (to == if truth { "true" } else { "false" }).then_some(SkipReason::LiteralTruth)
            }),
            Operator::StringLiteral | Operator::BooleanLiteral => {
                if self.discarded.contains(&region) {
                    return Some(SkipReason::VoidOperand);
                }
                if self.bare_strings.contains(&region) {
                    return Some(SkipReason::BareString);
                }
                let comparison = self.comparisons.get(self.operands.get(&region)?)?;
                comparison
                    .keeps_operand(region)
                    .then_some(SkipReason::ProvenComparison)
            }
            Operator::NullishFallback => self
                .never_nullish
                .contains(&site)
                .then_some(SkipReason::NeverNullish),
            _ => None,
        }
    }

    fn comparison(&self, span: Range, replacement: &str) -> Option<SkipReason> {
        self.comparisons
            .get(&span)?
            .keeps_operator(replacement)
            .then_some(SkipReason::ProvenComparison)
    }

    /// The flip of `candidate`, when it edits a literal or removes a `!` of
    /// a constant test. `-x` and `~x` share the operator of `!x`, but no
    /// constant test holds them.
    fn flip(&self, site: Range, candidate: &Candidate) -> Option<TruthFlip> {
        let part = match candidate.operator {
            Operator::StringLiteral | Operator::BooleanLiteral => candidate.region,
            Operator::UnaryOperator => site,
            _ => return None,
        };
        self.flips.get(&part).copied()
    }
}

/// The truth of a primitive literal behind any number of `!`. `parts` gets
/// the span of the literal and of each `!` expression: an edit of one of
/// them flips the truth.
fn constant_truth(expression: &Expression<'_>, parts: &mut Vec<Range>) -> Option<bool> {
    let inner = expression.without_parentheses();
    let truth = match inner {
        Expression::UnaryExpression(unary) if unary.operator == UnaryOperator::LogicalNot => {
            !constant_truth(&unary.argument, parts)?
        }
        _ => Primitive::of(inner)?.truth(),
    };
    parts.push(pair(inner.span()));
    Some(truth)
}

impl<'a> Visit<'a> for Facts<'a> {
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        self.functions += 1;
        walk::walk_function(self, it, flags);
        self.functions -= 1;
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        self.functions += 1;
        walk::walk_arrow_function_expression(self, it);
        self.functions -= 1;
    }

    /// A string that starts with `use ` outside the directive prologue has
    /// no meaning for the engine, but a bundler or a framework can read it.
    /// It keeps its mutant.
    fn visit_expression_statement(&mut self, it: &ExpressionStatement<'a>) {
        if (self.module || self.functions > 0)
            && let Some(Primitive::Text(text)) = Primitive::of(&it.expression)
            && !text.starts_with("use ")
        {
            self.bare_strings
                .insert(pair(it.expression.without_parentheses().span()));
        }
        walk::walk_expression_statement(self, it);
        // Without the fallback, `"use strict" ?? 0` is a directive.
        if let Expression::LogicalExpression(logical) = &it.expression
            && matches!(
                logical.left.without_parentheses(),
                Expression::StringLiteral(_)
            )
        {
            self.never_nullish.remove(&pair(logical.span));
        }
    }

    fn visit_if_statement(&mut self, it: &IfStatement<'a>) {
        self.test(&it.test);
        walk::walk_if_statement(self, it);
    }

    fn visit_while_statement(&mut self, it: &WhileStatement<'a>) {
        self.test(&it.test);
        walk::walk_while_statement(self, it);
    }

    fn visit_do_while_statement(&mut self, it: &DoWhileStatement<'a>) {
        self.test(&it.test);
        walk::walk_do_while_statement(self, it);
    }

    fn visit_for_statement(&mut self, it: &ForStatement<'a>) {
        if let Some(test) = &it.test {
            self.test(test);
        }
        walk::walk_for_statement(self, it);
    }

    fn visit_conditional_expression(&mut self, it: &ConditionalExpression<'a>) {
        self.test(&it.test);
        walk::walk_conditional_expression(self, it);
    }

    fn visit_binary_expression(&mut self, it: &BinaryExpression<'a>) {
        let span = pair(it.span);
        if matches!(
            it.operator,
            BinaryOperator::Multiplication | BinaryOperator::Division
        ) && is_unit(&it.right)
        {
            self.identities.insert(span);
        }
        if let Some(comparison) = Comparison::of(it) {
            self.operands.insert(comparison.left.0, span);
            self.operands.insert(comparison.right.0, span);
            self.comparisons.insert(span, comparison);
        }
        walk::walk_binary_expression(self, it);
    }

    fn visit_assignment_expression(&mut self, it: &AssignmentExpression<'a>) {
        let identity = match it.operator {
            AssignmentOperator::Multiplication | AssignmentOperator::Division => is_unit(&it.right),
            AssignmentOperator::ShiftLeft | AssignmentOperator::ShiftRight => {
                is_zero_shift(&it.right)
            }
            _ => false,
        };
        if identity {
            self.identities.insert(pair(it.span));
        }
        walk::walk_assignment_expression(self, it);
    }

    fn visit_logical_expression(&mut self, it: &LogicalExpression<'a>) {
        if it.operator == LogicalOperator::Coalesce
            && is_never_nullish(&it.left)
            && !sets_module_mode(&it.right, self.functions > 0)
        {
            self.never_nullish.insert(pair(it.span));
        }
        walk::walk_logical_expression(self, it);
    }

    fn visit_unary_expression(&mut self, it: &UnaryExpression<'a>) {
        match it.operator {
            UnaryOperator::Void if Primitive::of(&it.argument).is_some() => {
                self.discarded
                    .insert(pair(it.argument.without_parentheses().span()));
            }
            UnaryOperator::LogicalNot => self.test(&it.argument),
            _ => {}
        }
        walk::walk_unary_expression(self, it);
    }
}

/// Marks each candidate of `sites` that a rule proves equivalent, and gives
/// each literal edit of a constant test the mutant that it repeats.
pub(super) fn mark(program: &Program<'_>, sites: &mut [Site]) {
    let mut facts = Facts {
        module: has_module_syntax(program),
        functions: 0,
        identities: FxHashSet::default(),
        discarded: FxHashSet::default(),
        bare_strings: FxHashSet::default(),
        comparisons: FxHashMap::default(),
        operands: FxHashMap::default(),
        constants: FxHashMap::default(),
        flips: FxHashMap::default(),
        never_nullish: FxHashSet::default(),
    };
    facts.visit_program(program);
    for site in sites.iter_mut().filter(|site| !site.statement) {
        for candidate in &mut site.candidates {
            candidate.skip = facts.reason(site.span, candidate);
            candidate.repeats = facts.flip(site.span, candidate);
        }
    }
}
