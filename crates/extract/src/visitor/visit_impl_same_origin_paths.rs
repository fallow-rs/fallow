//! Same-origin path guard for URL sinks (issue #5541).
//!
//! The guard has three parts:
//!
//! 1. `const url = new URL(value, origin)`, where `origin` is a trusted
//!    origin: a function parameter, a `const` bound to
//!    `new URL(request.url).origin`, or `location.origin`;
//! 2. an `if` without `else` that returns or throws when
//!    `url.origin !== origin || url.pathname.startsWith("//")`;
//! 3. a target that starts with `url.pathname` and adds only `url.search`
//!    and `url.hash`.
//!
//! For an `http:` or `https:` origin, `url.pathname` starts with one `/`, and
//! the `//` check removes a protocol-relative path. The target is then a path
//! on the current origin. Each part is necessary:
//!
//! - without the `//` check, `/.//evil.example` gives the path
//!   `//evil.example`;
//! - with an origin that the caller controls, a non-special scheme has the
//!   origin `"null"`, and its path can start with `/\`, which a browser reads
//!   as `//`;
//! - literal text or a second `url.pathname` after the path can produce `//`.
//!
//! The URL binding must be `const`, and the function may read only its
//! properties. A property assignment or a bare reference (`Object.assign(url,
//! ...)`) can change the path after the guard, so it disables the guard.
//!
//! A helper function can hold the three parts in a `try` block that is its
//! last statement (issue #5714). `new URL` throws on a value such as
//! `http://[`. The `catch` block must return a fixed path or throw, and the
//! `try` statement must have no `finally` block, because a `return` in
//! `finally` replaces the result of the `try` block.
//!
//! Each other exit of a helper returns a fixed path: a string literal, a
//! React Router `href` call with one string-literal argument, or a `const`
//! bound to one of them. Without a params argument, the result of `href`
//! depends only on the literal.

use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::ScopeFlags;
use oxc_span::GetSpan;
use rustc_hash::{FxHashMap, FxHashSet};

use super::super::super::{ModuleInfoExtractor, SameOriginFrame};
use super::super::flatten_member_path;
use super::{static_string_literal_value, unwrap_parens};

/// Member paths that hold the origin of the current page.
const TRUSTED_LOCATION_ORIGINS: &[&str] = &[
    "location.origin",
    "window.location.origin",
    "self.location.origin",
    "globalThis.location.origin",
    "document.location.origin",
];

/// Receivers of a server request whose `url` is an absolute `http(s)` URL.
const REQUEST_RECEIVERS: &[&str] = &["request", "req"];

/// `N.prop` with an identifier object, as `(N, prop)`.
fn identifier_member<'b>(expr: &'b Expression<'_>) -> Option<(&'b str, &'b str)> {
    let Expression::StaticMemberExpression(member) = unwrap_parens(expr) else {
        return None;
    };
    let Expression::Identifier(object) = &member.object else {
        return None;
    };
    Some((object.name.as_str(), member.property.name.as_str()))
}

/// The URL binding of a target that starts with `N.pathname` and adds only
/// `N.search` and `N.hash`.
fn same_origin_path_target<'b>(expr: &'b Expression<'_>) -> Option<&'b str> {
    if !matches!(
        unwrap_parens(expr),
        Expression::TemplateLiteral(_)
            | Expression::BinaryExpression(_)
            | Expression::StaticMemberExpression(_)
    ) {
        return None;
    }
    let parts: Vec<&Expression<'_>> = match unwrap_parens(expr) {
        Expression::TemplateLiteral(template) => {
            if template
                .quasis
                .iter()
                .any(|quasi| !quasi.value.raw.is_empty())
            {
                return None;
            }
            template.expressions.iter().collect()
        }
        Expression::BinaryExpression(_) => {
            let mut parts = Vec::new();
            collect_addition_operands(expr, &mut parts)?;
            parts
        }
        other => vec![other],
    };
    let (first, rest) = parts.split_first()?;
    let (url, "pathname") = identifier_member(first)? else {
        return None;
    };
    rest.iter()
        .all(|part| {
            identifier_member(part)
                .is_some_and(|(object, prop)| object == url && matches!(prop, "search" | "hash"))
        })
        .then_some(url)
}

fn collect_addition_operands<'b, 'a>(
    expr: &'b Expression<'a>,
    out: &mut Vec<&'b Expression<'a>>,
) -> Option<()> {
    match unwrap_parens(expr) {
        Expression::BinaryExpression(binary) => {
            if binary.operator != BinaryOperator::Addition {
                return None;
            }
            collect_addition_operands(&binary.left, out)?;
            collect_addition_operands(&binary.right, out)
        }
        other => {
            out.push(other);
            Some(())
        }
    }
}

/// `new URL(request.url).origin`, `request.nextUrl.origin` or
/// `location.origin`.
fn is_trusted_origin_expr(expr: &Expression<'_>) -> bool {
    let expr = unwrap_parens(expr);
    let Expression::StaticMemberExpression(member) = expr else {
        return false;
    };
    if member.property.name != "origin" {
        return false;
    }
    if let Some(path) = flatten_member_path(expr) {
        if TRUSTED_LOCATION_ORIGINS.contains(&path.as_str()) {
            return true;
        }
        if let Some(receiver) = path.strip_suffix(".nextUrl.origin") {
            return REQUEST_RECEIVERS.contains(&receiver);
        }
    }
    let Some([Argument::StaticMemberExpression(url)]) = new_url_arguments(&member.object) else {
        return false;
    };
    matches!(&url.object, Expression::Identifier(receiver) if REQUEST_RECEIVERS.contains(&receiver.name.as_str()))
        && url.property.name == "url"
}

fn new_url_arguments<'b, 'a>(expr: &'b Expression<'a>) -> Option<&'b [Argument<'a>]> {
    let Expression::NewExpression(new_expr) = unwrap_parens(expr) else {
        return None;
    };
    let Expression::Identifier(callee) = &new_expr.callee else {
        return None;
    };
    (callee.name == "URL").then_some(new_expr.arguments.as_slice())
}

/// The origin that a `new URL(value, origin)` call uses as its base.
#[derive(Debug, Clone, PartialEq, Eq)]
enum OriginRef {
    /// A parameter of the enclosing helper, by index.
    Param(u32, String),
    /// A `const` bound to a trusted origin, or a trusted member path.
    Trusted(String),
}

impl OriginRef {
    fn key(&self) -> &str {
        match self {
            Self::Param(_, key) | Self::Trusted(key) => key,
        }
    }
}

/// Statement-level facts of one statement list.
#[derive(Debug, Default)]
struct GuardScan {
    trusted_origins: FxHashSet<String>,
    url_origins: FxHashMap<String, OriginRef>,
    /// Validated URL binding, with its origin and the end of its guard.
    validated: FxHashMap<String, (OriginRef, u32)>,
}

impl GuardScan {
    fn origin_ref(&self, expr: &Expression<'_>, params: &[&str]) -> Option<OriginRef> {
        let expr = unwrap_parens(expr);
        if let Expression::Identifier(ident) = expr {
            let name = ident.name.as_str();
            if self.trusted_origins.contains(name) {
                return Some(OriginRef::Trusted(name.to_string()));
            }
            let index = params.iter().position(|param| *param == name)?;
            return Some(OriginRef::Param(
                u32::try_from(index).ok()?,
                name.to_string(),
            ));
        }
        let path = flatten_member_path(expr)?;
        TRUSTED_LOCATION_ORIGINS
            .contains(&path.as_str())
            .then_some(OriginRef::Trusted(path))
    }

    fn record_declaration(&mut self, decl: &VariableDeclaration<'_>, params: &[&str]) {
        for declarator in &decl.declarations {
            let BindingPattern::BindingIdentifier(id) = &declarator.id else {
                continue;
            };
            let name = id.name.as_str();
            self.trusted_origins.remove(name);
            self.url_origins.remove(name);
            self.validated.remove(name);
            let Some(init) = declarator.init.as_ref() else {
                continue;
            };
            if decl.kind != VariableDeclarationKind::Const {
                continue;
            }
            if is_trusted_origin_expr(init) {
                self.trusted_origins.insert(name.to_string());
            } else if let Some([value, base]) = new_url_arguments(init)
                && !matches!(value, Argument::SpreadElement(_))
                && let Some(origin) = base
                    .as_expression()
                    .and_then(|base| self.origin_ref(base, params))
            {
                self.url_origins.insert(name.to_string(), origin);
            }
        }
    }

    fn record_guard(&mut self, if_stmt: &IfStatement<'_>) {
        if if_stmt.alternate.is_some() || !statement_exits(&if_stmt.consequent) {
            return;
        }
        let mut operands = Vec::new();
        collect_or_operands(&if_stmt.test, &mut operands);
        let mut origin_checked = FxHashSet::default();
        let mut path_checked = FxHashSet::default();
        for operand in operands {
            if let Some(url) = self.origin_mismatch_url(operand) {
                origin_checked.insert(url);
            }
            if let Some(url) = protocol_relative_check_url(operand) {
                path_checked.insert(url);
            }
        }
        for url in origin_checked.intersection(&path_checked) {
            if let Some(origin) = self.url_origins.get(*url) {
                self.validated
                    .insert((*url).to_string(), (origin.clone(), if_stmt.span.end));
            }
        }
    }

    /// `N.origin !== origin` (either order, `!=` too), where `origin` is the
    /// base of `N`.
    fn origin_mismatch_url<'b>(&self, expr: &'b Expression<'_>) -> Option<&'b str> {
        let Expression::BinaryExpression(binary) = unwrap_parens(expr) else {
            return None;
        };
        if !matches!(
            binary.operator,
            BinaryOperator::StrictInequality | BinaryOperator::Inequality
        ) {
            return None;
        }
        [(&binary.left, &binary.right), (&binary.right, &binary.left)]
            .into_iter()
            .find_map(|(url_side, origin_side)| {
                let (url, "origin") = identifier_member(url_side)? else {
                    return None;
                };
                let origin = self.url_origins.get(url)?;
                let other = match unwrap_parens(origin_side) {
                    Expression::Identifier(ident) => ident.name.to_string(),
                    other => flatten_member_path(other)?,
                };
                (other == origin.key()).then_some(url)
            })
    }
}

fn collect_or_operands<'b, 'a>(expr: &'b Expression<'a>, out: &mut Vec<&'b Expression<'a>>) {
    match unwrap_parens(expr) {
        Expression::LogicalExpression(logical) if logical.operator == LogicalOperator::Or => {
            collect_or_operands(&logical.left, out);
            collect_or_operands(&logical.right, out);
        }
        other => out.push(other),
    }
}

/// `N.pathname.startsWith("//")`.
fn protocol_relative_check_url<'b>(expr: &'b Expression<'_>) -> Option<&'b str> {
    let Expression::CallExpression(call) = unwrap_parens(expr) else {
        return None;
    };
    let Expression::StaticMemberExpression(method) = &call.callee else {
        return None;
    };
    if method.property.name != "startsWith" || call.arguments.len() != 1 {
        return None;
    }
    let prefix = call.arguments[0]
        .as_expression()
        .and_then(static_string_literal_value)?;
    if prefix != "//" {
        return None;
    }
    let (url, "pathname") = identifier_member(&method.object)? else {
        return None;
    };
    Some(url)
}

fn statement_exits(stmt: &Statement<'_>) -> bool {
    match stmt {
        Statement::ReturnStatement(_) | Statement::ThrowStatement(_) => true,
        Statement::BlockStatement(block) => block.body.last().is_some_and(statement_exits),
        _ => false,
    }
}

/// Whether a statement list only reads properties of `url` and never binds
/// or assigns `url`, the origin or `URL` again.
///
/// A second binding anywhere in the body (a `var`, a `switch` case, a catch
/// parameter, a nested function) can shadow the checked binding, so it
/// disables the guard. A read of `url` in a nested function declaration can
/// run before the guard, because the declaration is hoisted.
fn url_binding_stays_intact(statements: &[Statement<'_>], url: &str, origin: &OriginRef) -> bool {
    let (origin_root, origin_bindings) = match origin {
        OriginRef::Param(_, name) => (name.as_str(), 0),
        OriginRef::Trusted(key) => match key.split_once('.') {
            Some((root, _)) => (root, 0),
            None => (key.as_str(), 1),
        },
    };
    let mut check = UrlUseCheck {
        url,
        origin: origin_root,
        url_bindings: 0,
        origin_bindings: 0,
        function_declaration_depth: 0,
        intact: true,
    };
    for statement in statements {
        check.visit_statement(statement);
        if !check.intact {
            return false;
        }
    }
    check.url_bindings == 1 && check.origin_bindings == origin_bindings
}

struct UrlUseCheck<'n> {
    url: &'n str,
    origin: &'n str,
    url_bindings: u32,
    origin_bindings: u32,
    function_declaration_depth: u32,
    intact: bool,
}

impl<'a> Visit<'a> for UrlUseCheck<'_> {
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        let declaration = it.is_declaration();
        self.function_declaration_depth += u32::from(declaration);
        walk::walk_function(self, it, flags);
        self.function_declaration_depth -= u32::from(declaration);
    }

    fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
        if it.name == self.url {
            self.url_bindings += 1;
        }
        if it.name == self.origin {
            self.origin_bindings += 1;
        }
        if it.name == "URL" {
            self.intact = false;
        }
    }

    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        if matches!(&it.object, Expression::Identifier(object) if object.name == self.url) {
            if self.function_declaration_depth > 0 {
                self.intact = false;
            }
            return;
        }
        walk::walk_static_member_expression(self, it);
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        if it.name == self.url {
            self.intact = false;
        }
    }

    fn visit_simple_assignment_target(&mut self, it: &SimpleAssignmentTarget<'a>) {
        match it {
            SimpleAssignmentTarget::AssignmentTargetIdentifier(id)
                if id.name == self.url || id.name == self.origin =>
            {
                self.intact = false;
            }
            SimpleAssignmentTarget::StaticMemberExpression(member) if matches!(&member.object, Expression::Identifier(object) if object.name == self.url) =>
            {
                self.intact = false;
            }
            _ => walk::walk_simple_assignment_target(self, it),
        }
    }
}

/// Scan the statements of the guard. `body` is the complete statement list of
/// the function, which the binding checks read.
fn scan_statements<'s, 'a: 's>(
    scanned: impl IntoIterator<Item = &'s Statement<'a>>,
    body: &[Statement<'a>],
    params: &[&str],
) -> GuardScan {
    let mut scan = GuardScan::default();
    for statement in scanned {
        match statement {
            Statement::VariableDeclaration(decl) => scan.record_declaration(decl, params),
            Statement::IfStatement(if_stmt) => scan.record_guard(if_stmt),
            _ => {}
        }
    }
    scan.validated
        .retain(|url, (origin, _)| url_binding_stays_intact(body, url, origin));
    if !scan.trusted_origins.is_empty() {
        let mut counter = BindingCounter::default();
        for statement in body {
            counter.visit_statement(statement);
        }
        scan.trusted_origins
            .retain(|name| counter.count(name) == 1 && !counter.binds_url_class);
    }
    scan
}

/// Counts the bindings of each name in a statement list.
#[derive(Default)]
struct BindingCounter {
    counts: FxHashMap<String, u32>,
    binds_url_class: bool,
}

impl BindingCounter {
    fn count(&self, name: &str) -> u32 {
        self.counts.get(name).copied().unwrap_or(0)
    }
}

impl<'a> Visit<'a> for BindingCounter {
    fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
        if it.name == "URL" {
            self.binds_url_class = true;
        }
        *self.counts.entry(it.name.to_string()).or_default() += 1;
    }
}

/// The origin that a same-origin path helper validates against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HelperOrigin {
    /// The helper uses a trusted origin itself.
    Trusted,
    /// The call must pass a trusted origin as this argument.
    Argument(u32),
}

/// The origin of a helper whose every return is a fixed path or a
/// same-origin path.
///
/// `fixed_path_callees` holds the local names of the React Router `href`
/// imports of the module.
pub(super) fn same_origin_path_helper(
    params: &FormalParameters<'_>,
    body: &FunctionBody<'_>,
    fixed_path_callees: &[String],
) -> Option<HelperOrigin> {
    let names: Vec<&str> = params
        .items
        .iter()
        .map(|param| match &param.pattern {
            BindingPattern::BindingIdentifier(id) => Some(id.name.as_str()),
            _ => None,
        })
        .collect::<Option<_>>()?;
    if params.rest.is_some() {
        return None;
    }
    let statements = body.statements.as_slice();
    let (last, outer) = statements.split_last()?;
    let (guarded, ret, catch_body) = match last {
        Statement::ReturnStatement(ret) => (&[][..], &**ret, None),
        Statement::TryStatement(try_stmt) if try_stmt.finalizer.is_none() => {
            let handler = try_stmt.handler.as_ref()?;
            let (Statement::ReturnStatement(ret), guarded) = try_stmt.block.body.split_last()?
            else {
                return None;
            };
            (guarded, &**ret, Some(handler.body.body.as_slice()))
        }
        _ => return None,
    };
    // The shape checks above reject most functions before the binding walk.
    let url = same_origin_path_target(ret.argument.as_ref()?)?;
    let mut counter = BindingCounter::default();
    for statement in statements {
        counter.visit_statement(statement);
    }
    let mut fixed = FixedPaths {
        callees: fixed_path_callees
            .iter()
            .map(String::as_str)
            .filter(|callee| counter.count(callee) == 0 && !names.contains(callee))
            .collect(),
        consts: FxHashSet::default(),
        params: &names,
        counter: &counter,
    };
    // A `const` of the `try` block is out of scope in the `catch` block, so
    // the `catch` block is checked before the `try` block records its consts.
    if !fixed.prefix_exits_are_fixed(outer)
        || catch_body.is_some_and(|body| !fixed.block_exits_with_fixed_path(body))
        || !fixed.prefix_exits_are_fixed(guarded)
    {
        return None;
    }
    let scan = scan_statements(outer.iter().chain(guarded), statements, &names);
    match &scan.validated.get(url)?.0 {
        OriginRef::Param(index, _) => Some(HelperOrigin::Argument(*index)),
        OriginRef::Trusted(_) => Some(HelperOrigin::Trusted),
    }
}

/// The fixed paths that a helper can return.
struct FixedPaths<'n, 'c> {
    /// Local `href` import bindings that the helper does not shadow.
    callees: Vec<&'n str>,
    /// `const` bindings of a fixed path that are in scope.
    consts: FxHashSet<String>,
    params: &'c [&'c str],
    counter: &'c BindingCounter,
}

impl FixedPaths<'_, '_> {
    /// A string literal, `href("<literal>")`, or a `const` bound to one.
    fn is_fixed_path(&self, expr: &Expression<'_>) -> bool {
        if static_string_literal_value(expr).is_some() {
            return true;
        }
        match unwrap_parens(expr) {
            Expression::Identifier(ident) => self.consts.contains(ident.name.as_str()),
            Expression::CallExpression(call) => {
                matches!(&call.callee, Expression::Identifier(callee)
                    if self.callees.contains(&callee.name.as_str()))
                    && matches!(call.arguments.as_slice(), [arg]
                        if arg.as_expression().and_then(static_string_literal_value).is_some())
            }
            _ => false,
        }
    }

    /// Record each `const` bound to a fixed path. A name with a second
    /// binding in the helper, or a parameter name, stays out, because the
    /// other binding can shadow it.
    fn record_consts(&mut self, decl: &VariableDeclaration<'_>) {
        if decl.kind != VariableDeclarationKind::Const {
            return;
        }
        for declarator in &decl.declarations {
            if let BindingPattern::BindingIdentifier(id) = &declarator.id
                && declarator
                    .init
                    .as_ref()
                    .is_some_and(|init| self.is_fixed_path(init))
                && self.counter.count(&id.name) == 1
                && !self.params.contains(&id.name.as_str())
            {
                self.consts.insert(id.name.to_string());
            }
        }
    }

    /// Whether each statement before the final exit is a declaration, an
    /// expression statement, or an `if` without `else` that exits with a
    /// fixed path.
    fn prefix_exits_are_fixed(&mut self, statements: &[Statement<'_>]) -> bool {
        statements.iter().all(|statement| match statement {
            Statement::VariableDeclaration(decl) => {
                self.record_consts(decl);
                true
            }
            Statement::ExpressionStatement(_) => true,
            Statement::IfStatement(if_stmt) => {
                if_stmt.alternate.is_none() && self.exits_with_fixed_path(&if_stmt.consequent)
            }
            _ => false,
        })
    }

    /// A `return` of a fixed path, a `throw`, or a block of expression
    /// statements that ends in one of them.
    fn exits_with_fixed_path(&self, stmt: &Statement<'_>) -> bool {
        match stmt {
            Statement::ReturnStatement(ret) => ret
                .argument
                .as_ref()
                .is_some_and(|arg| self.is_fixed_path(arg)),
            Statement::ThrowStatement(_) => true,
            Statement::BlockStatement(block) => self.block_exits_with_fixed_path(&block.body),
            _ => false,
        }
    }

    fn block_exits_with_fixed_path(&self, statements: &[Statement<'_>]) -> bool {
        statements.split_last().is_some_and(|(last, init)| {
            self.exits_with_fixed_path(last)
                && init
                    .iter()
                    .all(|stmt| matches!(stmt, Statement::ExpressionStatement(_)))
        })
    }
}

impl ModuleInfoExtractor {
    /// Open the same-origin frame of a function body. Returns whether a frame
    /// was pushed.
    pub(in crate::visitor) fn push_same_origin_frame(
        &mut self,
        statements: &[Statement<'_>],
    ) -> bool {
        if self.namespace_depth > 0 {
            return false;
        }
        let scan = scan_statements(statements, statements, &[]);
        if scan.trusted_origins.is_empty() && scan.validated.is_empty() {
            return false;
        }
        self.same_origin_frames.push(SameOriginFrame {
            depth: self.nested_declaration_stack.len(),
            origins: scan.trusted_origins,
            urls: scan
                .validated
                .into_iter()
                .map(|(url, (_, guard_end))| (url, guard_end))
                .collect(),
        });
        true
    }

    pub(in crate::visitor) fn pop_same_origin_frame(&mut self, pushed: bool) {
        if pushed {
            self.same_origin_frames.pop();
        }
    }

    /// The frame that declares `name`, when no nearer scope shadows it.
    fn same_origin_frame_for(&self, name: &str) -> Option<&SameOriginFrame> {
        let declaring = self
            .nested_declaration_stack
            .iter()
            .rposition(|scope| scope.contains(name))?;
        self.same_origin_frames
            .iter()
            .rev()
            .find(|frame| frame.depth == declaring + 1)
    }

    /// Whether `expr` is a same-origin path from a URL that a guard before
    /// `expr` validated.
    pub(super) fn is_same_origin_path_expr(&self, expr: &Expression<'_>) -> bool {
        if self.same_origin_frames.is_empty() {
            return false;
        }
        let Some(url) = same_origin_path_target(expr) else {
            return false;
        };
        let start = unwrap_parens(expr).span().start;
        self.same_origin_frame_for(url)
            .and_then(|frame| frame.urls.get(url))
            .is_some_and(|guard_end| start >= *guard_end)
    }

    /// Whether a helper argument is a trusted origin.
    pub(super) fn is_trusted_origin_arg(&self, arg: &Argument<'_>) -> bool {
        let Some(expr) = arg.as_expression() else {
            return false;
        };
        if is_trusted_origin_expr(expr) {
            return true;
        }
        let Expression::Identifier(ident) = unwrap_parens(expr) else {
            return false;
        };
        self.same_origin_frame_for(&ident.name)
            .is_some_and(|frame| frame.origins.contains(ident.name.as_str()))
    }
}
