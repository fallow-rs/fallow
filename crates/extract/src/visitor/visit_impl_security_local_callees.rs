//! Local callees that cannot reach a library sink.
//!
//! Some catalogue rows match a callee by name only (`request(url)`,
//! `x.merge(a, b)`). A module can declare its own function, method, class, or
//! pure numeric callback parameter of that name. When the implementation is
//! shallow-safe or the callback parameter signature is strictly non-string
//! scalar to scalar, a call of it cannot send a request or pollute a
//! prototype, so it is not a sink. A body is shallow-safe when it has no
//! effect outside the function:
//!
//! - it calls only the shallow builtins of the global `Object` in
//!   [`SHALLOW_OBJECT_BUILTINS`] (`Object.assign` only into a fresh object),
//!   the pure builtins of `Math`, `Number`, and `Array.isArray`, or the pure
//!   global numeric functions in [`PURE_NUMERIC_GLOBALS`]. A module that
//!   binds, writes, deletes, or escapes any global used by a body keeps the
//!   sink;
//! - it writes a member only one level deep (`copy[key] = value`), and only
//!   on a fresh local: a binding that the function declares in its own scope
//!   with an object literal, `Object.assign({}, ...)` or
//!   `Object.create(null)`, and never reassigns. The function has no other
//!   binding of that name, also not in an inner block or a nested function;
//! - it has no `new`, no tagged template, no `import()` and no `delete`.
//!
//! Any other call keeps the name match, also a call of the function itself (a
//! recursive merge). Such a body can forward the argument to the real
//! library, and the taint of the argument is visible only at the outer call.
//!
//! A write or alias can replace a local callee at run time: a reassignment
//! (`request = got`), a member write (`utils.merge = _.merge`,
//! `Words.prototype.merge = _.merge`), an escaped alias (`const alias = words;
//! alias.merge = _.merge`), or a call that takes an object or prototype
//! (`Object.assign(utils, ...)`, `Object.assign(Words.prototype, ...)`). A
//! subclass in the module (`class Sub extends Words`) can also override an
//! inert method on a typed `Words` parameter. The order of the source does
//! not show when such a write runs. The visitor therefore keeps the sink
//! sites of each inert callee until the walk ends, and drops them only when
//! the module never compromises the callee root, its class, or any builtin
//! global that its body used.
//!
//! The module also records the names under which it exports a shallow-safe
//! function. The analysis reads them to clear a call of that function in a
//! module that imports it directly.

use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{ScopeFlags, ScopeId};
use oxc_span::{GetSpan, Span};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::Cell;
use std::sync::Arc;

use super::super::super::{FunctionTypeAliasBinding, ModuleInfoExtractor};
use super::super::visit_structural::nearest_type_binding;
use super::{ParameterSinkBindings, ReceiverPath, SinkBinding, unwrap_static_expr};
use crate::js_text::JsText;
use fallow_types::extract::ModuleInfo;

/// Shared map of inert method names to the builtin globals each method body
/// relied on.
pub(super) type InertMethodMap = Arc<FxHashMap<String, InertGlobals>>;

/// Global object aliases whose properties reach the global scope.
const GLOBAL_OBJECT_ROOTS: &[&str] = &["globalThis", "window", "self", "global"];

/// Builtin globals that a shallow-safe body relied on.
///
/// Each bit corresponds to one global identifier. If the module binds,
/// writes, deletes, or escapes that global (directly or through a global
/// object root such as `globalThis.Math`), any shallow-safe proof that
/// depended on it is discarded.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct InertGlobals(u16);

impl InertGlobals {
    const EMPTY: Self = Self(0);
    const OBJECT: Self = Self(1 << 0);
    const MATH: Self = Self(1 << 1);
    const NUMBER: Self = Self(1 << 2);
    const ARRAY: Self = Self(1 << 3);
    const BIGINT: Self = Self(1 << 4);
    const IS_FINITE: Self = Self(1 << 5);
    const IS_NAN: Self = Self(1 << 6);
    const PARSE_INT: Self = Self(1 << 7);
    const PARSE_FLOAT: Self = Self(1 << 8);
    const ALL_MASK: Self = Self((1 << 9) - 1);

    const ALL: &[(Self, &str)] = &[
        (Self::OBJECT, "Object"),
        (Self::MATH, "Math"),
        (Self::NUMBER, "Number"),
        (Self::ARRAY, "Array"),
        (Self::BIGINT, "BigInt"),
        (Self::IS_FINITE, "isFinite"),
        (Self::IS_NAN, "isNaN"),
        (Self::PARSE_INT, "parseInt"),
        (Self::PARSE_FLOAT, "parseFloat"),
    ];

    fn from_name(name: &str) -> Self {
        match name {
            "Object" => Self::OBJECT,
            "Math" => Self::MATH,
            "Number" => Self::NUMBER,
            "Array" => Self::ARRAY,
            "BigInt" => Self::BIGINT,
            "isFinite" => Self::IS_FINITE,
            "isNaN" => Self::IS_NAN,
            "parseInt" => Self::PARSE_INT,
            "parseFloat" => Self::PARSE_FLOAT,
            _ => Self::EMPTY,
        }
    }

    const fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }

    const fn intersects(self, other: Self) -> bool {
        (self.0 & other.0) != 0
    }

    const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// The `Object` builtins that a shallow-safe body may call. None of them runs
/// user code. Only `Object.assign` writes to an existing object, so it must
/// target a fresh object.
const SHALLOW_OBJECT_BUILTINS: &[&str] = &[
    "assign",
    "create",
    "entries",
    "freeze",
    "fromEntries",
    "getOwnPropertyNames",
    "hasOwn",
    "isFrozen",
    "keys",
    "values",
];

/// Pure numeric `Math` methods that a shallow-safe body may call.
/// `Math.random` is omitted because it is nondeterministic.
const PURE_MATH_BUILTINS: &[&str] = &[
    "abs",
    "acos",
    "acosh",
    "asin",
    "asinh",
    "atan",
    "atan2",
    "atanh",
    "cbrt",
    "ceil",
    "clz32",
    "cos",
    "cosh",
    "exp",
    "expm1",
    "f16round",
    "floor",
    "fround",
    "hypot",
    "imul",
    "log",
    "log10",
    "log1p",
    "log2",
    "max",
    "min",
    "pow",
    "round",
    "sign",
    "sin",
    "sinh",
    "sqrt",
    "sumPrecise",
    "tan",
    "tanh",
    "trunc",
];

/// Pure `Number` static predicates and parsers that a shallow-safe body may call.
const PURE_NUMBER_BUILTINS: &[&str] = &[
    "isFinite",
    "isInteger",
    "isNaN",
    "isSafeInteger",
    "parseFloat",
    "parseInt",
];

/// Pure `Array` static checks that a shallow-safe body may call.
const PURE_ARRAY_BUILTINS: &[&str] = &["isArray"];

/// Pure global numeric conversion and predicate functions.
const PURE_NUMERIC_GLOBALS: &[&str] = &[
    "Number",
    "BigInt",
    "isFinite",
    "isNaN",
    "parseInt",
    "parseFloat",
];

/// The `(object, method)` names of a static `<Global>.<method>` callee.
fn static_global_method<'b>(callee: &'b Expression<'_>) -> Option<(&'b str, &'b str)> {
    let Expression::StaticMemberExpression(member) = unwrap_static_expr(callee) else {
        return None;
    };
    let Expression::Identifier(object) = unwrap_static_expr(&member.object) else {
        return None;
    };
    Some((object.name.as_str(), member.property.name.as_str()))
}

fn object_builtin_name<'b>(callee: &'b Expression<'_>) -> Option<&'b str> {
    let (object, method) = static_global_method(callee)?;
    (object == "Object").then_some(method)
}

fn first_argument_is_object_literal(call: &CallExpression<'_>) -> bool {
    call.arguments
        .first()
        .and_then(Argument::as_expression)
        .is_some_and(|target| matches!(unwrap_static_expr(target), Expression::ObjectExpression(_)))
}

/// Whether `value` creates a new object: an object literal (also with a
/// spread), `Object.assign({}, ...)` or `Object.create(null)`.
fn is_fresh_object(value: &Expression<'_>) -> bool {
    match unwrap_static_expr(value) {
        Expression::ObjectExpression(_) => true,
        Expression::CallExpression(call) => match object_builtin_name(&call.callee) {
            Some("assign") => first_argument_is_object_literal(call),
            Some("create") => {
                call.arguments.len() == 1
                    && matches!(
                        call.arguments[0].as_expression().map(unwrap_static_expr),
                        Some(Expression::NullLiteral(_))
                    )
            }
            _ => false,
        },
        _ => false,
    }
}

/// Collects the fresh locals of one function: the names whose every binding
/// in the function is a declarator with a fresh object in the function scope
/// itself, and that no assignment or update targets. A parameter, a nested
/// function, a catch parameter or a declaration in an inner scope (a block,
/// a loop or a nested function) of the same name removes the name.
///
/// The visitor runs before semantic analysis, so binding symbols are not
/// available. The rule gives the same answer: when the function has only
/// function-scope bindings of a name, every reference to that name inside
/// the function resolves to one of them.
#[derive(Default)]
struct FreshLocals {
    /// Per name: the count of all bindings and the count of fresh declarators.
    bindings: FxHashMap<String, (u32, u32)>,
    reassigned: FxHashSet<String>,
    /// The scope depth of the walk: 1 is the function scope.
    depth: u32,
}

impl FreshLocals {
    fn finish(self) -> FxHashSet<String> {
        let reassigned = self.reassigned;
        self.bindings
            .into_iter()
            .filter(|(name, (all, fresh))| all == fresh && !reassigned.contains(name))
            .map(|(name, _)| name)
            .collect()
    }
}

impl<'a> Visit<'a> for FreshLocals {
    fn enter_scope(&mut self, _flags: ScopeFlags, _scope_id: &Cell<Option<ScopeId>>) {
        self.depth += 1;
    }

    fn leave_scope(&mut self) {
        self.depth -= 1;
    }

    fn visit_binding_identifier(&mut self, id: &BindingIdentifier<'a>) {
        self.bindings.entry(id.name.to_string()).or_default().0 += 1;
    }

    fn visit_variable_declarator(&mut self, declarator: &VariableDeclarator<'a>) {
        if self.depth == 1
            && let BindingPattern::BindingIdentifier(id) = &declarator.id
            && declarator.init.as_ref().is_some_and(is_fresh_object)
        {
            self.bindings.entry(id.name.to_string()).or_default().1 += 1;
        }
        walk::walk_variable_declarator(self, declarator);
    }

    fn visit_assignment_target(&mut self, target: &AssignmentTarget<'a>) {
        if let AssignmentTarget::AssignmentTargetIdentifier(id) = target {
            self.reassigned.insert(id.name.to_string());
            return;
        }
        if matches!(
            target,
            AssignmentTarget::ArrayAssignmentTarget(_)
                | AssignmentTarget::ObjectAssignmentTarget(_)
        ) {
            let mut written = WrittenRoots {
                in_target: true,
                ..WrittenRoots::default()
            };
            written.visit_assignment_target(target);
            self.reassigned.extend(written.written);
        }
        walk::walk_assignment_target(self, target);
    }

    fn visit_update_expression(&mut self, expr: &UpdateExpression<'a>) {
        if let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = &expr.argument {
            self.reassigned.insert(id.name.to_string());
        }
        walk::walk_update_expression(self, expr);
    }
}

/// Finds an expression that can have an effect outside the function: a call
/// other than an allowed pure or shallow builtin, a `new`, a tagged template,
/// a dynamic import, a `delete`, or a member write other than one level deep
/// on a fresh local.
#[derive(Default)]
struct EffectFinder {
    found: bool,
    fresh: FxHashSet<String>,
    used_globals: InertGlobals,
}

impl EffectFinder {
    fn is_fresh_root(&self, object: &Expression<'_>) -> bool {
        matches!(
            unwrap_static_expr(object),
            Expression::Identifier(id) if self.fresh.contains(id.name.as_str())
        )
    }

    /// Whether a member write target is one level deep on a fresh local.
    fn is_fresh_member_target(&self, target: &SimpleAssignmentTarget<'_>) -> bool {
        match target {
            SimpleAssignmentTarget::StaticMemberExpression(member) => {
                self.is_fresh_root(&member.object)
            }
            SimpleAssignmentTarget::ComputedMemberExpression(member) => {
                self.is_fresh_root(&member.object)
            }
            _ => false,
        }
    }

    fn shallow_builtin_global(&self, call: &CallExpression<'_>) -> Option<InertGlobals> {
        if let Some((object, method)) = static_global_method(&call.callee) {
            return match object {
                "Object" => self
                    .is_shallow_object_call(method, call)
                    .then_some(InertGlobals::OBJECT),
                "Math" => PURE_MATH_BUILTINS
                    .contains(&method)
                    .then_some(InertGlobals::MATH),
                "Number" => PURE_NUMBER_BUILTINS
                    .contains(&method)
                    .then_some(InertGlobals::NUMBER),
                "Array" => PURE_ARRAY_BUILTINS
                    .contains(&method)
                    .then_some(InertGlobals::ARRAY),
                _ => None,
            };
        }
        if let Expression::Identifier(id) = unwrap_static_expr(&call.callee)
            && PURE_NUMERIC_GLOBALS.contains(&id.name.as_str())
        {
            return Some(InertGlobals::from_name(id.name.as_str()));
        }
        None
    }

    fn is_shallow_object_call(&self, method: &str, call: &CallExpression<'_>) -> bool {
        if method == "assign" {
            return first_argument_is_object_literal(call)
                || call
                    .arguments
                    .first()
                    .and_then(Argument::as_expression)
                    .is_some_and(|target| self.is_fresh_root(target));
        }
        SHALLOW_OBJECT_BUILTINS.contains(&method)
    }
}

impl<'a> Visit<'a> for EffectFinder {
    fn visit_expression(&mut self, expr: &Expression<'a>) {
        if !self.found {
            walk::walk_expression(self, expr);
        }
    }

    fn visit_statement(&mut self, stmt: &Statement<'a>) {
        if !self.found {
            walk::walk_statement(self, stmt);
        }
    }

    fn visit_call_expression(&mut self, expr: &CallExpression<'a>) {
        let Some(global) = self.shallow_builtin_global(expr) else {
            self.found = true;
            return;
        };
        self.used_globals.insert(global);
        for argument in &expr.arguments {
            self.visit_argument(argument);
        }
    }

    fn visit_new_expression(&mut self, _expr: &NewExpression<'a>) {
        self.found = true;
    }

    fn visit_tagged_template_expression(&mut self, _expr: &TaggedTemplateExpression<'a>) {
        self.found = true;
    }

    fn visit_import_expression(&mut self, _expr: &ImportExpression<'a>) {
        self.found = true;
    }

    fn visit_unary_expression(&mut self, expr: &UnaryExpression<'a>) {
        if expr.operator == UnaryOperator::Delete {
            self.found = true;
            return;
        }
        walk::walk_unary_expression(self, expr);
    }

    fn visit_assignment_expression(&mut self, expr: &AssignmentExpression<'a>) {
        match &expr.left {
            AssignmentTarget::AssignmentTargetIdentifier(_) => {}
            target => match target.as_simple_assignment_target() {
                Some(simple) if self.is_fresh_member_target(simple) => {}
                _ => {
                    self.found = true;
                    return;
                }
            },
        }
        walk::walk_assignment_expression(self, expr);
    }

    fn visit_update_expression(&mut self, expr: &UpdateExpression<'a>) {
        if !matches!(
            expr.argument,
            SimpleAssignmentTarget::AssignmentTargetIdentifier(_)
        ) && !self.is_fresh_member_target(&expr.argument)
        {
            self.found = true;
            return;
        }
        walk::walk_update_expression(self, expr);
    }
}

/// Detects whether a class constructor contains a `return <expr>` statement,
/// which can return an arbitrary replacement object instead of `this`.
#[derive(Default)]
struct ConstructorReturnFinder {
    returns_value: bool,
}

impl<'a> Visit<'a> for ConstructorReturnFinder {
    fn visit_function(&mut self, _func: &Function<'a>, _flags: ScopeFlags) {}

    fn visit_arrow_function_expression(&mut self, _expr: &ArrowFunctionExpression<'a>) {}

    fn visit_class(&mut self, _class: &Class<'a>) {}

    fn visit_return_statement(&mut self, stmt: &ReturnStatement<'a>) {
        if stmt.argument.is_some() {
            self.returns_value = true;
        }
    }
}

/// Scans a class body for writes to `this` or handoffs of `this` to a call
/// that could replace an inert method at runtime.
#[derive(Default)]
struct ThisMemberMutator {
    mutated_props: FxHashSet<String>,
    any_prop_mutated: bool,
}

impl ThisMemberMutator {
    fn record_this_target(&mut self, target: &SimpleAssignmentTarget<'_>) {
        match target {
            SimpleAssignmentTarget::StaticMemberExpression(member)
                if matches!(
                    unwrap_static_expr(&member.object),
                    Expression::ThisExpression(_)
                ) =>
            {
                self.mutated_props.insert(member.property.name.to_string());
            }
            SimpleAssignmentTarget::ComputedMemberExpression(member)
                if matches!(
                    unwrap_static_expr(&member.object),
                    Expression::ThisExpression(_)
                ) =>
            {
                self.any_prop_mutated = true;
            }
            _ => {}
        }
    }

    fn check_argument_for_this(&mut self, arg: &Argument<'_>) {
        let expr = match arg {
            Argument::SpreadElement(spread) => &spread.argument,
            other => match other.as_expression() {
                Some(expr) => expr,
                None => return,
            },
        };
        if matches!(unwrap_static_expr(expr), Expression::ThisExpression(_)) {
            self.any_prop_mutated = true;
        }
    }
}

impl<'a> Visit<'a> for ThisMemberMutator {
    fn visit_function(&mut self, _func: &Function<'a>, _flags: ScopeFlags) {
        // A nested `function` binds its own `this`, not the enclosing class instance.
    }

    fn visit_class(&mut self, _class: &Class<'a>) {
        // A nested class binds its own `this`.
    }

    fn visit_assignment_target(&mut self, target: &AssignmentTarget<'a>) {
        if let Some(simple) = target.as_simple_assignment_target() {
            self.record_this_target(simple);
        }
        walk::walk_assignment_target(self, target);
    }

    fn visit_update_expression(&mut self, expr: &UpdateExpression<'a>) {
        self.record_this_target(&expr.argument);
        walk::walk_update_expression(self, expr);
    }

    fn visit_unary_expression(&mut self, expr: &UnaryExpression<'a>) {
        if expr.operator == UnaryOperator::Delete {
            match unwrap_static_expr(&expr.argument) {
                Expression::StaticMemberExpression(member)
                    if matches!(
                        unwrap_static_expr(&member.object),
                        Expression::ThisExpression(_)
                    ) =>
                {
                    self.mutated_props.insert(member.property.name.to_string());
                }
                Expression::ComputedMemberExpression(member)
                    if matches!(
                        unwrap_static_expr(&member.object),
                        Expression::ThisExpression(_)
                    ) =>
                {
                    self.any_prop_mutated = true;
                }
                _ => {}
            }
        }
        walk::walk_unary_expression(self, expr);
    }

    fn visit_call_expression(&mut self, expr: &CallExpression<'a>) {
        for argument in &expr.arguments {
            self.check_argument_for_this(argument);
        }
        walk::walk_call_expression(self, expr);
    }

    fn visit_new_expression(&mut self, expr: &NewExpression<'a>) {
        for argument in &expr.arguments {
            self.check_argument_for_this(argument);
        }
        walk::walk_new_expression(self, expr);
    }
}

/// First property accessed directly on a global object root
/// (`globalThis.Math.abs` -> `Static("Math")`, `globalThis[k]` -> `Computed`).
#[derive(Clone, Copy)]
enum GlobalRootMember<'a> {
    Static(&'a str),
    Computed,
}

fn global_root_member_of_expr<'e>(mut expr: &'e Expression<'e>) -> Option<GlobalRootMember<'e>> {
    let mut last_member: Option<GlobalRootMember<'e>> = None;
    loop {
        crate::cost::walk_step();
        match unwrap_static_expr(expr) {
            Expression::Identifier(id) if GLOBAL_OBJECT_ROOTS.contains(&id.name.as_str()) => {
                return last_member;
            }
            Expression::StaticMemberExpression(member) => {
                last_member = Some(GlobalRootMember::Static(member.property.name.as_str()));
                expr = &member.object;
            }
            Expression::ComputedMemberExpression(member) => {
                last_member = Some(GlobalRootMember::Computed);
                expr = &member.object;
            }
            Expression::ChainExpression(chain) => match &chain.expression {
                ChainElement::StaticMemberExpression(member) => {
                    last_member = Some(GlobalRootMember::Static(member.property.name.as_str()));
                    expr = &member.object;
                }
                ChainElement::ComputedMemberExpression(member) => {
                    last_member = Some(GlobalRootMember::Computed);
                    expr = &member.object;
                }
                _ => return None,
            },
            _ => return None,
        }
    }
}

fn global_root_member_of_target<'e>(
    target: &'e SimpleAssignmentTarget<'e>,
) -> Option<GlobalRootMember<'e>> {
    match target {
        SimpleAssignmentTarget::StaticMemberExpression(member) => {
            if let Expression::Identifier(id) = unwrap_static_expr(&member.object)
                && GLOBAL_OBJECT_ROOTS.contains(&id.name.as_str())
            {
                return Some(GlobalRootMember::Static(member.property.name.as_str()));
            }
            global_root_member_of_expr(&member.object)
        }
        SimpleAssignmentTarget::ComputedMemberExpression(member) => {
            if let Expression::Identifier(id) = unwrap_static_expr(&member.object)
                && GLOBAL_OBJECT_ROOTS.contains(&id.name.as_str())
            {
                return Some(GlobalRootMember::Computed);
            }
            global_root_member_of_expr(&member.object)
        }
        _ => None,
    }
}

/// Tracks names that the module writes, deletes, or escapes (through aliasing,
/// call arguments, object/array placement, or returns), builtin globals bound
/// or mutated through global-object aliases, and class names that another
/// class extends. The walk does not track scopes, so a write or escape of a
/// shadowing local also counts, which keeps more sink sites.
#[derive(Default)]
struct WrittenRoots {
    /// Names targeted by an assignment, update, or `delete`.
    written: FxHashSet<String>,
    /// Names referenced in an escaping position (call/`new` argument, variable
    /// initializer or assignment RHS, object/array literal, return, or
    /// `X.prototype` access).
    escaped: FxHashSet<String>,
    in_target: bool,
    /// Span of the immediate expression in a non-escaping read position
    /// (callee of a call/`new`, object of a non-`prototype` member read,
    /// `typeof`/`!`/`void` operand, equality/`instanceof` operand, or `extends`
    /// base).
    non_escaping_expr: Option<Span>,
    /// Builtin globals bound anywhere in the module or mutated/escaped through
    /// a global object root (`globalThis.Math.abs = ...`).
    bound_globals: InertGlobals,
    /// Class names extended by another class in the module (`class Sub extends Base`).
    subclassed_classes: FxHashSet<String>,
}

impl WrittenRoots {
    fn mark_global_member(&mut self, member: GlobalRootMember<'_>) {
        match member {
            GlobalRootMember::Static(name) => {
                self.bound_globals.insert(InertGlobals::from_name(name));
            }
            GlobalRootMember::Computed => {
                self.bound_globals.insert(InertGlobals::ALL_MASK);
            }
        }
    }

    fn visit_non_escaping(&mut self, expr: &Expression<'_>) {
        let unwrapped = unwrap_static_expr(expr);
        let outer = self.non_escaping_expr.replace(unwrapped.span());
        self.visit_expression(unwrapped);
        self.non_escaping_expr = outer;
    }

    fn global_is_compromised(&self, globals: InertGlobals) -> bool {
        if globals.is_empty() {
            return false;
        }
        if self.bound_globals.intersects(globals) {
            return true;
        }
        if GLOBAL_OBJECT_ROOTS
            .iter()
            .any(|root| self.written.contains(*root) || self.escaped.contains(*root))
        {
            return true;
        }
        InertGlobals::ALL.iter().any(|&(bit, name)| {
            globals.intersects(bit) && (self.written.contains(name) || self.escaped.contains(name))
        })
    }

    fn callee_is_compromised(&self, sinks: &InertCalleeSinks) -> bool {
        if self.global_is_compromised(sinks.used_globals) || self.written.contains(&sinks.root) {
            return true;
        }
        match &sinks.kind {
            InertCalleeKind::BareFunction => false,
            InertCalleeKind::ObjectMember => self.escaped.contains(&sinks.root),
            InertCalleeKind::ClassInstanceMember {
                class_name,
                from_type_annotation,
            } => {
                self.escaped.contains(&sinks.root)
                    || self.written.contains(class_name)
                    || self.escaped.contains(class_name)
                    || (*from_type_annotation && self.subclassed_classes.contains(class_name))
            }
        }
    }
}

impl<'a> Visit<'a> for WrittenRoots {
    // Type-only AST nodes have no runtime effect and cannot bind, write, or
    // escape values (`words: Words` references `Words` only at compile time).
    fn visit_ts_type(&mut self, _ty: &TSType<'a>) {}
    fn visit_ts_type_annotation(&mut self, _ann: &TSTypeAnnotation<'a>) {}
    fn visit_ts_type_parameter_declaration(&mut self, _decl: &TSTypeParameterDeclaration<'a>) {}
    fn visit_ts_type_parameter_instantiation(&mut self, _inst: &TSTypeParameterInstantiation<'a>) {}
    fn visit_ts_type_alias_declaration(&mut self, _decl: &TSTypeAliasDeclaration<'a>) {}
    fn visit_ts_interface_declaration(&mut self, _decl: &TSInterfaceDeclaration<'a>) {}

    fn visit_binding_identifier(&mut self, id: &BindingIdentifier<'a>) {
        self.bound_globals
            .insert(InertGlobals::from_name(id.name.as_str()));
    }

    fn visit_class(&mut self, class: &Class<'a>) {
        if let Some(heritage) = &class.heritage {
            let base = unwrap_static_expr(&heritage.expression);
            if let Expression::Identifier(id) = base {
                self.subclassed_classes.insert(id.name.to_string());
            }
            for decorator in &class.decorators {
                self.visit_decorator(decorator);
            }
            if let Some(id) = &class.id {
                self.visit_binding_identifier(id);
            }
            self.visit_non_escaping(&heritage.expression);
            self.visit_class_body(&class.body);
            return;
        }
        walk::walk_class(self, class);
    }

    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        if self.in_target {
            self.written.insert(id.name.to_string());
            return;
        }
        if self.non_escaping_expr == Some(id.span) {
            return;
        }
        self.escaped.insert(id.name.to_string());
    }

    fn visit_assignment_target(&mut self, target: &AssignmentTarget<'a>) {
        if self.in_target
            && let Some(simple) = target.as_simple_assignment_target()
            && let Some(member) = global_root_member_of_target(simple)
        {
            self.mark_global_member(member);
        }
        walk::walk_assignment_target(self, target);
    }

    fn visit_assignment_expression(&mut self, expr: &AssignmentExpression<'a>) {
        let outer_target = std::mem::replace(&mut self.in_target, true);
        let outer_non_escaping = self.non_escaping_expr.take();
        self.visit_assignment_target(&expr.left);
        self.in_target = outer_target;
        self.visit_expression(&expr.right);
        self.non_escaping_expr = outer_non_escaping;
    }

    fn visit_update_expression(&mut self, expr: &UpdateExpression<'a>) {
        let outer_target = std::mem::replace(&mut self.in_target, true);
        let outer_non_escaping = self.non_escaping_expr.take();
        if let Some(member) = global_root_member_of_target(&expr.argument) {
            self.mark_global_member(member);
        }
        self.visit_simple_assignment_target(&expr.argument);
        self.in_target = outer_target;
        self.non_escaping_expr = outer_non_escaping;
    }

    fn visit_unary_expression(&mut self, expr: &UnaryExpression<'a>) {
        match expr.operator {
            UnaryOperator::Delete => {
                let outer_target = std::mem::replace(&mut self.in_target, true);
                let outer_non_escaping = self.non_escaping_expr.take();
                if let Some(member) = global_root_member_of_expr(&expr.argument) {
                    self.mark_global_member(member);
                }
                self.visit_expression(&expr.argument);
                self.in_target = outer_target;
                self.non_escaping_expr = outer_non_escaping;
            }
            UnaryOperator::Typeof | UnaryOperator::LogicalNot | UnaryOperator::Void => {
                self.visit_non_escaping(&expr.argument);
            }
            _ => walk::walk_unary_expression(self, expr),
        }
    }

    fn visit_binary_expression(&mut self, expr: &BinaryExpression<'a>) {
        if matches!(
            expr.operator,
            BinaryOperator::Equality
                | BinaryOperator::Inequality
                | BinaryOperator::StrictEquality
                | BinaryOperator::StrictInequality
                | BinaryOperator::Instanceof
        ) {
            self.visit_non_escaping(&expr.left);
            self.visit_non_escaping(&expr.right);
            return;
        }
        walk::walk_binary_expression(self, expr);
    }

    fn visit_static_member_expression(&mut self, member: &StaticMemberExpression<'a>) {
        let is_non_escaping = !self.in_target && self.non_escaping_expr == Some(member.span);
        if !is_non_escaping
            && let Expression::Identifier(id) = unwrap_static_expr(&member.object)
            && GLOBAL_OBJECT_ROOTS.contains(&id.name.as_str())
        {
            self.bound_globals
                .insert(InertGlobals::from_name(member.property.name.as_str()));
        }
        if !self.in_target && member.property.name != "prototype" {
            self.visit_non_escaping(&member.object);
            return;
        }
        let outer_non_escaping = self.non_escaping_expr.take();
        self.visit_expression(&member.object);
        self.non_escaping_expr = outer_non_escaping;
    }

    fn visit_computed_member_expression(&mut self, member: &ComputedMemberExpression<'a>) {
        if !self.in_target {
            if let Expression::Identifier(id) = unwrap_static_expr(&member.object)
                && GLOBAL_OBJECT_ROOTS.contains(&id.name.as_str())
                && self.non_escaping_expr != Some(member.span)
            {
                self.bound_globals.insert(InertGlobals::ALL_MASK);
            }
            self.visit_non_escaping(&member.object);
            let outer_non_escaping = self.non_escaping_expr.take();
            self.visit_expression(&member.expression);
            self.non_escaping_expr = outer_non_escaping;
            return;
        }
        walk::walk_computed_member_expression(self, member);
    }

    fn visit_chain_expression(&mut self, chain: &ChainExpression<'a>) {
        let is_non_escaping = !self.in_target && self.non_escaping_expr == Some(chain.span);
        let outer = if is_non_escaping {
            self.non_escaping_expr.replace(chain.expression.span())
        } else {
            self.non_escaping_expr.take()
        };
        walk::walk_chain_expression(self, chain);
        self.non_escaping_expr = outer;
    }

    fn visit_call_expression(&mut self, expr: &CallExpression<'a>) {
        self.visit_non_escaping(&expr.callee);
        let outer_non_escaping = self.non_escaping_expr.take();
        for argument in &expr.arguments {
            self.visit_argument(argument);
        }
        self.non_escaping_expr = outer_non_escaping;
    }

    fn visit_new_expression(&mut self, expr: &NewExpression<'a>) {
        self.visit_non_escaping(&expr.callee);
        let outer_non_escaping = self.non_escaping_expr.take();
        for argument in &expr.arguments {
            self.visit_argument(argument);
        }
        self.non_escaping_expr = outer_non_escaping;
    }
}

/// How an inert callee was resolved, which determines which module mutations
/// can invalidate it.
pub(super) enum InertCalleeKind {
    /// A bare function binding (`request(x)`). Only a reassignment of the
    /// binding can change what it invokes; passing the function value to
    /// another call cannot rebind it.
    BareFunction,
    /// A method on an object literal (`utils.merge(a, b)`) or a static class
    /// method (`Words.merge(a, b)`). A reassignment, member write, or escaping
    /// the object (aliasing or passing to a call) can replace the method.
    ObjectMember,
    /// An instance method on a local class (`words.merge(a, b)`). Invalidated
    /// by mutating or escaping the receiver, mutating or escaping the class or
    /// its prototype, or (when resolved from a type annotation) subclassing
    /// the class in the module.
    ClassInstanceMember {
        class_name: String,
        from_type_annotation: bool,
    },
}

/// Resolved inert-callee metadata for one call site.
pub(super) struct InertCalleeMatch {
    pub(super) root: String,
    pub(super) kind: InertCalleeKind,
    pub(super) used_globals: InertGlobals,
}

/// The sink sites `start..end` of one call of an inert callee named by `root`.
pub(super) struct InertCalleeSinks {
    root: String,
    kind: InertCalleeKind,
    used_globals: InertGlobals,
    start: usize,
    end: usize,
}

/// The builtin globals used by a shallow-safe function body, or `None` when
/// the function has an effect or no body (an overload or ambient declaration).
fn inert_function_globals(function: &Function<'_>) -> Option<InertGlobals> {
    function.body.as_ref()?;
    let mut locals = FreshLocals::default();
    locals.visit_function(function, ScopeFlags::Function);
    let mut finder = EffectFinder {
        fresh: locals.finish(),
        ..EffectFinder::default()
    };
    finder.visit_function(function, ScopeFlags::Function);
    (!finder.found).then_some(finder.used_globals)
}

fn inert_arrow_globals(arrow: &ArrowFunctionExpression<'_>) -> Option<InertGlobals> {
    let mut locals = FreshLocals::default();
    locals.visit_arrow_function_expression(arrow);
    let mut finder = EffectFinder {
        fresh: locals.finish(),
        ..EffectFinder::default()
    };
    finder.visit_arrow_function_expression(arrow);
    (!finder.found).then_some(finder.used_globals)
}

fn inert_function_value_globals(value: &Expression<'_>) -> Option<InertGlobals> {
    match unwrap_static_expr(value) {
        Expression::FunctionExpression(function) => inert_function_globals(function),
        Expression::ArrowFunctionExpression(arrow) => inert_arrow_globals(arrow),
        _ => None,
    }
}

/// Per-scope (instance or static) method accumulator for a class body.
///
/// Own class fields run during construction (or static initialization) after
/// prototype/class methods are defined, so a computed field or a non-inert
/// own field overrides a same-named method regardless of source order.
#[derive(Default)]
struct ClassMemberBucket {
    prototype_methods: FxHashMap<String, InertGlobals>,
    own_inert_fields: FxHashMap<String, InertGlobals>,
    own_non_inert_fields: FxHashSet<String>,
    has_computed_field: bool,
    mutator: ThisMemberMutator,
}

impl ClassMemberBucket {
    fn record_prototype_method(&mut self, key: String, inert: Option<InertGlobals>) {
        match inert {
            Some(globals) => {
                self.prototype_methods.insert(key, globals);
            }
            None => {
                self.prototype_methods.remove(&key);
            }
        }
    }

    fn record_own_field(&mut self, key: String, inert: Option<InertGlobals>) {
        match inert {
            Some(globals) => {
                self.own_non_inert_fields.remove(&key);
                self.own_inert_fields.insert(key, globals);
            }
            None => {
                self.own_inert_fields.remove(&key);
                self.own_non_inert_fields.insert(key);
            }
        }
    }

    fn finish(self) -> Option<InertMethodMap> {
        if self.has_computed_field || self.mutator.any_prop_mutated {
            return None;
        }
        let mut combined = self.prototype_methods;
        for name in &self.own_non_inert_fields {
            combined.remove(name);
        }
        for (name, globals) in self.own_inert_fields {
            combined.insert(name, globals);
        }
        if !self.mutator.mutated_props.is_empty() {
            combined.retain(|name, _| !self.mutator.mutated_props.contains(name));
        }
        (!combined.is_empty()).then(|| Arc::new(combined))
    }
}

/// Collect the inert instance and static methods of a local class.
///
/// Ambient classes (`declare class`), subclasses (`extends Base`), decorated
/// classes, and classes whose constructor returns a value are skipped because
/// their runtime implementation or constructed instance may differ. Any
/// `this.m =` assignment, `this[k] =` write, `delete this.m`, constructor
/// parameter property, computed field, non-inert own field, or call taking
/// `this` removes affected methods.
fn inert_class_binding(class: &Class<'_>) -> Option<SinkBinding> {
    if class.declare || class.heritage.is_some() || !class.decorators.is_empty() {
        return None;
    }
    let mut instance = ClassMemberBucket::default();
    let mut static_bucket = ClassMemberBucket::default();

    for element in &class.body.body {
        collect_class_element(element, &mut instance, &mut static_bucket);
    }

    let instance_methods = instance.finish();
    let static_methods = static_bucket.finish();

    (instance_methods.is_some() || static_methods.is_some()).then_some(SinkBinding::InertClass {
        instance_methods,
        static_methods,
    })
}

fn collect_class_element(
    element: &ClassElement<'_>,
    instance: &mut ClassMemberBucket,
    static_bucket: &mut ClassMemberBucket,
) {
    match element {
        ClassElement::MethodDefinition(method) => {
            collect_class_method(method, instance, static_bucket);
        }
        ClassElement::PropertyDefinition(prop) => {
            let bucket = if prop.r#static {
                static_bucket
            } else {
                instance
            };
            if let Some(value) = &prop.value {
                bucket.mutator.visit_expression(value);
            }
            let key = (!prop.key.is_computed())
                .then(|| prop.key.static_name().map(|name| name.text().into_owned()))
                .flatten();
            let Some(key) = key else {
                bucket.has_computed_field = true;
                return;
            };
            let inert = (prop.decorators.is_empty() && !prop.declare)
                .then(|| prop.value.as_ref().and_then(inert_function_value_globals))
                .flatten();
            bucket.record_own_field(key, inert);
        }
        ClassElement::AccessorProperty(prop) => {
            let bucket = if prop.r#static {
                static_bucket
            } else {
                instance
            };
            if let Some(value) = &prop.value {
                bucket.mutator.visit_expression(value);
            }
            let key = (!prop.key.is_computed())
                .then(|| prop.key.static_name().map(|name| name.text().into_owned()))
                .flatten();
            match key {
                Some(key) => bucket.record_own_field(key, None),
                None => bucket.has_computed_field = true,
            }
        }
        ClassElement::StaticBlock(block) => {
            static_bucket.mutator.visit_static_block(block);
        }
        ClassElement::TSIndexSignature(_) => {}
    }
}

fn collect_class_method(
    method: &MethodDefinition<'_>,
    instance: &mut ClassMemberBucket,
    static_bucket: &mut ClassMemberBucket,
) {
    if method.kind == MethodDefinitionKind::Constructor {
        for param in &method.value.params.items {
            if param.accessibility.is_some() || param.readonly {
                for id in param.pattern.get_binding_identifiers() {
                    instance.mutator.mutated_props.insert(id.name.to_string());
                }
            }
        }
        instance
            .mutator
            .visit_formal_parameters(&method.value.params);
        if let Some(body) = &method.value.body {
            let mut returns = ConstructorReturnFinder::default();
            returns.visit_function_body(body);
            if returns.returns_value {
                instance.mutator.any_prop_mutated = true;
            }
            instance.mutator.visit_function_body(body);
        }
        return;
    }
    let bucket = if method.r#static {
        static_bucket
    } else {
        instance
    };
    bucket.mutator.visit_formal_parameters(&method.value.params);
    if let Some(body) = &method.value.body {
        bucket.mutator.visit_function_body(body);
    }
    let key = (!method.key.is_computed())
        .then(|| {
            method
                .key
                .static_name()
                .map(|name| name.text().into_owned())
        })
        .flatten();
    let Some(key) = key else {
        bucket.prototype_methods.clear();
        return;
    };
    if method.value.body.is_none() {
        if method.r#type == MethodDefinitionType::TSAbstractMethodDefinition {
            bucket.prototype_methods.remove(&key);
        }
        return;
    }
    let inert = (method.kind == MethodDefinitionKind::Method && method.decorators.is_empty())
        .then(|| inert_function_globals(&method.value))
        .flatten();
    bucket.record_prototype_method(key, inert);
}

/// The sink binding of an inert function value, a class expression with inert
/// methods, or an object literal with inert inline methods
/// (`{ merge(a, b) { return a + b; } }`). A later property of the same name
/// removes a method. A spread or a computed key can replace any method, so it
/// removes all earlier methods.
pub(super) fn inert_value_binding(value: &Expression<'_>) -> Option<SinkBinding> {
    if let Some(used_globals) = inert_function_value_globals(value) {
        return Some(SinkBinding::InertFunction {
            used_globals,
            from_type_annotation: false,
        });
    }
    match unwrap_static_expr(value) {
        Expression::ClassExpression(class) => inert_class_binding(class),
        Expression::ObjectExpression(object) => inert_object_literal_binding(object),
        _ => None,
    }
}

fn inert_object_literal_binding(object: &ObjectExpression<'_>) -> Option<SinkBinding> {
    let mut methods: FxHashMap<String, InertGlobals> = FxHashMap::default();
    for property in &object.properties {
        match property {
            ObjectPropertyKind::ObjectProperty(property) => {
                let Some(key) = property
                    .key
                    .static_name()
                    .filter(|_| !property.key.is_computed())
                else {
                    methods.clear();
                    continue;
                };
                let key = key.text().into_owned();
                if let Some(used_globals) = inert_function_value_globals(&property.value) {
                    methods.insert(key, used_globals);
                } else {
                    methods.remove(&key);
                }
            }
            ObjectPropertyKind::MethodProperty(method) => {
                let Some(key) = method
                    .key
                    .static_name()
                    .filter(|_| !method.key.is_computed())
                else {
                    methods.clear();
                    continue;
                };
                let key = key.text().into_owned();
                if method.kind == ObjectMethodKind::Method
                    && let Some(used_globals) = inert_function_globals(&method.value)
                {
                    methods.insert(key, used_globals);
                } else {
                    methods.remove(&key);
                }
            }
            ObjectPropertyKind::SpreadProperty(_) => {
                methods.clear();
            }
        }
    }
    (!methods.is_empty()).then(|| SinkBinding::InertMethods(Arc::new(methods)))
}

/// Single-pass classification of a TypeScript type subtree for pure scalar
/// function signatures. Avoids repeated traversal on nested parenthesized
/// unions such as `(((number | null) | null) | null)`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ScalarTypeClass {
    Invalid,
    Nullish,
    Scalar,
}

fn classify_scalar_type(ty: &TSType<'_>, allow_strings: bool) -> ScalarTypeClass {
    crate::cost::walk_step();
    match ty {
        TSType::TSNumberKeyword(_)
        | TSType::TSBooleanKeyword(_)
        | TSType::TSBigIntKeyword(_)
        | TSType::TSSymbolKeyword(_) => ScalarTypeClass::Scalar,
        TSType::TSStringKeyword(_) => {
            if allow_strings {
                ScalarTypeClass::Scalar
            } else {
                ScalarTypeClass::Invalid
            }
        }
        TSType::TSNullKeyword(_) | TSType::TSUndefinedKeyword(_) => ScalarTypeClass::Nullish,
        TSType::TSLiteralType(lit) => {
            if allow_strings
                || matches!(
                    lit.literal,
                    TSLiteral::NumericLiteral(_)
                        | TSLiteral::BooleanLiteral(_)
                        | TSLiteral::BigIntLiteral(_)
                        | TSLiteral::UnaryExpression(_)
                )
            {
                ScalarTypeClass::Scalar
            } else {
                ScalarTypeClass::Invalid
            }
        }
        TSType::TSParenthesizedType(paren) => {
            classify_scalar_type(&paren.type_annotation, allow_strings)
        }
        TSType::TSUnionType(union) => {
            if union.types.is_empty() {
                return ScalarTypeClass::Invalid;
            }
            let mut has_scalar = false;
            for member in &union.types {
                match classify_scalar_type(member, allow_strings) {
                    ScalarTypeClass::Invalid => return ScalarTypeClass::Invalid,
                    ScalarTypeClass::Scalar => has_scalar = true,
                    ScalarTypeClass::Nullish => {}
                }
            }
            if has_scalar {
                ScalarTypeClass::Scalar
            } else {
                ScalarTypeClass::Nullish
            }
        }
        _ => ScalarTypeClass::Invalid,
    }
}

/// Whether `ty` is a function type whose parameters are all non-string scalar
/// primitives and whose return type is a synchronous scalar primitive (e.g.
/// `(n: number) => number`). No name-only call sink in the security catalogue
/// matches this signature.
fn is_pure_scalar_ts_function_type(ty: &TSType<'_>) -> bool {
    match ty {
        TSType::TSParenthesizedType(paren) => {
            is_pure_scalar_ts_function_type(&paren.type_annotation)
        }
        TSType::TSFunctionType(function) => {
            if function.this_param.is_some()
                || function.type_parameters.is_some()
                || function.params.rest.is_some()
                || function.params.items.is_empty()
            {
                return false;
            }
            let all_params_scalar = function.params.items.iter().all(|param| {
                param.type_annotation.as_deref().is_some_and(|ann| {
                    classify_scalar_type(&ann.type_annotation, false) == ScalarTypeClass::Scalar
                })
            });
            all_params_scalar
                && classify_scalar_type(&function.return_type.type_annotation, true)
                    == ScalarTypeClass::Scalar
        }
        _ => false,
    }
}

/// Extract a single named class type from `ty`, unwrapping parentheses,
/// `Readonly<T>`, and `T | null | undefined`. Returns `None` for unions of
/// multiple named types, intersections, or non-identifier references.
fn extract_single_class_type_name<'t>(ty: &'t TSType<'_>) -> Option<&'t str> {
    crate::cost::walk_step();
    match ty {
        TSType::TSParenthesizedType(paren) => {
            extract_single_class_type_name(&paren.type_annotation)
        }
        TSType::TSTypeReference(reference) => {
            let TSTypeName::IdentifierReference(id) = &reference.type_name else {
                return None;
            };
            if id.name == "Readonly"
                && let Some(args) = reference.type_arguments.as_deref()
                && args.params.len() == 1
            {
                return extract_single_class_type_name(&args.params[0]);
            }
            Some(id.name.as_str())
        }
        TSType::TSUnionType(union) => {
            let mut target = None;
            for member in &union.types {
                if matches!(
                    member,
                    TSType::TSNullKeyword(_) | TSType::TSUndefinedKeyword(_)
                ) {
                    continue;
                }
                let name = extract_single_class_type_name(member)?;
                if target.is_some_and(|existing| existing != name) {
                    return None;
                }
                target = Some(name);
            }
            target
        }
        _ => None,
    }
}

/// Whether `expr` contains a TypeScript type assertion (`as T` or `<T>expr`)
/// at the outer level, which can bypass a parameter's declared type contract.
fn has_outer_type_assertion(expr: &Expression<'_>) -> bool {
    match expr {
        Expression::ParenthesizedExpression(paren) => has_outer_type_assertion(&paren.expression),
        Expression::TSAsExpression(_) | Expression::TSTypeAssertion(_) => true,
        Expression::TSNonNullExpression(non_null) => has_outer_type_assertion(&non_null.expression),
        Expression::TSSatisfiesExpression(sat) => has_outer_type_assertion(&sat.expression),
        _ => false,
    }
}

fn call_has_type_assertion_arg(arguments: &[Argument<'_>]) -> bool {
    arguments
        .iter()
        .any(|arg| arg.as_expression().is_some_and(has_outer_type_assertion))
}

/// The value that a module-scope declaration binds to a name.
enum DeclaredValue<'d, 'a> {
    Function(&'d Function<'a>),
    Init(Option<&'d Expression<'a>>),
}

impl DeclaredValue<'_, '_> {
    fn inert_globals(&self) -> Option<InertGlobals> {
        match self {
            Self::Function(function) => inert_function_globals(function),
            Self::Init(init) => init.and_then(inert_function_value_globals),
        }
    }
}

/// The names that a function or variable declaration binds. A function
/// without a body (an overload signature) binds no value.
fn declared_bindings<'d, 'a>(
    declaration: &'d Declaration<'a>,
) -> Vec<(&'d str, DeclaredValue<'d, 'a>)> {
    match declaration {
        Declaration::FunctionDeclaration(function) if function.body.is_some() => function
            .id
            .iter()
            .map(|id| (id.name.as_str(), DeclaredValue::Function(function)))
            .collect(),
        Declaration::VariableDeclaration(variable) => variable
            .declarations
            .iter()
            .filter_map(|declarator| match &declarator.id {
                BindingPattern::BindingIdentifier(id) => Some((
                    id.name.as_str(),
                    DeclaredValue::Init(declarator.init.as_ref()),
                )),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// The module-scope functions with a shallow-safe body: function
/// declarations and variables bound to a function or arrow expression. A
/// name with a second, non-inert binding is left out.
fn module_inert_functions(program: &Program<'_>) -> FxHashMap<String, InertGlobals> {
    let mut inert: FxHashMap<String, InertGlobals> = FxHashMap::default();
    let mut other = FxHashSet::default();
    for statement in &program.body {
        let declaration = match statement {
            Statement::ExportDeclaration(export) => Some(&export.declaration),
            _ => statement.as_declaration(),
        };
        for (name, value) in declaration.map_or_default(declared_bindings) {
            if let Some(globals) = value.inert_globals() {
                inert.insert(name.to_string(), globals);
            } else {
                other.insert(name.to_string());
            }
        }
    }
    inert.retain(|name, _| !other.contains(name));
    inert
}

/// A shallow-safe default export and the local name behind it, if any.
enum InertDefault {
    Anonymous(InertGlobals),
    Local(String, InertGlobals),
}

/// The shallow-safe default export, or `None` when the default export is not
/// shallow-safe.
fn inert_default_export(
    declaration: &ExportDefaultDeclarationKind<'_>,
    locals: &FxHashMap<String, InertGlobals>,
) -> Option<InertDefault> {
    if let ExportDefaultDeclarationKind::FunctionDeclaration(function) = declaration {
        return inert_function_globals(function).map(|globals| {
            function
                .id
                .as_ref()
                .map_or(InertDefault::Anonymous(globals), |id| {
                    InertDefault::Local(id.name.to_string(), globals)
                })
        });
    }
    let value = declaration.as_expression()?;
    if let Some(globals) = inert_function_value_globals(value) {
        return Some(InertDefault::Anonymous(globals));
    }
    match unwrap_static_expr(value) {
        Expression::Identifier(id) => locals
            .get(id.name.as_str())
            .copied()
            .map(|globals| InertDefault::Local(id.name.to_string(), globals)),
        _ => None,
    }
}

/// The export names of the module's shallow-safe functions, each with the
/// local name that a write can replace and the globals its body used. An
/// anonymous default export has no local name. A re-export
/// (`export { merge } from "./merge"`) is not recorded: the analysis follows
/// one import hop only.
fn inert_export_candidates(program: &Program<'_>) -> Vec<(String, Option<String>, InertGlobals)> {
    let locals = module_inert_functions(program);
    let mut exports = Vec::new();
    for statement in &program.body {
        match statement {
            Statement::ExportDeclaration(export) => {
                for (name, _) in declared_bindings(&export.declaration) {
                    if let Some(&globals) = locals.get(name) {
                        exports.push((name.to_string(), Some(name.to_string()), globals));
                    }
                }
            }
            Statement::ExportNamedDeclaration(export) if !export.export_kind.is_type() => {
                for specifier in &export.specifiers {
                    let local = specifier.local.name();
                    if !specifier.export_kind.is_type()
                        && let Some(&globals) = locals.get(local.as_str())
                    {
                        exports.push((
                            specifier.exported.name().to_string(),
                            Some(local.to_string()),
                            globals,
                        ));
                    }
                }
            }
            Statement::ExportDefaultDeclaration(export) => {
                if let Some(inert) = inert_default_export(&export.declaration, &locals) {
                    let (local, globals) = match inert {
                        InertDefault::Anonymous(globals) => (None, globals),
                        InertDefault::Local(name, globals) => (Some(name), globals),
                    };
                    exports.push(("default".to_string(), local, globals));
                }
            }
            _ => {}
        }
    }
    exports
}

impl ModuleInfoExtractor {
    /// Append the security facts of this extractor to `info`.
    pub(crate) fn merge_security_info(&mut self, info: &mut ModuleInfo) {
        info.update_security_facts(|facts| {
            facts.security_sinks.append(&mut self.security_sinks);
            facts.security_sinks_skipped += self.security_sinks_skipped;
            facts
                .security_unresolved_callee_sites
                .append(&mut self.security_unresolved_callee_sites);
            facts
                .inert_function_exports
                .append(&mut self.inert_function_exports);
            facts.tainted_bindings.append(&mut self.tainted_bindings);
            facts
                .sanitized_sink_args
                .append(&mut self.sanitized_sink_args);
            facts
                .security_control_sites
                .append(&mut self.security_control_sites);
            facts
                .markup_sink_anchors
                .append(&mut self.markup_sink_anchors);
        });
    }

    /// Resolve a `new ClassName(...)` expression to an inert class instance
    /// binding when `ClassName` is a local class with inert instance methods.
    pub(super) fn inert_new_class_binding(&self, value: &Expression<'_>) -> Option<SinkBinding> {
        let Expression::NewExpression(new_expr) = unwrap_static_expr(value) else {
            return None;
        };
        let Expression::Identifier(class_id) = unwrap_static_expr(&new_expr.callee) else {
            return None;
        };
        let Some(SinkBinding::InertClass {
            instance_methods: Some(methods),
            ..
        }) = self.sink_binding(class_id.name.as_str())
        else {
            return None;
        };
        Some(SinkBinding::InertClassInstance {
            class_name: class_id.name.to_string(),
            methods: Arc::clone(methods),
            from_type_annotation: false,
        })
    }

    /// Resolve a TypeScript type annotation on a formal parameter to an inert
    /// sink binding: either a pure non-string scalar function signature
    /// (`(n: number) => number`, or a local alias of one) or a local class
    /// with inert instance methods (`words: Words`).
    fn sink_binding_from_parameter_type(&self, ty: &TSType<'_>) -> Option<SinkBinding> {
        if self.is_pure_scalar_function_type(ty) {
            return Some(SinkBinding::InertFunction {
                used_globals: InertGlobals::EMPTY,
                from_type_annotation: true,
            });
        }
        let class_name = extract_single_class_type_name(ty)?;
        match nearest_type_binding(&self.function_type_alias_scopes, class_name) {
            None
            | Some(FunctionTypeAliasBinding::ClassSelf | FunctionTypeAliasBinding::LocalClass) => {}
            Some(
                FunctionTypeAliasBinding::Function(_)
                | FunctionTypeAliasBinding::Store(_)
                | FunctionTypeAliasBinding::NonFunction,
            ) => return None,
        }
        let Some(SinkBinding::InertClass {
            instance_methods: Some(methods),
            ..
        }) = self.sink_binding(class_name)
        else {
            return None;
        };
        Some(SinkBinding::InertClassInstance {
            class_name: class_name.to_string(),
            methods: Arc::clone(methods),
            from_type_annotation: true,
        })
    }

    fn is_pure_scalar_function_type(&self, ty: &TSType<'_>) -> bool {
        if is_pure_scalar_ts_function_type(ty) {
            return true;
        }
        match ty {
            TSType::TSParenthesizedType(paren) => {
                self.is_pure_scalar_function_type(&paren.type_annotation)
            }
            TSType::TSTypeReference(reference) => {
                if reference.type_arguments.is_some() {
                    return false;
                }
                let TSTypeName::IdentifierReference(id) = &reference.type_name else {
                    return false;
                };
                self.sink_aliases
                    .pure_scalar_fn_type_aliases
                    .contains(id.name.as_str())
                    && nearest_type_binding(&self.function_type_alias_scopes, id.name.as_str())
                        .is_none()
            }
            _ => false,
        }
    }

    /// Collect inert sink bindings from a function's formal parameter type
    /// annotations before pushing the function's own declaration scope, so a
    /// parameter named after a class still resolves the outer class.
    pub(in crate::visitor) fn collect_parameter_sink_bindings(
        &self,
        params: &FormalParameters<'_>,
    ) -> ParameterSinkBindings {
        let mut bindings = FxHashMap::default();
        if self
            .flags
            .contains(crate::visitor::VisitorFlags::SKIP_SECURITY)
        {
            return ParameterSinkBindings(bindings);
        }
        for param in &params.items {
            if param.initializer.is_some() {
                continue;
            }
            let BindingPattern::BindingIdentifier(id) = &param.pattern else {
                continue;
            };
            let Some(type_annotation) = param.type_annotation.as_deref() else {
                continue;
            };
            if let Some(binding) =
                self.sink_binding_from_parameter_type(&type_annotation.type_annotation)
            {
                bindings.insert(id.name.to_string(), binding);
            }
        }
        ParameterSinkBindings(bindings)
    }

    /// The inert callee match when `receiver` calls an inert local function,
    /// an inert inline method of a local object literal, a static method of a
    /// local class, or an instance method on a local class instance. Calls
    /// resolved from a parameter type annotation stay conservative when an
    /// argument uses an explicit type assertion (`as any`).
    pub(super) fn inert_local_callee(
        &self,
        receiver: &ReceiverPath,
        arguments: &[Argument<'_>],
    ) -> Option<InertCalleeMatch> {
        if !receiver.is_static() {
            return None;
        }
        let path = receiver.path.as_str();
        let (root, rest) = match path.split_once('.') {
            Some((root, rest)) => (root, Some(rest)),
            None => (path, None),
        };
        let (kind, used_globals) = match (self.sink_binding(root), rest) {
            (
                Some(SinkBinding::InertFunction {
                    used_globals,
                    from_type_annotation,
                }),
                None,
            ) => {
                if *from_type_annotation && call_has_type_assertion_arg(arguments) {
                    return None;
                }
                (InertCalleeKind::BareFunction, *used_globals)
            }
            (
                Some(
                    SinkBinding::InertMethods(methods)
                    | SinkBinding::InertClass {
                        static_methods: Some(methods),
                        ..
                    },
                ),
                Some(method),
            ) => {
                let used_globals = *methods.get(method)?;
                (InertCalleeKind::ObjectMember, used_globals)
            }
            (
                Some(SinkBinding::InertClassInstance {
                    class_name,
                    methods,
                    from_type_annotation,
                }),
                Some(method),
            ) => {
                if *from_type_annotation && call_has_type_assertion_arg(arguments) {
                    return None;
                }
                let used_globals = *methods.get(method)?;
                (
                    InertCalleeKind::ClassInstanceMember {
                        class_name: class_name.clone(),
                        from_type_annotation: *from_type_annotation,
                    },
                    used_globals,
                )
            }
            _ => return None,
        };
        Some(InertCalleeMatch {
            root: root.to_string(),
            kind,
            used_globals,
        })
    }

    /// Keep the sink sites from `start` to the current end until the walk
    /// ends. They belong to one call of an inert callee.
    pub(super) fn defer_inert_callee_sinks(&mut self, matched: InertCalleeMatch, start: usize) {
        let end = self.security_sinks.len();
        if end > start {
            self.sink_aliases.inert_callee_sinks.push(InertCalleeSinks {
                root: matched.root,
                kind: matched.kind,
                used_globals: matched.used_globals,
                start,
                end,
            });
        }
    }

    /// Walk the program, then drop the sink sites of the inert callees that
    /// the module never compromises, and record the inert function exports.
    pub(in crate::visitor) fn walk_program_and_finish_inert_callees(
        &mut self,
        program: &Program<'_>,
    ) {
        walk::walk_program(self, program);
        if self
            .flags
            .contains(crate::visitor::VisitorFlags::SKIP_SECURITY)
        {
            return;
        }
        let mut dropped = vec![false; self.security_sinks.len()];
        self.mark_inert_callee_sinks(program, &mut dropped);
        if !dropped.contains(&true) {
            return;
        }
        let mut index = 0;
        self.security_sinks.retain(|_| {
            let keep = !dropped[index];
            index += 1;
            keep
        });
    }

    /// Mark the deferred sink sites of the inert callees that the module
    /// never compromises, and record the inert function exports.
    fn mark_inert_callee_sinks(&mut self, program: &Program<'_>, dropped: &mut [bool]) {
        let deferred = std::mem::take(&mut self.sink_aliases.inert_callee_sinks);
        let exports = inert_export_candidates(program);
        if deferred.is_empty() && exports.is_empty() {
            return;
        }
        let mut written = WrittenRoots::default();
        written.visit_program(program);
        self.inert_function_exports = exports
            .into_iter()
            .filter(|(_, local, globals)| {
                !written.global_is_compromised(*globals)
                    && local
                        .as_ref()
                        .is_none_or(|local| !written.written.contains(local))
            })
            .map(|(exported, _, _)| exported)
            .collect();
        for sinks in deferred
            .iter()
            .filter(|sinks| !written.callee_is_compromised(sinks))
        {
            for flag in dropped.iter_mut().take(sinks.end).skip(sinks.start) {
                *flag = true;
            }
        }
    }

    /// Record the inert function declarations of a statement list. A
    /// function declaration is hoisted, so a call before it also runs the
    /// local body.
    fn record_inert_function_declarations(&mut self, statements: &[Statement<'_>]) {
        if self
            .flags
            .contains(crate::visitor::VisitorFlags::SKIP_SECURITY)
        {
            return;
        }
        for statement in statements {
            let declaration = match statement {
                Statement::ExportDeclaration(export) => Some(&export.declaration),
                _ => statement.as_declaration(),
            };
            let Some(Declaration::FunctionDeclaration(function)) = declaration else {
                continue;
            };
            let Some(id) = function.id.as_ref() else {
                continue;
            };
            let Some(used_globals) = inert_function_globals(function) else {
                continue;
            };
            let name = id.name.as_str();
            if let Some(bindings) = self.declaration_sink_bindings(name) {
                bindings.insert(
                    name.to_string(),
                    SinkBinding::InertFunction {
                        used_globals,
                        from_type_annotation: false,
                    },
                );
            }
        }
    }

    /// Record the local class declarations with inert methods in a statement
    /// list before walking it, so a function declared above the class still
    /// resolves a typed parameter referencing that class.
    fn record_inert_class_declarations(&mut self, statements: &[Statement<'_>]) {
        if self
            .flags
            .contains(crate::visitor::VisitorFlags::SKIP_SECURITY)
        {
            return;
        }
        for statement in statements {
            let class = match statement {
                Statement::ClassDeclaration(class) => Some(class.as_ref()),
                Statement::ExportDeclaration(export) => match &export.declaration {
                    Declaration::ClassDeclaration(class) => Some(class.as_ref()),
                    _ => None,
                },
                Statement::ExportDefaultDeclaration(export) => match &export.declaration {
                    ExportDefaultDeclarationKind::ClassDeclaration(class) => Some(class.as_ref()),
                    _ => None,
                },
                _ => None,
            };
            let Some(class) = class else {
                continue;
            };
            let Some(id) = class.id.as_ref() else {
                continue;
            };
            let Some(binding) = inert_class_binding(class) else {
                continue;
            };
            let name = id.name.as_str();
            if let Some(bindings) = self.declaration_sink_bindings(name) {
                bindings.insert(name.to_string(), binding);
            }
        }
    }

    /// Record module-scope non-generic type aliases whose right-hand side is a
    /// pure scalar function type (`type Op = (n: number) => number`).
    fn record_pure_scalar_fn_type_aliases(&mut self, program: &Program<'_>) {
        if self
            .flags
            .contains(crate::visitor::VisitorFlags::SKIP_SECURITY)
        {
            return;
        }
        for statement in &program.body {
            let alias = match statement {
                Statement::TSTypeAliasDeclaration(alias) => Some(alias.as_ref()),
                Statement::ExportDeclaration(export) => match &export.declaration {
                    Declaration::TSTypeAliasDeclaration(alias) => Some(alias.as_ref()),
                    _ => None,
                },
                _ => None,
            };
            let Some(alias) = alias else {
                continue;
            };
            if alias.type_parameters.is_none()
                && is_pure_scalar_ts_function_type(&alias.type_annotation)
            {
                self.sink_aliases
                    .pure_scalar_fn_type_aliases
                    .insert(alias.id.name.to_string());
            }
        }
    }

    /// Preseed the declarations of a nested scope, then its inert function
    /// and class declarations.
    pub(in crate::visitor) fn preseed_scope_declarations(&mut self, statements: &[Statement<'_>]) {
        self.preseed_nested_declarations(statements);
        self.record_inert_function_declarations(statements);
        self.record_inert_class_declarations(statements);
    }

    /// Record the sanitizer functions and the inert function, class, and type
    /// alias facts at module scope.
    pub(in crate::visitor) fn record_program_function_facts(&mut self, program: &Program<'_>) {
        self.record_program_sanitizer_functions(program);
        self.record_inert_function_declarations(&program.body);
        self.record_inert_class_declarations(&program.body);
        self.record_pure_scalar_fn_type_aliases(program);
    }
}
