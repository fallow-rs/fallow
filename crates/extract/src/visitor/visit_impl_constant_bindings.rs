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

/// What is known about the value of a function-scope `const`. Only `ParsedUrl`
/// can carry caller input.
#[derive(Debug, Clone)]
pub(in crate::visitor) enum LocalConstValue {
    /// A value with a known text, or a static string too long to keep.
    Static(StaticSinkValue),
    /// A value with no single text, such as `desc ? "DESC" : "ASC"` or
    /// `path.join(process.cwd(), "logo.png")`. `trusted_base` is `true` when
    /// the value starts from a trusted path base.
    Fixed { trusted_base: bool },
    /// A `new URL(..)` that can carry caller input. A check of its host covers
    /// the whole address.
    ParsedUrl,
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

/// Collects the names that a program writes: an assignment, an update, a
/// `for...in` or `for...of` head, a destructuring assignment, a write through
/// a TypeScript wrapper such as `(x as T) = v`, or a `var` declaration.
struct WrittenNames<'s> {
    names: &'s mut FxHashSet<String>,
}

fn wrapped_identifier<'b>(expr: &'b Expression<'_>) -> Option<&'b str> {
    match unwrap_static_expr(expr) {
        Expression::Identifier(ident) => Some(ident.name.as_str()),
        _ => None,
    }
}

impl<'a> Visit<'a> for WrittenNames<'_> {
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
            self.names.insert(name.to_string());
        }
        walk::walk_simple_assignment_target(self, target);
    }

    fn visit_assignment_target_property_identifier(
        &mut self,
        property: &AssignmentTargetPropertyIdentifier<'a>,
    ) {
        self.names.insert(property.binding.name.to_string());
        walk::walk_assignment_target_property_identifier(self, property);
    }

    fn visit_variable_declaration(&mut self, declaration: &VariableDeclaration<'a>) {
        if declaration.kind == VariableDeclarationKind::Var {
            for declarator in &declaration.declarations {
                for id in declarator.id.get_binding_identifiers() {
                    self.names.insert(id.name.to_string());
                }
            }
        }
        walk::walk_variable_declaration(self, declaration);
    }
}

fn is_url_construction(init: &Expression<'_>) -> bool {
    matches!(
        unwrap_static_expr(init),
        Expression::NewExpression(new)
            if matches!(&new.callee, Expression::Identifier(callee) if callee.name == "URL")
    )
}

impl ModuleInfoExtractor {
    /// Record the names that `program` writes. An SFC visits several
    /// programs with one extractor, so the set keeps the names of each.
    pub(in crate::visitor) fn record_program_written_names(&mut self, program: &Program<'_>) {
        if self.flags.contains(VisitorFlags::SKIP_SECURITY) {
            return;
        }
        WrittenNames {
            names: &mut self.constant_bindings.written,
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
            .or_else(|| is_url_construction(init).then_some(LocalConstValue::ParsedUrl))
    }

    /// Whether `name` is a local `const` with a `new URL(..)`.
    pub(in crate::visitor) fn is_parsed_url(&self, name: &str) -> bool {
        matches!(
            self.local_const_binding(name),
            LocalBinding::Local(Some(LocalConstValue::ParsedUrl))
        )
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
