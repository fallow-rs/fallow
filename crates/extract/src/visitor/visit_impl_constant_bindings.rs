//! Function-scope constants and equality guards for security sink arguments
//! (issue #5399).
//!
//! A `const` in a function or a block that holds a static value, or a value
//! built only from literals and trusted path bases, cannot carry caller input.
//! Each frame of [`ConstantBindings`] matches one frame of the nested
//! declaration stack, so the innermost declaration of a name decides its value.
//!
//! An `if (name === <static value>)` test fixes `name` in the consequent. The
//! guard does not apply in the alternate, in a nested function, or under an
//! inner declaration of the same name.
//!
//! A write to a name anywhere in the file, or a `var` declaration of it,
//! disables both rules for that name. A closure, a hoisted `var` or a call can
//! change a binding outside the code that reads it, and the visitor has no
//! symbol identity, so the check uses the name.

use crate::visitor::VisitorFlags;
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::template_usage::StaticSinkValue;

use super::super::ModuleInfoExtractor;
use super::unwrap_static_expr;
use super::visit_helpers::TRPC_INPUT_SOURCE;
use super::visit_node_runtime::{OrpcBindingKind, ScopedApiBinding};
use super::visit_param_sources::{
    NamedRpcHandlerKind, OrpcNamedHandlerMatch, classify_orpc_named_handler, trpc_named_handler,
};

/// The value of a function-scope `const` that cannot carry caller input.
#[derive(Debug, Clone)]
pub(in crate::visitor) enum LocalConstValue {
    /// A value with a known text, or a static string too long to keep.
    Static(StaticSinkValue),
    /// A value with no single text, such as `desc ? "DESC" : "ASC"` or
    /// `path.join(process.cwd(), "logo.png")`. `trusted_base` is `true` when
    /// the value starts from a trusted path base.
    Fixed { trusted_base: bool },
}

/// How the innermost declaration of a name relates to the constant frames.
pub(in crate::visitor) enum LocalBinding<'s> {
    /// No function or block scope declares the name.
    NotLocal,
    /// A function or block scope declares the name. `None` means that the
    /// binding can carry caller input.
    Local(Option<&'s LocalConstValue>),
}

#[derive(Debug)]
struct EqualityGuard {
    name: String,
    value: StaticSinkValue,
    declaration_depth: usize,
    catch_depth: usize,
    function_depth: u32,
}

#[derive(Debug, Default)]
pub(in crate::visitor) struct ConstantBindings {
    scoped: Vec<FxHashMap<String, LocalConstValue>>,
    guards: Vec<EqualityGuard>,
    /// Names that the file writes or declares with `var`.
    written: FxHashSet<String>,
}

impl ConstantBindings {
    pub(in crate::visitor) fn push_frame(&mut self) {
        self.scoped.push(FxHashMap::default());
    }

    pub(in crate::visitor) fn pop_frame(&mut self) {
        self.scoped.pop();
    }
}

struct ShadowFrame {
    names: FxHashSet<String>,
    is_function: bool,
}

/// Collects the names that a program writes: an assignment, an update, a
/// `for...in` or `for...of` head, a destructuring assignment, a write through
/// a TypeScript wrapper such as `(x as T) = v`, or a `var` declaration.
///
/// The same walk collects the named tRPC and oRPC handlers, because a handler
/// can be declared before the call that passes it. One walk serves both sets.
struct ProgramNameFacts<'s> {
    written: &'s mut FxHashSet<String>,
    named_rpc_handlers: &'s mut FxHashMap<String, NamedRpcHandlerKind>,
    orpc_bindings: &'s FxHashMap<String, Vec<ScopedApiBinding<OrpcBindingKind>>>,
    shadowed: Vec<ShadowFrame>,
}

fn collect_statement_declarations(statements: &[Statement<'_>], names: &mut FxHashSet<String>) {
    for stmt in statements {
        match stmt {
            Statement::FunctionDeclaration(func) => {
                if let Some(id) = &func.id {
                    names.insert(id.name.to_string());
                }
            }
            Statement::ClassDeclaration(class) => {
                if let Some(id) = &class.id {
                    names.insert(id.name.to_string());
                }
            }
            Statement::VariableDeclaration(decl) => {
                for declarator in &decl.declarations {
                    for id in declarator.id.get_binding_identifiers() {
                        names.insert(id.name.to_string());
                    }
                }
            }
            _ => {}
        }
    }
}

impl ProgramNameFacts<'_> {
    fn is_shadowed(&self, name: &str) -> bool {
        self.shadowed.iter().any(|frame| frame.names.contains(name))
    }

    fn push_param_frame(
        &mut self,
        func_id: Option<&BindingIdentifier<'_>>,
        params: &FormalParameters<'_>,
    ) {
        let mut names = FxHashSet::default();
        if let Some(id) = func_id {
            names.insert(id.name.to_string());
        }
        for param in &params.items {
            for id in param.pattern.get_binding_identifiers() {
                names.insert(id.name.to_string());
            }
        }
        if let Some(rest) = &params.rest {
            for id in rest.rest.argument.get_binding_identifiers() {
                names.insert(id.name.to_string());
            }
        }
        self.shadowed.push(ShadowFrame {
            names,
            is_function: true,
        });
    }
}

fn wrapped_identifier<'b>(expr: &'b Expression<'_>) -> Option<&'b str> {
    match unwrap_static_expr(expr) {
        Expression::Identifier(ident) => Some(ident.name.as_str()),
        _ => None,
    }
}

impl<'a> Visit<'a> for ProgramNameFacts<'_> {
    fn visit_simple_assignment_target(&mut self, target: &SimpleAssignmentTarget<'a>) {
        let name = match target {
            SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => Some(id.name.as_str()),
            SimpleAssignmentTarget::TSAsExpression(wrapped) => {
                wrapped_identifier(&wrapped.expression)
            }
            SimpleAssignmentTarget::TSSatisfiesExpression(wrapped) => {
                wrapped_identifier(&wrapped.expression)
            }
            SimpleAssignmentTarget::TSNonNullExpression(wrapped) => {
                wrapped_identifier(&wrapped.expression)
            }
            SimpleAssignmentTarget::TSTypeAssertion(wrapped) => {
                wrapped_identifier(&wrapped.expression)
            }
            _ => None,
        };
        if let Some(name) = name {
            self.written.insert(name.to_string());
        }
        walk::walk_simple_assignment_target(self, target);
    }

    fn visit_assignment_target_property_identifier(
        &mut self,
        property: &AssignmentTargetPropertyIdentifier<'a>,
    ) {
        self.written.insert(property.binding.name.to_string());
        walk::walk_assignment_target_property_identifier(self, property);
    }

    fn visit_variable_declaration(&mut self, declaration: &VariableDeclaration<'a>) {
        let is_var = declaration.kind == VariableDeclarationKind::Var;
        if is_var {
            for declarator in &declaration.declarations {
                for id in declarator.id.get_binding_identifiers() {
                    self.written.insert(id.name.to_string());
                }
            }
        }
        let target_frame = if is_var {
            self.shadowed
                .iter_mut()
                .rev()
                .find(|frame| frame.is_function)
        } else {
            self.shadowed.last_mut()
        };
        if let Some(frame) = target_frame {
            for declarator in &declaration.declarations {
                for id in declarator.id.get_binding_identifiers() {
                    frame.names.insert(id.name.to_string());
                }
            }
        }
        walk::walk_variable_declaration(self, declaration);
    }

    fn visit_function(&mut self, func: &Function<'a>, flags: oxc_syntax::scope::ScopeFlags) {
        let shadow_func_id = (!func.is_declaration() || !self.shadowed.is_empty())
            .then_some(func.id.as_ref())
            .flatten();
        self.push_param_frame(shadow_func_id, &func.params);
        walk::walk_function(self, func, flags);
        self.shadowed.pop();
    }

    fn visit_arrow_function_expression(&mut self, expr: &ArrowFunctionExpression<'a>) {
        self.push_param_frame(None, &expr.params);
        walk::walk_arrow_function_expression(self, expr);
        self.shadowed.pop();
    }

    fn visit_function_body(&mut self, body: &FunctionBody<'a>) {
        let mut names = FxHashSet::default();
        collect_statement_declarations(&body.statements, &mut names);
        self.shadowed.push(ShadowFrame {
            names,
            is_function: true,
        });
        walk::walk_function_body(self, body);
        self.shadowed.pop();
    }

    fn visit_block_statement(&mut self, block: &BlockStatement<'a>) {
        let mut names = FxHashSet::default();
        collect_statement_declarations(&block.body, &mut names);
        self.shadowed.push(ShadowFrame {
            names,
            is_function: false,
        });
        walk::walk_block_statement(self, block);
        self.shadowed.pop();
    }

    fn visit_for_statement(&mut self, stmt: &ForStatement<'a>) {
        self.shadowed.push(ShadowFrame {
            names: FxHashSet::default(),
            is_function: false,
        });
        walk::walk_for_statement(self, stmt);
        self.shadowed.pop();
    }

    fn visit_for_in_statement(&mut self, stmt: &ForInStatement<'a>) {
        self.shadowed.push(ShadowFrame {
            names: FxHashSet::default(),
            is_function: false,
        });
        walk::walk_for_in_statement(self, stmt);
        self.shadowed.pop();
    }

    fn visit_for_of_statement(&mut self, stmt: &ForOfStatement<'a>) {
        self.shadowed.push(ShadowFrame {
            names: FxHashSet::default(),
            is_function: false,
        });
        walk::walk_for_of_statement(self, stmt);
        self.shadowed.pop();
    }

    fn visit_switch_statement(&mut self, stmt: &SwitchStatement<'a>) {
        self.visit_expression(&stmt.discriminant);
        let mut names = FxHashSet::default();
        for case in &stmt.cases {
            collect_statement_declarations(&case.consequent, &mut names);
        }
        self.shadowed.push(ShadowFrame {
            names,
            is_function: false,
        });
        for case in &stmt.cases {
            self.visit_switch_case(case);
        }
        self.shadowed.pop();
    }

    fn visit_static_block(&mut self, block: &StaticBlock<'a>) {
        let mut names = FxHashSet::default();
        collect_statement_declarations(&block.body, &mut names);
        self.shadowed.push(ShadowFrame {
            names,
            is_function: true,
        });
        walk::walk_static_block(self, block);
        self.shadowed.pop();
    }

    fn visit_catch_clause(&mut self, clause: &CatchClause<'a>) {
        let mut names = FxHashSet::default();
        if let Some(param) = &clause.param {
            for id in param.pattern.get_binding_identifiers() {
                names.insert(id.name.to_string());
            }
        }
        self.shadowed.push(ShadowFrame {
            names,
            is_function: false,
        });
        walk::walk_catch_clause(self, clause);
        self.shadowed.pop();
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        match classify_orpc_named_handler(call, self.orpc_bindings, &|name| self.is_shadowed(name))
        {
            OrpcNamedHandlerMatch::Handler(handler, kind) => {
                self.named_rpc_handlers.insert(handler.to_string(), kind);
            }
            OrpcNamedHandlerMatch::OrpcIgnored => {}
            OrpcNamedHandlerMatch::NotOrpc => {
                if let Some(handler) = trpc_named_handler(call)
                    && !self.is_shadowed(handler)
                {
                    self.named_rpc_handlers.insert(
                        handler.to_string(),
                        NamedRpcHandlerKind::InputObject(TRPC_INPUT_SOURCE),
                    );
                }
            }
        }
        walk::walk_call_expression(self, call);
    }
}

impl ModuleInfoExtractor {
    /// Record the names that `program` writes and the named tRPC and oRPC
    /// handlers. An SFC visits several programs with one extractor, so the set
    /// of written names keeps the names of each.
    pub(in crate::visitor) fn record_program_name_facts(&mut self, program: &Program<'_>) {
        if self.flags.contains(VisitorFlags::SKIP_SECURITY) {
            return;
        }
        ProgramNameFacts {
            written: &mut self.constant_bindings.written,
            named_rpc_handlers: &mut self.named_rpc_handlers,
            orpc_bindings: &self.const_specifiers.orpc_bindings,
            shadowed: Vec::new(),
        }
        .visit_program(program);
    }

    /// Record the value of a `const` (or the absence of one for `let` and
    /// `var`) in the frame that declares the name.
    pub(in crate::visitor) fn record_local_const_value(
        &mut self,
        decl: &VariableDeclaration<'_>,
        declarator: &VariableDeclarator<'_>,
        init: &Expression<'_>,
    ) {
        if self.flags.contains(VisitorFlags::SKIP_SECURITY) || self.namespace_depth > 0 {
            return;
        }
        let BindingPattern::BindingIdentifier(id) = &declarator.id else {
            return;
        };
        let name = id.name.as_str();
        let Some(index) = self
            .nested_declaration_stack
            .iter()
            .rposition(|scope| scope.contains(name))
        else {
            return;
        };
        let value = if decl.kind == VariableDeclarationKind::Const {
            self.local_const_value_of(init)
        } else {
            None
        };
        let Some(frame) = self.constant_bindings.scoped.get_mut(index) else {
            return;
        };
        match value {
            Some(value) => {
                frame.insert(name.to_string(), value);
            }
            None => {
                frame.remove(name);
            }
        }
    }

    fn local_const_value_of(&self, init: &Expression<'_>) -> Option<LocalConstValue> {
        if let Some(value) = self.static_sink_value(init) {
            return Some(LocalConstValue::Static(match value {
                StaticSinkValue::Known(value) => {
                    super::visit_scope_bindings::capped_static_sink_value(value)
                }
                StaticSinkValue::Long => StaticSinkValue::Long,
            }));
        }
        self.fixed_value_trust(init)
            .map(|trusted_base| LocalConstValue::Fixed { trusted_base })
    }

    /// The constant value of the innermost function or block declaration of
    /// `name`. A catch parameter of the same name hides any such value.
    pub(in crate::visitor) fn local_const_binding(&self, name: &str) -> LocalBinding<'_> {
        let Some(index) = self
            .nested_declaration_stack
            .iter()
            .rposition(|scope| scope.contains(name))
        else {
            return LocalBinding::NotLocal;
        };
        if self.is_catch_param_name(name) || self.constant_bindings.written.contains(name) {
            return LocalBinding::Local(None);
        }
        LocalBinding::Local(
            self.constant_bindings
                .scoped
                .get(index)
                .and_then(|frame| frame.get(name)),
        )
    }

    /// The value that an enclosing equality guard fixes for `name`.
    pub(in crate::visitor) fn equality_guard_value(&self, name: &str) -> Option<StaticSinkValue> {
        let guard = self
            .constant_bindings
            .guards
            .iter()
            .rev()
            .find(|guard| guard.name == name)?;
        let shadowed = self
            .nested_declaration_stack
            .get(guard.declaration_depth..)
            .is_some_and(|frames| frames.iter().any(|scope| scope.contains(name)))
            || self.is_catch_param_name_since(guard.catch_depth, name);
        (guard.function_depth == self.function_depth && !shadowed).then(|| guard.value.clone())
    }

    /// Open the equality guards of an `if` test for its consequent. Returns
    /// the guard count to pass to [`Self::pop_equality_guards`].
    pub(in crate::visitor) fn push_equality_guards(&mut self, test: &Expression<'_>) -> usize {
        let previous = self.constant_bindings.guards.len();
        if self.flags.contains(VisitorFlags::SKIP_SECURITY) || self.namespace_depth > 0 {
            return previous;
        }
        let mut pairs = Vec::new();
        self.collect_equality_guards(test, &mut pairs);
        for (name, value) in pairs {
            if self.constant_bindings.written.contains(&name) {
                continue;
            }
            self.constant_bindings.guards.push(EqualityGuard {
                name,
                value,
                declaration_depth: self.nested_declaration_stack.len(),
                catch_depth: self.catch_scope_depth(),
                function_depth: self.function_depth,
            });
        }
        previous
    }

    pub(in crate::visitor) fn pop_equality_guards(&mut self, previous: usize) {
        self.constant_bindings.guards.truncate(previous);
    }

    fn collect_equality_guards(
        &self,
        test: &Expression<'_>,
        out: &mut Vec<(String, StaticSinkValue)>,
    ) {
        match unwrap_static_expr(test) {
            Expression::LogicalExpression(logical) if logical.operator == LogicalOperator::And => {
                self.collect_equality_guards(&logical.left, out);
                self.collect_equality_guards(&logical.right, out);
            }
            Expression::BinaryExpression(binary)
                if binary.operator == BinaryOperator::StrictEquality =>
            {
                let pair = self
                    .guard_pair(&binary.left, &binary.right)
                    .or_else(|| self.guard_pair(&binary.right, &binary.left));
                out.extend(pair);
            }
            _ => {}
        }
    }

    fn guard_pair(
        &self,
        name: &Expression<'_>,
        value: &Expression<'_>,
    ) -> Option<(String, StaticSinkValue)> {
        let Expression::Identifier(ident) = unwrap_static_expr(name) else {
            return None;
        };
        Some((ident.name.to_string(), self.static_sink_value(value)?))
    }
}
