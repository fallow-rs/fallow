//! Opt-in per-function wall-time instrumentation keyed by `fnMap` id.
//!
//! Each wrapped synchronous function body becomes:
//!
//! ```js
//! function f() {
//!   ++cov_x().f[0];
//!   let cov_x_t = cov_x_cd ? (--cov_x_cd[0] > 0 ? -1 : cov_x_ts(0)) : -1;
//!   try { /* original statements */ } finally { cov_x_t < 0 || cov_x_te(0, cov_x_t); }
//! }
//! ```
//!
//! Unsampled calls take the inline countdown fast path with no clock read, no
//! helper call, and no closure or object allocation. Checking `cov_x_cd` keeps
//! hoisted functions safe when an ES module import cycle invokes them before
//! the module body initializes the timing state.
//!
//! Sampled synchronous calls push onto a shared per-realm active-frame stack on
//! `globalThis.__fallow_wall_time__` so nested instrumented calls (within the
//! same file or across files) subtract child time from the parent's `selfMs`.
//!
//! Wrapped `async` functions use a per-call state object (allocated only on
//! sampled calls) and pause/resume around every `await` so awaited idle time
//! leaves the sync stack clean and does not pollute `selfMs` or interfere with
//! concurrent async calls. Returns of a Promise or thenable are awaited when
//! sampled so total wall time covers settlement without altering resolution
//! values, rejection reasons, or unhandled-rejection tracking. The `await` runs
//! after the user code of the body, so each `finally` block, iterator and
//! `using` resource closes first, and the user's `catch` does not see a
//! rejection. A `return` in a user `finally` block ends the measurement at the
//! return.
//!
//! A non-async function gets a settlement listener on a plain `Promise`. Each
//! other value ends the measurement at the return. A `return` in the `try` or
//! `catch` block of a statement with a `finally` block, or in the scope of a
//! `using` declaration, has no listener.
//!
//! The settlement listener is a `then` call, and the function returns the
//! promise of that call. A caller of a non-async function thus gets a different
//! object than the function returned. The original promise counts as handled,
//! so the new promise carries the unhandled-rejection event.
//!
//! Generators (`function*`, `async function*`) are never wrapped because their
//! bodies suspend at `yield` and may never reach `finally`. Bodies with
//! top-level function declarations that collide with a parameter, a `var`, or
//! another function declaration are also skipped because moving them into the
//! `try` block would change their scoping semantics.

use std::fmt::Write;
use std::mem;

use oxc_allocator::{Allocator, CloneIn, Vec as ArenaVec};
use oxc_ast::AstKind;
use oxc_ast::ast::*;
use oxc_ast::builder::AstBuilder;
use oxc_ast_visit::{Visit, VisitMut, walk_mut};
use oxc_coverage_instrument::{InstrumentExtension, SetupSite, TransformSite};
use oxc_coverage_transform::CoverageState;
use oxc_parser::Parser;
use oxc_span::{SPAN, SourceType, Span};
use oxc_syntax::operator::{
    AssignmentOperator, BinaryOperator, LogicalOperator, UnaryOperator, UpdateOperator,
};
use oxc_syntax::scope::ScopeFlags;
use oxc_traverse::{Ancestor, TraverseCtx};

use crate::error::WallTimeError;

/// Global variable name used to store per-file wall-time aggregates.
pub const WALL_TIME_VARIABLE: &str = "__fallow_wall_time__";

/// Options for opt-in per-function wall-time instrumentation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WallTimeOptions {
    /// Fraction of calls sampled per function, in `(0.0, 1.0]`.
    ///
    /// Defaults to `0.01` (1 in 100 calls). Set to `1.0` to sample every call.
    pub sample_rate: f64,
}

impl WallTimeOptions {
    /// Default sampling rate (1 in 100 calls).
    pub const DEFAULT_SAMPLE_RATE: f64 = 0.01;

    /// Create wall-time options with an explicit per-call sample rate.
    #[must_use]
    pub const fn new(sample_rate: f64) -> Self {
        Self { sample_rate }
    }

    /// Validate `sample_rate` and convert it to an integer stride in
    /// `1..=i32::MAX`.
    ///
    /// # Errors
    ///
    /// Returns [`WallTimeError::InvalidSampleRate`] when
    /// `sample_rate` is not finite, is outside `(0.0, 1.0]`, or has a stride
    /// above `i32::MAX`. The stride is `1 / sample_rate`, rounded to the nearest
    /// integer.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "stride is validated finite and within 1.0..=f64::from(i32::MAX)"
    )]
    fn validated_sample_every(self) -> Result<u32, WallTimeError> {
        let rate = self.sample_rate;
        if !rate.is_finite() || rate <= 0.0 || rate > 1.0 {
            return Err(WallTimeError::InvalidSampleRate(rate));
        }
        let max_stride = f64::from(i32::MAX);
        let stride = (1.0 / rate).round();
        if !stride.is_finite() || stride < 1.0 || stride > max_stride {
            return Err(WallTimeError::InvalidSampleRate(rate));
        }
        Ok(stride as u32)
    }
}

impl Default for WallTimeOptions {
    fn default() -> Self {
        Self {
            sample_rate: Self::DEFAULT_SAMPLE_RATE,
        }
    }
}

/// Binding suffixes appended to `cov_fn_name` by the wall-time helpers.
const WALL_TIME_BINDING_SUFFIXES: [&str; 23] = [
    "_O", "_wt", "_st", "_now", "_P", "_push", "_pop", "_clz", "_rec", "_ts", "_te", "_tr", "_as",
    "_ap", "_aw", "_ar", "_ac", "_ae", "_isp", "_cd", "_t", "_r", "_x",
];

/// Wall-time sampling as an extension: it wraps each eligible function body
/// once the host has placed the function counter, and it inserts the helpers
/// that the wrappers call.
pub struct WallTimePass<'a> {
    /// Integer sampling stride (`1` samples every call, `100` samples 1 in 100).
    sample_every: u32,
    /// The helper names. `None` until the host gives the coverage function
    /// name.
    names: Option<WallTimeNames<'a>>,
    /// The function id of each function body the traverse is in. `None` for a
    /// function with no counter.
    frames: Vec<Option<usize>>,
    /// The function id of each arrow whose body the traverse left but whose
    /// concise body is not yet a `return`.
    pending_arrows: Vec<Option<usize>>,
}

impl WallTimePass<'_> {
    /// # Errors
    ///
    /// Returns [`WallTimeError::InvalidSampleRate`] when the sample
    /// rate of `options` is invalid.
    pub fn new(options: WallTimeOptions) -> Result<Self, WallTimeError> {
        Ok(Self {
            sample_every: options.validated_sample_every()?,
            names: None,
            frames: Vec::new(),
            pending_arrows: Vec::new(),
        })
    }
}

impl<'a> InstrumentExtension<'a> for WallTimePass<'a> {
    fn reserved_binding_suffixes(&self) -> &'static [&'static str] {
        &WALL_TIME_BINDING_SUFFIXES
    }

    fn begin(&mut self, allocator: &'a Allocator, site: &TransformSite<'_>) {
        self.names = Some(WallTimeNames::new(allocator, site.coverage_function));
    }

    fn enter_function_body(&mut self, function_id: Option<usize>) {
        self.frames.push(function_id);
    }

    fn exit_function_body(
        &mut self,
        body: &mut FunctionBody<'a>,
        ctx: &mut TraverseCtx<'a, CoverageState>,
    ) {
        let Some(names) = self.names else { return };
        let fn_id = self.frames.pop().flatten();
        match ctx.parent() {
            // The wrap of an arrow waits until the kernel has turned a
            // concise body into a `return`. The push is unconditional, so it
            // stays balanced with the pop on the way out of the arrow.
            Ancestor::ArrowFunctionExpressionBody(_) => self.pending_arrows.push(fn_id),
            Ancestor::FunctionBody(func) if !*func.generator() => {
                if let Some(fn_id) = fn_id
                    && can_wrap_body(func.params(), body)
                {
                    let timed = TimedBody {
                        fn_id,
                        leading: 1,
                        is_async: *func.r#async(),
                    };
                    wrap_body_with_wall_time(body, timed, names, ctx);
                }
            }
            _ => {}
        }
    }

    fn exit_arrow_function_expression(
        &mut self,
        arrow: &mut ArrowFunctionExpression<'a>,
        ctx: &mut TraverseCtx<'a, CoverageState>,
    ) {
        if let Some(names) = self.names
            && let Some(fn_id) = self.pending_arrows.pop().flatten()
            && let Some(body) = arrow.body.as_function_body_mut()
            && can_wrap_body(&arrow.params, body)
        {
            let timed = TimedBody {
                fn_id,
                leading: 1,
                is_async: arrow.r#async,
            };
            wrap_body_with_wall_time(body, timed, names, ctx);
        }
    }

    /// Inserts the helpers. The wrappers and the helpers have no semantic
    /// data, so the result is `true`.
    fn after_setup(
        &mut self,
        allocator: &'a Allocator,
        program: &mut Program<'a>,
        site: &SetupSite<'_>,
    ) -> bool {
        let inputs = WallTimeHelperInputs {
            site: *site,
            sample_every: self.sample_every,
        };
        insert_wall_time_helpers(allocator, program, &inputs);
        true
    }
}

/// Numeric literal for a function id. Ids are bounded by the number of AST
/// nodes in one file, so the saturating narrowing is unreachable.
fn index_literal<'a>(ctx: &TraverseCtx<'a, CoverageState>, index: usize) -> Expression<'a> {
    let index = f64::from(u32::try_from(index).unwrap_or(u32::MAX));
    Expression::new_numeric_literal(SPAN, index, None, ctx)
}

/// Placeholder expression for `mem::replace`, never reachable in the output.
fn dummy_expr<'a>(ctx: &TraverseCtx<'a, CoverageState>) -> Expression<'a> {
    Expression::new_numeric_literal(SPAN, 0.0, None, ctx)
}

/// Arena-interned names of the wall-time helpers of one file.
#[derive(Clone, Copy)]
struct WallTimeNames<'a> {
    /// `${cov_fn_name}_cd`: per-function `Int32Array` countdown.
    countdown: &'a str,
    /// `${cov_fn_name}_ts`: sync sample entry.
    sync_start: &'a str,
    /// `${cov_fn_name}_te`: sync sample exit.
    sync_end: &'a str,
    /// `${cov_fn_name}_tr`: sync return of a `Promise`.
    sync_settle: &'a str,
    /// `${cov_fn_name}_as`: async sample entry.
    async_start: &'a str,
    /// `${cov_fn_name}_ap`: async pause before `await`.
    async_pause: &'a str,
    /// `${cov_fn_name}_ar`: async resume after `await`.
    async_resume: &'a str,
    /// `${cov_fn_name}_ac`: async resume in `catch` / `finally`.
    async_catch_resume: &'a str,
    /// `${cov_fn_name}_ae`: async sample exit.
    async_end: &'a str,
    /// `${cov_fn_name}_aw`: async pause before the `await` of a returned value.
    async_return: &'a str,
    /// `${cov_fn_name}_isp`: thenable predicate for async returns. It is false
    /// for a `then` getter, because the `await` and the `return` can both read it.
    is_thenable: &'a str,
    /// `${cov_fn_name}_t`: per-call timing local.
    local: &'a str,
    /// `${cov_fn_name}_r`: return-value local.
    ret_local: &'a str,
    /// `${cov_fn_name}_x`: label that a sampled async `return` leaves.
    exit_label: &'a str,
}

impl<'a> WallTimeNames<'a> {
    fn new(allocator: &'a Allocator, cov_fn_name: &str) -> Self {
        Self {
            countdown: allocator.alloc_str(&format!("{cov_fn_name}_cd")),
            sync_start: allocator.alloc_str(&format!("{cov_fn_name}_ts")),
            sync_end: allocator.alloc_str(&format!("{cov_fn_name}_te")),
            sync_settle: allocator.alloc_str(&format!("{cov_fn_name}_tr")),
            async_start: allocator.alloc_str(&format!("{cov_fn_name}_as")),
            async_pause: allocator.alloc_str(&format!("{cov_fn_name}_ap")),
            async_resume: allocator.alloc_str(&format!("{cov_fn_name}_ar")),
            async_catch_resume: allocator.alloc_str(&format!("{cov_fn_name}_ac")),
            async_end: allocator.alloc_str(&format!("{cov_fn_name}_ae")),
            async_return: allocator.alloc_str(&format!("{cov_fn_name}_aw")),
            is_thenable: allocator.alloc_str(&format!("{cov_fn_name}_isp")),
            local: allocator.alloc_str(&format!("{cov_fn_name}_t")),
            ret_local: allocator.alloc_str(&format!("{cov_fn_name}_r")),
            exit_label: allocator.alloc_str(&format!("{cov_fn_name}_x")),
        }
    }
}

/// The body to wrap with wall-time instrumentation.
#[derive(Clone, Copy)]
struct TimedBody {
    /// The `fnMap` id of the function.
    fn_id: usize,
    /// Number of leading statements to keep outside the `try` (the function counter).
    leading: usize,
    /// Whether the function is `async`.
    is_async: bool,
}

/// Wrap `body` in `try { .. } finally { .. }` with inline sampling and
/// self/total wall-time tracking.
fn wrap_body_with_wall_time<'a>(
    body: &mut FunctionBody<'a>,
    timed: TimedBody,
    names: WallTimeNames<'a>,
    ctx: &mut TraverseCtx<'a, CoverageState>,
) {
    let TimedBody {
        fn_id,
        leading,
        is_async,
    } = timed;
    let leading = leading.min(body.statements.len());

    let track_self = if is_async {
        !has_implicit_async_suspension(&body.statements[leading..])
    } else {
        true
    };

    let has_exit = if is_async {
        let mut rewriter = AsyncBodyRewriter {
            track_self,
            in_finalizer: false,
            has_exit: false,
            names,
            ctx,
        };
        for stmt in body.statements.iter_mut().skip(leading) {
            rewriter.visit_statement(stmt);
        }
        rewriter.has_exit
    } else {
        let mut rewriter = SyncBodyRewriter {
            fn_id,
            finally_depth: 0,
            names,
            ctx,
        };
        rewriter.visit_scope(&mut body.statements[leading..]);
        false
    };

    let mut outer = ArenaVec::new_in(ctx);
    let mut inner = ArenaVec::new_in(ctx);
    for (index, stmt) in body.statements.drain(..).enumerate() {
        if index < leading {
            outer.push(stmt);
        } else {
            inner.push(stmt);
        }
    }
    if has_exit {
        inner = build_async_exit(inner, names, ctx);
    }

    let start_expr = if is_async {
        async_start_expression(fn_id, track_self, names, ctx)
    } else {
        sync_start_expression(fn_id, names, ctx)
    };
    let declarator = VariableDeclarator::new(
        SPAN,
        BindingPattern::new_binding_identifier(SPAN, names.local, ctx),
        None,
        Some(start_expr),
        false,
        ctx,
    );
    outer.push(Statement::new_variable_declaration(
        SPAN,
        VariableDeclarationKind::Let,
        vec_of(ctx, [declarator]),
        false,
        ctx,
    ));

    let end_expr = if is_async {
        async_end_expression(fn_id, names, ctx)
    } else {
        sync_end_expression(fn_id, names, ctx)
    };
    let end_stmt = Statement::new_expression_statement(SPAN, end_expr, ctx);

    let try_scope = ctx.create_child_scope_of_current(ScopeFlags::empty());
    let finally_scope = ctx.create_child_scope_of_current(ScopeFlags::empty());
    let block = BlockStatement::boxed_with_scope_id(SPAN, inner, try_scope, ctx);
    let finalizer =
        BlockStatement::boxed_with_scope_id(SPAN, vec_of(ctx, [end_stmt]), finally_scope, ctx);
    outer.push(Statement::new_try_statement(
        SPAN,
        block,
        None,
        Some(finalizer),
        ctx,
    ));
    body.statements = outer;
}

/// Whether [`wrap_body_with_wall_time`] preserves the scoping semantics of `body`.
///
/// Returns `false` when a top-level function declaration in `body` shares a
/// name with a parameter, a `var` binding in the body, another top-level
/// function declaration, or a nested block function declaration (sloppy Annex B
/// hoisting), or when the body also contains a direct `eval(...)` call. Inside
/// a `try` block those declarations become block-scoped and would change
/// runtime bindings or fail strict-mode parsing.
fn can_wrap_body<'a>(params: &FormalParameters<'a>, body: &FunctionBody<'a>) -> bool {
    let functions = body_function_names(&body.statements);
    if functions.is_empty() {
        return true;
    }
    let mut scanner = BodyScopeScanner::default();
    for pattern in params.iter_bindings() {
        scanner.add_binding(pattern);
    }
    scanner.scan_top_level(&body.statements);
    if scanner.has_direct_eval {
        return false;
    }
    let mut seen: Vec<Ident<'a>> = Vec::with_capacity(functions.len());
    for name in functions {
        if seen.contains(&name)
            || scanner.var_and_param_names.contains(&name)
            || scanner.nested_block_fn_names.contains(&name)
        {
            return false;
        }
        seen.push(name);
    }
    true
}

/// Names of top-level function declarations in `statements`.
fn body_function_names<'a>(statements: &[Statement<'a>]) -> Vec<Ident<'a>> {
    let mut names = Vec::new();
    for stmt in statements {
        let mut stmt = stmt;
        while let Statement::LabeledStatement(labeled) = stmt {
            stmt = &labeled.body;
        }
        if let Statement::FunctionDeclaration(func) = stmt
            && func.body.is_some()
            && let Some(id) = &func.id
        {
            names.push(id.name);
        }
    }
    names
}

/// Scans one function body (ignoring nested functions and classes) for `var`
/// bindings, nested block-scoped function declarations, and direct `eval` calls.
#[derive(Default)]
struct BodyScopeScanner<'a> {
    var_and_param_names: Vec<Ident<'a>>,
    nested_block_fn_names: Vec<Ident<'a>>,
    has_direct_eval: bool,
    depth: usize,
}

impl<'a> BodyScopeScanner<'a> {
    fn add_binding(&mut self, pattern: &BindingPattern<'a>) {
        self.var_and_param_names.extend(
            pattern
                .get_binding_identifiers()
                .into_iter()
                .map(|id| id.name),
        );
    }

    fn scan_top_level(&mut self, statements: &[Statement<'a>]) {
        for stmt in statements {
            self.visit_statement(stmt);
        }
    }
}

impl<'a> Visit<'a> for BodyScopeScanner<'a> {
    fn visit_function(&mut self, it: &Function<'a>, _flags: ScopeFlags) {
        if self.depth > 0
            && it.r#type == FunctionType::FunctionDeclaration
            && it.body.is_some()
            && let Some(id) = &it.id
        {
            self.nested_block_fn_names.push(id.name);
        }
    }

    fn visit_arrow_function_expression(&mut self, _it: &ArrowFunctionExpression<'a>) {}

    fn visit_class(&mut self, _it: &Class<'a>) {}

    fn visit_block_statement(&mut self, it: &BlockStatement<'a>) {
        self.depth += 1;
        oxc_ast_visit::walk::walk_block_statement(self, it);
        self.depth -= 1;
    }

    fn visit_switch_statement(&mut self, it: &SwitchStatement<'a>) {
        self.depth += 1;
        oxc_ast_visit::walk::walk_switch_statement(self, it);
        self.depth -= 1;
    }

    fn visit_if_statement(&mut self, it: &IfStatement<'a>) {
        self.visit_expression(&it.test);
        self.depth += 1;
        self.visit_statement(&it.consequent);
        if let Some(alt) = &it.alternate {
            self.visit_statement(alt);
        }
        self.depth -= 1;
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if let Expression::Identifier(ident) = it.callee.without_parentheses()
            && ident.name == "eval"
        {
            self.has_direct_eval = true;
        }
        oxc_ast_visit::walk::walk_call_expression(self, it);
    }

    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        if it.kind == VariableDeclarationKind::Var {
            for declarator in &it.declarations {
                self.add_binding(&declarator.id);
            }
        }
        oxc_ast_visit::walk::walk_variable_declaration(self, it);
    }
}

/// Whether `statements` contain `for await` or `await using` at the current
/// function level (excluding nested functions and classes).
fn has_implicit_async_suspension(statements: &[Statement<'_>]) -> bool {
    let mut finder = ImplicitAsyncSuspensionFinder { found: false };
    for stmt in statements {
        finder.visit_statement(stmt);
        if finder.found {
            break;
        }
    }
    finder.found
}

struct ImplicitAsyncSuspensionFinder {
    found: bool,
}

impl<'a> Visit<'a> for ImplicitAsyncSuspensionFinder {
    fn visit_function(&mut self, _it: &Function<'a>, _flags: ScopeFlags) {}

    fn visit_arrow_function_expression(&mut self, _it: &ArrowFunctionExpression<'a>) {}

    fn visit_class(&mut self, _it: &Class<'a>) {}

    fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
        if it.r#await {
            self.found = true;
            return;
        }
        oxc_ast_visit::walk::walk_for_of_statement(self, it);
    }

    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        if it.kind == VariableDeclarationKind::AwaitUsing {
            self.found = true;
            return;
        }
        oxc_ast_visit::walk::walk_variable_declaration(self, it);
    }
}

/// Whether the head of a loop declares a resource, which each iteration
/// disposes.
fn head_declares_resource(left: &ForStatementLeft<'_>) -> bool {
    matches!(left, ForStatementLeft::VariableDeclaration(decl) if is_resource(decl.kind))
}

const fn is_resource(kind: VariableDeclarationKind) -> bool {
    matches!(
        kind,
        VariableDeclarationKind::Using | VariableDeclarationKind::AwaitUsing
    )
}

/// True when `expr` statically cannot evaluate to a `Promise` (or, when
/// `is_async` is true, a thenable).
///
/// The check looks through TypeScript type syntax. An anonymous function in
/// `return (() => {}) as T` must stay in the `return`: a variable gives its name
/// to the function when a later step removes the type.
fn cannot_be_promise(expr: &Expression<'_>, is_async: bool) -> bool {
    match expr.get_inner_expression() {
        Expression::NumericLiteral(_)
        | Expression::StringLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::BigIntLiteral(_)
        | Expression::RegExpLiteral(_)
        | Expression::TemplateLiteral(_)
        | Expression::BinaryExpression(_)
        | Expression::UnaryExpression(_)
        | Expression::UpdateExpression(_)
        | Expression::ArrayExpression(_)
        | Expression::ArrowFunctionExpression(_)
        | Expression::FunctionExpression(_) => true,
        // A class with a static `then` method is a thenable. Only a class without
        // a name takes the name of a variable.
        Expression::ClassExpression(class) => !is_async || class.id.is_none(),
        // A plain object literal is never `instanceof Promise`, though it can
        // define a `then` method and act as a thenable in an `async` function.
        Expression::ObjectExpression(_) => !is_async,
        // `await` unwraps any Promise or thenable.
        Expression::AwaitExpression(_) => is_async,
        _ => false,
    }
}

/// `cd ? (--cd[id] > 0 ? -1 : ts(id)) : -1`.
fn sync_start_expression<'a>(
    fn_id: usize,
    names: WallTimeNames<'a>,
    ctx: &TraverseCtx<'a, CoverageState>,
) -> Expression<'a> {
    let slot = MemberExpression::new_computed_member_expression(
        SPAN,
        Expression::new_identifier(SPAN, names.countdown, ctx),
        index_literal(ctx, fn_id),
        false,
        ctx,
    );
    let decrement = Expression::new_update_expression(
        SPAN,
        UpdateOperator::Decrement,
        true,
        SimpleAssignmentTarget::from(slot),
        ctx,
    );
    let test = Expression::new_binary_expression(
        SPAN,
        decrement,
        BinaryOperator::GreaterThan,
        index_literal(ctx, 0),
        ctx,
    );
    let start = call(
        names.sync_start,
        vec_of(ctx, [index_literal(ctx, fn_id)]),
        ctx,
    );
    let inner = Expression::new_conditional_expression(SPAN, test, minus_one(ctx), start, ctx);
    Expression::new_conditional_expression(
        SPAN,
        Expression::new_identifier(SPAN, names.countdown, ctx),
        inner,
        minus_one(ctx),
        ctx,
    )
}

/// `t < 0 || te(id, t)`.
fn sync_end_expression<'a>(
    fn_id: usize,
    names: WallTimeNames<'a>,
    ctx: &TraverseCtx<'a, CoverageState>,
) -> Expression<'a> {
    let test = Expression::new_binary_expression(
        SPAN,
        Expression::new_identifier(SPAN, names.local, ctx),
        BinaryOperator::LessThan,
        index_literal(ctx, 0),
        ctx,
    );
    let end = call(
        names.sync_end,
        vec_of(
            ctx,
            [
                index_literal(ctx, fn_id),
                Expression::new_identifier(SPAN, names.local, ctx),
            ],
        ),
        ctx,
    );
    Expression::new_logical_expression(SPAN, test, LogicalOperator::Or, end, ctx)
}

/// `cd ? (--cd[id] > 0 ? null : as(id, trackSelf)) : null`.
fn async_start_expression<'a>(
    fn_id: usize,
    track_self: bool,
    names: WallTimeNames<'a>,
    ctx: &TraverseCtx<'a, CoverageState>,
) -> Expression<'a> {
    let slot = MemberExpression::new_computed_member_expression(
        SPAN,
        Expression::new_identifier(SPAN, names.countdown, ctx),
        index_literal(ctx, fn_id),
        false,
        ctx,
    );
    let decrement = Expression::new_update_expression(
        SPAN,
        UpdateOperator::Decrement,
        true,
        SimpleAssignmentTarget::from(slot),
        ctx,
    );
    let test = Expression::new_binary_expression(
        SPAN,
        decrement,
        BinaryOperator::GreaterThan,
        index_literal(ctx, 0),
        ctx,
    );
    let start = call(
        names.async_start,
        vec_of(
            ctx,
            [
                index_literal(ctx, fn_id),
                index_literal(ctx, usize::from(track_self)),
            ],
        ),
        ctx,
    );
    let inner = Expression::new_conditional_expression(
        SPAN,
        test,
        Expression::new_null_literal(SPAN, ctx),
        start,
        ctx,
    );
    Expression::new_conditional_expression(
        SPAN,
        Expression::new_identifier(SPAN, names.countdown, ctx),
        inner,
        Expression::new_null_literal(SPAN, ctx),
        ctx,
    )
}

/// `t === null || ae(id, t)`.
fn async_end_expression<'a>(
    fn_id: usize,
    names: WallTimeNames<'a>,
    ctx: &TraverseCtx<'a, CoverageState>,
) -> Expression<'a> {
    let test = Expression::new_binary_expression(
        SPAN,
        Expression::new_identifier(SPAN, names.local, ctx),
        BinaryOperator::StrictEquality,
        Expression::new_null_literal(SPAN, ctx),
        ctx,
    );
    let end = call(
        names.async_end,
        vec_of(
            ctx,
            [
                index_literal(ctx, fn_id),
                Expression::new_identifier(SPAN, names.local, ctx),
            ],
        ),
        ctx,
    );
    Expression::new_logical_expression(SPAN, test, LogicalOperator::Or, end, ctx)
}

/// Rewrites each `return expr` in a synchronous function body that can return a
/// plain `Promise`, so sampled calls measure until settlement. It skips a
/// `return` in the `try` or `catch` block of a statement with a `finally` block,
/// and a `return` that follows a `using` declaration in the same scope.
/// The settle helper returns the promise of its `then` call, so a rejection that
/// no caller handles stays unhandled.
struct SyncBodyRewriter<'c, 'a> {
    fn_id: usize,
    finally_depth: usize,
    names: WallTimeNames<'a>,
    ctx: &'c mut TraverseCtx<'a, CoverageState>,
}

impl<'a> SyncBodyRewriter<'_, 'a> {
    /// Visits the statements of one scope. A `using` declaration has an effect
    /// only on the statements after it.
    fn visit_scope(&mut self, statements: &mut [Statement<'a>]) {
        let depth = self.finally_depth;
        for stmt in statements {
            if matches!(stmt, Statement::VariableDeclaration(decl) if is_resource(decl.kind)) {
                self.finally_depth += 1;
            }
            self.visit_statement(stmt);
        }
        self.finally_depth = depth;
    }
}

impl<'a> VisitMut<'a> for SyncBodyRewriter<'_, 'a> {
    fn visit_function(&mut self, _it: &mut Function<'a>, _flags: ScopeFlags) {}

    fn visit_arrow_function_expression(&mut self, _it: &mut ArrowFunctionExpression<'a>) {}

    fn visit_class(&mut self, _it: &mut Class<'a>) {}

    fn visit_statements(&mut self, it: &mut ArenaVec<'a, Statement<'a>>) {
        self.visit_scope(it);
    }

    fn visit_switch_statement(&mut self, it: &mut SwitchStatement<'a>) {
        self.visit_expression(&mut it.discriminant);
        let depth = self.finally_depth;
        for case in &mut it.cases {
            if let Some(test) = &mut case.test {
                self.visit_expression(test);
            }
            for stmt in &mut case.consequent {
                if matches!(stmt, Statement::VariableDeclaration(decl) if is_resource(decl.kind)) {
                    self.finally_depth += 1;
                }
                self.visit_statement(stmt);
            }
        }
        self.finally_depth = depth;
    }

    fn visit_for_statement(&mut self, it: &mut ForStatement<'a>) {
        let depth = usize::from(matches!(
            &it.init,
            Some(ForStatementInit::VariableDeclaration(decl)) if is_resource(decl.kind)
        ));
        self.finally_depth += depth;
        walk_mut::walk_for_statement(self, it);
        self.finally_depth -= depth;
    }

    fn visit_for_of_statement(&mut self, it: &mut ForOfStatement<'a>) {
        let depth = usize::from(head_declares_resource(&it.left));
        self.finally_depth += depth;
        walk_mut::walk_for_of_statement(self, it);
        self.finally_depth -= depth;
    }

    fn visit_try_statement(&mut self, it: &mut TryStatement<'a>) {
        let has_finalizer = it.finalizer.is_some();
        if has_finalizer {
            self.finally_depth += 1;
        }
        self.visit_block_statement(&mut it.block);
        if let Some(handler) = &mut it.handler {
            walk_mut::walk_catch_clause(self, handler);
        }
        if has_finalizer {
            self.finally_depth -= 1;
        }
        if let Some(finalizer) = &mut it.finalizer {
            self.visit_block_statement(finalizer);
        }
    }

    fn visit_statement(&mut self, it: &mut Statement<'a>) {
        if let Statement::ReturnStatement(ret) = it {
            if self.finally_depth > 0
                || ret
                    .argument
                    .as_ref()
                    .is_none_or(|arg| cannot_be_promise(arg, false))
            {
                return;
            }
            if let Some(arg) = ret.argument.take() {
                *it = build_sync_promise_return_stmt(self.fn_id, arg, self.names, self.ctx);
            }
            return;
        }
        walk_mut::walk_statement(self, it);
    }
}

/// Build for `return expr` in a sync function (when `finally_depth == 0`):
/// - For `this` (always side-effect-free):
///   `return cov_t < 0 ? this : cov_tr(id, cov_t, this, cov_t = -1);`
/// - For any other expression (evaluated strictly once):
///   `{ let cov_r = expr; return cov_t < 0 ? cov_r : cov_tr(id, cov_t, cov_r, cov_t = -1); }`
fn build_sync_promise_return_stmt<'a>(
    fn_id: usize,
    arg: Expression<'a>,
    names: WallTimeNames<'a>,
    ctx: &mut TraverseCtx<'a, CoverageState>,
) -> Statement<'a> {
    let unsampled = Expression::new_binary_expression(
        SPAN,
        Expression::new_identifier(SPAN, names.local, ctx),
        BinaryOperator::LessThan,
        index_literal(ctx, 0),
        ctx,
    );
    let clear = Expression::new_assignment_expression(
        SPAN,
        AssignmentOperator::Assign,
        AssignmentTarget::new_assignment_target_identifier(SPAN, names.local, ctx),
        minus_one(ctx),
        ctx,
    );

    if matches!(arg, Expression::ThisExpression(_)) {
        let settle_call = call(
            names.sync_settle,
            vec_of(
                ctx,
                [
                    index_literal(ctx, fn_id),
                    Expression::new_identifier(SPAN, names.local, ctx),
                    Expression::new_this_expression(SPAN, ctx),
                    clear,
                ],
            ),
            ctx,
        );
        let cond = Expression::new_conditional_expression(
            SPAN,
            unsampled,
            Expression::new_this_expression(SPAN, ctx),
            settle_call,
            ctx,
        );
        return Statement::new_return_statement(SPAN, Some(cond), ctx);
    }

    let decl = VariableDeclarator::new(
        SPAN,
        BindingPattern::new_binding_identifier(SPAN, names.ret_local, ctx),
        None,
        Some(arg),
        false,
        ctx,
    );
    let let_stmt = Statement::new_variable_declaration(
        SPAN,
        VariableDeclarationKind::Let,
        vec_of(ctx, [decl]),
        false,
        ctx,
    );
    let settle_call = call(
        names.sync_settle,
        vec_of(
            ctx,
            [
                index_literal(ctx, fn_id),
                Expression::new_identifier(SPAN, names.local, ctx),
                Expression::new_identifier(SPAN, names.ret_local, ctx),
                clear,
            ],
        ),
        ctx,
    );
    let cond = Expression::new_conditional_expression(
        SPAN,
        unsampled,
        Expression::new_identifier(SPAN, names.ret_local, ctx),
        settle_call,
        ctx,
    );
    let ret_stmt = Statement::new_return_statement(SPAN, Some(cond), ctx);
    let block_scope = ctx.create_child_scope_of_current(ScopeFlags::empty());
    Statement::new_block_statement_with_scope_id(
        SPAN,
        vec_of(ctx, [let_stmt, ret_stmt]),
        block_scope,
        ctx,
    )
}

/// Rewrite `await`, `return`, `catch`, and `finally` inside an `async` body
/// (without descending into nested function bodies or class member bodies).
struct AsyncBodyRewriter<'c, 'a> {
    track_self: bool,
    /// Whether the visitor is in the `finally` block of a user `try`.
    in_finalizer: bool,
    /// Whether a `return` leaves the label of [`build_async_exit`].
    has_exit: bool,
    names: WallTimeNames<'a>,
    ctx: &'c mut TraverseCtx<'a, CoverageState>,
}

impl<'a> VisitMut<'a> for AsyncBodyRewriter<'_, 'a> {
    fn visit_function(&mut self, _it: &mut Function<'a>, _flags: ScopeFlags) {}

    fn visit_arrow_function_expression(&mut self, _it: &mut ArrowFunctionExpression<'a>) {}

    fn visit_class(&mut self, it: &mut Class<'a>) {
        // Class decorators, `extends` heritage, member decorators, and computed
        // member keys evaluate in the enclosing async function, so any `await`
        // there must pause and resume this function's frame. Method bodies,
        // field initializers, and static blocks execute in their own scopes.
        for decorator in &mut it.decorators {
            self.visit_expression(&mut decorator.expression);
        }
        if let Some(heritage) = &mut it.heritage {
            self.visit_class_heritage(heritage);
        }
        for element in &mut it.body.body {
            match element {
                ClassElement::MethodDefinition(method) => {
                    for decorator in &mut method.decorators {
                        self.visit_expression(&mut decorator.expression);
                    }
                    if method.key.is_computed() {
                        self.visit_property_key(&mut method.key);
                    }
                }
                ClassElement::PropertyDefinition(prop) => {
                    for decorator in &mut prop.decorators {
                        self.visit_expression(&mut decorator.expression);
                    }
                    if prop.key.is_computed() {
                        self.visit_property_key(&mut prop.key);
                    }
                }
                ClassElement::AccessorProperty(prop) => {
                    for decorator in &mut prop.decorators {
                        self.visit_expression(&mut decorator.expression);
                    }
                    if prop.key.is_computed() {
                        self.visit_property_key(&mut prop.key);
                    }
                }
                ClassElement::StaticBlock(_) | ClassElement::TSIndexSignature(_) => {}
            }
        }
    }

    fn visit_try_statement(&mut self, it: &mut TryStatement<'a>) {
        self.visit_block_statement(&mut it.block);
        if let Some(handler) = &mut it.handler {
            walk_mut::walk_catch_clause(self, handler);
            if self.track_self {
                let resume = build_async_catch_resume_stmt(self.names, self.ctx);
                handler.body.body.insert(0, resume);
            }
        }
        if let Some(finalizer) = &mut it.finalizer {
            let outer = mem::replace(&mut self.in_finalizer, true);
            self.visit_block_statement(finalizer);
            self.in_finalizer = outer;
            if self.track_self {
                let resume = build_async_catch_resume_stmt(self.names, self.ctx);
                finalizer.body.insert(0, resume);
            }
        }
    }

    fn visit_expression(&mut self, it: &mut Expression<'a>) {
        if self.track_self && matches!(it, Expression::AwaitExpression(_)) {
            walk_mut::walk_expression(self, it);
            let orig = mem::replace(it, dummy_expr(self.ctx));
            if let Expression::AwaitExpression(mut await_expr) = orig {
                let arg = mem::replace(&mut await_expr.argument, dummy_expr(self.ctx));
                let paused = call(
                    self.names.async_pause,
                    vec_of(
                        self.ctx,
                        [
                            Expression::new_identifier(SPAN, self.names.local, self.ctx),
                            arg,
                        ],
                    ),
                    self.ctx,
                );
                await_expr.argument = paused;
                *it = call(
                    self.names.async_resume,
                    vec_of(
                        self.ctx,
                        [
                            Expression::new_identifier(SPAN, self.names.local, self.ctx),
                            Expression::AwaitExpression(await_expr),
                        ],
                    ),
                    self.ctx,
                );
            }
            return;
        }
        walk_mut::walk_expression(self, it);
    }

    fn visit_statement(&mut self, it: &mut Statement<'a>) {
        if let Statement::ReturnStatement(ret) = it {
            // A `finally` block can run while an earlier `return` waits to leave
            // the label. A second write to the value local would replace the
            // value of that `return`, so a `finally` block keeps its own.
            let skip_wrap = self.in_finalizer
                || ret
                    .argument
                    .as_ref()
                    .is_none_or(|arg| cannot_be_promise(arg, true));
            if let Some(arg) = &mut ret.argument {
                self.visit_expression(arg);
            }
            if skip_wrap {
                return;
            }
            if let Some(arg) = ret.argument.take() {
                *it = build_async_return_block(arg, self.names, self.ctx);
                self.has_exit = true;
            }
            return;
        }
        walk_mut::walk_statement(self, it);
    }
}

/// `if (cov_t !== null) cov_ac(cov_t);`
fn build_async_catch_resume_stmt<'a>(
    names: WallTimeNames<'a>,
    ctx: &TraverseCtx<'a, CoverageState>,
) -> Statement<'a> {
    let cond = Expression::new_binary_expression(
        SPAN,
        Expression::new_identifier(SPAN, names.local, ctx),
        BinaryOperator::StrictInequality,
        Expression::new_null_literal(SPAN, ctx),
        ctx,
    );
    let resume = Statement::new_expression_statement(
        SPAN,
        call(
            names.async_catch_resume,
            vec_of(ctx, [Expression::new_identifier(SPAN, names.local, ctx)]),
            ctx,
        ),
        ctx,
    );
    Statement::new_if_statement(SPAN, cond, resume, None, ctx)
}

/// Build for `return expr` in an `async` function:
/// ```js
/// {
///   cov_r = arg;
///   if (cov_t !== null && cov_isp(cov_r)) break cov_x;
///   return cov_r;
/// }
/// ```
fn build_async_return_block<'a>(
    arg: Expression<'a>,
    names: WallTimeNames<'a>,
    ctx: &mut TraverseCtx<'a, CoverageState>,
) -> Statement<'a> {
    let assign = Statement::new_expression_statement(
        SPAN,
        Expression::new_assignment_expression(
            SPAN,
            AssignmentOperator::Assign,
            AssignmentTarget::new_assignment_target_identifier(SPAN, names.ret_local, ctx),
            arg,
            ctx,
        ),
        ctx,
    );
    let is_sampled = Expression::new_binary_expression(
        SPAN,
        Expression::new_identifier(SPAN, names.local, ctx),
        BinaryOperator::StrictInequality,
        Expression::new_null_literal(SPAN, ctx),
        ctx,
    );
    let is_thenable = call(
        names.is_thenable,
        vec_of(
            ctx,
            [Expression::new_identifier(SPAN, names.ret_local, ctx)],
        ),
        ctx,
    );
    let cond = Expression::new_logical_expression(
        SPAN,
        is_sampled,
        LogicalOperator::And,
        is_thenable,
        ctx,
    );
    let exit = Statement::new_break_statement(
        SPAN,
        Some(LabelIdentifier::new(SPAN, names.exit_label, ctx)),
        ctx,
    );
    let if_stmt = Statement::new_if_statement(SPAN, cond, exit, None, ctx);
    let return_stmt = Statement::new_return_statement(
        SPAN,
        Some(Expression::new_identifier(SPAN, names.ret_local, ctx)),
        ctx,
    );

    let block_scope = ctx.create_child_scope_of_current(ScopeFlags::empty());
    Statement::new_block_statement_with_scope_id(
        SPAN,
        vec_of(ctx, [assign, if_stmt, return_stmt]),
        block_scope,
        ctx,
    )
}

/// Build the body of an `async` function that has a [`build_async_return_block`]:
/// ```js
/// let cov_r;
/// cov_x: {
///   ...statements;
///   return;
/// }
/// return await cov_aw(cov_t, cov_r);
/// ```
///
/// The `break` runs the same cleanup in the same order as the `return` of the
/// user: `finally` blocks, iterators and `using` resources. The `await` comes
/// after that cleanup and outside each user `catch`. The `return` at the end of
/// the block keeps a body that reaches its end away from the `await`.
fn build_async_exit<'a>(
    mut statements: ArenaVec<'a, Statement<'a>>,
    names: WallTimeNames<'a>,
    ctx: &mut TraverseCtx<'a, CoverageState>,
) -> ArenaVec<'a, Statement<'a>> {
    let declarator = VariableDeclarator::new(
        SPAN,
        BindingPattern::new_binding_identifier(SPAN, names.ret_local, ctx),
        None,
        None,
        false,
        ctx,
    );
    let value = Statement::new_variable_declaration(
        SPAN,
        VariableDeclarationKind::Let,
        vec_of(ctx, [declarator]),
        false,
        ctx,
    );

    statements.push(Statement::new_return_statement(SPAN, None, ctx));
    let block_scope = ctx.create_child_scope_of_current(ScopeFlags::empty());
    let block = Statement::new_block_statement_with_scope_id(SPAN, statements, block_scope, ctx);
    let labeled = Statement::new_labeled_statement(
        SPAN,
        LabelIdentifier::new(SPAN, names.exit_label, ctx),
        block,
        ctx,
    );

    let paused = call(
        names.async_return,
        vec_of(
            ctx,
            [
                Expression::new_identifier(SPAN, names.local, ctx),
                Expression::new_identifier(SPAN, names.ret_local, ctx),
            ],
        ),
        ctx,
    );
    let await_return = Statement::new_return_statement(
        SPAN,
        Some(Expression::new_await_expression(SPAN, paused, ctx)),
        ctx,
    );
    vec_of(ctx, [value, labeled, await_return])
}

fn minus_one<'a>(ctx: &TraverseCtx<'a, CoverageState>) -> Expression<'a> {
    Expression::new_unary_expression(
        SPAN,
        UnaryOperator::UnaryNegation,
        index_literal(ctx, 1),
        ctx,
    )
}

fn call<'a>(
    callee: &'a str,
    args: ArenaVec<'a, Expression<'a>>,
    ctx: &TraverseCtx<'a, CoverageState>,
) -> Expression<'a> {
    let mut arguments = ArenaVec::new_in(ctx);
    arguments.extend(args.into_iter().map(Argument::from));
    Expression::new_call_expression(
        SPAN,
        Expression::new_identifier(SPAN, callee, ctx),
        None,
        arguments,
        false,
        ctx,
    )
}

fn vec_of<'a, T, const N: usize>(
    ctx: &TraverseCtx<'a, CoverageState>,
    items: [T; N],
) -> ArenaVec<'a, T> {
    let mut out = ArenaVec::with_capacity_in(N, ctx);
    out.extend(items);
    out
}

/// Inputs to [`insert_wall_time_helpers`].
#[derive(Clone, Copy)]
struct WallTimeHelperInputs<'a> {
    /// The values of the coverage setup that the helpers name.
    site: SetupSite<'a>,
    /// Integer sampling stride (`1` samples every call, `100` samples 1 in 100).
    sample_every: u32,
}

/// Insert the wall-time helpers into `program.body` after the coverage setup.
///
/// The helpers are fixed text apart from the interpolated names and values,
/// so the function parses that text into the arena of the program. It then
/// clears every span, because a helper node has no position in the source of
/// the program and must get no source-map segment. It also gives every node an
/// id of `program`. The ids of the second parse are equal to ids of the
/// program, and the printer would print a comment of the source at the helper
/// node with the same id.
///
/// The helpers get the global object from [`SetupSite::global_object`]. The
/// text reads it only in an ordinary function that it calls without a receiver.
///
/// The function registers no scope, symbol or reference for the helpers.
fn insert_wall_time_helpers<'a>(
    allocator: &'a Allocator,
    program: &mut Program<'a>,
    inputs: &WallTimeHelperInputs<'_>,
) {
    if inputs.site.function_count == 0 {
        return;
    }
    let global = inputs
        .site
        .global_object(&AstBuilder::from_program(allocator, program));
    let source = allocator.alloc_str(&wall_time_helper_source(inputs));
    let mut parsed = Parser::new(allocator, source, SourceType::cjs()).parse();
    debug_assert!(
        !parsed.diagnostics.has_errors(),
        "the wall-time helper text parses"
    );
    SpanEraser.visit_program(&mut parsed.program);
    GlobalObjectWriter {
        allocator,
        global: &global,
    }
    .visit_program(&mut parsed.program);
    let mut ids = NodeIdWriter(program.next_node_id);
    for statement in &parsed.program.body {
        ids.visit_statement(statement);
    }
    let index = inputs.site.index.min(program.body.len());
    let mut rest = program.body.split_off(index);
    program.body.extend(parsed.program.body);
    program.body.append(&mut rest);
}

/// Sets every span to the empty span.
struct SpanEraser;

impl VisitMut<'_> for SpanEraser {
    fn visit_span(&mut self, it: &mut Span) {
        *it = SPAN;
    }
}

/// Gives every node the next id of a program.
struct NodeIdWriter<'a>(NodeIdCounter<'a>);

impl<'a> Visit<'a> for NodeIdWriter<'_> {
    fn enter_node(&mut self, kind: AstKind<'a>) {
        kind.set_node_id(self.0.next_id());
    }
}

/// The name that the helper text uses for the global object.
/// [`GlobalObjectWriter`] replaces each identifier with this name.
const GLOBAL_OBJECT: &str = "__global_object__";

/// Replaces each [`GLOBAL_OBJECT`] identifier with a copy of `global`.
struct GlobalObjectWriter<'a, 'g> {
    allocator: &'a Allocator,
    global: &'g Expression<'a>,
}

impl<'a> VisitMut<'a> for GlobalObjectWriter<'a, '_> {
    fn visit_expression(&mut self, it: &mut Expression<'a>) {
        if it.is_specific_id(GLOBAL_OBJECT) {
            *it = self.global.clone_in(self.allocator);
        } else {
            walk_mut::walk_expression(self, it);
        }
    }
}

/// The global wall-time store setup, the shared sync stack, and the timing
/// helpers, as source text.
///
/// The countdown array is initialized last so any hoisted function called
/// during an ES module import cycle sees `undefined` and skips timing cleanly.
/// Each countdown starts at a random value in `1..=sample_every` to avoid
/// phase-locking callers and callees or always sampling the cold first call.
fn wall_time_helper_source(inputs: &WallTimeHelperInputs<'_>) -> String {
    let WallTimeHelperInputs {
        site:
            SetupSite {
                path,
                coverage_hash,
                coverage_function,
                function_count,
                ..
            },
        sample_every,
    } = *inputs;
    let mut text = String::with_capacity(6144);
    let buf = &mut text;
    let path_json = serde_json::Value::from(path).to_string();
    let hash_json = serde_json::Value::from(coverage_hash).to_string();
    let n = function_count;
    let every = sample_every;
    let effective_rate = 1.0 / f64::from(every);
    let rate_json = serde_json::Value::from(effective_rate).to_string();
    let var = WALL_TIME_VARIABLE;
    let p = coverage_function;

    let _ = writeln!(buf, "var {p}_O = ({{}}).constructor;");
    let _ = writeln!(
        buf,
        "var {p}_wt = (function () {{ var g = {GLOBAL_OBJECT}; var store = g.{var}; if (!store) {{ store = g.{var} = {p}_O.create(null); }} var path = {path_json}; var hash = {hash_json}; var e = store[path]; if (!e || e.hash !== hash) {{ e = {{ path: path, hash: hash, sampleRate: {rate_json}, sampleEvery: {every}, f: {{}} }}; store[path] = e; }} return e; }})();"
    );
    let _ = writeln!(
        buf,
        "var {p}_st = (function () {{ var g = {GLOBAL_OBJECT}; var store = g.{var}; var S = g.Symbol; var k = typeof S === 'function' && typeof S.for === 'function' ? S.for('__fallow_wall_time_stack__') : '__fallow_wall_time_stack__'; var st = store[k]; if (!st) {{ var F = g.Float64Array; var c = typeof F === 'function' && F.BYTES_PER_ELEMENT === 8 && F.prototype && typeof F.prototype.set === 'function' ? new F(256) : []; st = {{ c: c, d: 0 }}; if (typeof k === 'string') {{ {p}_O.defineProperty(store, k, {{ value: st, enumerable: false, writable: true, configurable: true }}); }} else {{ store[k] = st; }} }} return st; }})();"
    );
    let _ = writeln!(
        buf,
        "var {p}_now = (function () {{ var g = {GLOBAL_OBJECT}; var perf = g.performance; if (perf && typeof perf.now === 'function') {{ var perfNow = perf.now; return function () {{ return perfNow.call(perf); }}; }} var D = g.Date; if (D && typeof D.now === 'function') {{ var dateNow = D.now; return function () {{ return dateNow.call(D); }}; }} return function () {{ return 0; }}; }})();"
    );
    let _ = writeln!(
        buf,
        "var {p}_P = (function () {{ var g = {GLOBAL_OBJECT}; var P = g.Promise; return typeof P === 'function' && P.prototype && typeof P.prototype.then === 'function' ? P : null; }})();"
    );
    let _ = writeln!(
        buf,
        "function {p}_push() {{ var st = {p}_st; var d = st.d; if (d === st.c.length && typeof st.c.set === 'function') {{ var next = new st.c.constructor(d * 2); next.set(st.c); st.c = next; }} st.c[d] = 0; st.d = d + 1; }}"
    );
    let _ = writeln!(
        buf,
        "function {p}_pop(segStart, now) {{ var seg = now - segStart; if (!(seg >= 0)) {{ seg = 0; }} var st = {p}_st; var d = st.d - 1; if (d < 0) {{ return seg; }} st.d = d; var child = st.c[d]; if (d > 0) {{ st.c[d - 1] += seg; }} var self = seg - child; return self >= 0 ? self : 0; }}"
    );
    let _ = writeln!(
        buf,
        "var {p}_clz = (function () {{ var M = ({GLOBAL_OBJECT}).Math; return M && typeof M.clz32 === 'function' ? M.clz32 : function (v) {{ var n = 32; while (v >= 1) {{ v /= 2; n--; }} return n; }}; }})();"
    );
    let _ = writeln!(
        buf,
        "function {p}_rec(id, total, self) {{ if (!(total >= 0)) {{ total = 0; }} if (!(self >= 0)) {{ self = 0; }} if (self > total) {{ self = total; }} var m = {p}_wt.f; var s = m[id]; if (!s) {{ s = m[id] = {{ samples: 0, totalMs: 0, selfMs: 0, maxTotalMs: 0 }}; }} s.samples++; s.totalMs += total; s.selfMs += self; if (total > s.maxTotalMs) {{ s.maxTotalMs = total; }} var h = s.histogram; if (!h) {{ h = s.histogram = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]; }} h[total < 0.25 ? 0 : total >= 4096 ? 15 : 32 - {p}_clz(total * 4)]++; }}"
    );
    let _ = writeln!(
        buf,
        "function {p}_ts(id) {{ {p}_cd[id] = {every}; {p}_push(); return {p}_now(); }}"
    );
    let _ = writeln!(
        buf,
        "function {p}_te(id, t) {{ var now = {p}_now(); var total = now - t; var self = {p}_pop(t, now); {p}_rec(id, total, self); }}"
    );
    let _ = writeln!(
        buf,
        "function {p}_tr(id, t, v) {{ if ({p}_P && v !== null && typeof v === 'object') {{ try {{ if ({p}_O.getPrototypeOf(v) === {p}_P.prototype && {p}_O.getOwnPropertyNames(v).length === 0 && {p}_O.getOwnPropertySymbols(v).length === 0) {{ var self = 0; var p = {p}_P.prototype.then.call(v, function (r) {{ {p}_rec(id, {p}_now() - t, self); return r; }}, function (e) {{ {p}_rec(id, {p}_now() - t, self); throw e; }}); self = {p}_pop(t, {p}_now()); return p; }} }} catch {{}} }} {p}_te(id, t); return v; }}"
    );
    write_async_helpers(buf, p, every);
    let _ = writeln!(
        buf,
        "var {p}_cd = (function () {{ var g = {GLOBAL_OBJECT}; var I = g.Int32Array; var M = g.Math; var cd = typeof I === 'function' && I.BYTES_PER_ELEMENT === 4 ? new I({n}) : []; var hasRand = M && typeof M.floor === 'function' && typeof M.random === 'function'; for (var i = 0; i < {n}; i++) {{ cd[i] = hasRand ? 1 + M.floor(M.random() * {every}) : 1 + (i % {every}); }} return cd; }})();"
    );
    text
}

/// The helpers that only wrapped `async` functions call. `p` is the name of the
/// coverage function, and `every` is the sampling stride.
fn write_async_helpers(buf: &mut String, p: &str, every: u32) {
    let _ = writeln!(
        buf,
        "function {p}_as(id, trackSelf) {{ {p}_cd[id] = {every}; if (trackSelf) {{ {p}_push(); }} var now = {p}_now(); return {{ s: now, g: now, f: 0, a: !!trackSelf }}; }}"
    );
    let _ = writeln!(
        buf,
        "function {p}_ap(s, v) {{ if (s !== null && s.a) {{ s.f += {p}_pop(s.g, {p}_now()); s.a = false; }} return v; }}"
    );
    // An `await` of a promise can ignore its own or inherited `then`, but a
    // `return` calls it. The resolve function of a new promise also calls it.
    let _ = writeln!(
        buf,
        "function {p}_aw(s, v) {{ {p}_ap(s, v); return {p}_P ? new {p}_P(function (r) {{ r(v); }}) : v; }}"
    );
    let _ = writeln!(
        buf,
        "function {p}_ar(s, v) {{ if (s !== null && !s.a) {{ {p}_push(); s.g = {p}_now(); s.a = true; }} return v; }}"
    );
    let _ = writeln!(
        buf,
        "function {p}_ac(s) {{ if (s !== null && !s.a) {{ {p}_push(); s.g = {p}_now(); s.a = true; }} }}"
    );
    let _ = writeln!(
        buf,
        "function {p}_ae(id, s) {{ var now = {p}_now(); if (s.a) {{ s.f += {p}_pop(s.g, now); s.a = false; }} {p}_rec(id, now - s.s, s.f); }}"
    );
    let _ = writeln!(
        buf,
        "function {p}_isp(v) {{ if (v === null || (typeof v !== 'object' && typeof v !== 'function')) {{ return false; }} try {{ for (var p = v; p !== null; p = {p}_O.getPrototypeOf(p)) {{ var d = {p}_O.getOwnPropertyDescriptor(p, 'then'); if (d) {{ return typeof d.value === 'function'; }} }} }} catch {{}} return false; }}"
    );
}
