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

    pub(in crate::visitor) fn record_express_binding(
        &mut self,
        declarator: &VariableDeclarator<'_>,
        init: &Expression<'_>,
    ) {
        let Expression::CallExpression(call) = init.get_inner_expression() else {
            return;
        };
        let BindingPattern::BindingIdentifier(id) = &declarator.id else {
            return;
        };
        let kind = if self.express_require(call) {
            ExpressBinding::Factory
        } else if call.arguments.is_empty() && self.express_factory(&call.callee) {
            ExpressBinding::Application
        } else {
            return;
        };
        let catch_depth = self.catch_scope_depth();
        insert_scoped_api_binding(
            &mut self.const_specifiers.express_bindings,
            id.name.to_string(),
            self.nested_declaration_stack.len(),
            catch_depth,
            kind,
        );
    }

    pub(in crate::visitor) fn invalidate_express_assignment(
        &mut self,
        target: &AssignmentTarget<'_>,
    ) {
        if self.const_specifiers.express_bindings.is_empty() {
            return;
        }
        let mut names = Vec::new();
        collect_assignment_target_names(target, &mut names);
        let mut bindings = std::mem::take(&mut self.const_specifiers.express_bindings);
        for name in names {
            invalidate_scoped_api_binding(self, &mut bindings, name);
        }
        self.const_specifiers.express_bindings = bindings;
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
