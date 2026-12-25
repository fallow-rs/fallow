//! The code that a side-effect sink makes unsafe to mutate.
//!
//! A mutant changes when the code around it runs. The guard of a sink can sit
//! in a nested function, such as `if (allowed.some((x) => x === path))
//! rmSync(path)`. A mutant of that callback opens the guard, so the whole
//! outermost function that holds the sink is unsafe, with each function in it.

use oxc_ast::ast::{
    Argument, ArrowFunctionExpression, CallExpression, Expression, Function, NewExpression,
};
use oxc_ast_visit::{Visit, walk};
use oxc_syntax::scope::ScopeFlags;

use super::layout::Layout;

/// The parts of a file in which each mutant can change what a sink does.
#[derive(Default)]
pub(super) struct SinkRegions {
    /// The spans of the outermost functions.
    functions: Vec<(u32, u32)>,
    /// Whether the code outside each function is unsafe. That code runs on
    /// each import of the module, so each part of it can change a sink there.
    top_level: bool,
}

impl SinkRegions {
    /// The regions of the sinks at the offsets `starts` of the source.
    pub(super) fn new(starts: &[u32], source: &str, layout: Layout) -> Self {
        if starts.is_empty() {
            return Self::default();
        }
        let (text, kind) = layout.parse_view(source);
        let outermost =
            fallow_extract::parse_bounded_or_default(&text, kind.source_type(), |parsed| {
                let mut outermost = Outermost::default();
                outermost.visit_program(&parsed.program);
                outermost.functions
            });
        let holds = |function: &OutermostFunction, start: u32| {
            function.span.0 <= start && start < function.span.1
        };
        let top_level = starts
            .iter()
            .any(|&start| !outermost.iter().any(|function| holds(function, start)));
        let functions = outermost
            .iter()
            .filter(|function| {
                (top_level && function.runs_on_load)
                    || starts.iter().any(|&start| holds(function, start))
            })
            .map(|function| function.span)
            .collect();
        Self {
            functions,
            top_level,
        }
    }

    /// Whether a mutant can change what a sink does. `in_function` tells
    /// whether a function holds the mutant.
    pub(super) fn holds(&self, mutant: (u32, u32), in_function: bool) -> bool {
        if in_function {
            self.functions
                .iter()
                .any(|&(from, to)| from <= mutant.0 && mutant.1 <= to)
        } else {
            self.top_level
        }
    }
}

/// A function that no other function holds.
struct OutermostFunction {
    span: (u32, u32),
    /// Whether a call outside each function gets or runs the function, such as
    /// `paths.some((path) => ...)`. It can then run when the module loads.
    runs_on_load: bool,
}

#[derive(Default)]
struct Outermost {
    functions: Vec<OutermostFunction>,
    depth: u32,
    /// The start offsets of the functions that a top-level call gets or runs.
    called: Vec<u32>,
}

impl Outermost {
    fn enter(&mut self, span: oxc_span::Span) {
        if self.depth == 0 {
            self.functions.push(OutermostFunction {
                span: (span.start, span.end),
                runs_on_load: self.called.contains(&span.start),
            });
        }
        self.depth += 1;
    }

    fn call(&mut self, callee: &Expression<'_>, arguments: &[Argument<'_>]) {
        if self.depth > 0 {
            return;
        }
        let called = arguments
            .iter()
            .filter_map(Argument::as_expression)
            .chain([callee])
            .filter_map(|value| match value.get_inner_expression() {
                Expression::ArrowFunctionExpression(function) => Some(function.span.start),
                Expression::FunctionExpression(function) => Some(function.span.start),
                _ => None,
            });
        self.called.extend(called);
    }
}

impl<'a> Visit<'a> for Outermost {
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        self.enter(it.span);
        walk::walk_function(self, it, flags);
        self.depth -= 1;
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        self.enter(it.span);
        walk::walk_arrow_function_expression(self, it);
        self.depth -= 1;
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        self.call(&it.callee, &it.arguments);
        walk::walk_call_expression(self, it);
    }

    fn visit_new_expression(&mut self, it: &NewExpression<'a>) {
        self.call(&it.callee, &it.arguments);
        walk::walk_new_expression(self, it);
    }
}
