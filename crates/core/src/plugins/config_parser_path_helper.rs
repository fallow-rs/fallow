//! Calls in a path expression: module-level path helpers and `process.cwd()`.

use std::cell::RefCell;
use std::rc::Rc;

use oxc_ast::{AstKind, ast::*};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{NodeId, Semantic, SemanticBuilder};
use oxc_span::{GetSpan, Span};
use oxc_str::Ident;
use oxc_syntax::{scope::ScopeFlags, symbol::SymbolId};
use rustc_hash::{FxHashMap, FxHashSet};

use super::const_inline::{ProgramKey, binding_counts, program_key};
use super::{PathScope, expression_to_string, path_string_in};

/// Whether `call` is `process.cwd()`.
pub(super) fn is_process_cwd_call(call: &CallExpression<'_>) -> bool {
    matches!(&call.callee, Expression::StaticMemberExpression(member)
        if member.property.name == "cwd"
            && matches!(&member.object, Expression::Identifier(id) if id.name == "process"))
}

/// The most functions of one kind that one call evaluates. It bounds the work
/// for a program that assigns one name many times.
const MAX_WRITES: usize = 64;

/// One write to a helper name in module code: a declaration or an assignment.
struct HelperWrite {
    /// The span of the function that the write gives. `None` when Fallow
    /// cannot read the value, as in `p = other` or `[p] = others`.
    function: Option<Span>,
    /// The source offset after which the name holds the value. It is zero for
    /// a function declaration, which the program hoists.
    from: u32,
    /// Whether the write always runs: it is a statement of the module.
    is_certain: bool,
}

/// What one program does with one module-level name.
#[derive(Default)]
struct HelperName {
    /// The function of the first declaration.
    initial: Option<Span>,
    /// `None` for a name that only its declaration writes.
    rewrites: Option<Rewrites>,
}

/// The writes and the uses of a name that the program writes again.
#[derive(Default)]
struct Rewrites {
    /// The writes in module code, in the order of [`HelperWrite::from`].
    writes: Vec<HelperWrite>,
    /// The values of the writes in functions, which can run at any time.
    function_writes: Vec<Option<Span>>,
    /// The offset of each reference to the module-level name, and whether it
    /// is in a function. Such a reference can run after a later write.
    uses: FxHashMap<u32, bool>,
}

type HelperIndex = FxHashMap<String, HelperName>;

thread_local! {
    /// The helpers of the last program that a helper call read. A config can
    /// call one helper for many paths, so the program is read once for all of
    /// them.
    static HELPERS: RefCell<Option<(ProgramKey, Rc<HelperIndex>)>> = const { RefCell::new(None) };
}

/// The cache key includes arena addresses. Clear it before the arena is freed.
pub(super) fn clear_helpers() {
    HELPERS.set(None);
}

#[cfg(test)]
thread_local! {
    /// The number of programs that a helper call read on this thread.
    static HELPER_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The number of programs that a helper call read on this thread since the
/// last call. The count starts again at zero.
#[cfg(test)]
pub fn take_helper_reads() -> usize {
    HELPER_READS.replace(0)
}

/// Evaluate a call to a module-level path helper with one literal argument.
///
/// Configs often declare a small helper such as
/// `const p = (rel) => fileURLToPath(new URL(rel, import.meta.url))` and call
/// it as `p("./src/main.ts")`. The helper body is evaluated with its parameter
/// bound to the literal argument. The body can not call another helper.
///
/// When the program assigns the name again, this is the first path of
/// [`local_helper_call_paths`].
pub(super) fn local_helper_call_path(
    program: &Program,
    name: &str,
    call: &CallExpression,
) -> Option<String> {
    local_helper_call_paths(program, name, call)
        .into_iter()
        .next()
}

/// Each path that a call to a module-level path helper can give, the most
/// probable one first.
///
/// The last module-level assignment before the call gives the first path. An
/// assignment that the program can skip adds a path, as in
/// `if (ci) p = (rel) => ...`. When Fallow cannot read an assignment that can
/// give the value, the function of the declaration gives the first path.
pub(super) fn local_helper_call_paths(
    program: &Program,
    name: &str,
    call: &CallExpression,
) -> Vec<String> {
    let [argument] = call.arguments.as_slice() else {
        return Vec::new();
    };
    let Some(argument) = argument.as_expression().and_then(expression_to_string) else {
        return Vec::new();
    };
    let index = helper_index(program);
    index.get(name).map_or_else(Vec::new, |helper| {
        HelperCall {
            program,
            argument,
            offset: call.span.start,
        }
        .paths(helper)
    })
}

/// A call to a local helper with one literal argument.
struct HelperCall<'p> {
    program: &'p Program<'p>,
    argument: String,
    /// The source offset of the call.
    offset: u32,
}

impl HelperCall<'_> {
    fn paths(&self, name: &HelperName) -> Vec<String> {
        let initial = || self.evaluate(name.initial).into_iter().collect();
        // Without an entry in `uses`, the call names an inner binding.
        let written = name.rewrites.as_ref().and_then(|rewrites| {
            let is_delayed = *rewrites.uses.get(&self.offset)?;
            Some(self.written_paths(rewrites, is_delayed))
        });
        let Some(written) = written else {
            return initial();
        };
        let mut paths: Vec<String> = if written.contains(&None) {
            initial()
        } else {
            Vec::new()
        };
        for path in written.into_iter().flatten() {
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
        if paths.is_empty() { initial() } else { paths }
    }

    /// The path of each write that can give the value of the call, the last
    /// certain one first. `None` stands for a write that does not evaluate.
    fn written_paths(&self, rewrites: &Rewrites, is_delayed: bool) -> Vec<Option<String>> {
        let split = rewrites
            .writes
            .partition_point(|write| write.from <= self.offset);
        let (before, after) = rewrites.writes.split_at(split);

        let mut paths = Vec::new();
        let mut has_certain = false;
        for write in before.iter().rev().take(MAX_WRITES) {
            let path = self.evaluate(write.function);
            has_certain = write.is_certain && path.is_some();
            paths.push(path);
            if has_certain {
                break;
            }
        }
        if has_certain {
            paths.rotate_right(1);
            paths[1..].reverse();
        } else {
            paths.reverse();
            if before.len() > MAX_WRITES {
                paths.push(None);
            }
        }

        let after = if is_delayed { after } else { &[] };
        let mut later = after
            .iter()
            .map(|write| write.function)
            .chain(rewrites.function_writes.iter().copied());
        paths.extend(
            later
                .by_ref()
                .take(MAX_WRITES)
                .map(|function| self.evaluate(function)),
        );
        if later.next().is_some() {
            paths.push(None);
        }
        paths
    }

    /// The path that `function` returns for the argument of the call.
    fn evaluate(&self, function: Option<Span>) -> Option<String> {
        let function = function?;
        let mut evaluation = Evaluation {
            function,
            argument: &self.argument,
            path: None,
        };
        evaluation.visit_statement(statement_with(self.program, function)?);
        evaluation.path
    }
}

/// The module-level statement that holds `span`.
fn statement_with<'p>(program: &'p Program<'p>, span: Span) -> Option<&'p Statement<'p>> {
    let next = program
        .body
        .partition_point(|statement| statement.span().end < span.end);
    program
        .body
        .get(next)
        .filter(|statement| statement.span().contains_inclusive(span))
}

/// Finds one function by its span and evaluates its body. It enters only the
/// nodes that hold the span.
struct Evaluation<'v> {
    function: Span,
    argument: &'v str,
    path: Option<String>,
}

impl Evaluation<'_> {
    fn evaluate(&mut self, helper: Option<HelperBody<'_>>) {
        self.path = helper.and_then(|(name, body)| {
            path_string_in(
                body,
                PathScope::Param {
                    name,
                    value: self.argument,
                },
            )
        });
    }
}

impl<'a> Visit<'a> for Evaluation<'_> {
    fn visit_statement(&mut self, statement: &Statement<'a>) {
        if statement.span().contains_inclusive(self.function) {
            walk::walk_statement(self, statement);
        }
    }

    fn visit_expression(&mut self, expression: &Expression<'a>) {
        if expression.span().contains_inclusive(self.function) {
            walk::walk_expression(self, expression);
        }
    }

    fn visit_function(&mut self, function: &Function<'a>, flags: ScopeFlags) {
        if function.span == self.function {
            self.evaluate(function_helper_body(function));
        } else {
            walk::walk_function(self, function, flags);
        }
    }

    fn visit_arrow_function_expression(&mut self, arrow: &ArrowFunctionExpression<'a>) {
        if arrow.span == self.function {
            self.evaluate(arrow_helper_body(arrow));
        } else {
            walk::walk_arrow_function_expression(self, arrow);
        }
    }
}

fn helper_index(program: &Program<'_>) -> Rc<HelperIndex> {
    let key = program_key(program);
    if let Some(index) = HELPERS.with_borrow(|cached| {
        cached
            .as_ref()
            .filter(|(cached_key, _)| *cached_key == key)
            .map(|(_, index)| Rc::clone(index))
    }) {
        return index;
    }
    let index = Rc::new(read_helpers(program));
    HELPERS.set(Some((key, Rc::clone(&index))));
    index
}

fn read_helpers(program: &Program<'_>) -> HelperIndex {
    #[cfg(test)]
    HELPER_READS.set(HELPER_READS.get() + 1);
    let mut index = HelperIndex::default();
    // The names that a later expression can write to.
    let mut writable: FxHashSet<&str> = FxHashSet::default();
    for stmt in &program.body {
        match declaration(stmt) {
            Some(HelperDeclaration::Function(func)) => {
                let Some(id) = &func.id else { continue };
                writable.insert(id.name.as_str());
                let function = function_helper_body(func).map(|_| func.span);
                add_declared(&mut index, id, function);
            }
            Some(HelperDeclaration::Variables(variables)) => {
                for (id, variable) in named_variables(variables) {
                    if !variables.kind.is_const() {
                        writable.insert(id.name.as_str());
                    }
                    let function = variable.init.as_ref().and_then(helper_function);
                    add_declared(&mut index, id, function);
                }
            }
            None => {}
        }
    }
    add_rewrites(&mut index, program, writable);
    index
}

/// Add the helper `function` of a module-level declaration of `id`.
fn add_declared(index: &mut HelperIndex, id: &BindingIdentifier<'_>, function: Option<Span>) {
    if function.is_some() {
        let name = index.entry(id.name.to_string()).or_default();
        name.initial = name.initial.or(function);
    }
}

/// The declarators of a statement that bind one plain name.
fn named_variables<'a>(
    variables: &'a VariableDeclaration<'a>,
) -> impl Iterator<Item = (&'a BindingIdentifier<'a>, &'a VariableDeclarator<'a>)> {
    variables
        .declarations
        .iter()
        .filter_map(|variable| match &variable.id {
            BindingPattern::BindingIdentifier(id) => Some((&**id, variable)),
            _ => None,
        })
}

/// Add the writes and the uses of each of the module-level `names` that the
/// program writes again. A binding of the same name in an inner scope is
/// another name.
fn add_rewrites(index: &mut HelperIndex, program: &Program<'_>, mut names: FxHashSet<&str>) {
    if names.is_empty() {
        return;
    }
    let counts = binding_counts(program, names.iter().copied(), false);
    names.retain(|name| !counts.get(name).is_some_and(|count| count.is_stable(true)));
    if names.is_empty() {
        return;
    }
    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .build(program)
        .semantic;
    for name in names {
        let Some(symbol) = semantic.scoping().get_root_binding(Ident::from(name)) else {
            continue;
        };
        let rewrites = read_rewrites(program, &semantic, symbol);
        let helper = index.entry(name.to_string()).or_default();
        let writes = rewrites.writes.len() + rewrites.function_writes.len();
        if writes > usize::from(helper.initial.is_some()) {
            helper.rewrites = Some(rewrites);
        }
    }
}

fn read_rewrites(program: &Program<'_>, semantic: &Semantic<'_>, symbol: SymbolId) -> Rewrites {
    let mut rewrites = Rewrites::default();
    for declaration in semantic.scoping().symbol_declarations(symbol) {
        rewrites
            .writes
            .extend(declared_write(program, semantic, declaration));
    }
    for reference in semantic.scoping().get_resolved_references(symbol) {
        let node = reference.node_id();
        let is_in_function = is_in_function(semantic, node);
        if !reference.is_write() {
            // The constant inline pass copies a reference with its offset.
            // Only the source of the copy tells when the reference runs.
            let offset = semantic.nodes().kind(node).span().start;
            let is_delayed = rewrites.uses.entry(offset).or_insert(true);
            *is_delayed &= is_in_function;
            continue;
        }
        let write = assigned_write(program, semantic, node);
        if is_in_function {
            rewrites.function_writes.push(write.function);
        } else {
            rewrites.writes.push(write);
        }
    }
    rewrites.writes.sort_by_key(|write| write.from);
    rewrites
}

/// The write of the declaration `node`. `None` for a declaration that gives no
/// value, as `let p`.
fn declared_write(
    program: &Program<'_>,
    semantic: &Semantic<'_>,
    node: NodeId,
) -> Option<HelperWrite> {
    match semantic.nodes().kind(node) {
        AstKind::Function(function) => Some(HelperWrite {
            function: function_helper_body(function).map(|_| function.span),
            from: 0,
            is_certain: true,
        }),
        AstKind::VariableDeclarator(variable) => {
            let mut ancestors = semantic.nodes().ancestor_kinds(node).skip(1);
            let is_loop_head = matches!(
                ancestors.next(),
                Some(AstKind::ForInStatement(_) | AstKind::ForOfStatement(_))
            );
            if variable.init.is_none() && !is_loop_head {
                return None;
            }
            let is_plain = matches!(variable.id, BindingPattern::BindingIdentifier(_));
            Some(HelperWrite {
                function: variable
                    .init
                    .as_ref()
                    .filter(|_| is_plain)
                    .and_then(helper_function),
                from: variable.span.end,
                is_certain: statement_with(program, variable.span)
                    .and_then(declaration)
                    .is_some(),
            })
        }
        _ => None,
    }
}

fn is_in_function(semantic: &Semantic<'_>, node: NodeId) -> bool {
    semantic.nodes().ancestor_kinds(node).any(|kind| {
        matches!(
            kind,
            AstKind::Function(_) | AstKind::ArrowFunctionExpression(_)
        )
    })
}

/// The write of the reference `node`.
fn assigned_write(program: &Program<'_>, semantic: &Semantic<'_>, node: NodeId) -> HelperWrite {
    let assignment = match semantic.nodes().parent_kind(node) {
        AstKind::AssignmentExpression(assignment) => assignment,
        _ => {
            return HelperWrite {
                function: None,
                from: semantic.nodes().kind(node).span().end,
                is_certain: false,
            };
        }
    };
    HelperWrite {
        function: assigned_function(assignment),
        from: assignment.span.end,
        is_certain: statement_with(program, assignment.span)
            .is_some_and(|statement| is_module_level_assignment(statement, assignment)),
    }
}

/// The span of the helper that `assignment` gives to a plain name.
fn assigned_function(assignment: &AssignmentExpression<'_>) -> Option<Span> {
    let can_assign_right_side = assignment.operator.is_assign() || assignment.operator.is_logical();
    if !can_assign_right_side
        || !matches!(
            assignment.left,
            AssignmentTarget::AssignmentTargetIdentifier(_)
        )
    {
        return None;
    }
    helper_function(&assignment.right)
}

/// Whether `statement` is only `assignment`, with the operator `=`.
fn is_module_level_assignment(
    statement: &Statement<'_>,
    assignment: &AssignmentExpression<'_>,
) -> bool {
    assignment.operator.is_assign()
        && matches!(statement, Statement::ExpressionStatement(statement)
            if matches!(statement.expression.without_parentheses(),
                Expression::AssignmentExpression(whole) if whole.span == assignment.span))
}

/// The parameter name of a helper, and the expression that it returns.
type HelperBody<'a> = (&'a str, &'a Expression<'a>);

/// A module-level statement that can declare a helper.
enum HelperDeclaration<'a> {
    Function(&'a Function<'a>),
    Variables(&'a VariableDeclaration<'a>),
}

fn declaration<'a>(statement: &'a Statement<'a>) -> Option<HelperDeclaration<'a>> {
    match statement {
        Statement::FunctionDeclaration(func) => Some(HelperDeclaration::Function(func)),
        Statement::VariableDeclaration(variables) => Some(HelperDeclaration::Variables(variables)),
        Statement::ExportDeclaration(export) => match &export.declaration {
            Declaration::FunctionDeclaration(func) => Some(HelperDeclaration::Function(func)),
            Declaration::VariableDeclaration(variables) => {
                Some(HelperDeclaration::Variables(variables))
            }
            _ => None,
        },
        _ => None,
    }
}

/// The span of the function that `value` is, when the function has the shape of
/// a helper: one simple parameter, and a body that only returns one expression.
fn helper_function(value: &Expression<'_>) -> Option<Span> {
    match value.get_inner_expression() {
        Expression::ArrowFunctionExpression(arrow) => arrow_helper_body(arrow).map(|_| arrow.span),
        Expression::FunctionExpression(func) => function_helper_body(func).map(|_| func.span),
        _ => None,
    }
}

fn arrow_helper_body<'a>(arrow: &'a ArrowFunctionExpression<'a>) -> Option<HelperBody<'a>> {
    let param = single_simple_param(&arrow.params)?;
    let body = match &arrow.body {
        ArrowFunctionBody::FunctionBody(body) => single_returned_expression(body)?,
        body => body.as_expression()?,
    };
    Some((param, body))
}

fn function_helper_body<'a>(func: &'a Function<'a>) -> Option<HelperBody<'a>> {
    let param = single_simple_param(&func.params)?;
    let body = single_returned_expression(func.body.as_ref()?)?;
    Some((param, body))
}

fn single_simple_param<'a>(params: &'a FormalParameters<'a>) -> Option<&'a str> {
    let [param] = params.items.as_slice() else {
        return None;
    };
    if params.rest.is_some() || param.initializer.is_some() {
        return None;
    }
    match &param.pattern {
        BindingPattern::BindingIdentifier(id) => Some(id.name.as_str()),
        _ => None,
    }
}

fn single_returned_expression<'a>(body: &'a FunctionBody<'a>) -> Option<&'a Expression<'a>> {
    match body.statements.as_slice() {
        [Statement::ReturnStatement(ret)] => ret.argument.as_ref(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::{ParsedConfigAst, find_config_object, get_nested_string_or_array};
    use super::*;

    /// The value of `files` in the config `source`, and the number of programs
    /// that the helper lookup read.
    fn files(source: &str) -> (Vec<String>, usize) {
        ParsedConfigAst::with(source, Path::new("/repo/a.config.ts"), |ast| {
            take_helper_reads();
            let files = ast.read(|program| {
                let config = find_config_object(program)?;
                get_nested_string_or_array(config, &["files"], PathScope::Program(program))
            });
            (files.unwrap_or_default(), take_helper_reads())
        })
    }

    fn assert_files(program: &str, expected: &[&str]) {
        assert_eq!(files(program).0, expected, "{program}");
    }

    const OLD: &str = "(x) => join(__dirname, 'old', x)";
    const NEW: &str = "(x) => join(__dirname, 'new', x)";
    const LATE: &str = "(x) => join(__dirname, 'late', x)";
    const EXPORT: &str = "export default { files: [p('a.ts')] };";

    /// `folder = ...` before the config gives the value that the tool uses
    /// (issue #7193).
    #[test]
    fn the_last_module_level_assignment_before_the_call_gives_the_path() {
        for program in [
            format!("let p = {OLD}; p = {NEW}; {EXPORT}"),
            format!("let p; p = {OLD}; p = ({NEW}); {EXPORT}"),
            format!("function p(x) {{ return join('old', x); }} p = {NEW}; {EXPORT}"),
            format!("let p = {OLD}; if (ci) p = {OLD}; p = {NEW}; {EXPORT}"),
            format!("let p = {OLD}; p = other; p = {NEW} satisfies Helper; {EXPORT}"),
            format!(
                "let p = {NEW}; const files = [p('a.ts')]; p = {OLD}; export default {{ files }};"
            ),
        ] {
            assert_files(&program, &["new/a.ts"]);
        }
    }

    #[test]
    fn an_assignment_that_can_be_skipped_adds_a_path() {
        for write in [
            format!("if (ci) p = {NEW};"),
            format!("for (const x of xs) {{ p = {NEW}; }}"),
            format!("function use() {{ p = {NEW}; }} use();"),
            format!("ci && (p = {NEW});"),
        ] {
            let program = format!("let p = {OLD}; {write} {EXPORT}");
            assert_files(&program, &["old/a.ts", "new/a.ts"]);
        }
        let shadowed = format!("let p = {OLD}; function f(p) {{ p = {NEW}; }} {EXPORT}");
        assert_files(&shadowed, &["old/a.ts"]);
        let late =
            format!("let p = {OLD}; export default () => ({{ files: [p('a.ts')] }}); p = {NEW};");
        assert_files(&late, &["old/a.ts", "new/a.ts"]);
    }

    #[test]
    fn a_name_without_an_initial_value_gives_each_path_before_the_call() {
        let program = format!("let p; if (ci) p = {OLD}; else p = {NEW}; {EXPORT} p = {LATE};");
        assert_files(&program, &["old/a.ts", "new/a.ts"]);
        let program = format!("var p = {OLD}; if (ci) {{ var p = {NEW}; }} {EXPORT}");
        assert_files(&program, &["old/a.ts", "new/a.ts"]);
    }

    #[test]
    fn a_call_in_a_wrapper_gives_each_path() {
        for call in [
            "fileURLToPath(p('./new.ts'))",
            "p('./new.ts').pathname",
            "(p('./new.ts') as URL)",
        ] {
            let program = format!(
                "let p = (x) => new URL('./old.ts', import.meta.url);
                 if (ci) p = (x) => new URL(x, import.meta.url);
                 export default {{ files: [{call}] }};"
            );
            assert_files(&program, &["./old.ts", "./new.ts"]);
        }
    }

    /// A call names the innermost binding, so an assignment to the module-level
    /// name does not change its path.
    #[test]
    fn a_call_of_an_inner_binding_keeps_the_path_of_the_declaration() {
        let program = format!(
            "let p = {OLD}; p = {NEW};
             export default () => {{ const p = {OLD}; return {{ files: [p('a.ts')] }}; }};"
        );
        assert_files(&program, &["old/a.ts"]);
    }

    /// The last value that Fallow can read is not the value that the tool uses,
    /// so the file of the declaration keeps its credit.
    #[test]
    fn an_unreadable_assignment_after_a_known_one_keeps_the_declared_path() {
        for write in [
            "p = initial;".to_string(),
            format!("[p] = [{OLD}];"),
            format!("for (p of [{OLD}]) {{}}"),
            "function reset() { p = initial; }".to_string(),
        ] {
            let program = format!("let p = {OLD}; const initial = p; p = {NEW}; {write} {EXPORT}");
            assert_files(&program, &["old/a.ts", "new/a.ts"]);
        }
    }

    #[test]
    fn a_value_that_does_not_evaluate_keeps_the_path_before_it() {
        for write in [
            "p = other;",
            "[p] = others;",
            "p = (x) => join(root, x);",
            "if (ci) p = other;",
        ] {
            let program = format!("let p = {OLD}; {write} {EXPORT}");
            assert_files(&program, &["old/a.ts"]);
        }
    }

    #[test]
    fn many_calls_read_the_program_one_time() {
        let calls = "p('a.ts'), ".repeat(200);
        let program = format!("let p = {OLD}; p = {NEW}; export default {{ files: [{calls}] }};");
        let (files, reads) = files(&program);
        assert_eq!(files.len(), 200);
        assert_eq!(reads, 1);
    }
}
