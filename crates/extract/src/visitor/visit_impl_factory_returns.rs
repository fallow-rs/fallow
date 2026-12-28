//! Factory return and assignment proof helpers for the visitor implementation.

use oxc_ast::ast::*;
use oxc_span::Span;

use super::super::{FactoryAssignedValue, ObjectPropValueRef};
use super::visit_source_paths::join_member_path;
use super::{new_expression_class_name, unwrap_static_expr};
use crate::function_body::BodyRef;
use crate::js_text::JsText;

#[derive(Clone, Copy)]
pub(super) struct FactoryReturnFunctionInput<'site, 'ast> {
    pub(super) binding_span: Span,
    pub(super) params: &'site FormalParameters<'ast>,
    pub(super) body: Option<BodyRef<'site, 'ast>>,
    pub(super) is_async: bool,
    pub(super) is_generator: bool,
    /// The function's declared return-type annotation, used as a fallback
    /// TYPE-claim proof when the body yields no value proof (`new Class()` /
    /// returned identifier). See issue #1744.
    pub(super) return_type: Option<&'site TSTypeAnnotation<'ast>>,
}

/// Visit every `return` statement reachable in `statements` in source order,
/// recursing through control flow (block / if / loops / try / switch / labeled)
/// but NOT into nested functions, which have their own return scope. The shared
/// traversal behind the return-shape helpers (count / first-arg / collect-args)
/// so the control-flow node set lives in one place. See issues #1265, #1441.
fn for_each_return_statement<'b, 'a>(
    statements: &'b [Statement<'a>],
    visit: &mut impl FnMut(&'b ReturnStatement<'a>),
) {
    for stmt in statements {
        for_each_return_in_statement(stmt, visit);
    }
}

fn for_each_return_in_statement<'b, 'a>(
    stmt: &'b Statement<'a>,
    visit: &mut impl FnMut(&'b ReturnStatement<'a>),
) {
    match stmt {
        Statement::ReturnStatement(ret) => visit(ret),
        Statement::BlockStatement(block) => for_each_return_statement(&block.body, visit),
        Statement::IfStatement(s) => {
            for_each_return_in_statement(&s.consequent, visit);
            if let Some(alternate) = s.alternate.as_ref() {
                for_each_return_in_statement(alternate, visit);
            }
        }
        Statement::ForStatement(s) => for_each_return_in_statement(&s.body, visit),
        Statement::ForInStatement(s) => for_each_return_in_statement(&s.body, visit),
        Statement::ForOfStatement(s) => for_each_return_in_statement(&s.body, visit),
        Statement::WhileStatement(s) => for_each_return_in_statement(&s.body, visit),
        Statement::DoWhileStatement(s) => for_each_return_in_statement(&s.body, visit),
        Statement::TryStatement(s) => {
            for_each_return_statement(&s.block.body, visit);
            if let Some(handler) = s.handler.as_ref() {
                for_each_return_statement(&handler.body.body, visit);
            }
            if let Some(finalizer) = s.finalizer.as_ref() {
                for_each_return_statement(&finalizer.body, visit);
            }
        }
        Statement::SwitchStatement(s) => {
            for case in &s.cases {
                for_each_return_statement(&case.consequent, visit);
            }
        }
        Statement::LabeledStatement(s) => for_each_return_in_statement(&s.body, visit),
        _ => {}
    }
}

/// Count every `return` statement reachable inside a function body (recursively
/// through nested blocks / control flow, but NOT into nested function or arrow
/// bodies, which have their own return scope). More than one means an
/// early-return / multi-branch `load`, which the harvest abstains on.
pub(in super::super) fn count_returns_in_statements(statements: &[Statement<'_>]) -> usize {
    let mut count = 0;
    for_each_return_statement(statements, &mut |_| count += 1);
    count
}

/// Classify the right-hand side of a module-local assignment for the alias
/// value-proof: a direct `new Class()`, a bare `callee(...)` call (proven only if
/// `callee` is a strict same-file factory, resolved later), or anything else
/// (which poisons the proof). Unwraps parenthesized / `as` / `satisfies` / `!`
/// wrappers; `await` and every other shape are `Other`. See issue #1441 (Part A).
pub(super) fn classify_factory_assigned_value(expr: &Expression<'_>) -> FactoryAssignedValue {
    let expr = unwrap_static_expr(expr);
    match expr {
        Expression::NewExpression(_) => match new_expression_class_name(expr) {
            Some(class) => FactoryAssignedValue::NewClass(class),
            None => FactoryAssignedValue::Other,
        },
        Expression::CallExpression(call) => match &call.callee {
            Expression::Identifier(callee) => FactoryAssignedValue::Call(callee.name.to_string()),
            _ => FactoryAssignedValue::Other,
        },
        _ => FactoryAssignedValue::Other,
    }
}

/// Collect classified right-hand sides of plain `target = <rhs>` assignments
/// that DOMINATE the function's terminal return, so the proof reflects what the
/// alias actually returns. Only two dominating shapes are accepted:
///
/// - unconditional assignments at the function body's top level (incl. inside
///   an unconditionally-entered block / labeled statement), and
/// - the lazy-singleton init `if (!target) { target = ... }` (and the null /
///   undefined equivalents), whose guard guarantees `target` ends up set.
///
/// Assignments inside arbitrary conditionals, loops, switch, try, or nested
/// functions are NOT counted because they may not run. See #1441 (Part A);
/// covers the canonical `useApi` composable shape.
pub(super) fn collect_self_scope_assignments(
    statements: &[Statement<'_>],
    target: &str,
    out: &mut Vec<FactoryAssignedValue>,
) {
    for stmt in statements {
        collect_self_scope_assignments_in_statement(stmt, target, out);
    }
}

fn collect_self_scope_assignments_in_statement(
    stmt: &Statement<'_>,
    target: &str,
    out: &mut Vec<FactoryAssignedValue>,
) {
    match stmt {
        Statement::ExpressionStatement(expr_stmt) => {
            collect_self_scope_assignment_expr(&expr_stmt.expression, target, out);
        }
        Statement::BlockStatement(block) => {
            collect_self_scope_assignments(&block.body, target, out);
        }
        Statement::LabeledStatement(s) => {
            collect_self_scope_assignments_in_statement(&s.body, target, out);
        }
        // Lazy-singleton init: the `if (!target)` guard guarantees `target` is
        // assigned when it was unset, so the consequent's assignment dominates.
        // Only the consequent (the guarded branch) is inspected.
        Statement::IfStatement(s) if if_test_is_falsy_guard_on(&s.test, target) => {
            collect_self_scope_assignments_in_statement(&s.consequent, target, out);
        }
        _ => {}
    }
}

/// Whether an `if` test is a falsiness guard on `id` for the lazy-init pattern
/// `if (!api) { api = ... }`. An uninitialized typed module local holds
/// `undefined`, NOT `null`, so a STRICT `=== null` guard would never fire and is
/// unsound. Accepted: `!id`; loose `id == null` / `id == undefined` (loose `null`
/// matches `undefined`); strict `id === undefined` (either operand order). A
/// strict `=== null` is intentionally rejected. See #1441 (Part A).
fn if_test_is_falsy_guard_on(test: &Expression<'_>, id: &str) -> bool {
    match test {
        Expression::ParenthesizedExpression(paren) => {
            if_test_is_falsy_guard_on(&paren.expression, id)
        }
        Expression::UnaryExpression(unary) => {
            unary.operator == UnaryOperator::LogicalNot
                && matches!(&unary.argument, Expression::Identifier(arg) if arg.name.as_str() == id)
        }
        Expression::BinaryExpression(bin) => {
            let other = if is_identifier_named(&bin.left, id) {
                &bin.right
            } else if is_identifier_named(&bin.right, id) {
                &bin.left
            } else {
                return false;
            };
            match bin.operator {
                // Loose equality: `== null` and `== undefined` both match an
                // uninitialized (undefined) value.
                BinaryOperator::Equality => is_null_literal(other) || is_undefined(other),
                // Strict: only `=== undefined` matches an uninitialized value.
                BinaryOperator::StrictEquality => is_undefined(other),
                _ => false,
            }
        }
        _ => false,
    }
}

fn is_identifier_named(expr: &Expression<'_>, id: &str) -> bool {
    matches!(expr, Expression::Identifier(ident) if ident.name.as_str() == id)
}

fn is_null_literal(expr: &Expression<'_>) -> bool {
    matches!(expr, Expression::NullLiteral(_))
}

fn is_undefined(expr: &Expression<'_>) -> bool {
    matches!(expr, Expression::Identifier(ident) if ident.name == "undefined")
}

fn collect_self_scope_assignment_expr(
    expr: &Expression<'_>,
    target: &str,
    out: &mut Vec<FactoryAssignedValue>,
) {
    match expr {
        Expression::AssignmentExpression(assign)
            if matches!(assign.operator, AssignmentOperator::Assign)
                && matches!(
                    &assign.left,
                    AssignmentTarget::AssignmentTargetIdentifier(id)
                        if id.name.as_str() == target
                ) =>
        {
            out.push(classify_factory_assigned_value(&assign.right));
        }
        Expression::SequenceExpression(seq) => {
            for inner in &seq.expressions {
                collect_self_scope_assignment_expr(inner, target, out);
            }
        }
        Expression::ParenthesizedExpression(paren) => {
            collect_self_scope_assignment_expr(&paren.expression, target, out);
        }
        _ => {}
    }
}

/// The class a function body returns via `new Class()`: the sole expression of
/// an expression-bodied arrow, or the last top-level `return new Class()` of a
/// block body. Conservative, only a direct `new Class()` is traced (a value
/// first bound to one, or a non-`new` return, is out of scope). See issue #1441.
pub(super) fn function_body_returns_new_class(body: BodyRef<'_, '_>) -> Option<String> {
    function_body_returns_new_class_target(body).map(|(name, _)| name)
}

pub(super) fn function_body_returns_new_class_target(
    body: BodyRef<'_, '_>,
) -> Option<(String, Span)> {
    let select = |expression: &Expression<'_>| {
        let name = new_expression_class_name(expression)?;
        let Expression::NewExpression(expression) = unwrap_static_expr(expression) else {
            return None;
        };
        let Expression::Identifier(reference) = &expression.callee else {
            return None;
        };
        Some((name, reference.span))
    };
    match body {
        BodyRef::Concise(expression) => select(expression),
        BodyRef::Block(body) => body.statements.iter().rev().find_map(|statement| {
            let Statement::ReturnStatement(ret) = statement else {
                return None;
            };
            select(ret.argument.as_ref()?)
        }),
    }
}

/// The class a function body returns when EVERY static return path resolves to
/// `new SameClass()`, the all-paths-unanimous proof. `Some(class)` only when:
/// the body has at least one return, every reachable `return` carries an
/// argument (no bare `return;`), and every such argument is `new <class>()` for
/// the SAME class. A non-`new` return, a bare return, or two different classes
/// abstains. Stricter than `function_body_returns_new_class` (last-return), and
/// required before a factory is exported as cross-module metadata: a wrong
/// cross-module credit is a silent false-negative with a wide blast radius.
/// See issue #1441 (Part A).
pub(super) fn function_body_returns_new_class_unanimous(body: BodyRef<'_, '_>) -> Option<String> {
    let block = match body {
        BodyRef::Concise(expr) => return new_expression_class_name(expr),
        BodyRef::Block(block) => block,
    };
    // A body that can fall through to an implicit `undefined` (e.g.
    // `if (flag) return new C()` with no trailing return) does NOT provably
    // return the class on every path, so it must abstain. See #1441 (Part A).
    if !function_body_is_terminal(body) {
        return None;
    }
    let total_returns = count_returns_in_statements(&block.statements);
    if total_returns == 0 {
        return None;
    }
    let mut args = Vec::new();
    collect_return_args_in_statements(&block.statements, &mut args);
    // A bare `return;` (counted but argless) means a non-instance path exists.
    if args.len() != total_returns {
        return None;
    }
    let mut class: Option<String> = None;
    for arg in args {
        let name = new_expression_class_name(arg)?;
        match &class {
            None => class = Some(name),
            Some(existing) if *existing == name => {}
            Some(_) => return None,
        }
    }
    class
}

/// Whether a function body is guaranteed to return on its terminal path, it
/// cannot fall through to an implicit `undefined`. Conservative: an
/// expression-bodied arrow always returns; a block body qualifies only when its
/// LAST top-level statement is a `return` or `throw`. A branch-only terminal
/// (if/else where both arms return, with no trailing statement) is treated as
/// non-terminal, a safe coverage gap, never an over-credit. Required before a
/// factory may be exported cross-module. See issue #1441 (Part A).
pub(super) fn function_body_is_terminal(body: BodyRef<'_, '_>) -> bool {
    let BodyRef::Block(body) = body else {
        return true;
    };
    matches!(
        body.statements.last(),
        Some(Statement::ReturnStatement(_) | Statement::ThrowStatement(_))
    )
}

/// Collect the argument of EVERY `return` reachable in `statements` (through
/// control flow, not into nested functions). A bare `return;` contributes
/// nothing, so a shorter result than the return count signals a non-value return
/// path. See issue #1441.
pub(in super::super) fn collect_return_args_in_statements<'b, 'a>(
    statements: &'b [Statement<'a>],
    out: &mut Vec<&'b Expression<'a>>,
) {
    for_each_return_statement(statements, &mut |ret| {
        if let Some(arg) = ret.argument.as_ref() {
            out.push(arg);
        }
    });
}

/// The bare identifier a function returns as its single, unshadowed result.
/// `Some(id)` only when: an expression-bodied arrow is exactly `id`, or a block
/// body has EXACTLY ONE `return` anywhere (no branching / early returns) whose
/// argument is a bare identifier; AND that identifier is not bound by a parameter
/// or a local declaration in the function. Conservative on purpose: the class is
/// inferred later from a module binding (`let api: RESTApi`), so a shadowed local
/// or a branchy return must abstain rather than credit a class the function does
/// not actually return. Used only when the body does not directly return
/// `new Class()`. See issue #1441 (var-return case).
pub(super) fn function_body_returns_identifier(
    body: BodyRef<'_, '_>,
    params: &FormalParameters<'_>,
) -> Option<String> {
    let returned = match body {
        BodyRef::Concise(expr) => {
            let Expression::Identifier(id) = expr else {
                return None;
            };
            id.name.to_string()
        }
        BodyRef::Block(body) => {
            if count_returns_in_statements(&body.statements) != 1 {
                return None;
            }
            let Some(Expression::Identifier(id)) = first_return_arg_in_statements(&body.statements)
            else {
                return None;
            };
            id.name.to_string()
        }
    };
    if formal_params_bind_identifier(params, &returned)
        || statements_declare_identifier(body.statements(), &returned)
    {
        return None;
    }
    Some(returned)
}

/// The callee of a pass-through wrapper: a function whose single result is a
/// call `callee(...)` or `await callee(...)`, as in `const setup = () =>
/// newService(db)` or `async function get() { return load(); }`. Returns
/// `(callee, awaited)`. `None` for a branchy body, for an optional call, and
/// for a callee that a parameter or a local declaration of the wrapper binds.
pub(super) fn function_body_returns_call_of(
    body: BodyRef<'_, '_>,
    params: &FormalParameters<'_>,
) -> Option<(String, bool)> {
    let returned = match body {
        BodyRef::Concise(expr) => expr,
        BodyRef::Block(body) => {
            if count_returns_in_statements(&body.statements) != 1 {
                return None;
            }
            first_return_arg_in_statements(&body.statements)?
        }
    };
    let (expr, awaited) = match unwrap_static_expr(returned) {
        Expression::AwaitExpression(awaited) => (unwrap_static_expr(&awaited.argument), true),
        other => (other, false),
    };
    let Expression::CallExpression(call) = expr else {
        return None;
    };
    if call.optional {
        return None;
    }
    let callee = match &call.callee {
        Expression::Identifier(callee) => callee.name.to_string(),
        _ => super::visit_di::context_read_callee(call)?,
    };
    let root = callee
        .split_once('.')
        .map_or(callee.as_str(), |(root, _)| root);
    if formal_params_bind_identifier(params, root)
        || statements_declare_identifier(body.statements(), root)
    {
        return None;
    }
    Some((callee, awaited))
}

/// The single returned `CallExpression` of a function body, with whether it is
/// awaited. Used by context-key pass-throughs such as `() => useContext(Ctx)`.
pub(super) fn function_body_returned_call<'a>(
    body: BodyRef<'a, 'a>,
) -> Option<(&'a CallExpression<'a>, bool)> {
    let returned = match body {
        BodyRef::Concise(expr) => expr,
        BodyRef::Block(body) => {
            if count_returns_in_statements(&body.statements) != 1 {
                return None;
            }
            first_return_arg_in_statements(&body.statements)?
        }
    };
    let (expr, awaited) = match unwrap_static_expr(returned) {
        Expression::AwaitExpression(awaited) => (unwrap_static_expr(&awaited.argument), true),
        other => (other, false),
    };
    match expr {
        Expression::CallExpression(call) if !call.optional => Some((call, awaited)),
        _ => None,
    }
}

/// The properties of an object literal a function returns, flattened to dotted
/// paths with per-property value refs. `Some(props)` when the function's single
/// (or expression-body) return is an object literal, or a bare identifier bound
/// to a same-scope `const x = { ... }` initializer (assigned-then-returned).
/// Nested object literals recurse with a dotted prefix; spread, computed-key, and
/// dynamic-value (call / await / …) properties are skipped (a conservative gap,
/// never an over-credit). A property value that is `new Class()` records the class
/// directly; an identifier or a static-member expression records a `Path` the
/// finalize resolver hops through `binding_target_names`. See issue #1858.
pub(super) fn function_body_returns_object_shape(
    body: BodyRef<'_, '_>,
    params: &FormalParameters<'_>,
    include_factory_calls: bool,
) -> Option<Vec<(String, ObjectPropValueRef)>> {
    let object = object_literal_from_return(body)?;
    let local_calls = if include_factory_calls {
        collect_local_const_factory_calls(body.statements(), params)
    } else {
        rustc_hash::FxHashMap::default()
    };
    let ctx = ObjectShapeContext {
        body_statements: body.statements(),
        params,
        include_factory_calls,
        local_calls: &local_calls,
    };
    let mut out = Vec::new();
    flatten_object_shape(object, "", &ctx, &mut out);
    (!out.is_empty()).then_some(out)
}

/// Whether the object literal that a function returns gives the final value of
/// each property. A spread or a computed key can replace a property, and the
/// function can change a literal that it keeps in a local.
pub(super) fn returned_object_literal_is_final(body: BodyRef<'_, '_>) -> bool {
    let returned = match body {
        BodyRef::Concise(expr) => Some(expr),
        BodyRef::Block(body) => first_return_arg_in_statements(&body.statements),
    };
    returned
        .and_then(object_expression_of)
        .is_some_and(object_literal_is_final)
}

fn object_literal_is_final(object: &ObjectExpression<'_>) -> bool {
    object.properties.iter().all(|property| match property {
        ObjectPropertyKind::SpreadProperty(_) => false,
        ObjectPropertyKind::ObjectProperty(property) => {
            property.key.static_name().is_some()
                && object_expression_of(&property.value).is_none_or(object_literal_is_final)
        }
        ObjectPropertyKind::MethodProperty(method) => method.key.static_name().is_some(),
    })
}

/// The object literal a function returns: the sole expression of an
/// expression-bodied arrow, the argument of a block body's single `return`, or
/// the same-scope `const <id> = { ... }` initializer of a returned identifier.
pub(super) fn object_literal_from_return<'a>(
    body: BodyRef<'a, 'a>,
) -> Option<&'a ObjectExpression<'a>> {
    let body = match body {
        BodyRef::Concise(expr) => return object_expression_of(expr),
        BodyRef::Block(body) => body,
    };
    // A single return keeps the shape unambiguous; a branchy / multi-return
    // factory abstains (conservative, matching `function_body_returns_identifier`).
    if count_returns_in_statements(&body.statements) != 1 {
        return None;
    }
    let arg = first_return_arg_in_statements(&body.statements)?;
    if let Some(object) = object_expression_of(arg) {
        return Some(object);
    }
    // Assigned-then-returned: `const ui = { ... }; return ui;`.
    let Expression::Identifier(id) = unwrap_static_expr(arg) else {
        return None;
    };
    object_declarator_init(&body.statements, id.name.as_str())
}

/// The object-literal initializer of a top-level `const <name> = { ... }`
/// declarator in `statements` (assigned-then-returned support). First match wins.
///
/// Restricted to `const`: a `let` / `var` binding can be reassigned to a DIFFERENT
/// object before the `return` (`let ui = { p: new Ghost() }; ui = { p: new Real() };
/// return ui`), and this classifier only sees the first initializer, so trusting a
/// mutable binding would record a stale shape and credit a class that never flows to
/// the consumer (a false positive). A `const` binding cannot be reassigned, so its
/// initializer definitively describes the returned object. See issue #1858.
fn object_declarator_init<'a>(
    statements: &'a [Statement<'a>],
    name: &str,
) -> Option<&'a ObjectExpression<'a>> {
    for stmt in statements {
        let Statement::VariableDeclaration(decl) = stmt else {
            continue;
        };
        if decl.kind != VariableDeclarationKind::Const {
            continue;
        }
        for declarator in &decl.declarations {
            let BindingPattern::BindingIdentifier(binding) = &declarator.id else {
                continue;
            };
            if binding.name.as_str() != name {
                continue;
            }
            if let Some(init) = declarator.init.as_ref() {
                return object_expression_of(init);
            }
        }
    }
    None
}

/// The object expression an expression unwraps to (through paren / `as` /
/// `satisfies` / `!`), or `None`.
fn object_expression_of<'a>(expr: &'a Expression<'a>) -> Option<&'a ObjectExpression<'a>> {
    match unwrap_static_expr(expr) {
        Expression::ObjectExpression(object) => Some(object),
        _ => None,
    }
}

/// Collect top-level `const x = [await] callee(...)` bindings in a function
/// body so `return { x }` resolves the property to that factory call.
fn collect_local_const_factory_calls(
    statements: &[Statement<'_>],
    params: &FormalParameters<'_>,
) -> rustc_hash::FxHashMap<String, (String, bool)> {
    let mut map = rustc_hash::FxHashMap::default();
    for stmt in statements {
        let Statement::VariableDeclaration(decl) = stmt else {
            continue;
        };
        if decl.kind != VariableDeclarationKind::Const {
            continue;
        }
        for declarator in &decl.declarations {
            let BindingPattern::BindingIdentifier(binding) = &declarator.id else {
                continue;
            };
            // Keep explicit class type annotations (`const s: Store = await opaque()`)
            // on the `Path` route so `binding_target_names` resolves the type even
            // when the callee is not a known factory.
            if declarator
                .type_annotation
                .as_deref()
                .and_then(super::extract_type_annotation_name)
                .is_some()
            {
                continue;
            }
            if let Some(init) = declarator.init.as_ref()
                && let Some((callee, awaited)) = extract_object_prop_factory_call(init)
                && !is_call_root_shadowed_in_body(&callee, statements, params)
            {
                map.insert(binding.name.to_string(), (callee, awaited));
            }
        }
    }
    map
}

pub(super) fn is_call_root_shadowed_in_body(
    callee: &str,
    statements: &[Statement<'_>],
    params: &FormalParameters<'_>,
) -> bool {
    let root = callee.split_once('.').map_or(callee, |(root, _)| root);
    formal_params_bind_identifier(params, root) || statements_declare_identifier(statements, root)
}

fn extract_object_prop_factory_call(expr: &Expression<'_>) -> Option<(String, bool)> {
    let (inner, awaited) = match unwrap_static_expr(expr) {
        Expression::AwaitExpression(awaited) => (unwrap_static_expr(&awaited.argument), true),
        other => (other, false),
    };
    let Expression::CallExpression(call) = inner else {
        return None;
    };
    if call.optional {
        return None;
    }
    let callee = match call.callee.get_inner_expression() {
        Expression::Identifier(id) => id.name.to_string(),
        _ => super::visit_di::context_read_callee(call)?,
    };
    Some((callee, awaited))
}

struct ObjectShapeContext<'b, 'a> {
    body_statements: &'b [Statement<'a>],
    params: &'b FormalParameters<'a>,
    include_factory_calls: bool,
    local_calls: &'b rustc_hash::FxHashMap<String, (String, bool)>,
}

/// Recursively flatten an object literal into `(dotted_path, value_ref)` entries.
fn flatten_object_shape(
    object: &ObjectExpression<'_>,
    prefix: &str,
    ctx: &ObjectShapeContext<'_, '_>,
    out: &mut Vec<(String, ObjectPropValueRef)>,
) {
    for property in &object.properties {
        let ObjectPropertyKind::ObjectProperty(property) = property else {
            continue; // spread element: unknown keys, skip
        };
        let Some(key) = property.key.static_name() else {
            continue; // computed key: skip
        };
        let path = if prefix.is_empty() {
            key.text().into_owned()
        } else {
            format!("{prefix}.{}", key.text())
        };
        flatten_object_property_value(&property.value, path, ctx, out);
    }
}

fn flatten_object_property_value(
    raw_value: &Expression<'_>,
    path: String,
    ctx: &ObjectShapeContext<'_, '_>,
    out: &mut Vec<(String, ObjectPropValueRef)>,
) {
    let value = unwrap_static_expr(raw_value);
    match value {
        Expression::NewExpression(expression) => {
            if let Some(class) = new_expression_class_name(value) {
                let origin = match &expression.callee {
                    Expression::Identifier(reference) => Some(reference.span),
                    _ => None,
                };
                out.push((path, ObjectPropValueRef::Class(class, origin)));
            }
        }
        Expression::Identifier(id) => {
            if let Some((callee_name, awaited)) = ctx.local_calls.get(id.name.as_str()) {
                out.push((
                    path,
                    ObjectPropValueRef::FactoryCall {
                        callee_name: callee_name.clone(),
                        awaited: *awaited,
                        fallback_path: Some(id.name.to_string()),
                    },
                ));
            } else {
                out.push((path, ObjectPropValueRef::Path(id.name.to_string())));
            }
        }
        Expression::StaticMemberExpression(_) => {
            if let Some(flat) = flatten_member_path(value) {
                out.push((path, ObjectPropValueRef::Path(flat)));
            }
        }
        Expression::ObjectExpression(nested) => {
            flatten_object_shape(nested, &path, ctx, out);
        }
        Expression::CallExpression(_) | Expression::AwaitExpression(_)
            if ctx.include_factory_calls =>
        {
            if let Some((callee_name, awaited)) = extract_object_prop_factory_call(value)
                && !is_call_root_shadowed_in_body(&callee_name, ctx.body_statements, ctx.params)
            {
                out.push((
                    path,
                    ObjectPropValueRef::FactoryCall {
                        callee_name,
                        awaited,
                        fallback_path: None,
                    },
                ));
            }
        }
        _ => {}
    }
}

/// Flatten an identifier / static-member chain (`factory.ordersPage`) to a dotted
/// path string, or `None` for any non-static-member shape.
fn flatten_member_path(expr: &Expression<'_>) -> Option<String> {
    let mut properties = Vec::new();
    let mut expr = expr;
    let root = loop {
        crate::cost::walk_step();
        match unwrap_static_expr(expr) {
            Expression::Identifier(id) => break id.name.as_str(),
            Expression::StaticMemberExpression(member) => {
                properties.push(member.property.name.as_str());
                expr = &member.object;
            }
            _ => return None,
        }
    };
    Some(join_member_path(root, &properties))
}

/// The argument of the single `return` reachable in `statements` (through
/// control flow, not into nested functions). The caller guarantees exactly one
/// return exists; a leading bare `return;` (no argument) is skipped. See #1441.
pub(super) fn first_return_arg_in_statements<'b, 'a>(
    statements: &'b [Statement<'a>],
) -> Option<&'b Expression<'a>> {
    let mut first = None;
    for_each_return_statement(statements, &mut |ret| {
        if first.is_none()
            && let Some(arg) = ret.argument.as_ref()
        {
            first = Some(arg);
        }
    });
    first
}

/// Whether a parameter list binds `name` (including via destructuring / defaults).
pub(super) fn formal_params_bind_identifier(params: &FormalParameters<'_>, name: &str) -> bool {
    let binds = |pattern: &BindingPattern<'_>| {
        pattern
            .get_binding_identifiers()
            .into_iter()
            .any(|id| id.name.as_str() == name)
    };
    params.items.iter().any(|p| binds(&p.pattern))
}

/// Whether any local declaration in `statements` (recursively through control
/// flow, not into nested functions) binds `name`, a local that would shadow a
/// module binding of the same name, making a `return name` untrustworthy. #1441.
pub(super) fn statements_declare_identifier(statements: &[Statement<'_>], name: &str) -> bool {
    statements
        .iter()
        .any(|stmt| statement_declares_identifier(stmt, name))
}

fn statement_declares_identifier(stmt: &Statement<'_>, name: &str) -> bool {
    let binds = |pattern: &BindingPattern<'_>| {
        pattern
            .get_binding_identifiers()
            .into_iter()
            .any(|id| id.name.as_str() == name)
    };
    match stmt {
        Statement::VariableDeclaration(decl) => decl.declarations.iter().any(|d| binds(&d.id)),
        Statement::FunctionDeclaration(func) => {
            func.id.as_ref().is_some_and(|id| id.name.as_str() == name)
        }
        Statement::ClassDeclaration(class) => {
            class.id.as_ref().is_some_and(|id| id.name.as_str() == name)
        }
        Statement::BlockStatement(block) => statements_declare_identifier(&block.body, name),
        Statement::IfStatement(if_stmt) => {
            statement_declares_identifier(&if_stmt.consequent, name)
                || if_stmt
                    .alternate
                    .as_ref()
                    .is_some_and(|a| statement_declares_identifier(a, name))
        }
        Statement::ForStatement(s) => {
            matches!(
                s.init.as_ref(),
                Some(ForStatementInit::VariableDeclaration(decl))
                    if decl.declarations.iter().any(|d| binds(&d.id))
            ) || statement_declares_identifier(&s.body, name)
        }
        Statement::ForInStatement(s) => {
            for_statement_left_binds(&s.left, name) || statement_declares_identifier(&s.body, name)
        }
        Statement::ForOfStatement(s) => {
            for_statement_left_binds(&s.left, name) || statement_declares_identifier(&s.body, name)
        }
        Statement::WhileStatement(s) => statement_declares_identifier(&s.body, name),
        Statement::DoWhileStatement(s) => statement_declares_identifier(&s.body, name),
        Statement::TryStatement(s) => {
            statements_declare_identifier(&s.block.body, name)
                || s.handler.as_ref().is_some_and(|h| {
                    h.param.as_ref().is_some_and(|p| binds(&p.pattern))
                        || statements_declare_identifier(&h.body.body, name)
                })
                || s.finalizer
                    .as_ref()
                    .is_some_and(|f| statements_declare_identifier(&f.body, name))
        }
        Statement::SwitchStatement(s) => s
            .cases
            .iter()
            .any(|case| statements_declare_identifier(&case.consequent, name)),
        Statement::LabeledStatement(s) => statement_declares_identifier(&s.body, name),
        _ => false,
    }
}

/// Whether a `for-in` / `for-of` header binds `name` (loop-variable shadowing).
fn for_statement_left_binds(left: &ForStatementLeft<'_>, name: &str) -> bool {
    match left {
        ForStatementLeft::VariableDeclaration(decl) => decl.declarations.iter().any(|d| {
            d.id.get_binding_identifiers()
                .into_iter()
                .any(|id| id.name.as_str() == name)
        }),
        ForStatementLeft::AssignmentTargetIdentifier(id) => id.name.as_str() == name,
        _ => false,
    }
}
