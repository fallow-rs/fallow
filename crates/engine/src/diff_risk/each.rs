//! A literal table registers one test per row. Its inline callback runs once
//! for each of those tests, even though the assertions appear only once.

use oxc_ast::ast::{Argument, CallExpression, Expression};
use oxc_ast_visit::{Visit, walk};
use oxc_span::{GetSpan, SourceType};

use super::{assertion_count, is_test_case, test_case_count};

pub(in crate::diff_risk) fn test_counts(path: &str, source: &str) -> (usize, usize) {
    let ordinary = (test_case_count(source), assertion_count(source));
    // Avoid parsing files that only contain unrelated methods such as .forEach.
    let has_for = source
        .split(".for")
        .skip(1)
        .any(|tail| tail.trim_start().starts_with(['(', '<', '/']));
    if !source.contains(".each") && !has_for {
        return ordinary;
    }
    let kind = SourceType::from_path(path).unwrap_or_default();
    fallow_extract::parse_bounded_or_default(source, kind, |parsed| {
        if parsed.fatal_error || parsed.diagnostics.has_errors() {
            return None;
        }
        let mut counter = Counter {
            source,
            cases: ordinary.0,
            assertions: ordinary.1,
        };
        counter.visit_program(&parsed.program);
        Some((counter.cases, counter.assertions))
    })
    .unwrap_or(ordinary)
}

struct Counter<'s> {
    source: &'s str,
    cases: usize,
    assertions: usize,
}

impl<'a> Visit<'a> for Counter<'_> {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if let Expression::CallExpression(table) = &call.callee
            && let Some(rows) = literal_rows(table)
        {
            // Replace just the registration counted by the line scanner. A
            // generic or line-broken callee may have contributed no call.
            let registration = table.span.source_text(self.source);
            self.cases = self.cases.saturating_sub(test_case_count(registration)) + rows;
            // Options can precede the callback and a timeout can follow it.
            if let Some(callback) = call.arguments.iter().skip(1).find(|arg| {
                matches!(
                    arg,
                    Argument::ArrowFunctionExpression(_) | Argument::FunctionExpression(_)
                )
            }) {
                let checks = assertion_count(callback.span().source_text(self.source));
                self.assertions = self.assertions.saturating_sub(checks) + rows * checks;
            }
        }
        walk::walk_call_expression(self, call);
    }
}

fn literal_rows(table: &CallExpression<'_>) -> Option<usize> {
    let [arg] = table.arguments.as_slice() else {
        return None;
    };
    let Expression::ArrayExpression(array) = arg.as_expression()?.get_inner_expression() else {
        return None;
    };
    let mut chain = Vec::new();
    let mut callee = &table.callee;
    while let Expression::StaticMemberExpression(member) = callee {
        chain.push(member.property.name.as_str());
        callee = &member.object;
    }
    let Expression::Identifier(root) = callee else {
        return None;
    };
    chain.push(root.name.as_str());
    chain.reverse();
    if !matches!(chain.last().copied(), Some("each" | "for"))
        || !is_test_case(&chain)
        || array
            .elements
            .iter()
            .any(|row| row.is_spread() || row.is_elision())
    {
        return None;
    }
    Some(array.elements.len())
}

#[cfg(test)]
mod tests {
    use super::test_counts;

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
