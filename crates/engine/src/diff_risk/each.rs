//! A literal table registers one test per row. Its inline callback runs once
//! for each of those tests, even though the assertions appear only once.
//!
//! When any changed test file in a diff has a parameterized or loop-registered
//! test with an unknown row count, all changed test files fall back to
//! declaration-based counts so refactors and cross-file moves do not report a
//! false drop.

use oxc_ast::ast::{
    Argument, ArrowFunctionExpression, CallExpression, DoWhileStatement, Expression,
    ForInStatement, ForOfStatement, ForStatement, Function, TaggedTemplateExpression,
    WhileStatement,
};
use oxc_ast_visit::{Visit, walk};
use oxc_span::{GetSpan, SourceType, Span};
use oxc_syntax::scope::ScopeFlags;

use super::{assertion_count, is_suite, is_test_case, test_case_count};

/// Comparable test-case and assertion counts for the base and head of one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::diff_risk) struct FileTestCounts {
    pub base_cases: usize,
    pub head_cases: usize,
    pub base_asserts: usize,
    pub head_asserts: usize,
    pub base_ordinary_asserts: usize,
    pub head_ordinary_asserts: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ScannedCounts {
    cases: usize,
    assertions: usize,
    ordinary_cases: usize,
    ordinary_assertions: usize,
    unknown_rows: bool,
    unknown_assertions: bool,
}

pub(in crate::diff_risk) fn diff_file_test_counts(
    files: &[(&str, &str, &str)],
) -> Vec<FileTestCounts> {
    let any_table_syntax = files
        .iter()
        .any(|(_, base, head)| has_table_syntax(base) || has_table_syntax(head));
    if !any_table_syntax {
        return files
            .iter()
            .map(|(_, base, head)| {
                let base_cases = test_case_count(base);
                let head_cases = test_case_count(head);
                let base_asserts = assertion_count(base);
                let head_asserts = assertion_count(head);
                FileTestCounts {
                    base_cases,
                    head_cases,
                    base_asserts,
                    head_asserts,
                    base_ordinary_asserts: base_asserts,
                    head_ordinary_asserts: head_asserts,
                }
            })
            .collect();
    }

    let scanned: Vec<(ScannedCounts, ScannedCounts)> = files
        .iter()
        .map(|(path, base, head)| (scan_test_counts(path, base), scan_test_counts(path, head)))
        .collect();
    let fallback_cases = scanned
        .iter()
        .any(|(base, head)| base.unknown_rows || head.unknown_rows);
    let fallback_asserts = fallback_cases
        || scanned
            .iter()
            .any(|(base, head)| base.unknown_assertions || head.unknown_assertions);

    scanned
        .into_iter()
        .map(|(base, head)| FileTestCounts {
            base_cases: if fallback_cases {
                base.ordinary_cases
            } else {
                base.cases
            },
            head_cases: if fallback_cases {
                head.ordinary_cases
            } else {
                head.cases
            },
            base_asserts: if fallback_asserts {
                base.ordinary_assertions
            } else {
                base.assertions
            },
            head_asserts: if fallback_asserts {
                head.ordinary_assertions
            } else {
                head.assertions
            },
            base_ordinary_asserts: base.ordinary_assertions,
            head_ordinary_asserts: head.ordinary_assertions,
        })
        .collect()
}

fn has_table_syntax(source: &str) -> bool {
    // Avoid parsing diffs that only contain unrelated methods such as .forEach.
    source.contains(".each")
        || source
            .split(".for")
            .skip(1)
            .any(|tail| tail.trim_start().starts_with(['(', '<', '/', '`']))
}

fn scan_test_counts(path: &str, source: &str) -> ScannedCounts {
    let ordinary_cases = test_case_count(source);
    let ordinary_assertions = assertion_count(source);
    let ordinary = ScannedCounts {
        cases: ordinary_cases,
        assertions: ordinary_assertions,
        ordinary_cases,
        ordinary_assertions,
        unknown_rows: false,
        unknown_assertions: false,
    };
    if source.is_empty() {
        return ordinary;
    }
    let kind = SourceType::from_path(path).unwrap_or_default();
    fallow_extract::parse_bounded_or_default(source, kind, |parsed| {
        if parsed.fatal_error || parsed.diagnostics.has_errors() {
            return None;
        }
        let mut counter = Counter {
            source,
            cases: ordinary_cases,
            assertions: ordinary_assertions,
            unknown_rows: false,
            unknown_assertions: false,
            loop_depth: 0,
            helper_fn_depth: 0,
            handled_table_span: None,
            suite_callback_span: None,
        };
        counter.visit_program(&parsed.program);
        Some(ScannedCounts {
            cases: counter.cases,
            assertions: counter.assertions,
            ordinary_cases,
            ordinary_assertions,
            unknown_rows: counter.unknown_rows,
            unknown_assertions: counter.unknown_assertions,
        })
    })
    .unwrap_or(ScannedCounts {
        unknown_rows: true,
        unknown_assertions: true,
        ..ordinary
    })
}

struct Counter<'s> {
    source: &'s str,
    cases: usize,
    assertions: usize,
    unknown_rows: bool,
    unknown_assertions: bool,
    loop_depth: usize,
    helper_fn_depth: usize,
    handled_table_span: Option<Span>,
    suite_callback_span: Option<Span>,
}

impl Counter<'_> {
    fn count_test_table(&mut self, table: &CallExpression<'_>, call: &CallExpression<'_>) {
        let Some(rows) = literal_array_rows(table) else {
            self.unknown_rows = true;
            return;
        };
        // Replace just the registration counted by the line scanner. A
        // generic or line-broken callee may have contributed no call.
        let registration = table.span.source_text(self.source);
        self.cases = self
            .cases
            .saturating_sub(test_case_count(registration))
            .saturating_add(rows);
        // Options can precede the callback and a timeout can follow it.
        if let Some(callback) = call
            .arguments
            .iter()
            .skip(1)
            .find(|arg| is_inline_function(arg))
        {
            let checks = assertion_count(callback.span().source_text(self.source));
            self.assertions = self
                .assertions
                .saturating_sub(checks)
                .saturating_add(rows.saturating_mul(checks));
        } else if call.arguments.len() > 1 {
            self.unknown_assertions = true;
        }
    }

    fn try_count_suite_table<'a>(
        &mut self,
        table: &CallExpression<'a>,
        call: &CallExpression<'a>,
    ) -> bool {
        if self.loop_depth == 0
            && let Some(rows) = literal_array_rows(table)
            && let Some(callback) = call
                .arguments
                .iter()
                .skip(1)
                .find(|arg| is_inline_function(arg))
        {
            self.count_suite(callback, rows);
            return true;
        }
        self.unknown_rows = true;
        false
    }

    fn count_suite(&mut self, callback: &Argument<'_>, rows: usize) {
        // Expand nested tables before multiplying the callback's counts.
        // Keep uncertainty flags shared so unknown rows still trigger diff-wide fallback.
        let body = callback.span().source_text(self.source);
        let cases = test_case_count(body);
        let assertions = assertion_count(body);
        let outer_cases = std::mem::replace(&mut self.cases, cases).saturating_sub(cases);
        let outer_assertions =
            std::mem::replace(&mut self.assertions, assertions).saturating_sub(assertions);
        let prev_suite_cb = self.suite_callback_span.take();
        self.suite_callback_span = inline_function_span(callback);
        self.visit_argument(callback);
        self.suite_callback_span = prev_suite_cb;
        if rows > 0 && self.cases == 0 {
            self.unknown_rows = true;
        }
        self.cases = outer_cases.saturating_add(rows.saturating_mul(self.cases));
        self.assertions = outer_assertions.saturating_add(rows.saturating_mul(self.assertions));
    }
}

impl<'a> Visit<'a> for Counter<'_> {
    fn visit_arrow_function_expression(&mut self, arrow: &ArrowFunctionExpression<'a>) {
        let is_suite_cb = self.suite_callback_span == Some(arrow.span);
        if !is_suite_cb {
            self.helper_fn_depth += 1;
        }
        walk::walk_arrow_function_expression(self, arrow);
        if !is_suite_cb {
            self.helper_fn_depth -= 1;
        }
    }

    fn visit_function(&mut self, func: &Function<'a>, flags: ScopeFlags) {
        let is_suite_cb = self.suite_callback_span == Some(func.span);
        if !is_suite_cb {
            self.helper_fn_depth += 1;
        }
        walk::walk_function(self, func, flags);
        if !is_suite_cb {
            self.helper_fn_depth -= 1;
        }
    }
    fn visit_for_statement(&mut self, stmt: &ForStatement<'a>) {
        self.loop_depth += 1;
        walk::walk_for_statement(self, stmt);
        self.loop_depth -= 1;
    }

    fn visit_for_in_statement(&mut self, stmt: &ForInStatement<'a>) {
        self.loop_depth += 1;
        walk::walk_for_in_statement(self, stmt);
        self.loop_depth -= 1;
    }

    fn visit_for_of_statement(&mut self, stmt: &ForOfStatement<'a>) {
        self.loop_depth += 1;
        walk::walk_for_of_statement(self, stmt);
        self.loop_depth -= 1;
    }

    fn visit_while_statement(&mut self, stmt: &WhileStatement<'a>) {
        self.loop_depth += 1;
        walk::walk_while_statement(self, stmt);
        self.loop_depth -= 1;
    }

    fn visit_do_while_statement(&mut self, stmt: &DoWhileStatement<'a>) {
        self.loop_depth += 1;
        walk::walk_do_while_statement(self, stmt);
        self.loop_depth -= 1;
    }

    fn visit_tagged_template_expression(&mut self, tagged: &TaggedTemplateExpression<'a>) {
        if is_test_table_callee(&tagged.tag) || is_suite_table_callee(&tagged.tag) {
            self.unknown_rows = true;
        }
        walk::walk_tagged_template_expression(self, tagged);
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        let mut prev_handled = None;
        let mut pushed_handled = false;
        let mut prev_suite_cb = None;
        let mut pushed_suite_cb = false;
        let mut entered_iteration = false;

        match call.callee.get_inner_expression() {
            Expression::CallExpression(table) if is_test_table_callee(&table.callee) => {
                prev_handled = self.handled_table_span.replace(table.span);
                pushed_handled = true;
                self.count_test_table(table, call);
            }
            Expression::CallExpression(table) if is_suite_table_callee(&table.callee) => {
                if self.try_count_suite_table(table, call) {
                    return;
                }
            }
            Expression::StaticMemberExpression(member)
                if matches!(member.property.name.as_str(), "forEach" | "map" | "flatMap") =>
            {
                entered_iteration = true;
            }
            _ => {}
        }

        if is_suite_callee(&call.callee)
            && let Some(span) = call.arguments.iter().skip(1).find_map(inline_function_span)
        {
            prev_suite_cb = self.suite_callback_span.replace(span);
            pushed_suite_cb = true;
        }

        if self.handled_table_span != Some(call.span)
            && (is_test_table_callee(&call.callee) || is_suite_table_callee(&call.callee))
        {
            self.unknown_rows = true;
        }

        if (self.loop_depth > 0 || self.helper_fn_depth > 0) && is_test_case_callee(&call.callee) {
            self.unknown_rows = true;
        }

        if entered_iteration {
            self.visit_expression(&call.callee);
            self.loop_depth += 1;
            self.visit_arguments(&call.arguments);
            self.loop_depth -= 1;
        } else {
            walk::walk_call_expression(self, call);
        }

        if pushed_suite_cb {
            self.suite_callback_span = prev_suite_cb;
        }

        if pushed_handled {
            self.handled_table_span = prev_handled;
        }
    }
}

fn callee_chain<'a>(mut callee: &'a Expression<'a>) -> Option<Vec<&'a str>> {
    let mut chain = Vec::new();
    loop {
        match callee.get_inner_expression() {
            Expression::StaticMemberExpression(member) => {
                chain.push(member.property.name.as_str());
                callee = &member.object;
            }
            Expression::CallExpression(call) if !chain.is_empty() => {
                callee = &call.callee;
            }
            Expression::Identifier(root) => {
                chain.push(root.name.as_str());
                break;
            }
            _ => return None,
        }
    }
    chain.reverse();
    Some(chain)
}

fn is_test_table_callee(callee: &Expression<'_>) -> bool {
    callee_chain(callee).is_some_and(|chain| {
        matches!(chain.last().copied(), Some("each" | "for")) && is_test_case(&chain)
    })
}

fn is_suite_table_callee(callee: &Expression<'_>) -> bool {
    callee_chain(callee).is_some_and(|chain| {
        matches!(chain.last().copied(), Some("each" | "for")) && is_suite(&chain)
    })
}

fn is_suite_callee(callee: &Expression<'_>) -> bool {
    callee_chain(callee).is_some_and(|chain| is_suite(&chain))
}

fn is_test_case_callee(callee: &Expression<'_>) -> bool {
    callee_chain(callee).is_some_and(|chain| is_test_case(&chain))
}

fn literal_array_rows(table: &CallExpression<'_>) -> Option<usize> {
    let [arg] = table.arguments.as_slice() else {
        return None;
    };
    let Expression::ArrayExpression(array) = arg.as_expression()?.get_inner_expression() else {
        return None;
    };
    if array
        .elements
        .iter()
        .any(|row| row.is_spread() || row.is_elision())
    {
        return None;
    }
    Some(array.elements.len())
}

fn inline_function_span(arg: &Argument<'_>) -> Option<Span> {
    let expr = arg.as_expression()?.get_inner_expression();
    matches!(
        expr,
        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
    )
    .then(|| expr.span())
}

fn is_inline_function(arg: &Argument<'_>) -> bool {
    inline_function_span(arg).is_some()
}

#[cfg(test)]
mod tests {
    use super::scan_test_counts;

    fn test_counts(path: &str, source: &str) -> (usize, usize) {
        let scanned = scan_test_counts(path, source);
        (scanned.cases, scanned.assertions)
    }

    #[test]
    fn literal_each_rows_count_cases_and_inline_assertions() {
        let counts = |source| test_counts("double.test.ts", source);
        let ordinary = "it('one', () => expect(double(1)).toBe(2));\nit('two', () => expect(double(2)).toBe(4));";
        let two =
            "it.each([\n [1, 2],\n [2, 4],\n])('double %i', (x, y) => expect(double(x)).toBe(y));";
        let three = "test.concurrent.each([[1, 2], [2, 4], [3, 6]])('double %i', (x, y) => expect(double(x)).toBe(y), 5000);";
        assert_eq!(counts(two), counts(ordinary));
        assert_eq!(counts(three), (3, 3));
        assert_eq!(
            counts("it.each([])('case', () => expect(1).toBe(1))"),
            (0, 0)
        );
    }

    #[test]
    fn vitest_for_counts_rows_and_inline_assertions() {
        let counts = |source| test_counts("flags.test.ts", source);
        let two = "test.for([true, false])('flag %s', flag => expect(flag).toBeDefined())";
        let one = "test.for([true])('flag %s', flag => expect(flag).toBeDefined())";
        assert_eq!(counts(two), (2, 2));
        assert_eq!(counts(one), (1, 1));
        assert_eq!(
            counts("it.for([[1, 2], [2, 4]] as const)('pair', ([x, y]) => expect(x * 2).toBe(y))"),
            (2, 2)
        );
        assert_eq!(
            counts("test.for /* flags */ ([true, false])('flag', check)"),
            (2, 0)
        );
        assert_eq!(counts("it.for(rows)('dynamic', check)"), (1, 0));
        assert_eq!(counts("items.for([1, 2])('other', check)"), (0, 0));
    }

    #[test]
    fn nested_suite_rows_multiply_only_their_own_tests_and_assertions() {
        let source = r"
            it('outside', () => expect(true).toBe(true));
            describe.each([1, 2])('outer', x => {
                it('positive', () => expect(x).toBeGreaterThan(0));
                describe.shuffle.for([3, 4])('inner', (y => {
                    test.each([5, 6, 7])('case', z => expect(z).toBeGreaterThan(y));
                }));
            });
        ";
        assert_eq!(test_counts("nested.test.ts", source), (15, 15));
        let empty = source.replace("[1, 2]", "[]");
        assert_eq!(test_counts("nested.test.ts", &empty), (1, 1));
    }

    #[test]
    fn dynamic_rows_inside_a_literal_suite_keep_the_diff_wide_fallback() {
        let source = "describe.each([1, 2])('suite', () => { it.each(rows)('case', check); });";
        let literal = "it.each([1, 2])('case', () => expect(true).toBe(true));";
        let counts = super::diff_file_test_counts(&[
            ("suite.test.ts", source, source),
            ("other.test.ts", literal, literal),
        ]);
        assert_eq!(counts[1].head_cases, 1);
        assert_eq!(counts[1].head_asserts, 1);
    }

    #[test]
    fn only_known_rows_in_test_registrations_expand() {
        let source = r"
            it.each(rows)('dynamic', check);
            it.each([1, ...rest])('spread', check);
            collection.each([1, 2])('other', check);
            test.each([{x: 'a,b'}, {x: 'c'}] as const)('object', check);
        ";
        assert_eq!(test_counts("rows.test.ts", source), (4, 0));
    }
}
