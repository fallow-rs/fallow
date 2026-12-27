//! Resolve config object bindings that statements mutate before returning or
//! exporting them.
//!
//! A config file often builds an object literal, then changes one key before
//! returning or exporting it:
//! `const config = { entry: "./src/app.js", module: ... }; if (dev) config.devtool = "eval"; return config;`.
//! Because the binding is mutated, the constant pass leaves it un-inlined.
//! This module clones the literal initializer, applies the direct changes in
//! source order, removes keys that indirect alias or helper writes reach, and
//! strips complete-list keys (`include`, `exclude`, `testMatch`, ...) whenever
//! a change could make them partial or conditional.

use oxc_allocator::{Allocator, CloneIn};
use oxc_ast::ast::*;
use oxc_ast::builder::AstBuilder;
use oxc_span::{GetSpan, SPAN, Span};
use rustc_hash::{FxHashMap, FxHashSet};

use super::super::merge_config::is_merge_config_callee;
use super::literals::{array_element, literal_value};
use super::value_changes::{Chain, KeyChainChange};
use super::{InlineScope, binding_counts, changed_chains, mutated_target, static_key};

/// Maximum number of recorded changes on one binding before giving up on it.
const MAX_CHANGES: usize = 2000;

/// Maximum control-flow nesting depth when scanning statements for changes.
const MAX_STATEMENT_DEPTH: u8 = 32;

/// Maximum number of elements appended to one array across `push`/`unshift`
/// calls on a mutated config object.
const MAX_PUSHED_ELEMENTS: usize = 512;

/// One direct mutation of a tracked binding in source order.
struct KeyChange<'e, 'a> {
    /// Key chain under the binding root. Empty for a whole-binding change.
    chain: Chain,
    kind: KeyChangeKind<'e, 'a>,
    conditional: bool,
}

enum SelfMerge<'e, 'a> {
    Spread(&'e ObjectExpression<'a>),
    Call,
}

enum KeyChangeKind<'e, 'a> {
    /// Assignment `x.a = rhs` (`Some(rhs)`) or compound/delete/update (`None`).
    Assign(Option<&'e Expression<'a>>),
    /// `x.a.push(...)` or `x.a.unshift(...)`.
    ArrayPush {
        args: &'e [Argument<'a>],
        unshift: bool,
    },
    /// `Object.assign(x.a, ...sources)`.
    ObjectAssign(&'e [Argument<'a>]),
    /// `x = merge(x, ...)` or `x = { ...x, ... }`.
    MergeSelf(SelfMerge<'e, 'a>),
    /// Unconditional `x = other` where `other` does not merge `x`.
    ReplaceUnknown,
    /// Other mutating call (`splice`, `pop`, `Object.defineProperty`, etc.).
    OpaqueMutation,
}

/// Resolved mutated object bindings and the subset that should be treated as
/// partial for complete-list scopes.
pub(in super::super) struct ResolvedChangedObjects<'a> {
    pub(in super::super) values: FxHashMap<String, Expression<'a>>,
    pub(in super::super) partial: FxHashSet<String>,
}

/// Resolve mutated object bindings declared across `scopes` in one batched
/// binding-count pass.
///
/// A binding qualifies when:
/// - a `const`, `let`, or `var` declaration at a scope's own level
///   initializes it with an object literal;
/// - it is not already resolved in `already_resolved`;
/// - it is the only binding of its name in `program` (`bindings == 1`);
/// - the alias analysis did not hit its step or edge limit;
/// - no unconditional non-merge reassignment or nested-function reassignment
///   replaces it; and
/// - it has at most [`MAX_CHANGES`] direct changes.
///
/// For bindings in `directly_exported`, indirect non-write mutations (such as
/// `const rules = c.module.rules; rules.push(extra)`) preserve existing
/// non-list properties instead of removing them.
pub(in super::super) fn resolve_changed_objects_in_scopes<'a>(
    allocator: &'a Allocator,
    program: &Program<'a>,
    scopes: &[&[Statement<'a>]],
    already_resolved: &FxHashSet<String>,
    directly_exported: &FxHashSet<String>,
) -> ResolvedChangedObjects<'a> {
    let mut candidates: Vec<(usize, String, &ObjectExpression<'a>, bool)> = Vec::new();
    for (scope_idx, statements) in scopes.iter().enumerate() {
        for (name, obj, is_var) in collect_object_candidates(statements, already_resolved) {
            candidates.push((scope_idx, name, obj, is_var));
        }
    }
    if candidates.is_empty() {
        return ResolvedChangedObjects {
            values: FxHashMap::default(),
            partial: FxHashSet::default(),
        };
    }

    let tracked: FxHashMap<String, (usize, &ObjectExpression<'a>, usize)> = {
        let counts = binding_counts(
            program,
            candidates.iter().map(|(_, name, _, _)| name.as_str()),
            false,
        );
        candidates
            .iter()
            .filter_map(|(scope_idx, name, obj, is_var)| {
                let count = counts.get(name.as_str())?;
                if count.bindings() != 1 {
                    return None;
                }
                // Stable `const`/`let` bindings are already handled by `Literals`.
                // Track mutated bindings and unique `var` object bindings.
                if !*is_var && count.is_stable(false) {
                    return None;
                }
                Some((name.clone(), (*scope_idx, *obj, count.rebinds())))
            })
            .collect()
    };

    if tracked.is_empty() {
        return ResolvedChangedObjects {
            values: FxHashMap::default(),
            partial: FxHashSet::default(),
        };
    }

    let Some(all_chains) = changed_chains(program) else {
        return ResolvedChangedObjects {
            values: FxHashMap::default(),
            partial: FxHashSet::default(),
        };
    };

    let (mut changes_by_name, aborted, handled_spans, direct_rebinds) =
        collect_scope_changes(scopes, &tracked);

    let mut values = FxHashMap::default();
    let mut partial = FxHashSet::default();

    for (name, (_scope_idx, init_obj, total_rebinds)) in tracked {
        if aborted.contains(&name) {
            continue;
        }
        let seen_rebinds = direct_rebinds.get(&name).copied().unwrap_or(0);
        if total_rebinds > seen_rebinds {
            continue;
        }
        let direct_changes = changes_by_name.remove(&name).unwrap_or_default();
        if direct_changes.len() > MAX_CHANGES {
            continue;
        }
        let (expr, had_any_change) = resolve_one_binding(
            allocator,
            init_obj,
            &direct_changes,
            all_chains.get(&name).map(Vec::as_slice),
            &handled_spans,
            directly_exported.contains(&name),
        );
        if had_any_change {
            partial.insert(name.clone());
        }
        values.insert(name, expr);
    }

    ResolvedChangedObjects { values, partial }
}

fn resolve_one_binding<'a>(
    allocator: &'a Allocator,
    init_obj: &ObjectExpression<'a>,
    direct_changes: &[KeyChange<'_, 'a>],
    indirect_chains: Option<&[KeyChainChange]>,
    handled_spans: &FxHashSet<Span>,
    preserve_additive_mutations: bool,
) -> (Expression<'a>, bool) {
    let mut cloned = init_obj.clone_in(allocator);
    let mut had_any_change = !direct_changes.is_empty();

    for change in direct_changes {
        apply_direct_change(allocator, &mut cloned, change, InlineScope::Default);
    }

    for chain_change in indirect_chains.into_iter().flatten() {
        if chain_change
            .direct_span
            .is_some_and(|span| handled_spans.contains(&span))
        {
            continue;
        }
        had_any_change = true;
        apply_indirect_change(
            &mut cloned,
            chain_change,
            InlineScope::Default,
            preserve_additive_mutations,
        );
    }

    let expr = Expression::ObjectExpression(oxc_allocator::Box::new_in(cloned, &allocator));
    (expr, had_any_change)
}

type CollectedScopeChanges<'e, 'a> = (
    FxHashMap<String, Vec<KeyChange<'e, 'a>>>,
    FxHashSet<String>,
    FxHashSet<Span>,
    FxHashMap<String, usize>,
);

fn collect_scope_changes<'e, 'a>(
    scopes: &[&'e [Statement<'a>]],
    tracked: &FxHashMap<String, (usize, &'e ObjectExpression<'a>, usize)>,
) -> CollectedScopeChanges<'e, 'a> {
    let mut all_changes: FxHashMap<String, Vec<KeyChange<'e, 'a>>> = FxHashMap::default();
    let mut all_aborted: FxHashSet<String> = FxHashSet::default();
    let mut all_handled: FxHashSet<Span> = FxHashSet::default();
    let mut all_rebinds: FxHashMap<String, usize> = FxHashMap::default();

    for (scope_idx, statements) in scopes.iter().enumerate() {
        let scope_tracked: FxHashSet<&str> = tracked
            .iter()
            .filter(|(_, (idx, _, _))| *idx == scope_idx)
            .map(|(name, _)| name.as_str())
            .collect();
        if scope_tracked.is_empty() {
            continue;
        }
        let mut collector = ChangeCollector::new(&scope_tracked);
        collector.walk_statements(statements, false, MAX_STATEMENT_DEPTH);
        all_changes.extend(collector.changes);
        all_aborted.extend(collector.aborted);
        all_handled.extend(collector.handled_spans);
        all_rebinds.extend(collector.direct_rebinds);
    }
    (all_changes, all_aborted, all_handled, all_rebinds)
}

/// Collect `const`/`let`/`var` declarations in `statements` whose initializer
/// is an object literal and whose name is not in `already_resolved`.
fn collect_object_candidates<'e, 'a>(
    statements: &'e [Statement<'a>],
    already_resolved: &FxHashSet<String>,
) -> Vec<(String, &'e ObjectExpression<'a>, bool)> {
    let mut out = Vec::new();
    let declarations = statements.iter().filter_map(|statement| match statement {
        Statement::VariableDeclaration(decl) => Some(&**decl),
        Statement::ExportDeclaration(export) => match &export.declaration {
            Declaration::VariableDeclaration(decl) => Some(&**decl),
            _ => None,
        },
        _ => None,
    });
    for decl in declarations {
        let is_var = decl.kind == VariableDeclarationKind::Var;
        for declarator in &decl.declarations {
            let (BindingPattern::BindingIdentifier(id), Some(init)) =
                (&declarator.id, &declarator.init)
            else {
                continue;
            };
            if already_resolved.contains(id.name.as_str()) {
                continue;
            }
            if let Some(Expression::ObjectExpression(obj)) = literal_value(init) {
                out.push((id.name.to_string(), &**obj, is_var));
            }
        }
    }
    out
}

/// Walks statements in source order (excluding nested function bodies) to
/// collect direct changes on tracked bindings.
struct ChangeCollector<'t, 'e, 'a> {
    tracked: &'t FxHashSet<&'t str>,
    changes: FxHashMap<String, Vec<KeyChange<'e, 'a>>>,
    aborted: FxHashSet<String>,
    handled_spans: FxHashSet<Span>,
    direct_rebinds: FxHashMap<String, usize>,
}

impl<'t, 'e, 'a> ChangeCollector<'t, 'e, 'a> {
    fn new(tracked: &'t FxHashSet<&'t str>) -> Self {
        Self {
            tracked,
            changes: FxHashMap::default(),
            aborted: FxHashSet::default(),
            handled_spans: FxHashSet::default(),
            direct_rebinds: FxHashMap::default(),
        }
    }

    fn push_change(&mut self, name: &str, change: KeyChange<'e, 'a>) {
        if self.aborted.contains(name) {
            return;
        }
        if matches!(change.kind, KeyChangeKind::ReplaceUnknown) && !change.conditional {
            self.aborted.insert(name.to_owned());
            return;
        }
        let list = self.changes.entry(name.to_owned()).or_default();
        if list.len() > MAX_CHANGES {
            self.aborted.insert(name.to_owned());
            return;
        }
        list.push(change);
    }

    fn walk_statements(&mut self, statements: &'e [Statement<'a>], conditional: bool, depth: u8) {
        let Some(next_depth) = depth.checked_sub(1) else {
            return;
        };
        for statement in statements {
            self.walk_statement(statement, conditional, next_depth);
        }
    }

    fn walk_statement(&mut self, statement: &'e Statement<'a>, conditional: bool, depth: u8) {
        match statement {
            Statement::ExpressionStatement(stmt) => {
                self.walk_expression(&stmt.expression, conditional, depth);
            }
            Statement::BlockStatement(block) => {
                self.walk_statements(&block.body, conditional, depth);
            }
            Statement::VariableDeclaration(decl) => {
                for declarator in &decl.declarations {
                    if let Some(init) = &declarator.init {
                        self.walk_expression(init, conditional, depth);
                    }
                }
            }
            Statement::ReturnStatement(ret) => {
                if let Some(arg) = &ret.argument {
                    self.walk_expression(arg, conditional, depth);
                }
            }
            Statement::LabeledStatement(labeled) => {
                self.walk_statement(&labeled.body, conditional, depth);
            }
            other => self.walk_control_flow_statement(other, conditional, depth),
        }
    }

    fn walk_control_flow_statement(
        &mut self,
        statement: &'e Statement<'a>,
        conditional: bool,
        depth: u8,
    ) {
        match statement {
            Statement::IfStatement(if_stmt) => {
                self.walk_expression(&if_stmt.test, conditional, depth);
                self.walk_statement(&if_stmt.consequent, true, depth);
                if let Some(alternate) = &if_stmt.alternate {
                    self.walk_statement(alternate, true, depth);
                }
            }
            Statement::SwitchStatement(switch) => {
                self.walk_expression(&switch.discriminant, conditional, depth);
                for case in &switch.cases {
                    if let Some(test) = &case.test {
                        self.walk_expression(test, true, depth);
                    }
                    self.walk_statements(&case.consequent, true, depth);
                }
            }
            Statement::TryStatement(try_stmt) => {
                self.walk_statements(&try_stmt.block.body, conditional, depth);
                if let Some(handler) = &try_stmt.handler {
                    self.walk_statements(&handler.body.body, true, depth);
                }
                if let Some(finalizer) = &try_stmt.finalizer {
                    self.walk_statements(&finalizer.body, conditional, depth);
                }
            }
            Statement::ForStatement(s) => self.walk_statement(&s.body, true, depth),
            Statement::ForInStatement(s) => self.walk_statement(&s.body, true, depth),
            Statement::ForOfStatement(s) => self.walk_statement(&s.body, true, depth),
            Statement::WhileStatement(s) => self.walk_statement(&s.body, true, depth),
            Statement::DoWhileStatement(s) => self.walk_statement(&s.body, true, depth),
            _ => {}
        }
    }

    fn walk_expression(&mut self, expr: &'e Expression<'a>, conditional: bool, depth: u8) {
        let Some(next_depth) = depth.checked_sub(1) else {
            return;
        };
        match expr {
            Expression::ParenthesizedExpression(paren) => {
                self.walk_expression(&paren.expression, conditional, next_depth);
            }
            Expression::SequenceExpression(seq) => {
                for item in &seq.expressions {
                    self.walk_expression(item, conditional, next_depth);
                }
            }
            Expression::LogicalExpression(logical) => {
                self.walk_expression(&logical.left, conditional, next_depth);
                self.walk_expression(&logical.right, true, next_depth);
            }
            Expression::ConditionalExpression(cond) => {
                self.walk_expression(&cond.test, conditional, next_depth);
                self.walk_expression(&cond.consequent, true, next_depth);
                self.walk_expression(&cond.alternate, true, next_depth);
            }
            Expression::AssignmentExpression(assign) => {
                self.handle_assignment(assign, conditional);
                self.walk_expression(&assign.right, conditional, next_depth);
            }
            Expression::CallExpression(call) => {
                self.handle_call(call, conditional);
            }
            Expression::UnaryExpression(unary) => {
                if unary.operator == UnaryOperator::Delete
                    && let Some(member) = unary.argument.as_member_expression()
                    && let Some((root, chain)) = tracked_member_chain(member, self.tracked)
                {
                    self.handled_spans.insert(unary.span);
                    self.push_change(
                        root,
                        KeyChange {
                            chain,
                            kind: KeyChangeKind::Assign(None),
                            conditional,
                        },
                    );
                }
            }
            Expression::UpdateExpression(update) => {
                if let Some(member) = update.argument.as_member_expression()
                    && let Some((root, chain)) = tracked_member_chain(member, self.tracked)
                {
                    self.handled_spans.insert(update.span);
                    self.push_change(
                        root,
                        KeyChange {
                            chain,
                            kind: KeyChangeKind::Assign(None),
                            conditional,
                        },
                    );
                }
            }
            // Do not descend into nested functions; `value_changes` handles
            // changes inside nested functions via indirect/unhandled spans.
            _ => {}
        }
    }

    fn handle_assignment(&mut self, assign: &'e AssignmentExpression<'a>, conditional: bool) {
        if let AssignmentTarget::AssignmentTargetIdentifier(target) = &assign.left {
            let name = target.name.as_str();
            if !self.tracked.contains(name) {
                return;
            }
            *self.direct_rebinds.entry(name.to_owned()).or_default() += 1;
            let is_conditional = conditional
                || matches!(
                    assign.operator,
                    AssignmentOperator::LogicalOr
                        | AssignmentOperator::LogicalNullish
                        | AssignmentOperator::LogicalAnd
                );
            if assign.operator == AssignmentOperator::Assign
                && let Some(merge_kind) = self_merge_replacement(name, &assign.right)
            {
                self.push_change(
                    name,
                    KeyChange {
                        chain: Vec::new(),
                        kind: KeyChangeKind::MergeSelf(merge_kind),
                        conditional: is_conditional,
                    },
                );
                return;
            }
            self.push_change(
                name,
                KeyChange {
                    chain: Vec::new(),
                    kind: KeyChangeKind::ReplaceUnknown,
                    conditional: is_conditional,
                },
            );
            return;
        }

        if let Some(member) = assign
            .left
            .as_simple_assignment_target()
            .and_then(SimpleAssignmentTarget::as_member_expression)
            && let Some((root, chain)) = tracked_member_chain(member, self.tracked)
        {
            self.handled_spans.insert(assign.span);
            let (kind, effective_conditional) = match assign.operator {
                AssignmentOperator::Assign => {
                    (KeyChangeKind::Assign(Some(&assign.right)), conditional)
                }
                AssignmentOperator::LogicalOr
                | AssignmentOperator::LogicalNullish
                | AssignmentOperator::LogicalAnd => {
                    (KeyChangeKind::Assign(Some(&assign.right)), true)
                }
                _ => (KeyChangeKind::Assign(None), conditional),
            };
            self.push_change(
                root,
                KeyChange {
                    chain,
                    kind,
                    conditional: effective_conditional,
                },
            );
        }
    }

    fn handle_call(&mut self, call: &'e CallExpression<'a>, conditional: bool) {
        let Some(target) = mutated_target(call) else {
            return;
        };
        let Some((root, chain)) = tracked_expr_chain(target, self.tracked) else {
            return;
        };
        self.handled_spans.insert(call.span);

        if let Some(method) = callee_method_name(&call.callee) {
            if method == "push" || method == "unshift" {
                self.push_change(
                    root,
                    KeyChange {
                        chain,
                        kind: KeyChangeKind::ArrayPush {
                            args: &call.arguments,
                            unshift: method == "unshift",
                        },
                        conditional,
                    },
                );
                return;
            }
            if method == "assign" && call.arguments.len() > 1 {
                self.push_change(
                    root,
                    KeyChange {
                        chain,
                        kind: KeyChangeKind::ObjectAssign(&call.arguments[1..]),
                        conditional,
                    },
                );
                return;
            }
        }

        self.push_change(
            root,
            KeyChange {
                chain,
                kind: KeyChangeKind::OpaqueMutation,
                conditional,
            },
        );
    }
}

/// Checks whether `rhs` merges `name` with other config parts:
/// - `merge(name, ...)` / `mergeConfig(name, ...)` / `webpackMerge(name, ...)`
/// - `Object.assign({}, name, ...)`
/// - `{ ...name, ... }` (returns `SelfMerge::Spread(obj)` so static properties can be applied).
fn self_merge_replacement<'e, 'a>(
    name: &str,
    rhs: &'e Expression<'a>,
) -> Option<SelfMerge<'e, 'a>> {
    match rhs.without_parentheses().get_inner_expression() {
        Expression::ObjectExpression(obj) => {
            let spreads_self = obj.properties.iter().any(|prop| {
                matches!(
                    prop,
                    ObjectPropertyKind::SpreadProperty(spread)
                        if matches!(
                            spread.argument.without_parentheses().get_inner_expression(),
                            Expression::Identifier(id) if id.name == name
                        )
                )
            });
            spreads_self.then_some(SelfMerge::Spread(obj))
        }
        Expression::CallExpression(call) => {
            let mentions_self = call.arguments.iter().any(|arg| {
                arg.as_expression().is_some_and(|expr| {
                    matches!(
                        expr.without_parentheses().get_inner_expression(),
                        Expression::Identifier(id) if id.name == name
                    )
                })
            });
            if !mentions_self {
                return None;
            }
            if is_merge_config_callee(&call.callee)
                || callee_method_name(&call.callee) == Some("assign")
            {
                return Some(SelfMerge::Call);
            }
            None
        }
        _ => None,
    }
}

fn callee_method_name<'e>(callee: &'e Expression<'_>) -> Option<&'e str> {
    match callee.without_parentheses() {
        Expression::StaticMemberExpression(member) => Some(member.property.name.as_str()),
        Expression::ComputedMemberExpression(member) => {
            let Expression::StringLiteral(lit) = member.expression.without_parentheses() else {
                return None;
            };
            lit.value.as_str()
        }
        _ => None,
    }
}

fn tracked_member_chain<'e>(
    member: &'e MemberExpression<'_>,
    tracked: &FxHashSet<&str>,
) -> Option<(&'e str, Chain)> {
    let (root, mut chain) = tracked_expr_chain(member.object(), tracked)?;
    let key = member
        .static_property_name()
        .and_then(|name| name.as_str().map(str::to_owned));
    chain.push(key);
    Some((root, chain))
}

fn tracked_expr_chain<'e>(
    expr: &'e Expression<'_>,
    tracked: &FxHashSet<&str>,
) -> Option<(&'e str, Chain)> {
    let mut keys = Vec::new();
    let mut current = expr.without_parentheses().get_inner_expression();
    loop {
        let member = match current {
            Expression::Identifier(id) => {
                if !tracked.contains(id.name.as_str()) {
                    return None;
                }
                keys.reverse();
                return Some((id.name.as_str(), keys));
            }
            Expression::ChainExpression(chain) => chain.expression.as_member_expression()?,
            other => other.as_member_expression()?,
        };
        let key = member
            .static_property_name()
            .and_then(|name| name.as_str().map(str::to_owned));
        keys.push(key);
        current = member.object().without_parentheses().get_inner_expression();
    }
}

/// Apply one direct change to `obj` at `scope`.
fn apply_direct_change<'a>(
    allocator: &'a Allocator,
    obj: &mut ObjectExpression<'a>,
    change: &KeyChange<'_, 'a>,
    scope: InlineScope,
) {
    apply_direct_at(
        allocator,
        obj,
        &change.chain,
        &change.kind,
        change.conditional,
        scope,
    );
}

fn apply_direct_at<'a>(
    allocator: &'a Allocator,
    obj: &mut ObjectExpression<'a>,
    chain: &[Option<String>],
    kind: &KeyChangeKind<'_, 'a>,
    conditional: bool,
    scope: InlineScope,
) {
    let Some(first) = chain.first() else {
        apply_whole_object_change(allocator, obj, kind, conditional, scope);
        return;
    };
    let Some(key) = first.as_deref() else {
        strip_complete_list_keys(obj, scope);
        return;
    };

    let child_scope = scope.below(key);
    let rest = &chain[1..];
    if !rest.is_empty() {
        if let Some(prop) = find_static_property_mut(obj, key)
            && let Expression::ObjectExpression(nested) = prop.value.get_inner_expression_mut()
        {
            apply_direct_at(allocator, nested, rest, kind, conditional, child_scope);
        } else if child_scope.is_complete_list() {
            remove_static_property(obj, key);
        }
        return;
    }

    match kind {
        KeyChangeKind::Assign(Some(rhs)) => {
            apply_direct_assign(allocator, obj, key, rhs, conditional, child_scope);
        }
        KeyChangeKind::ArrayPush { args, unshift } => {
            apply_array_push(allocator, obj, key, args, *unshift, child_scope);
        }
        KeyChangeKind::ObjectAssign(sources) => {
            apply_nested_object_assign(obj, key, sources, child_scope);
        }
        KeyChangeKind::OpaqueMutation => remove_static_property(obj, key),
        KeyChangeKind::Assign(None)
        | KeyChangeKind::MergeSelf(_)
        | KeyChangeKind::ReplaceUnknown => {
            apply_opaque_or_delete(obj, key, child_scope);
        }
    }
}

fn apply_whole_object_change<'a>(
    allocator: &'a Allocator,
    obj: &mut ObjectExpression<'a>,
    kind: &KeyChangeKind<'_, 'a>,
    conditional: bool,
    scope: InlineScope,
) {
    match kind {
        KeyChangeKind::ObjectAssign(sources) => apply_object_assign(obj, sources, scope),
        KeyChangeKind::MergeSelf(merge_kind) => {
            strip_complete_list_keys(obj, scope);
            if let SelfMerge::Spread(spread_obj) = merge_kind {
                apply_object_literal_props(allocator, obj, spread_obj, conditional, scope);
            }
        }
        _ => strip_complete_list_keys(obj, scope),
    }
}

fn apply_direct_assign<'a>(
    allocator: &'a Allocator,
    obj: &mut ObjectExpression<'a>,
    key: &str,
    rhs: &Expression<'a>,
    conditional: bool,
    child_scope: InlineScope,
) {
    if child_scope.is_complete_list() {
        if conditional || expr_has_conditional_spread(rhs) {
            remove_static_property(obj, key);
        } else {
            set_static_property(allocator, obj, key, rhs.clone_in(allocator));
        }
        return;
    }
    if !conditional {
        set_static_property(allocator, obj, key, rhs.clone_in(allocator));
        return;
    }
    if let Some(existing) = find_static_property_mut(obj, key) {
        if let Expression::ObjectExpression(nested) = existing.value.get_inner_expression_mut() {
            strip_complete_list_keys(nested, child_scope);
        }
        return;
    }
    let mut cloned_rhs = rhs.clone_in(allocator);
    if let Expression::ObjectExpression(nested) = cloned_rhs.get_inner_expression_mut() {
        strip_complete_list_keys(nested, child_scope);
    }
    set_static_property(allocator, obj, key, cloned_rhs);
}

fn apply_nested_object_assign<'a>(
    obj: &mut ObjectExpression<'a>,
    key: &str,
    sources: &[Argument<'a>],
    child_scope: InlineScope,
) {
    if child_scope.is_complete_list() {
        remove_static_property(obj, key);
        return;
    }
    if let Some(prop) = find_static_property_mut(obj, key)
        && let Expression::ObjectExpression(nested) = prop.value.get_inner_expression_mut()
    {
        apply_object_assign(nested, sources, child_scope);
    } else {
        remove_static_property(obj, key);
    }
}

fn apply_opaque_or_delete(obj: &mut ObjectExpression<'_>, key: &str, child_scope: InlineScope) {
    if child_scope.is_complete_list() {
        remove_static_property(obj, key);
    } else if let Some(existing) = find_static_property_mut(obj, key)
        && let Expression::ObjectExpression(nested) = existing.value.get_inner_expression_mut()
    {
        strip_complete_list_keys(nested, child_scope);
    }
}

fn apply_array_push<'a>(
    allocator: &'a Allocator,
    obj: &mut ObjectExpression<'a>,
    key: &str,
    args: &[Argument<'a>],
    unshift: bool,
    child_scope: InlineScope,
) {
    if child_scope.is_complete_list() {
        remove_static_property(obj, key);
        return;
    }
    if let Some(prop) = find_static_property_mut(obj, key)
        && let Expression::ArrayExpression(array) = prop.value.get_inner_expression_mut()
    {
        if array.elements.len() + args.len() > MAX_PUSHED_ELEMENTS {
            return;
        }
        if unshift {
            let old =
                std::mem::replace(&mut array.elements, oxc_allocator::Vec::new_in(&allocator));
            array
                .elements
                .extend(args.iter().map(|arg| array_element(allocator, arg)));
            array.elements.extend(old);
        } else {
            array
                .elements
                .extend(args.iter().map(|arg| array_element(allocator, arg)));
        }
    }
}

/// Apply `Object.assign(target, ...sources)` to `obj`.
///
/// A literal object source removes the static keys it overwrites; an unknown
/// source strips complete-list keys and keeps all other keys.
fn apply_object_assign<'a>(
    obj: &mut ObjectExpression<'a>,
    sources: &[Argument<'a>],
    scope: InlineScope,
) {
    let mut has_unknown_source = false;
    for source in sources {
        if let Some(Expression::ObjectExpression(src_obj)) =
            source.as_expression().and_then(literal_value)
        {
            for prop in &src_obj.properties {
                if let Some(key) = static_key(prop) {
                    remove_static_property(obj, key);
                } else {
                    has_unknown_source = true;
                }
            }
        } else {
            has_unknown_source = true;
        }
    }
    if has_unknown_source {
        strip_complete_list_keys(obj, scope);
    }
}

/// Apply static properties from `src_obj` onto `obj`.
fn apply_object_literal_props<'a>(
    allocator: &'a Allocator,
    obj: &mut ObjectExpression<'a>,
    src_obj: &ObjectExpression<'a>,
    conditional: bool,
    scope: InlineScope,
) {
    for prop in &src_obj.properties {
        let ObjectPropertyKind::ObjectProperty(prop) = prop else {
            strip_complete_list_keys(obj, scope);
            continue;
        };
        if prop.computed || prop.kind != PropertyKind::Init {
            strip_complete_list_keys(obj, scope);
            continue;
        }
        let Some(key) = prop.key.static_name() else {
            strip_complete_list_keys(obj, scope);
            continue;
        };
        let Some(key) = key.as_str() else {
            strip_complete_list_keys(obj, scope);
            continue;
        };
        let child_scope = scope.below(key);
        if child_scope.is_complete_list() {
            if conditional {
                remove_static_property(obj, key);
            } else {
                set_static_property(allocator, obj, key, prop.value.clone_in(allocator));
            }
        } else if !conditional || find_static_property_mut(obj, key).is_none() {
            set_static_property(allocator, obj, key, prop.value.clone_in(allocator));
        }
    }
}

/// Whether `expr` is an array containing a conditional/logical spread or a
/// `.filter(Boolean)` call that must not populate a complete-list key.
fn expr_has_conditional_spread(expr: &Expression<'_>) -> bool {
    match expr.get_inner_expression() {
        Expression::ArrayExpression(array) => array.elements.iter().any(|el| {
            matches!(
                el,
                ArrayExpressionElement::SpreadElement(spread)
                    if matches!(
                        spread.argument.get_inner_expression(),
                        Expression::ConditionalExpression(_) | Expression::LogicalExpression(_)
                    )
            )
        }),
        Expression::CallExpression(call) => {
            callee_method_name(&call.callee) == Some("filter")
                && matches!(
                    call.arguments.as_slice(),
                    [Argument::Identifier(id)] if id.name == "Boolean"
                )
        }
        _ => false,
    }
}

/// Apply an indirect change (from an alias, local helper call, or nested
/// function) by removing only the changed key or stripping complete-list keys.
fn apply_indirect_change(
    obj: &mut ObjectExpression<'_>,
    change: &KeyChainChange,
    scope: InlineScope,
    preserve_additive_mutations: bool,
) {
    apply_indirect_at(
        obj,
        &change.chain,
        change.is_write,
        scope,
        preserve_additive_mutations,
    );
}

fn apply_indirect_at(
    obj: &mut ObjectExpression<'_>,
    chain: &[Option<String>],
    is_write: bool,
    scope: InlineScope,
    preserve_additive_mutations: bool,
) {
    let Some(first) = chain.first() else {
        strip_complete_list_keys(obj, scope);
        return;
    };
    let Some(key) = first.as_deref() else {
        strip_complete_list_keys(obj, scope);
        let rest = &chain[1..];
        if !rest.is_empty() {
            for prop in &mut obj.properties {
                if let ObjectPropertyKind::ObjectProperty(prop) = prop {
                    let child_scope = prop
                        .key
                        .static_name()
                        .and_then(|n| n.as_str().map(|k| scope.below(k)))
                        .unwrap_or(InlineScope::Default);
                    if let Expression::ObjectExpression(nested) =
                        prop.value.get_inner_expression_mut()
                    {
                        apply_indirect_at(
                            nested,
                            rest,
                            is_write,
                            child_scope,
                            preserve_additive_mutations,
                        );
                    }
                }
            }
        }
        return;
    };
    let child_scope = scope.below(key);
    let rest = &chain[1..];
    if rest.is_empty() {
        if is_write || child_scope.is_complete_list() || !preserve_additive_mutations {
            remove_static_property(obj, key);
        }
        return;
    }
    if let Some(prop) = find_static_property_mut(obj, key)
        && let Expression::ObjectExpression(nested) = prop.value.get_inner_expression_mut()
    {
        apply_indirect_at(
            nested,
            rest,
            is_write,
            child_scope,
            preserve_additive_mutations,
        );
    } else if is_write || child_scope.is_complete_list() || !preserve_additive_mutations {
        remove_static_property(obj, key);
    }
}

/// Remove every property in `obj` whose key is a complete-list key under
/// `scope` (and recursively inside nested objects).
fn strip_complete_list_keys(obj: &mut ObjectExpression<'_>, scope: InlineScope) {
    if scope == InlineScope::AdditiveObject {
        return;
    }
    obj.properties
        .retain(|prop| static_key(prop).is_none_or(|key| !scope.below(key).is_complete_list()));
    for prop in &mut obj.properties {
        if let ObjectPropertyKind::ObjectProperty(prop) = prop
            && let Some(key) = prop
                .key
                .static_name()
                .and_then(|n| n.as_str().map(str::to_owned))
        {
            let child_scope = scope.below(&key);
            if let Expression::ObjectExpression(nested) = prop.value.get_inner_expression_mut() {
                strip_complete_list_keys(nested, child_scope);
            }
        }
    }
}

fn find_static_property_mut<'p, 'a>(
    obj: &'p mut ObjectExpression<'a>,
    key: &str,
) -> Option<&'p mut ObjectProperty<'a>> {
    obj.properties.iter_mut().rev().find_map(|prop| {
        if static_key(prop) != Some(key) {
            return None;
        }
        match prop {
            ObjectPropertyKind::ObjectProperty(prop) => Some(&mut **prop),
            ObjectPropertyKind::SpreadProperty(_) => None,
        }
    })
}

fn remove_static_property(obj: &mut ObjectExpression<'_>, key: &str) {
    obj.properties.retain(|prop| static_key(prop) != Some(key));
}

fn set_static_property<'a>(
    allocator: &'a Allocator,
    obj: &mut ObjectExpression<'a>,
    key: &str,
    value: Expression<'a>,
) {
    if let Some(prop) = find_static_property_mut(obj, key) {
        prop.value = value;
        prop.shorthand = false;
        return;
    }
    let builder = AstBuilder::new(allocator);
    let span = value.span();
    let prop_key = PropertyKey::new_string_literal(SPAN, allocator.alloc_str(key), None, &builder);
    let prop = ObjectPropertyKind::new_object_property(
        span,
        PropertyKind::Init,
        prop_key,
        value,
        false,
        false,
        false,
        &builder,
    );
    obj.properties.push(prop);
}

#[cfg(test)]
#[path = "config_parser_changed_values_tests.rs"]
mod tests;
