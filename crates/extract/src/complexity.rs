//! Cyclomatic and cognitive complexity computation via Oxc AST visitor.
//!
//! Computes both metrics in a single AST traversal using a function scope stack.
//! Each function/method/arrow gets its own independent complexity frame.
//!
//! **Cyclomatic complexity** (McCabe): 1 + number of decision points per function.
//! Counts `if`, `for`, `while`, `do`, `case`, `catch`, `?:`, `&&`, `||`, `??`,
//! `&&=`/`||=`/`??=`, and `?.`.
//!
//! **Cognitive complexity** (SonarSource): structural increments with nesting penalty.
//! Counts control flow breaks weighted by nesting depth. Boolean operator sequences
//! add +1 per operator kind change. Optional chaining (`?.`) is NOT counted (Principle 3).
//!
//! **React context**: JSX max depth, hook calls, and destructured prop counts
//! are tracked as descriptive hotspot context and do not alter cognitive
//! complexity.

/// Arguments that take the span name of `Effect.fn("span")(...)`: only the
/// body. The later arguments are pipeline transforms.
const SPAN_NAMED_ARGUMENTS: std::ops::Range<usize> = 0..1;

/// Arguments that take the name of a call with a string-literal first
/// argument: every argument after that literal.
const STRING_KEYED_ARGUMENTS: std::ops::RangeFrom<usize> = 1..;

use oxc_ast::ast::*;
use oxc_ast_visit::Visit;
use oxc_ast_visit::walk;
use oxc_semantic::ScopeFlags;
use oxc_span::GetSpan;
use oxc_span::Span;

use fallow_types::extract::{
    ANONYMOUS_ARROW_NAME, ANONYMOUS_FUNCTION_NAME, AnonymousFunctionKind, ComplexityContribution,
    ComplexityContributionKind, ComplexityMetric, FunctionComplexity,
};

use crate::complexity_names::NameReach;
use crate::split_facts::{NO_UNIT, SplitRecorder};
use crate::{complexity_names, js_text::JsText};

/// Per-function state on the scope stack.
struct FunctionFrame {
    identity: FunctionIdentity,
    span: Span,
    cyclomatic: u16,
    cognitive: u16,
    nesting_level: u16,
    /// Track the last logical operator for cognitive boolean sequence detection.
    last_logical_operator: Option<LogicalOperator>,
    /// Number of parameters (excluding TypeScript's `this` parameter).
    param_count: u8,
    /// Current JSX element nesting depth: how many JSX elements/fragments are
    /// open above the cursor in this frame's own body. Reset per frame so a
    /// nested render-prop arrow starts its own depth.
    jsx_depth: u16,
    /// Deepest JSX nesting reached in this frame (descriptive context).
    jsx_max_depth: u16,
    /// Count of React hook calls made directly in this frame's body.
    hook_count: u16,
    /// Number of props destructured from this function's first parameter, if it
    /// is a flat object pattern (`{ a, b, c }`). `0` for a bare `props`
    /// identifier or no parameter. Descriptive context only.
    prop_count: u16,
    /// Per-increment breakdown accumulated as the function body is walked.
    contributions: Vec<ComplexityContribution>,
    /// Levels of nested functions below this one (`function_hash`).
    height: u32,
    /// Unit of this frame in the split recorder, [`NO_UNIT`] for the module.
    unit: u32,
    /// Number of cognitive increments that carry a nesting penalty.
    penalized: u16,
}

#[derive(Clone)]
struct FunctionIdentity {
    name: String,
    is_private_member: bool,
    /// The name comes from the call or the function that holds this function
    /// (see `FunctionComplexity::context_named`). The kind starts as
    /// `Function` and an arrow sets `Arrow` when it takes the identity.
    context_named: Option<AnonymousFunctionKind>,
}

impl FunctionIdentity {
    fn public(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            is_private_member: false,
            context_named: None,
        }
    }

    fn private(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            is_private_member: true,
            context_named: None,
        }
    }

    fn from_context(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            is_private_member: false,
            context_named: Some(AnonymousFunctionKind::Function),
        }
    }
}

/// AST visitor that computes per-function complexity metrics.
pub struct ComplexityVisitor<'a> {
    stack: Vec<FunctionFrame>,
    pub results: Vec<FunctionComplexity>,
    /// Line offsets for byte-offset to line/col conversion.
    line_offsets: &'a [u32],
    /// Source text the AST was parsed from. Used to compute each function's
    /// content digest (`source_hash`) from its full-span byte slice.
    source: &'a str,
    /// Identity override from a parent node (e.g., method identity from
    /// `MethodDefinition`, variable name from `const foo = function() {}`).
    pending_identity: Option<FunctionIdentity>,
    /// A call whose anonymous generator arguments take a context name, keyed
    /// by the call span: the `Effect.gen(...)` call that a named function
    /// returns, or one passed to a string-keyed call.
    named_generator_call: Option<(Span, FunctionIdentity)>,
    /// Span of the outermost `||` chain under the cursor that is a literal
    /// membership chain. Its cyclomatic `||` increments carry the
    /// `literal_membership` flag.
    literal_membership_chain: Option<Span>,
    /// Spans of `||` expressions that are direct operands of an enclosing
    /// `||` expression. Such an expression is part of a longer chain, so it
    /// cannot open a literal membership chain of its own.
    nested_or_operands: Vec<Span>,
    split: SplitRecorder,
}

impl<'a> ComplexityVisitor<'a> {
    pub fn new(source: &'a str, line_offsets: &'a [u32]) -> Self {
        Self {
            stack: Vec::new(),
            results: Vec::new(),
            line_offsets,
            source,
            pending_identity: None,
            named_generator_call: None,
            literal_membership_chain: None,
            nested_or_operands: Vec::new(),
            split: SplitRecorder::default(),
        }
    }

    /// Split unit of the innermost function frame.
    fn unit(&self) -> u32 {
        self.stack.last().map_or(NO_UNIT, |frame| frame.unit)
    }

    /// Open the split unit of a function. Call it after the nesting of the
    /// parent frame went up for the function.
    fn enter_unit(&mut self, span: Span, has_own_id: bool, params: &FormalParameters<'_>) -> u32 {
        let (parent, nesting) = self
            .stack
            .last()
            .map_or((NO_UNIT, 0), |frame| (frame.unit, frame.nesting_level));
        self.split.enter(span, has_own_id, parent, nesting, params)
    }

    fn push_function(
        &mut self,
        identity: FunctionIdentity,
        span: Span,
        param_count: u8,
        prop_count: u16,
        unit: u32,
    ) {
        self.stack.push(FunctionFrame {
            identity,
            span,
            cyclomatic: 1,
            cognitive: 0,
            nesting_level: 0,
            last_logical_operator: None,
            param_count,
            jsx_depth: 0,
            jsx_max_depth: 0,
            hook_count: 0,
            prop_count,
            contributions: Vec::new(),
            height: 0,
            unit,
            penalized: 0,
        });
    }

    fn pop_function(&mut self) {
        if let Some(frame) = self.stack.pop() {
            let (line, col) =
                fallow_types::extract::byte_offset_to_line_col(self.line_offsets, frame.span.start);
            let end_line =
                fallow_types::extract::byte_offset_to_line_col(self.line_offsets, frame.span.end).0;
            let source_hash =
                crate::function_hash::function_source_hash(self.source, frame.span, frame.height);
            if let Some(parent) = self.stack.last_mut() {
                parent.height = parent.height.max(frame.height + 1);
            }
            self.results.push(FunctionComplexity {
                name: frame.identity.name,
                is_private_member: frame.identity.is_private_member,
                context_named: frame.identity.context_named,
                line,
                col,
                cyclomatic: frame.cyclomatic,
                cognitive: frame.cognitive,
                line_count: end_line.saturating_sub(line) + 1,
                param_count: frame.param_count,
                react_hook_count: frame.hook_count,
                react_jsx_max_depth: frame.jsx_max_depth,
                react_prop_count: frame.prop_count,
                source_hash,
                contributions: frame.contributions,
                split_facts: None,
            });
            self.split.exit(
                frame.unit,
                self.results.len() - 1,
                frame.cognitive,
                frame.penalized,
            );
        }
    }

    /// Pop the root module frame and emit it as a synthetic `<module>` unit.
    ///
    /// Separate from [`Self::pop_function`] on two points:
    ///
    /// 1. The unit is dropped when it never branched (`cyclomatic == 1 &&
    ///    cognitive == 0`), mirroring the template unit's emission gate. A file
    ///    with no module-scope decision point gets no new unit, so its existing
    ///    numbers are untouched.
    /// 2. It is anchored and sized by its own contributions rather than by the
    ///    program span, matching the template unit's anchor convention. The
    ///    anchor points at real branching instead of at line 1, and the size is
    ///    the distance between the first and last decision point rather than
    ///    the file's line count, which would otherwise push nearly every file
    ///    into the very-high-risk unit-size bin.
    ///
    /// `source_hash` is `None` like the template unit's: a whole-file slice
    /// joins nothing in the Istanbul or runtime-coverage function maps.
    fn pop_module_frame(&mut self) {
        let Some(frame) = self.stack.pop() else {
            return;
        };
        if frame.cyclomatic == 1 && frame.cognitive == 0 {
            return;
        }
        let Some((line, col)) = frame
            .contributions
            .iter()
            .map(|contribution| (contribution.line, contribution.col))
            .min()
        else {
            return;
        };
        let end_line = frame
            .contributions
            .iter()
            .map(|contribution| contribution.line)
            .max()
            .unwrap_or(line);
        self.results.push(FunctionComplexity {
            name: fallow_types::extract::MODULE_UNIT_NAME.to_string(),
            is_private_member: false,
            context_named: None,
            line,
            col,
            cyclomatic: frame.cyclomatic,
            cognitive: frame.cognitive,
            line_count: end_line.saturating_sub(line) + 1,
            param_count: 0,
            react_hook_count: 0,
            react_jsx_max_depth: 0,
            react_prop_count: 0,
            source_hash: None,
            contributions: frame.contributions,
            split_facts: None,
        });
    }

    /// Record one increment event at `span` and return nothing; the caller is
    /// responsible for applying the matching `+weight` to the counter so the
    /// recorded breakdown can never drift from the aggregate metric.
    fn push_contribution(
        &mut self,
        span: Span,
        metric: ComplexityMetric,
        kind: ComplexityContributionKind,
        weight: u16,
        nesting: u16,
    ) {
        let (line, col) =
            fallow_types::extract::byte_offset_to_line_col(self.line_offsets, span.start);
        if let Some(frame) = self.stack.last_mut() {
            frame.contributions.push(ComplexityContribution {
                line,
                col,
                metric,
                kind,
                weight,
                nesting,
                literal_membership: false,
            });
        }
    }

    /// Increment cyclomatic complexity for the current function and record the
    /// contributing construct. Cyclomatic increments are flat `+1`.
    fn inc_cyclomatic(&mut self, span: Span, kind: ComplexityContributionKind) {
        self.push_contribution(span, ComplexityMetric::Cyclomatic, kind, 1, 0);
        if let Some(frame) = self.stack.last_mut() {
            frame.cyclomatic = frame.cyclomatic.saturating_add(1);
        }
    }

    /// Count one link of an optional chain. Each `?.` is a decision point of
    /// its own, wherever it is in the chain: `a?.b?.c` has two, and `a?.b.c`
    /// has one. The span of the link starts where the chain starts, which is
    /// the wrong line for a chain over many lines. So record the `?.` token,
    /// the first one after `object`.
    fn count_optional_link(&mut self, optional: bool, object: &Expression<'_>) {
        if !optional {
            return;
        }
        let end = object.span().end;
        let gap = self
            .source
            .get(end as usize..)
            .and_then(|rest| rest.find("?."))
            .and_then(|gap| u32::try_from(gap).ok())
            .unwrap_or(0);
        self.inc_cyclomatic(
            Span::empty(end + gap),
            ComplexityContributionKind::OptionalChain,
        );
    }

    /// Increment cyclomatic complexity for one `||` operator of a literal
    /// membership chain. The count is the same as [`Self::inc_cyclomatic`];
    /// only the recorded contribution carries the `literal_membership` flag.
    fn inc_cyclomatic_literal_membership(&mut self, span: Span) {
        self.inc_cyclomatic(span, ComplexityContributionKind::LogicalOr);
        if let Some(contribution) = self
            .stack
            .last_mut()
            .and_then(|frame| frame.contributions.last_mut())
        {
            contribution.literal_membership = true;
        }
    }

    /// Increment cognitive complexity: +1 structural + nesting penalty, and
    /// record the contribution with `weight == 1 + nesting`.
    fn inc_cognitive_with_nesting(&mut self, span: Span, kind: ComplexityContributionKind) {
        let nesting = self.stack.last().map_or(0, |frame| frame.nesting_level);
        let weight = 1 + nesting;
        self.push_contribution(span, ComplexityMetric::Cognitive, kind, weight, nesting);
        if let Some(frame) = self.stack.last_mut() {
            frame.cognitive = frame.cognitive.saturating_add(weight);
            frame.penalized = frame.penalized.saturating_add(1);
        }
    }

    /// Increment cognitive complexity: flat +1 (no nesting penalty), and record
    /// the contribution.
    fn inc_cognitive_flat(&mut self, span: Span, kind: ComplexityContributionKind) {
        self.push_contribution(span, ComplexityMetric::Cognitive, kind, 1, 0);
        if let Some(frame) = self.stack.last_mut() {
            frame.cognitive = frame.cognitive.saturating_add(1);
        }
    }

    /// Open a JSX element/fragment: bump the frame's JSX depth and track the max
    /// for descriptive output only. Markup nesting is layout shape, not control
    /// flow, so it does not add cognitive weight or deepen structural nesting.
    fn open_jsx(&mut self) {
        let new_depth = self.stack.last().map_or(0, |frame| frame.jsx_depth) + 1;
        if let Some(frame) = self.stack.last_mut() {
            frame.jsx_depth = new_depth;
            frame.jsx_max_depth = frame.jsx_max_depth.max(new_depth);
        }
    }

    /// Close a JSX element/fragment opened by [`Self::open_jsx`].
    fn close_jsx(&mut self) {
        if let Some(frame) = self.stack.last_mut() {
            frame.jsx_depth = frame.jsx_depth.saturating_sub(1);
        }
    }

    /// Record one React hook call in the current frame for descriptive context.
    /// Hook calls are function calls, not control-flow breaks, so they do not
    /// add cognitive complexity.
    fn record_hook(&mut self) {
        if let Some(frame) = self.stack.last_mut() {
            frame.hook_count = frame.hook_count.saturating_add(1);
        }
    }

    /// Count function parameters, excluding TypeScript's `this` parameter.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "functions with >255 params are unrealistic"
    )]
    fn count_params(params: &FormalParameters<'_>) -> u8 {
        let mut count = params
            .items
            .iter()
            .filter(|p| {
                !matches!(&p.pattern, BindingPattern::BindingIdentifier(id) if id.name == "this")
            })
            .count();
        if params.rest.is_some() {
            count += 1;
        }
        count as u8
    }

    /// Count the props destructured from a function's first parameter, when it
    /// is a flat object pattern (`{ a, b, c }`, with or without a type
    /// annotation), the React component-props shape. A bare `props` identifier,
    /// a rest element, or no first parameter yields `0` (not statically
    /// countable, or not a props-destructuring component). Mirrors the
    /// statically-harvestable prop shape the React extractor uses, but counts
    /// only (it does not need to resolve names).
    #[expect(
        clippy::cast_possible_truncation,
        reason = "components with >65535 destructured props are impossible"
    )]
    fn count_props(params: &FormalParameters<'_>) -> u16 {
        let Some(first) = params.items.first() else {
            return 0;
        };
        let BindingPattern::ObjectPattern(obj) = &first.pattern else {
            return 0;
        };
        obj.properties.len().min(u16::MAX as usize) as u16
    }

    /// Increase nesting level for the current function.
    fn inc_nesting(&mut self) {
        if let Some(frame) = self.stack.last_mut() {
            frame.nesting_level = frame.nesting_level.saturating_add(1);
        }
    }

    /// Decrease nesting level for the current function.
    fn dec_nesting(&mut self) {
        if let Some(frame) = self.stack.last_mut() {
            frame.nesting_level = frame.nesting_level.saturating_sub(1);
        }
    }

    /// Handle a logical expression for cognitive complexity.
    /// Sequences of the same operator get +1 total; each operator change adds +1.
    /// `span` anchors the recorded contribution to the same node as the
    /// cyclomatic sibling so consumers can group both by line.
    fn handle_logical_operator(&mut self, op: LogicalOperator, span: Span) {
        let changed = match self
            .stack
            .last()
            .and_then(|frame| frame.last_logical_operator)
        {
            Some(prev) => prev != op,
            None => true,
        };
        if changed {
            self.push_contribution(span, ComplexityMetric::Cognitive, logical_kind(op), 1, 0);
            if let Some(frame) = self.stack.last_mut() {
                frame.cognitive = frame.cognitive.saturating_add(1);
                frame.last_logical_operator = Some(op);
            }
        }
    }

    /// Reset the logical operator tracking (end of a logical expression chain).
    fn reset_logical_operator(&mut self) {
        if let Some(frame) = self.stack.last_mut() {
            frame.last_logical_operator = None;
        }
    }

    /// Check if a node is the direct child of a `LogicalExpression`.
    /// Used to avoid resetting the logical operator tracker in the middle of a chain.
    const fn is_nested_logical(expr: &Expression<'_>) -> bool {
        matches!(expr, Expression::LogicalExpression(_))
    }

    /// Mark the generator call that the current function returns, so that the
    /// generator takes the name of that function. In
    /// `const load = () => Effect.gen(function* () {...})` the generator is the
    /// real body of `load`. A function with a placeholder name passes nothing.
    fn name_returned_generator(&mut self, returned: &Expression<'_>) {
        let Some(frame) = self.stack.last() else {
            return;
        };
        if complexity_names::is_placeholder_name(&frame.identity.name) {
            return;
        }
        if let Some(call) = complexity_names::returned_generator_call(returned) {
            let identity = FunctionIdentity::from_context(frame.identity.name.clone());
            self.named_generator_call = Some((call.span, identity));
        }
    }

    fn take_named_generator_call(&mut self, span: Span) -> Option<FunctionIdentity> {
        if self
            .named_generator_call
            .as_ref()
            .is_some_and(|(call_span, _)| *call_span == span)
        {
            return self
                .named_generator_call
                .take()
                .map(|(_, identity)| identity);
        }
        None
    }

    /// Walk a call and give `identity` to each anonymous generator argument.
    fn visit_call_with_named_generators(
        &mut self,
        call: &CallExpression<'_>,
        identity: &FunctionIdentity,
    ) {
        self.visit_expression(&call.callee);
        for argument in &call.arguments {
            let offered = self.pending_identity.is_none()
                && complexity_names::is_anonymous_generator(argument);
            if offered {
                self.pending_identity = Some(identity.clone());
            }
            self.visit_argument(argument);
            if offered {
                self.pending_identity = None;
            }
        }
    }

    /// Walk a call and offer `identity` to the arguments in `named`. A
    /// function argument takes it directly. A call argument passes it to its
    /// anonymous generator (`.handle("get", Effect.fn(function* ...))`), and
    /// to nothing else, so `it("x", wrap(() => ...))` keeps `<arrow>`.
    ///
    /// A binding or key name that waits for the first function keeps
    /// priority: the offer happens only when no such name is pending, so only
    /// a function that would get a placeholder takes the context name. In
    /// `const setup = Command.make("setup", {...}, cb)` the object argument
    /// consumes the binding name, so `cb` takes `Command.make("setup")`.
    fn visit_call_with_context_name(
        &mut self,
        call: &CallExpression<'_>,
        named: &impl std::ops::RangeBounds<usize>,
        identity: &FunctionIdentity,
        reach: NameReach,
    ) {
        self.visit_expression(&call.callee);
        for (index, argument) in call.arguments.iter().enumerate() {
            let offered = named.contains(&index)
                && self.pending_identity.is_none()
                && self.offer_context_name(argument, identity, reach);
            self.visit_argument(argument);
            if offered {
                self.pending_identity = None;
                self.named_generator_call = None;
            }
        }
    }

    /// Offer `identity` to one argument. Returns whether the argument can take
    /// it. A name with [`NameReach::DirectFunctions`] reaches no call
    /// argument, because the call can name its own generator.
    fn offer_context_name(
        &mut self,
        argument: &Argument<'_>,
        identity: &FunctionIdentity,
        reach: NameReach,
    ) -> bool {
        if matches!(
            argument,
            Argument::FunctionExpression(_) | Argument::ArrowFunctionExpression(_)
        ) {
            self.pending_identity = Some(identity.clone());
            return true;
        }
        if reach == NameReach::DirectFunctions {
            return false;
        }
        let Some(call) = argument
            .as_expression()
            .and_then(complexity_names::returned_generator_call)
        else {
            return false;
        };
        self.named_generator_call = Some((call.span, identity.clone()));
        true
    }

    /// Walk an `if` (or an `else if` continuation) computing both metrics.
    ///
    /// `is_else_if` is `true` when the statement is the `alternate` of a parent
    /// `if`. An `else if` adds a flat `+1` to cognitive complexity (SonarSource
    /// treats it as a same-level continuation, no nesting penalty), replacing
    /// the previous "+1+nesting then subtract nesting" arithmetic. This keeps
    /// the recorded contribution honest (the else-if is genuinely `+1`) while
    /// producing byte-identical cyclomatic and cognitive totals.
    fn visit_if_chain(&mut self, stmt: &IfStatement<'_>, is_else_if: bool) {
        let condition_kind = if is_else_if {
            ComplexityContributionKind::ElseIf
        } else {
            ComplexityContributionKind::If
        };
        self.inc_cyclomatic(stmt.span, condition_kind);
        if is_else_if {
            self.inc_cognitive_flat(stmt.span, ComplexityContributionKind::ElseIf);
        } else {
            self.inc_cognitive_with_nesting(stmt.span, ComplexityContributionKind::If);
        }

        self.visit_expression(&stmt.test);

        self.inc_nesting();
        self.visit_statement(&stmt.consequent);
        self.dec_nesting();

        if let Some(alternate) = &stmt.alternate {
            match alternate {
                Statement::IfStatement(else_if) => {
                    self.visit_if_chain(else_if, true);
                }
                _ => {
                    self.inc_cognitive_flat(alternate.span(), ComplexityContributionKind::Else);
                    self.inc_nesting();
                    self.visit_statement(alternate);
                    self.dec_nesting();
                }
            }
        }
    }
}

/// Map a logical operator to its [`ComplexityContributionKind`].
const fn logical_kind(op: LogicalOperator) -> ComplexityContributionKind {
    match op {
        LogicalOperator::And => ComplexityContributionKind::LogicalAnd,
        LogicalOperator::Or => ComplexityContributionKind::LogicalOr,
        LogicalOperator::Coalesce => ComplexityContributionKind::NullishCoalescing,
    }
}

impl<'ast> Visit<'ast> for ComplexityVisitor<'_> {
    /// Open a root frame for module scope before walking the program.
    ///
    /// Every counter writer targets `self.stack.last_mut()` and silently drops
    /// its increment when the stack is empty, so without this frame a top-level
    /// `if` ladder, `??` default, or `?.` access contributed to no metric at
    /// all. The frame is closed by [`ComplexityVisitor::pop_module_frame`],
    /// which drops it again when nothing branched.
    fn visit_program(&mut self, program: &Program<'ast>) {
        self.push_function(
            FunctionIdentity::public(fallow_types::extract::MODULE_UNIT_NAME),
            program.span,
            0,
            0,
            NO_UNIT,
        );
        walk::walk_program(self, program);
        self.pop_module_frame();
    }

    fn visit_function(&mut self, func: &Function<'ast>, flags: ScopeFlags) {
        if func.body.is_none() {
            walk::walk_function(self, func, flags);
            return;
        }
        let identity = func
            .id
            .as_ref()
            .map(|id| {
                self.pending_identity.take();
                FunctionIdentity::public(id.name.to_string())
            })
            .or_else(|| self.pending_identity.take())
            .unwrap_or_else(|| FunctionIdentity::public(ANONYMOUS_FUNCTION_NAME));

        if let Some(id) = func.id.as_ref().filter(|_| func.is_declaration()) {
            self.split.bind_local_name(self.unit(), id.span);
        }
        let is_nested = !self.stack.is_empty();
        if is_nested {
            self.inc_nesting();
        }

        let param_count = Self::count_params(&func.params);
        let prop_count = Self::count_props(&func.params);
        let unit = self.enter_unit(func.span, func.id.is_some(), &func.params);
        self.push_function(identity, func.span, param_count, prop_count, unit);
        walk::walk_function(self, func, flags);
        self.pop_function();

        if is_nested {
            self.dec_nesting();
        }
    }

    fn visit_arrow_function_expression(&mut self, arrow: &ArrowFunctionExpression<'ast>) {
        let identity = self.pending_identity.take().map_or_else(
            || FunctionIdentity::public(ANONYMOUS_ARROW_NAME),
            |mut identity| {
                if identity.context_named.is_some() {
                    identity.context_named = Some(AnonymousFunctionKind::Arrow);
                }
                identity
            },
        );

        let is_nested = !self.stack.is_empty();
        if is_nested {
            self.inc_nesting();
        }

        let param_count = Self::count_params(&arrow.params);
        let prop_count = Self::count_props(&arrow.params);
        let unit = self.enter_unit(arrow.span, false, &arrow.params);
        self.split.arrow_body(unit, arrow);
        self.push_function(identity, arrow.span, param_count, prop_count, unit);
        if let Some(body) = arrow.get_expression() {
            self.name_returned_generator(body);
        }
        walk::walk_arrow_function_expression(self, arrow);
        self.named_generator_call = None;
        self.pop_function();

        if is_nested {
            self.dec_nesting();
        }
    }

    /// Hold the member name back while the cursor is in a decorator. In
    /// `@Query(() => [Recipe]) recipes() {}` the name belongs to the method,
    /// not to the callback that comes first in the source.
    fn visit_decorator(&mut self, decorator: &Decorator<'ast>) {
        let member_identity = self.pending_identity.take();
        walk::walk_decorator(self, decorator);
        self.pending_identity = member_identity;
    }

    fn visit_method_definition(&mut self, method: &MethodDefinition<'ast>) {
        self.pending_identity = member_identity(&method.key);
        self.split.own_name_method(&method.value);
        walk::walk_method_definition(self, method);
        self.pending_identity = None;
    }

    fn visit_variable_declarator(&mut self, decl: &VariableDeclarator<'ast>) {
        if let Some(id) = decl.id.get_binding_identifier() {
            self.pending_identity = Some(FunctionIdentity::public(id.name.to_string()));
        }
        self.split.declarator(self.unit(), decl);
        walk::walk_variable_declarator(self, decl);
        self.pending_identity = None;
    }

    fn visit_property_definition(&mut self, prop: &PropertyDefinition<'ast>) {
        self.pending_identity = member_identity(&prop.key);
        self.split.own_member_name(prop.value.as_ref());
        walk::walk_property_definition(self, prop);
        self.pending_identity = None;
    }

    fn visit_accessor_property(&mut self, prop: &AccessorProperty<'ast>) {
        self.pending_identity = member_identity(&prop.key);
        self.split.own_member_name(prop.value.as_ref());
        walk::walk_accessor_property(self, prop);
        self.pending_identity = None;
    }

    /// The name of the binding belongs to the class, not to a function in it.
    fn visit_class_body(&mut self, body: &ClassBody<'ast>) {
        self.pending_identity = None;
        walk::walk_class_body(self, body);
    }

    fn visit_object_property(&mut self, prop: &ObjectProperty<'ast>) {
        if let Some(name) = prop.key.static_name() {
            self.pending_identity = Some(FunctionIdentity::public(name.text().into_owned()));
        }
        self.split.own_member_name(Some(&prop.value));
        walk::walk_object_property(self, prop);
        self.pending_identity = None;
    }

    fn visit_export_default_declaration(&mut self, decl: &ExportDefaultDeclaration<'ast>) {
        self.pending_identity = Some(FunctionIdentity::public("default"));
        if let ExportDefaultDeclarationKind::FunctionDeclaration(function) = &decl.declaration {
            self.split.exported_function(function);
        }
        walk::walk_export_default_declaration(self, decl);
        self.pending_identity = None;
    }

    fn visit_export_declaration(&mut self, decl: &ExportDeclaration<'ast>) {
        self.split.exported_declaration(&decl.declaration);
        walk::walk_export_declaration(self, decl);
    }

    fn visit_if_statement(&mut self, stmt: &IfStatement<'ast>) {
        self.visit_if_chain(stmt, false);
    }

    fn visit_for_statement(&mut self, stmt: &ForStatement<'ast>) {
        self.inc_cyclomatic(stmt.span, ComplexityContributionKind::For);
        self.inc_cognitive_with_nesting(stmt.span, ComplexityContributionKind::For);
        if let Some(init) = &stmt.init {
            self.visit_for_statement_init(init);
        }
        if let Some(test) = &stmt.test {
            self.visit_expression(test);
        }
        if let Some(update) = &stmt.update {
            self.visit_expression(update);
        }
        self.inc_nesting();
        self.visit_statement(&stmt.body);
        self.dec_nesting();
    }

    fn visit_for_in_statement(&mut self, stmt: &ForInStatement<'ast>) {
        self.inc_cyclomatic(stmt.span, ComplexityContributionKind::ForIn);
        self.inc_cognitive_with_nesting(stmt.span, ComplexityContributionKind::ForIn);
        self.visit_for_statement_left(&stmt.left);
        self.visit_expression(&stmt.right);
        self.inc_nesting();
        self.visit_statement(&stmt.body);
        self.dec_nesting();
    }

    fn visit_for_of_statement(&mut self, stmt: &ForOfStatement<'ast>) {
        self.inc_cyclomatic(stmt.span, ComplexityContributionKind::ForOf);
        self.inc_cognitive_with_nesting(stmt.span, ComplexityContributionKind::ForOf);
        self.visit_for_statement_left(&stmt.left);
        self.visit_expression(&stmt.right);
        self.inc_nesting();
        self.visit_statement(&stmt.body);
        self.dec_nesting();
    }

    fn visit_while_statement(&mut self, stmt: &WhileStatement<'ast>) {
        self.inc_cyclomatic(stmt.span, ComplexityContributionKind::While);
        self.inc_cognitive_with_nesting(stmt.span, ComplexityContributionKind::While);
        self.visit_expression(&stmt.test);
        self.inc_nesting();
        self.visit_statement(&stmt.body);
        self.dec_nesting();
    }

    fn visit_do_while_statement(&mut self, stmt: &DoWhileStatement<'ast>) {
        self.inc_cyclomatic(stmt.span, ComplexityContributionKind::DoWhile);
        self.inc_cognitive_with_nesting(stmt.span, ComplexityContributionKind::DoWhile);
        self.inc_nesting();
        self.visit_statement(&stmt.body);
        self.dec_nesting();
        self.visit_expression(&stmt.test);
    }

    fn visit_switch_statement(&mut self, stmt: &SwitchStatement<'ast>) {
        self.inc_cognitive_with_nesting(stmt.span, ComplexityContributionKind::Switch);
        self.visit_expression(&stmt.discriminant);
        self.inc_nesting();
        for case in &stmt.cases {
            self.visit_switch_case(case);
        }
        self.dec_nesting();
    }

    fn visit_switch_case(&mut self, case: &SwitchCase<'ast>) {
        if case.test.is_some() {
            self.inc_cyclomatic(case.span, ComplexityContributionKind::Case);
        }
        walk::walk_switch_case(self, case);
    }

    fn visit_catch_clause(&mut self, clause: &CatchClause<'ast>) {
        self.inc_cyclomatic(clause.span, ComplexityContributionKind::Catch);
        self.inc_cognitive_with_nesting(clause.span, ComplexityContributionKind::Catch);
        if let Some(param) = &clause.param {
            self.split.bind_local(self.unit(), &param.pattern);
        }
        self.inc_nesting();
        walk::walk_catch_clause(self, clause);
        self.dec_nesting();
    }

    fn visit_conditional_expression(&mut self, expr: &ConditionalExpression<'ast>) {
        self.inc_cyclomatic(expr.span, ComplexityContributionKind::Ternary);
        self.inc_cognitive_with_nesting(expr.span, ComplexityContributionKind::Ternary);
        self.visit_expression(&expr.test);
        self.inc_nesting();
        self.visit_expression(&expr.consequent);
        self.visit_expression(&expr.alternate);
        self.dec_nesting();
    }

    fn visit_logical_expression(&mut self, expr: &LogicalExpression<'ast>) {
        let chain_root = !self.nested_or_operands.contains(&expr.span);
        let opens_chain = chain_root
            && self.literal_membership_chain.is_none()
            && crate::literal_membership::is_literal_membership_chain(expr);
        if opens_chain {
            self.literal_membership_chain = Some(expr.span);
        }
        let nested_operands_before = self.nested_or_operands.len();
        if expr.operator == LogicalOperator::Or {
            for operand in [&expr.left, &expr.right] {
                if let Expression::LogicalExpression(inner) = operand.without_parentheses()
                    && inner.operator == LogicalOperator::Or
                {
                    self.nested_or_operands.push(inner.span);
                }
            }
        }
        if self.literal_membership_chain.is_some() && expr.operator == LogicalOperator::Or {
            self.inc_cyclomatic_literal_membership(expr.span);
        } else {
            self.inc_cyclomatic(expr.span, logical_kind(expr.operator));
        }

        self.handle_logical_operator(expr.operator, expr.span);

        self.visit_expression(&expr.left);

        self.visit_expression(&expr.right);

        if !Self::is_nested_logical(&expr.right) && !Self::is_nested_logical(&expr.left) {
            self.reset_logical_operator();
        }

        self.nested_or_operands.truncate(nested_operands_before);
        if opens_chain {
            self.literal_membership_chain = None;
        }
    }

    fn visit_assignment_expression(&mut self, expr: &AssignmentExpression<'ast>) {
        if matches!(
            expr.operator,
            AssignmentOperator::LogicalAnd
                | AssignmentOperator::LogicalOr
                | AssignmentOperator::LogicalNullish
        ) {
            self.inc_cyclomatic(expr.span, ComplexityContributionKind::LogicalAssignment);
        }
        walk::walk_assignment_expression(self, expr);
    }

    fn visit_simple_assignment_target(&mut self, target: &SimpleAssignmentTarget<'ast>) {
        self.split.write_target(self.unit(), target, self.source);
        walk::walk_simple_assignment_target(self, target);
    }

    fn visit_new_expression(&mut self, expr: &NewExpression<'ast>) {
        self.split.inline_arguments(&expr.arguments);
        walk::walk_new_expression(self, expr);
    }

    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'ast>) {
        self.split.identifier(id.span);
    }

    fn visit_static_member_expression(&mut self, expr: &StaticMemberExpression<'ast>) {
        self.count_optional_link(expr.optional, &expr.object);
        self.split.member(expr.span, expr.property.span);
        walk::walk_static_member_expression(self, expr);
    }

    fn visit_private_field_expression(&mut self, expr: &PrivateFieldExpression<'ast>) {
        self.count_optional_link(expr.optional, &expr.object);
        self.split.member(expr.span, expr.field.span);
        walk::walk_private_field_expression(self, expr);
    }

    fn visit_ts_type(&mut self, ty: &TSType<'ast>) {
        self.split.enter_type();
        walk::walk_ts_type(self, ty);
        self.split.leave_type();
    }

    fn visit_ts_interface_declaration(&mut self, decl: &TSInterfaceDeclaration<'ast>) {
        self.split.enter_type();
        walk::walk_ts_interface_declaration(self, decl);
        self.split.leave_type();
    }

    fn visit_ts_class_implements(&mut self, implements: &TSClassImplements<'ast>) {
        self.split.enter_type();
        walk::walk_ts_class_implements(self, implements);
        self.split.leave_type();
    }

    fn visit_computed_member_expression(&mut self, expr: &ComputedMemberExpression<'ast>) {
        self.count_optional_link(expr.optional, &expr.object);
        walk::walk_computed_member_expression(self, expr);
    }

    fn visit_break_statement(&mut self, stmt: &BreakStatement<'ast>) {
        if stmt.label.is_some() {
            self.inc_cognitive_flat(stmt.span, ComplexityContributionKind::LabeledBreak);
        }
        walk::walk_break_statement(self, stmt);
    }

    fn visit_continue_statement(&mut self, stmt: &ContinueStatement<'ast>) {
        if stmt.label.is_some() {
            self.inc_cognitive_flat(stmt.span, ComplexityContributionKind::LabeledContinue);
        }
        walk::walk_continue_statement(self, stmt);
    }

    fn visit_jsx_element(&mut self, element: &JSXElement<'ast>) {
        // JSX depth is descriptive context for render layout.
        self.open_jsx();
        walk::walk_jsx_element(self, element);
        self.close_jsx();
    }

    fn visit_jsx_fragment(&mut self, fragment: &JSXFragment<'ast>) {
        // A `<>...</>` fragment also contributes to descriptive JSX depth.
        self.open_jsx();
        walk::walk_jsx_fragment(self, fragment);
        self.close_jsx();
    }

    fn visit_return_statement(&mut self, stmt: &ReturnStatement<'ast>) {
        if let Some(argument) = &stmt.argument {
            self.name_returned_generator(argument);
            self.split.returned(self.unit(), argument);
        }
        walk::walk_return_statement(self, stmt);
        self.named_generator_call = None;
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'ast>) {
        self.count_optional_link(call.optional, &call.callee);
        if let Expression::Identifier(callee) = &call.callee
            && is_hook_callee(callee.name.as_str())
        {
            self.record_hook();
        }
        let (unit, nesting) = self
            .stack
            .last()
            .map_or((NO_UNIT, 0), |frame| (frame.unit, frame.nesting_level));
        self.split.call(unit, nesting, call, self.source);
        if let Some(identity) = self.take_named_generator_call(call.span) {
            let identity = match complexity_names::span_name(call, self.source) {
                Some(span) if span.reach == NameReach::Calls => {
                    FunctionIdentity::from_context(span.name)
                }
                _ => identity,
            };
            self.visit_call_with_named_generators(call, &identity);
            return;
        }
        if let Some(span) = complexity_names::span_name(call, self.source) {
            let identity = FunctionIdentity::from_context(span.name);
            self.visit_call_with_context_name(call, &SPAN_NAMED_ARGUMENTS, &identity, span.reach);
            return;
        }
        if let Some(name) = complexity_names::string_keyed_call_name(call, self.source) {
            let identity = FunctionIdentity::from_context(name.name);
            self.visit_call_with_context_name(call, &STRING_KEYED_ARGUMENTS, &identity, name.reach);
            return;
        }
        walk::walk_call_expression(self, call);
    }
}

/// The name that a class member gives to its function. `static_name` has no
/// answer for a private key, so `#work` needs its own case.
fn member_identity(key: &PropertyKey<'_>) -> Option<FunctionIdentity> {
    if let PropertyKey::PrivateIdentifier(private) = key {
        return Some(FunctionIdentity::private(format!("#{}", private.name)));
    }
    key.static_name()
        .map(|name| FunctionIdentity::public(name.text().into_owned()))
}

/// Whether a callee identifier names a React hook: a built-in
/// (`useState`, `useEffect`, `useMemo`, `useCallback`, `useRef`, etc.) or any
/// custom `use*` hook (`use` followed by an uppercase letter, so a bare `use` /
/// `used` is not a hook). Mirrors the React extractor's `hook_kind` /
/// `is_custom_hook_name`.
fn is_hook_callee(name: &str) -> bool {
    name.strip_prefix("use")
        .and_then(|rest| rest.chars().next())
        .is_some_and(char::is_uppercase)
}

/// Compute per-function complexity metrics from a parsed Oxc program.
pub fn compute_complexity(
    program: &Program<'_>,
    source: &str,
    line_offsets: &[u32],
) -> Vec<FunctionComplexity> {
    let mut visitor = ComplexityVisitor::new(source, line_offsets);

    visitor.visit_program(program);

    let ComplexityVisitor {
        mut results, split, ..
    } = visitor;
    split.finish(source, &mut results);
    results
}

#[cfg(all(test, not(miri)))]
#[path = "complexity_tests.rs"]
mod tests;
