//! An `instanceof` test adds possible classes to reads on each branch.
//! The declared type of the receiver keeps its own member reads.

use oxc_ast::ast::*;
use oxc_ast_visit::Visit;
use oxc_span::Span;

use super::{ModuleInfoExtractor, static_member_object_name};
use crate::visitor::InstanceofGuard;
use crate::visitor::helpers::is_builtin_constructor;

/// Each link of a logical chain can inspect its left operand again.
const MAX_GUARD_TEST_NODES: usize = 128;
const MAX_ACTIVE_GUARDS: usize = 64;

/// Only a direct test or an operand of a positive conjunction proves a
/// subclass. Other paths can still identify a possible class for a read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum GuardPath {
    Direct,
    Positive,
    Negative,
}

struct GuardTest<'t, 'a> {
    terms: Vec<(&'t BinaryExpression<'a>, GuardPath)>,
}

impl<'t, 'a> GuardTest<'t, 'a> {
    /// Collect both outcomes in one pass. Inspect the nearest operand first.
    fn collect(test: &'t Expression<'a>) -> Self {
        let mut terms = Vec::new();
        let mut pending = Vec::new();
        let mut next = Some((test, GuardPath::Direct));
        for _ in 0..MAX_GUARD_TEST_NODES {
            let Some((expr, path)) = next.take().or_else(|| pending.pop()) else {
                break;
            };
            match expr {
                Expression::ParenthesizedExpression(paren) => {
                    next = Some((&paren.expression, path));
                }
                Expression::UnaryExpression(unary)
                    if unary.operator == UnaryOperator::LogicalNot =>
                {
                    let inverted = match path {
                        GuardPath::Negative => GuardPath::Positive,
                        GuardPath::Direct | GuardPath::Positive => GuardPath::Negative,
                    };
                    next = Some((&unary.argument, inverted));
                }
                Expression::LogicalExpression(logical)
                    if logical.operator != LogicalOperator::Coalesce =>
                {
                    let path = match (logical.operator, path) {
                        (LogicalOperator::Or, GuardPath::Direct) => GuardPath::Positive,
                        _ => path,
                    };
                    pending.push((&logical.left, path));
                    next = Some((&logical.right, path));
                }
                Expression::BinaryExpression(binary)
                    if binary.operator == BinaryOperator::Instanceof =>
                {
                    terms.push((binary.as_ref(), path));
                }
                _ => {}
            }
        }
        Self { terms }
    }

    /// Keep the source order and the reference spans for direct subclass proofs.
    fn narrowings(&self) -> Vec<(String, String, Span, Span)> {
        self.terms
            .iter()
            .rev()
            .filter_map(|(binary, path)| {
                if *path == GuardPath::Direct
                    && let Expression::Identifier(left) = &binary.left
                    && let Expression::Identifier(right) = &binary.right
                {
                    Some((
                        left.name.to_string(),
                        right.name.to_string(),
                        left.span,
                        right.span,
                    ))
                } else {
                    None
                }
            })
            .collect()
    }
}

impl<'a> ModuleInfoExtractor {
    fn enter_instanceof_guards(&mut self, test: &GuardTest<'_, '_>, outcome: bool) -> usize {
        let depth = self.instanceof_guards.len();
        for &(binary, path) in &test.terms {
            if self.instanceof_guards.len() == MAX_ACTIVE_GUARDS {
                break;
            }
            if (path != GuardPath::Negative) == outcome {
                self.push_instanceof_guard(binary);
            }
        }
        depth
    }

    fn push_instanceof_guard(&mut self, binary: &BinaryExpression<'_>) {
        let (Some(receiver), Some(class)) = (
            static_member_object_name(&binary.left),
            static_member_object_name(&binary.right),
        ) else {
            return;
        };
        let root = class.split('.').next().unwrap_or_default();
        if root == "this"
            || is_builtin_constructor(&class)
            || self.static_call_root_is_shadowed(root)
        {
            return;
        }
        let guard = InstanceofGuard {
            receiver: self.qualify_this_scope(&receiver),
            class,
            scope: self.nested_declaration_stack.len(),
            catch_scope: self.catch_scope_depth(),
        };
        if !self.instanceof_guards.contains(&guard) {
            self.instanceof_guards.push(guard);
        }
    }

    pub(super) fn leave_instanceof_guards(&mut self, depth: usize) {
        self.instanceof_guards.truncate(depth);
    }

    /// An early exit narrows later reads only in the same statement list.
    pub(super) fn visit_guarded_statements(
        &mut self,
        statements: &[Statement<'a>],
        record_fail_closed_guards: bool,
    ) {
        let depth = self.instanceof_guards.len();
        for statement in statements {
            oxc_ast_visit::walk::walk_statement(self, statement);
            if record_fail_closed_guards {
                self.record_fail_closed_guard_after_statement(statement);
            }
        }
        self.leave_instanceof_guards(depth);
    }

    pub(super) fn visit_guarded_while(&mut self, stmt: &WhileStatement<'a>) {
        self.visit_expression(&stmt.test);
        let test = GuardTest::collect(&stmt.test);
        let values = self.push_conditional_binding_scope(&[]);
        let depth = self.enter_instanceof_guards(&test, true);
        self.visit_statement(&stmt.body);
        self.leave_instanceof_guards(depth);
        self.pop_optional_binding_scope(values);
        self.enter_instanceof_guards(&test, false);
    }

    pub(super) fn visit_guarded_logical(&mut self, expr: &LogicalExpression<'a>) {
        self.visit_expression(&expr.left);
        let values = self.push_conditional_binding_scope(&[]);
        let depth = self.instanceof_guards.len();
        if expr.operator != LogicalOperator::Coalesce {
            self.enter_instanceof_guards(
                &GuardTest::collect(&expr.left),
                expr.operator == LogicalOperator::And,
            );
        }
        self.visit_expression(&expr.right);
        self.leave_instanceof_guards(depth);
        self.pop_optional_binding_scope(values);
    }

    pub(super) fn visit_guarded_conditional(&mut self, expr: &ConditionalExpression<'a>) {
        self.visit_expression(&expr.test);
        let test = GuardTest::collect(&expr.test);
        let values = self.push_conditional_binding_scope(&[]);
        let depth = self.enter_instanceof_guards(&test, true);
        self.visit_expression(&expr.consequent);
        self.leave_instanceof_guards(depth);
        let consequent = self.pop_conditional_binding_scope(values);
        let values = self.push_conditional_binding_scope(&[]);
        self.enter_instanceof_guards(&test, false);
        self.visit_expression(&expr.alternate);
        self.leave_instanceof_guards(depth);
        let alternate = self.pop_conditional_binding_scope(values);
        self.join_conditional_binding_scopes(&consequent, &alternate);
    }

    pub(super) fn visit_guarded_if(&mut self, stmt: &IfStatement<'a>) {
        self.capture_origin_guard_observation(stmt);
        let test = GuardTest::collect(&stmt.test);
        let narrowings = test.narrowings();
        for (local, class, _, _) in &narrowings {
            self.insert_class_binding_target_if_absent(local.clone(), class.clone());
        }
        self.visit_expression(&stmt.test);
        let values = self.push_conditional_binding_scope(&narrowings);
        let guards = self.push_equality_guards(&stmt.test);
        let depth = self.enter_instanceof_guards(&test, true);
        self.visit_statement(&stmt.consequent);
        self.leave_instanceof_guards(depth);
        self.pop_equality_guards(guards);
        let consequent = self.pop_conditional_binding_scope(values);
        let values = self.push_conditional_binding_scope(&[]);
        if let Some(alternate) = &stmt.alternate {
            self.enter_instanceof_guards(&test, false);
            self.visit_statement(alternate);
            self.leave_instanceof_guards(depth);
        }
        let alternate = self.pop_conditional_binding_scope(values);
        self.join_conditional_binding_scopes(&consequent, &alternate);

        // Only the other branch can reach the next statement.
        if leaves_block(&stmt.consequent) {
            self.enter_instanceof_guards(&test, false);
        } else if stmt.alternate.as_ref().is_some_and(leaves_block) {
            self.enter_instanceof_guards(&test, true);
        }
    }
}

fn leaves_block(mut statement: &Statement<'_>) -> bool {
    while let Statement::BlockStatement(block) = statement {
        let Some(last) = block.body.last() else {
            return false;
        };
        statement = last;
    }
    matches!(
        statement,
        Statement::ReturnStatement(_)
            | Statement::ThrowStatement(_)
            | Statement::BreakStatement(_)
            | Statement::ContinueStatement(_)
    )
}

#[cfg(all(test, not(miri)))]
mod tests {
    use super::{MAX_ACTIVE_GUARDS, MAX_GUARD_TEST_NODES};
    use crate::tests::parse_ts;
    use std::fmt::Write as _;

    #[test]
    fn guarded_paths_stop_at_name_and_scope_boundaries() {
        let module = parse_ts(
            r"
            function use(item, items) {
                if (!(item instanceof Service)) return;
                item.client.open();
                items.other();
                function nested(item) { item.hidden(); }
                item.read();
            }
            function unrelated(item) { item.later(); }
            function loop(item, list) {
                for (const key of list) if (!(item instanceof Service)) continue;
                item.afterLoop();
            }
            ",
        );
        let mut reads: Vec<_> = module
            .member_accesses
            .iter()
            .filter(|read| read.object.starts_with("Service"))
            .map(|read| (read.object.as_str(), read.member.as_str()))
            .collect();
        reads.sort_unstable();
        assert_eq!(
            reads,
            [
                ("Service", "client"),
                ("Service", "read"),
                ("Service.client", "open")
            ]
        );
    }

    #[test]
    fn guard_limits_keep_the_last_admitted_class() {
        let mut source = String::new();
        for index in 0..=MAX_ACTIVE_GUARDS {
            writeln!(source, "if (!(v instanceof C{index})) throw v;").expect("source fixture");
        }
        source.push_str("v.run();");
        let module = parse_ts(&source);
        let has_run = |index| {
            let class = format!("C{index}");
            module
                .member_accesses
                .iter()
                .any(|read| read.object == class && read.member == "run")
        };
        assert!(has_run(MAX_ACTIVE_GUARDS - 1));
        assert!(!has_run(MAX_ACTIVE_GUARDS));
    }

    #[test]
    fn a_long_test_stops_at_the_node_limit() {
        let source = format!(
            "{}(v instanceof Near) ? v.read() : null; {}(v instanceof Far) ? v.read() : null;",
            "!".repeat(MAX_GUARD_TEST_NODES - 2),
            "!".repeat(MAX_GUARD_TEST_NODES)
        );
        let module = parse_ts(&source);
        let read = |class| {
            module
                .member_accesses
                .iter()
                .any(|access| access.object == class && access.member == "read")
        };
        assert!(read("Near"));
        assert!(!read("Far"));
    }
}
