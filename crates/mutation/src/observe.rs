//! The observers of the survivor cause pass (issue #5993).
//!
//! With [`crate::MutationOptions::observe`], the original branch of each
//! pure expression site passes its value to the runtime with one function
//! for each mutant of the site:
//!
//! ```text
//! (A("ID1") ? (MUT1) : (C("ID1"), O((ORIGINAL), OPERANDS, "ID1", () => (MUT1))))
//! ```
//!
//! `O` stands for `(typeof __fallow_m_o === "function" ? __fallow_m_o : (v)
//! => v)`, so a realm without the prelude gets the original value. The
//! runtime calls each mutant function and compares its value with the
//! original value. The call returns the original value, so the tests see
//! the original code. `OPERANDS` is `null`, or for a binary or logical
//! expression a function that gives both operands. The id of a
//! `negate-condition` mutant starts with `?`: its site only decides a
//! branch or a short circuit, so the runtime compares truthiness.
//!
//! A mutant function evaluates the site text a second time. Only a site
//! with the purity of the logging-only rule gets an observer: no call, no
//! construction, no assignment, no update, no `delete`, no `await`, no
//! `yield` and no function. A getter, a proxy or a `valueOf` method can
//! still run code, with the same accepted risk as that rule. An arrow
//! function keeps `this`, `arguments` and `super` of the site.

use std::collections::BTreeMap;

use oxc_ast::ast::Expression;
use oxc_ast_visit::{Visit, walk};
use oxc_span::GetSpan;

use crate::logging_only::is_pure;

/// The observer of one site.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Observer {
    /// The spans of the two operands of a binary or logical expression.
    pub operands: Option<((u32, u32), (u32, u32))>,
}

/// The pure expressions of `program`, by span. Empty when `enabled` is
/// false.
pub fn observers(
    program: &oxc_ast::ast::Program<'_>,
    enabled: bool,
) -> BTreeMap<(u32, u32), Observer> {
    let mut finder = Finder {
        found: BTreeMap::new(),
    };
    if enabled {
        finder.visit_program(program);
    }
    finder.found
}

struct Finder {
    found: BTreeMap<(u32, u32), Observer>,
}

const fn pair(span: oxc_span::Span) -> (u32, u32) {
    (span.start, span.end)
}

impl<'a> Visit<'a> for Finder {
    fn visit_expression(&mut self, it: &Expression<'a>) {
        if is_pure(it) {
            let operands = match it {
                Expression::BinaryExpression(binary) => {
                    Some((pair(binary.left.span()), pair(binary.right.span())))
                }
                Expression::LogicalExpression(logical) => {
                    Some((pair(logical.left.span()), pair(logical.right.span())))
                }
                _ => None,
            };
            self.found.insert(pair(it.span()), Observer { operands });
        }
        walk::walk_expression(self, it);
    }
}
