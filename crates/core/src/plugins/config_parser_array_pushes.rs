//! The values that top-level code adds to an array binding of a config file,
//! such as `if (needsDocker) globalSetup.push("./docker.ts")`.

use oxc_ast::ast::{Argument, BreakStatement, Expression, Statement, SwitchStatement};
use oxc_ast_visit::Visit;
use rustc_hash::FxHashMap;

/// Collect the arguments that `binding.push(...)`, `binding.unshift(...)` and
/// `binding.splice(start, count, ...)` calls add to the array of `binding`.
///
/// The calls can be top-level statements or sit in a top-level block, `if`,
/// `switch` or `try` statement, such as
/// `if (isDev) plugins.push("expo-dev-client")`. A call inside a function
/// body is not read, because the config can call the function zero times.
pub(super) fn collect_added_entries<'a>(
    statements: &'a [Statement<'a>],
    binding: &str,
    added: &mut Vec<&'a Argument<'a>>,
) {
    visit_added_entries(statements, &mut |name, _, arguments| {
        if name == binding {
            added.extend(arguments);
        }
    });
}

/// The arguments that `push` and `unshift` statements add to one array.
#[derive(Default)]
pub(super) struct AddedEntries<'e, 'a> {
    pub(super) first: Vec<&'e Argument<'a>>,
    pub(super) last: Vec<&'e Argument<'a>>,
    /// The number of statements that the lists come from.
    pub(super) calls: usize,
}

/// The entries that `statements` add to each binding. A `splice` call can
/// remove entries too, so it does not count.
pub(super) fn added_entries_by_binding<'e, 'a>(
    statements: &'e [Statement<'a>],
) -> FxHashMap<&'e str, AddedEntries<'e, 'a>> {
    let mut bindings: FxHashMap<&str, AddedEntries<'e, 'a>> = FxHashMap::default();
    visit_added_entries(statements, &mut |name, method, arguments| {
        let added = match method {
            "push" | "unshift" => bindings.entry(name).or_default(),
            _ => return,
        };
        added.calls += 1;
        if method == "push" {
            added.last.extend(arguments);
        } else {
            added.first.splice(0..0, arguments);
        }
    });
    bindings
}

/// Call `visit` with the binding name, the method name and the added arguments
/// of each call. Returns whether `statements` always end the function. A call
/// after that point never runs, so it adds no arguments.
fn visit_added_entries<'e, 'a>(
    statements: &'e [Statement<'a>],
    visit: &mut dyn FnMut(&'e str, &'e str, &'e [Argument<'a>]),
) -> bool {
    let mut ended = false;
    for statement in statements {
        if ended {
            visit_added_entry(statement, &mut |name, method, _| visit(name, method, &[]));
        } else {
            ended = visit_added_entry(statement, visit);
        }
    }
    ended
}

fn visit_added_entry<'e, 'a>(
    statement: &'e Statement<'a>,
    visit: &mut dyn FnMut(&'e str, &'e str, &'e [Argument<'a>]),
) -> bool {
    match statement {
        Statement::ExpressionStatement(statement) => {
            if let Some((name, method, arguments)) = added_arguments(&statement.expression) {
                visit(name, method, arguments);
            }
            false
        }
        Statement::BlockStatement(block) => visit_added_entries(&block.body, visit),
        Statement::IfStatement(branch) => {
            let consequent = visit_added_entry(&branch.consequent, visit);
            let alternate = branch
                .alternate
                .as_ref()
                .is_some_and(|alternate| visit_added_entry(alternate, visit));
            consequent && alternate
        }
        Statement::TryStatement(attempt) => {
            let block = visit_added_entries(&attempt.block.body, visit);
            let handler = attempt
                .handler
                .as_ref()
                .is_none_or(|handler| visit_added_entries(&handler.body.body, visit));
            let finalizer = attempt
                .finalizer
                .as_ref()
                .is_some_and(|finalizer| visit_added_entries(&finalizer.body, visit));
            (block && handler) || finalizer
        }
        Statement::SwitchStatement(switch) => {
            let mut last = false;
            for case in &switch.cases {
                last = visit_added_entries(&case.consequent, visit);
            }
            last && always_reaches_an_end(switch)
        }
        Statement::ReturnStatement(_) | Statement::ThrowStatement(_) => true,
        _ => false,
    }
}

/// Whether each run of a switch, whose last case ends the function, ends the
/// function: one case always matches, and no `break` leaves the switch. A case
/// without a `return` continues in the next one.
pub(super) fn always_reaches_an_end(switch: &SwitchStatement<'_>) -> bool {
    #[derive(Default)]
    struct Breaks(bool);
    impl<'a> Visit<'a> for Breaks {
        fn visit_break_statement(&mut self, _: &BreakStatement<'a>) {
            self.0 = true;
        }
    }
    let mut breaks = Breaks::default();
    breaks.visit_switch_statement(switch);
    !breaks.0 && switch.cases.iter().any(|case| case.test.is_none())
}

/// The binding that one call expression adds to, the method, and the arguments
/// that it adds.
fn added_arguments<'e, 'a>(
    expression: &'e Expression<'a>,
) -> Option<(&'e str, &'e str, &'e [Argument<'a>])> {
    let Expression::CallExpression(call) = expression.get_inner_expression() else {
        return None;
    };
    let Expression::StaticMemberExpression(member) = &call.callee else {
        return None;
    };
    let Expression::Identifier(binding) = member.object.get_inner_expression() else {
        return None;
    };
    let method = member.property.name.as_str();
    let skip = match method {
        "push" | "unshift" => 0,
        "splice" => 2,
        _ => return None,
    };
    Some((
        binding.name.as_str(),
        method,
        call.arguments.get(skip..).unwrap_or_default(),
    ))
}
