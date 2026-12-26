//! Test-integrity helpers for `low-signal-test`: empty test bodies,
//! discarded assertion results, and opt-in unguarded assertion loops.

use fallow_types::results::LowSignalTestCategory;
use oxc_ast::ast::{ArrayExpressionElement, ArrowFunctionBody, CallExpression, Expression};
use rustc_hash::FxHashSet;

use super::{
    CallbackBody, collect_member_chain, is_expect_root_callee, is_matcher_only_root,
    last_callee_name,
};

/// Bitset of enabled classifier categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::analyze) struct CategorySet(u16);

impl CategorySet {
    /// Enable all default categories (every category except opt-in
    /// `unguarded-assertion-loop`).
    #[must_use]
    pub(in crate::analyze) const fn default_enabled() -> Self {
        Self(0b0000_0000_1111_1111)
    }

    /// Enable all categories, including opt-in `unguarded-assertion-loop`.
    #[cfg(test)]
    #[must_use]
    pub(super) const fn all() -> Self {
        Self(0b0000_0001_1111_1111)
    }

    /// Empty category set.
    #[must_use]
    pub(in crate::analyze) const fn empty() -> Self {
        Self(0)
    }

    /// Add a category to the set.
    pub(in crate::analyze) fn insert(&mut self, category: LowSignalTestCategory) {
        self.0 |= Self::bit(category);
    }

    /// Return true when `category` is enabled.
    #[must_use]
    pub(in crate::analyze) const fn contains(self, category: LowSignalTestCategory) -> bool {
        (self.0 & Self::bit(category)) != 0
    }

    /// Return true when no category is enabled.
    #[must_use]
    pub(in crate::analyze) const fn is_empty(self) -> bool {
        self.0 == 0
    }

    const fn bit(category: LowSignalTestCategory) -> u16 {
        match category {
            LowSignalTestCategory::Smoke => 1 << 0,
            LowSignalTestCategory::MockCallMirror => 1 << 1,
            LowSignalTestCategory::RealTimerWait => 1 << 2,
            LowSignalTestCategory::WallClockPerf => 1 << 3,
            LowSignalTestCategory::DuplicateTableCase => 1 << 4,
            LowSignalTestCategory::EmptyTestBody => 1 << 5,
            LowSignalTestCategory::DiscardedTestResult => 1 << 6,
            LowSignalTestCategory::NoProductionReach => 1 << 7,
            LowSignalTestCategory::UnguardedAssertionLoop => 1 << 8,
        }
    }
}

/// Whether a test callback has an empty block body (`() => {}`, `function() {}`).
pub(super) fn is_empty_callback_body(body: CallbackBody<'_, '_>) -> bool {
    match body {
        CallbackBody::Function(f) => f.statements.is_empty(),
        CallbackBody::Arrow(ArrowFunctionBody::FunctionBody(block)) => block.statements.is_empty(),
        CallbackBody::Arrow(_) => false,
    }
}

/// Detect a discarded assertion or unawaited async assertion in a statement
/// expression inside a test body.
pub(super) fn detect_discarded_statement_result(
    expr: &Expression<'_>,
    assert_imports: &FxHashSet<String>,
) -> Option<String> {
    let inner = expr.without_parentheses();
    if let Some(evidence) = detect_bare_expect_without_matcher(inner) {
        return Some(evidence);
    }
    if let Expression::CallExpression(call) = inner {
        if let Some(evidence) = detect_unawaited_async_expect(call) {
            return Some(evidence);
        }
        if let Some(evidence) = detect_unawaited_async_assert(call, assert_imports) {
            return Some(evidence);
        }
    }
    None
}

/// Detect a bare `expect(...)` without a matcher in a concise arrow test body.
/// Async matchers are valid there because the arrow returns the promise.
pub(super) fn detect_discarded_arrow_expr(expr: &Expression<'_>) -> Option<String> {
    detect_bare_expect_without_matcher(expr.without_parentheses())
}

fn detect_bare_expect_without_matcher(expr: &Expression<'_>) -> Option<String> {
    match expr {
        Expression::CallExpression(call) if is_expect_root_callee(&call.callee) => {
            Some("expect() without matcher".to_string())
        }
        Expression::StaticMemberExpression(member) => {
            let mut props = vec![member.property.name.as_str()];
            let mut current = member.object.without_parentheses();
            loop {
                match current {
                    Expression::StaticMemberExpression(inner) => {
                        props.push(inner.property.name.as_str());
                        current = inner.object.without_parentheses();
                    }
                    Expression::CallExpression(root) if is_expect_root_callee(&root.callee) => {
                        let modifier_only = props
                            .iter()
                            .all(|p| matches!(*p, "not" | "resolves" | "rejects"));
                        if modifier_only || is_matcher_only_root(&root.callee) {
                            return Some("expect() without matcher".to_string());
                        }
                        return None;
                    }
                    _ => return None,
                }
            }
        }
        _ => None,
    }
}

fn detect_unawaited_async_expect(call: &CallExpression<'_>) -> Option<String> {
    let Expression::StaticMemberExpression(outer_member) = call.callee.without_parentheses() else {
        return None;
    };
    let matcher = outer_member.property.name.as_str();
    let mut async_modifier: Option<&str> = None;
    let mut current = outer_member.object.without_parentheses();

    loop {
        match current {
            Expression::StaticMemberExpression(member) => {
                let prop = member.property.name.as_str();
                if matches!(prop, "resolves" | "rejects") {
                    async_modifier = Some(prop);
                }
                current = member.object.without_parentheses();
            }
            Expression::CallExpression(root_call) => {
                if !is_expect_root_callee(&root_call.callee) {
                    return None;
                }
                if let Some(modifier) = async_modifier {
                    return Some(format!("unawaited expect().{modifier}.{matcher}()"));
                }
                if let Expression::StaticMemberExpression(root_member) =
                    root_call.callee.without_parentheses()
                    && matches!(root_member.property.name.as_str(), "poll" | "element")
                {
                    let root_prop = root_member.property.name.as_str();
                    return Some(format!("unawaited expect.{root_prop}().{matcher}()"));
                }
                return None;
            }
            _ => return None,
        }
    }
}

fn detect_unawaited_async_assert(
    call: &CallExpression<'_>,
    assert_imports: &FxHashSet<String>,
) -> Option<String> {
    let chain = collect_member_chain(&call.callee)?;
    let last = *chain.last()?;
    if !matches!(last, "rejects" | "doesNotReject") {
        return None;
    }
    let is_assert =
        chain.contains(&"assert") || (chain.len() <= 2 && assert_imports.contains(chain[0]));
    if is_assert {
        Some(format!("unawaited assert.{last}()"))
    } else {
        None
    }
}

/// Whether `call` is an assertion-count guard (`expect.assertions(n)`,
/// `expect.hasAssertions()`, or `t.plan(n)`).
pub(super) fn is_assertion_count_guard(
    call: &CallExpression<'_>,
    context_param: Option<&str>,
) -> bool {
    let Some(chain) = collect_member_chain(&call.callee) else {
        return false;
    };
    if matches!(chain.as_slice(), ["expect", "assertions" | "hasAssertions"]) {
        return true;
    }
    context_param.is_some_and(|ctx| chain.as_slice() == [ctx, "plan"])
}

/// Whether `expr` is a statically non-empty array literal (at least one
/// non-elision, non-spread element).
pub(super) fn is_non_empty_array_literal(expr: &Expression<'_>) -> bool {
    let Expression::ArrayExpression(arr) = expr.without_parentheses() else {
        return false;
    };
    arr.elements.iter().any(|elem| {
        !matches!(
            elem,
            ArrayExpressionElement::Elision(_) | ArrayExpressionElement::SpreadElement(_)
        )
    })
}

/// Whether `call` is a `.forEach(...)` loop whose receiver is not a statically
/// non-empty array literal.
pub(super) fn is_potentially_empty_for_each(call: &CallExpression<'_>) -> bool {
    if last_callee_name(&call.callee) != Some("forEach") {
        return false;
    }
    let Expression::StaticMemberExpression(member) = call.callee.without_parentheses() else {
        return false;
    };
    !is_non_empty_array_literal(&member.object)
}

/// Tracks whether a test's assertions only execute inside potentially empty loops.
#[derive(Default)]
pub(super) struct LoopAssertionTracker {
    depth: u32,
    inside_loop: u32,
    outside_loop: u32,
    has_count_guard: bool,
}

impl LoopAssertionTracker {
    pub(super) fn enter_loop(&mut self) {
        self.depth += 1;
    }

    pub(super) fn exit_loop(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    pub(super) fn record_assertion(&mut self) {
        if self.depth > 0 {
            self.inside_loop += 1;
        } else {
            self.outside_loop += 1;
        }
    }

    pub(super) fn mark_count_guard(&mut self) {
        self.has_count_guard = true;
    }

    fn evaluate(&self) -> Option<String> {
        if self.inside_loop > 0 && self.outside_loop == 0 && !self.has_count_guard {
            Some("assertions only inside loop without non-empty guard".to_string())
        } else {
            None
        }
    }
}

/// Evaluate test-integrity categories (`empty-test-body`, `discarded-test-result`,
/// and opt-in `unguarded-assertion-loop`) and return whether `smoke` should
/// suppress a redundant `"no assertion"` finding.
pub(super) fn evaluate_integrity_categories(
    categories: CategorySet,
    is_empty_body: bool,
    discarded_result: Option<String>,
    loop_tracker: &LoopAssertionTracker,
    matches: &mut Vec<(LowSignalTestCategory, String)>,
) -> bool {
    let reported_empty = is_empty_body && categories.contains(LowSignalTestCategory::EmptyTestBody);
    if reported_empty {
        matches.push((
            LowSignalTestCategory::EmptyTestBody,
            "empty test body".to_string(),
        ));
    }
    let reported_discarded = if let Some(evidence) = discarded_result
        && categories.contains(LowSignalTestCategory::DiscardedTestResult)
    {
        matches.push((LowSignalTestCategory::DiscardedTestResult, evidence));
        true
    } else {
        false
    };
    if categories.contains(LowSignalTestCategory::UnguardedAssertionLoop)
        && let Some(evidence) = loop_tracker.evaluate()
    {
        matches.push((LowSignalTestCategory::UnguardedAssertionLoop, evidence));
    }
    reported_empty || reported_discarded
}

pub(super) enum AssertionKind {
    Expect {
        matcher: String,
        negated: bool,
        /// The subject of `expect(subject)` is a callback double of the test.
        subject_is_callback_double: bool,
    },
    Other,
}

fn is_smoke_matcher(matcher: &str, negated: bool) -> bool {
    if negated {
        matches!(
            matcher,
            "toThrow" | "toThrowError" | "toBeUndefined" | "toBeNull"
        )
    } else {
        matches!(matcher, "toBeDefined" | "toBeTruthy")
    }
}

fn is_mock_call_matcher(matcher: &str) -> bool {
    matches!(
        matcher,
        "toHaveBeenCalled"
            | "toHaveBeenCalledOnce"
            | "toHaveBeenCalledTimes"
            | "toHaveBeenCalledWith"
            | "toHaveBeenCalledExactlyOnceWith"
            | "toHaveBeenLastCalledWith"
            | "toHaveBeenNthCalledWith"
            | "toHaveBeenCalledBefore"
            | "toHaveBeenCalledAfter"
            | "toBeCalled"
            | "toBeCalledTimes"
            | "toBeCalledWith"
            | "lastCalledWith"
            | "nthCalledWith"
    )
}

pub(super) fn evaluate_smoke(assertions: &[AssertionKind]) -> Option<String> {
    if assertions.is_empty() {
        return Some("no assertion".to_string());
    }
    let mut matchers = Vec::new();
    for assertion in assertions {
        let AssertionKind::Expect {
            matcher, negated, ..
        } = assertion
        else {
            return None;
        };
        if !is_smoke_matcher(matcher, *negated) {
            return None;
        }
        let label = if *negated {
            format!("not.{matcher}")
        } else {
            matcher.clone()
        };
        matchers.push(label);
    }
    matchers.sort();
    matchers.dedup();
    Some(format!("only {}", matchers.join(", ")))
}

pub(super) fn evaluate_mock_call_mirror(assertions: &[AssertionKind]) -> Option<String> {
    if assertions.is_empty() {
        return None;
    }
    let mut matchers = Vec::new();
    for assertion in assertions {
        let AssertionKind::Expect {
            matcher,
            negated,
            subject_is_callback_double,
        } = assertion
        else {
            return None;
        };
        if !is_mock_call_matcher(matcher) || *subject_is_callback_double {
            return None;
        }
        let label = if *negated {
            format!("not.{matcher}")
        } else {
            matcher.clone()
        };
        matchers.push(label);
    }
    matchers.sort();
    matchers.dedup();
    Some(format!("only call assertions: {}", matchers.join(", ")))
}
