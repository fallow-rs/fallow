//! Express loads the view engine by name. Other objects also have a `set`
//! method, so the receiver must come from the Express factory.

use oxc_ast::ast::*;

use super::super::super::ModuleInfoExtractor;
use super::visit_babel_core::collect_assignment_target_names;
use super::visit_vite_config::{
    insert_scoped_api_binding, invalidate_scoped_api_binding, resolve_scoped_api_binding,
    static_string_expr,
};
use crate::ImportedName;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::visitor) enum ExpressBinding {
    Factory,
    Application,
}

impl ModuleInfoExtractor {
    fn express_require(&self, call: &CallExpression<'_>) -> bool {
        matches!(call.arguments.as_slice(), [Argument::StringLiteral(name)] if name.value == "express")
            && self.is_unshadowed_module_require_callee(&call.callee)
    }

    fn express_binding(&self, name: &str) -> Option<ExpressBinding> {
        resolve_scoped_api_binding(self, &self.const_specifiers.express_bindings, name)
    }

    fn express_factory(&self, callee: &Expression<'_>) -> bool {
        match callee.get_inner_expression() {
            Expression::Identifier(id) => {
                let name = id.name.as_str();
                self.express_binding(name) == Some(ExpressBinding::Factory)
                    || (self.imports_for_local(name).any(|import| {
                        import.source == "express"
                            && !import.is_type_only
                            && matches!(
                                import.imported_name(),
                                ImportedName::Default | ImportedName::Namespace
                            )
                    }) && !self.nested_scope_shadows(name))
            }
            Expression::CallExpression(call) => self.express_require(call),
            _ => false,
        }
    }

    /// A function can configure a module constant before its declaration in source order.
    pub(in crate::visitor) fn record_program_express_bindings(&mut self, program: &Program<'_>) {
        if !program.source_text.contains("view engine") {
            return;
        }
        for statement in &program.body {
            match statement {
                Statement::ImportDeclaration(import)
                    if !import.import_kind.is_type() && import.source.value == "express" =>
                {
                    for spec in import.specifiers.iter().flatten() {
                        let local = match spec {
                            ImportDeclarationSpecifier::ImportDefaultSpecifier(spec) => &spec.local,
                            ImportDeclarationSpecifier::ImportNamespaceSpecifier(spec) => {
                                &spec.local
                            }
                            ImportDeclarationSpecifier::ImportSpecifier(_) => continue,
                        };
                        self.insert_express_binding(
                            local.name.to_string(),
                            0,
                            ExpressBinding::Factory,
                        );
                    }
                }
                Statement::VariableDeclaration(decl)
                    if decl.kind == VariableDeclarationKind::Const =>
                {
                    for binding in &decl.declarations {
                        if let Some(init) = &binding.init {
                            self.record_express_binding(binding, init);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn express_initializer(&self, init: &Expression<'_>) -> Option<ExpressBinding> {
        let Expression::CallExpression(call) = init.get_inner_expression() else {
            return None;
        };
        if self.express_require(call) {
            Some(ExpressBinding::Factory)
        } else if call.arguments.is_empty() && self.express_factory(&call.callee) {
            Some(ExpressBinding::Application)
        } else {
            None
        }
    }

    fn insert_express_binding(&mut self, name: String, depth: usize, kind: ExpressBinding) {
        let catch_depth = self.catch_scope_depth();
        insert_scoped_api_binding(
            &mut self.const_specifiers.express_bindings,
            name,
            depth,
            catch_depth,
            kind,
        );
    }

    pub(in crate::visitor) fn record_express_binding(
        &mut self,
        declarator: &VariableDeclarator<'_>,
        init: &Expression<'_>,
    ) {
        if let BindingPattern::BindingIdentifier(id) = &declarator.id
            && let Some(kind) = self.express_initializer(init)
        {
            self.insert_express_binding(
                id.name.to_string(),
                self.nested_declaration_stack.len(),
                kind,
            );
        }
    }

    fn express_field(&self, member: &StaticMemberExpression<'_>) -> Option<String> {
        (matches!(member.object, Expression::ThisExpression(_))
            && self.independent_this_depth == 0
            && self.static_class_member_depth == 0)
            .then(|| self.this_member_key(member.property.name.as_str()))
    }

    pub(in crate::visitor) fn record_express_assignment(
        &mut self,
        expr: &AssignmentExpression<'_>,
    ) {
        let kind = (expr.operator == AssignmentOperator::Assign)
            .then(|| self.express_initializer(&expr.right))
            .flatten();
        if self.const_specifiers.express_bindings.is_empty() && kind.is_none() {
            return;
        }
        if let AssignmentTarget::StaticMemberExpression(member) = &expr.left {
            if let Some(key) = self.express_field(member) {
                if let Some(kind) = kind {
                    self.insert_express_binding(key, 0, kind);
                } else {
                    self.const_specifiers.express_bindings.remove(&key);
                }
            }
            return;
        }
        let mut names = Vec::new();
        collect_assignment_target_names(&expr.left, &mut names);
        let mut bindings = std::mem::take(&mut self.const_specifiers.express_bindings);
        for name in names {
            invalidate_scoped_api_binding(self, &mut bindings, name);
        }
        self.const_specifiers.express_bindings = bindings;
        if let AssignmentTarget::AssignmentTargetIdentifier(id) = &expr.left
            && let Some(kind) = kind
        {
            let name = id.name.as_str();
            let depth = self
                .nested_declaration_stack
                .iter()
                .rposition(|frame| frame.contains(name))
                .map_or(0, |index| index + 1);
            self.insert_express_binding(name.to_owned(), depth, kind);
        }
    }

    pub(super) fn try_record_express_packages(&mut self, call: &CallExpression<'_>) {
        let Expression::StaticMemberExpression(member) = &call.callee else {
            return;
        };
        if member.property.name == "static"
            && self.express_factory(&member.object)
            && let Some(directory) = call.arguments.first().and_then(Argument::as_expression)
        {
            self.record_package_path_value(directory);
            return;
        }
        if member.property.name != "set" || call.arguments.len() != 2 {
            return;
        }
        let is_app = match member.object.get_inner_expression() {
            Expression::Identifier(id) => {
                self.express_binding(id.name.as_str()) == Some(ExpressBinding::Application)
            }
            Expression::StaticMemberExpression(field) => {
                self.express_field(field)
                    .and_then(|key| self.express_binding(&key))
                    == Some(ExpressBinding::Application)
            }
            Expression::CallExpression(factory) => {
                factory.arguments.is_empty() && self.express_factory(&factory.callee)
            }
            _ => false,
        };
        if is_app
            && call.arguments[0]
                .as_expression()
                .and_then(static_string_expr)
                .as_deref()
                == Some("view engine")
            && let Some(engine) = call.arguments[1]
                .as_expression()
                .and_then(static_string_expr)
            && crate::node_modules_path::is_name(&engine)
        {
            self.push_package_path_references(vec![engine.into_owned()]);
        }
    }
}
