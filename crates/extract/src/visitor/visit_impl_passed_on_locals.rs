//! Factory results that one scope passes on to another scope of the module.
//!
//! A helper that keeps an instance under one name (`const store = await
//! load(); return { store }`) normally gives it to its users under the same
//! name. The declaration of the user (`const { store } = await setup()`) does
//! not show the class. Finalization therefore credits the reads on such a
//! local to the factory results of the same name that the module passes on.

use oxc_ast::ast::*;

use crate::js_text::JsText;

use super::super::{ModuleInfoExtractor, PassedOnRead, ScopedFactoryLocal};
use super::{is_nullish_value, unwrap_static_expr};

impl ModuleInfoExtractor {
    /// Record a member read on a named receiver.
    pub(super) fn record_receiver_read(
        &mut self,
        object_name: &str,
        member: &str,
        root_span: Option<oxc_span::Span>,
    ) {
        self.receiver_root = root_span;
        self.record_scoped_factory_member_access(object_name, member);
        self.record_named_member_access_at(object_name, member, root_span);
    }

    /// Mark the next entry of `member_accesses` as a read on a local that can
    /// hold a passed-on factory result.
    pub(super) fn record_passed_on_read(&mut self, object_name: &str) {
        let root = object_name.split('.').next().unwrap_or(object_name);
        if let Some(binding) = self.lexical_factory_local(root).cloned()
            && !matches!(
                binding,
                ScopedFactoryLocal::Assigned {
                    is_passed_on: false,
                    ..
                }
            )
        {
            self.passed_on_reads.push(PassedOnRead {
                access_index: self.member_accesses.len(),
                binding,
            });
        }
    }

    /// Mark a factory result as passed on when `ident` uses its local as a
    /// value and not as the receiver of a member read.
    pub(super) fn record_factory_local_value_use(&mut self, ident: &IdentifierReference<'_>) {
        let name = ident.name.as_str();
        if self.receiver_root == Some(ident.span) || !self.factory_local_names.contains(name) {
            return;
        }
        if let Some(&ScopedFactoryLocal::Call { candidate, .. }) = self.lexical_factory_local(name)
            && let Some(candidate) = self.factory_return_candidates.get_mut(candidate)
        {
            candidate.is_passed_on = true;
        }
    }

    /// Record the locals of `declaration` with an unknown value before the walk
    /// of the scope, because a function can read a local that follows it.
    pub(super) fn record_passed_on_declaration(&mut self, declaration: &Declaration<'_>) {
        if let Declaration::VariableDeclaration(declaration) = declaration {
            for declarator in &declaration.declarations {
                self.record_passed_on_declarator(declarator);
            }
        }
    }

    /// Record the names of `declarator` when its value stays unknown.
    pub(super) fn record_passed_on_declarator(&mut self, declarator: &VariableDeclarator<'_>) {
        let annotation = declarator.type_annotation.as_deref();
        if let BindingPattern::BindingIdentifier(id) = &declarator.id
            && declarator.init.as_ref().is_none_or(is_nullish_value)
        {
            let is_passed_on = declarator.init.is_none()
                && annotation.is_none_or(|ty| type_names_no_class(&ty.type_annotation));
            self.record_assigned_local(id.name.as_str(), is_passed_on);
            return;
        }
        let is_unknown = match (&declarator.id, &declarator.init) {
            (_, None) => true,
            (BindingPattern::BindingIdentifier(id), Some(init)) => {
                matches!(unwrap_awaited(init), Expression::StaticMemberExpression(member)
                    if member.property.name == id.name)
            }
            (_, Some(init)) => !matches!(
                unwrap_awaited(init),
                Expression::ObjectExpression(_) | Expression::ArrayExpression(_)
            ),
        };
        if is_unknown {
            self.record_passed_on_pattern(&declarator.id, annotation);
        }
    }

    /// Record a local that gets its value from assignments. The scope scan and
    /// the walk both reach the declaration, and the local keeps its first slot.
    fn record_assigned_local(&mut self, name: &str, is_passed_on: bool) {
        let scope = self
            .scoped_factory_return_locals
            .last()
            .unwrap_or(&self.module_factory_return_locals);
        if matches!(scope.get(name), Some(ScopedFactoryLocal::Assigned { .. })) {
            return;
        }
        let slot = self.assigned_factories.len();
        self.assigned_factories.push(Vec::new());
        self.record_scoped_factory_local(
            name.to_string(),
            ScopedFactoryLocal::Assigned { slot, is_passed_on },
        );
    }

    /// Record the parameters with an unknown value in the frame of the
    /// function, which must be open. A caller can replace a default value, so
    /// only a default instance shows the class.
    pub(super) fn record_passed_on_parameters(&mut self, params: &FormalParameters<'_>) {
        for param in &params.items {
            let default = param.initializer.as_deref().map(unwrap_static_expr);
            if !matches!(default, Some(Expression::NewExpression(_))) {
                self.record_passed_on_pattern(&param.pattern, param.type_annotation.as_deref());
            }
        }
    }

    /// Record the names of `pattern` that `annotation` gives no class.
    fn record_passed_on_pattern(
        &mut self,
        pattern: &BindingPattern<'_>,
        annotation: Option<&TSTypeAnnotation<'_>>,
    ) {
        let annotation = annotation.map(|annotation| &annotation.type_annotation);
        for id in pattern.get_binding_identifiers() {
            let is_unknown = match (annotation, pattern) {
                (Some(ty), BindingPattern::BindingIdentifier(_)) => type_names_no_class(ty),
                (Some(TSType::TSTypeLiteral(literal)), pattern) => {
                    literal_property_names_no_class(literal, pattern, id.name.as_str())
                }
                _ => true,
            };
            if is_unknown {
                self.record_scoped_factory_local(id.name.to_string(), ScopedFactoryLocal::PassedOn);
            }
        }
    }
}

fn unwrap_awaited<'b, 'a>(init: &'b Expression<'a>) -> &'b Expression<'a> {
    match unwrap_static_expr(init) {
        Expression::AwaitExpression(awaited) => unwrap_static_expr(&awaited.argument),
        init => init,
    }
}

/// Whether the inline type of a destructured value gives no class name for the
/// property that `local` binds.
fn literal_property_names_no_class(
    literal: &TSTypeLiteral<'_>,
    pattern: &BindingPattern<'_>,
    local: &str,
) -> bool {
    let BindingPattern::ObjectPattern(pattern) = pattern else {
        return false;
    };
    let key = pattern.properties.iter().find_map(|property| {
        matches!(&property.value, BindingPattern::BindingIdentifier(id) if id.name == local)
            .then(|| property.key.static_name())
            .flatten()
    });
    let Some(key) = key else {
        return false;
    };
    literal.members.iter().any(|member| {
        matches!(member, TSSignature::TSPropertySignature(property)
            if property.key.static_name().is_some_and(|name| name.text() == key.text())
                && property
                    .type_annotation
                    .as_deref()
                    .is_none_or(|ty| type_names_no_class(&ty.type_annotation)))
    })
}

/// Whether an annotation gives no class name to credit: `any`, `unknown`, or a
/// type computed from another value (`Awaited<ReturnType<typeof load>>`).
fn type_names_no_class(ty: &TSType<'_>) -> bool {
    match ty {
        TSType::TSAnyKeyword(_)
        | TSType::TSUnknownKeyword(_)
        | TSType::TSTypeQuery(_)
        | TSType::TSIndexedAccessType(_) => true,
        TSType::TSTypeReference(reference) => matches!(
            &reference.type_name,
            TSTypeName::IdentifierReference(name)
                if matches!(name.name.as_str(), "Awaited" | "ReturnType")
        ),
        _ => false,
    }
}
