//! The strict proof that a static method gives an instance of its class.

use oxc_ast::ast::{
    AssignmentExpression, AssignmentOperator, Class, ClassElement, Expression, MethodDefinition,
    MethodDefinitionKind, Program, PropertyKey, SimpleAssignmentTarget,
};
use oxc_ast_visit::{Visit, walk};
use rustc_hash::FxHashSet;

use super::super::agreed_factories::StaticFactory;
use super::super::visit_impl::{
    collect_return_args_in_statements, count_returns_in_statements, function_body_is_terminal,
};
use super::singleton_return::returned_static_singleton_field;
use super::{
    extract_type_annotation_name, is_self_construction_expression, return_type_element_name,
};
use crate::function_body::BodyRef;

/// The static methods of `class` that give an instance of it.
///
/// A method qualifies when its return type names the class, or when each return
/// gives `new Cls()`. A method with one return also qualifies when it gives the
/// static field that holds the instance. A method with overloads does not
/// qualify.
pub(in crate::visitor) fn static_factories(class: &Class<'_>, name: &str) -> Vec<StaticFactory> {
    let mut factories: Vec<StaticFactory> = Vec::new();
    let mut seen = FxHashSet::default();
    let mut repeated = FxHashSet::default();
    for element in &class.body.body {
        let ClassElement::MethodDefinition(method) = element else {
            continue;
        };
        if !method.r#static || method.kind != MethodDefinitionKind::Method {
            continue;
        }
        let Some(key) = method.key.static_name() else {
            continue;
        };
        let key = super::JsText::text(&key).into_owned();
        if !seen.insert(key.clone()) {
            repeated.insert(key);
            continue;
        }
        if let Some((is_async, singleton_field)) = gives_instance(class, method, name) {
            factories.push(StaticFactory {
                method: key,
                is_async,
                singleton_field,
            });
        }
    }
    factories.retain(|factory| !repeated.contains(&factory.method));
    factories
}

/// Whether the method gives a promise of the instance, and the static field
/// that holds the instance. `None` for a method that gives another value.
fn gives_instance(
    class: &Class<'_>,
    method: &MethodDefinition<'_>,
    name: &str,
) -> Option<(bool, Option<String>)> {
    let function = &method.value;
    if function.generator {
        return None;
    }
    if let Some(annotation) = function.return_type.as_deref() {
        if !function.r#async && extract_type_annotation_name(annotation).as_deref() == Some(name) {
            return Some((false, None));
        }
        // `Promise<Cls>`, also for a method that is not `async`.
        if return_type_element_name(&annotation.type_annotation).as_deref() == Some(name) {
            return Some((true, None));
        }
    }
    let body = function.body.as_deref()?;
    if !function_body_is_terminal(BodyRef::Block(body)) {
        return None;
    }
    let mut returned = Vec::new();
    collect_return_args_in_statements(&body.statements, &mut returned);
    if returned.is_empty() || returned.len() != count_returns_in_statements(&body.statements) {
        return None;
    }
    if returned
        .iter()
        .all(|value| is_self_construction_expression(value.get_inner_expression(), Some(name)))
    {
        return Some((function.r#async, None));
    }
    if returned.len() > 1 {
        return None;
    }
    let field = returned_static_singleton_field(class, body, Some(name))?;
    Some((function.r#async, Some(field)))
}

/// The pairs of `singletons` (class, static field) that code in `program`
/// writes with another value than `new Cls()`, `null` or `undefined`.
pub(in crate::visitor) fn replaced_singletons(
    program: &Program<'_>,
    singletons: &FxHashSet<(String, String)>,
) -> FxHashSet<(String, String)> {
    let mut writes = SingletonWrites {
        singletons,
        classes: Vec::new(),
        replaced: FxHashSet::default(),
    };
    writes.visit_program(program);
    writes.replaced
}

struct SingletonWrites<'s, 'a> {
    singletons: &'s FxHashSet<(String, String)>,
    /// The names of the classes around the current node.
    classes: Vec<Option<&'a str>>,
    replaced: FxHashSet<(String, String)>,
}

impl<'a> SingletonWrites<'_, 'a> {
    /// The class and the field of `Cls.field` or `this.field`, when it is one
    /// of the singletons.
    fn singleton(&self, object: &Expression<'a>, field: String) -> Option<(String, String)> {
        let class = match object.get_inner_expression() {
            Expression::ThisExpression(_) => self.classes.last().copied().flatten()?,
            Expression::Identifier(id) => id.name.as_str(),
            _ => return None,
        };
        let singleton = (class.to_string(), field);
        self.singletons.contains(&singleton).then_some(singleton)
    }

    fn written_singleton(&self, target: &SimpleAssignmentTarget<'a>) -> Option<(String, String)> {
        match target {
            SimpleAssignmentTarget::StaticMemberExpression(member) => {
                self.singleton(&member.object, member.property.name.to_string())
            }
            SimpleAssignmentTarget::PrivateFieldExpression(member) => {
                self.singleton(&member.object, format!("#{}", member.field.name))
            }
            _ => None,
        }
    }
}

impl<'a> Visit<'a> for SingletonWrites<'_, 'a> {
    fn visit_class(&mut self, class: &Class<'a>) {
        let name = class.id.as_ref().map(|id| id.name.as_str());
        self.classes.push(name);
        for element in &class.body.body {
            if let ClassElement::PropertyDefinition(property) = element
                && property.r#static
                && let (Some(name), Some(value)) = (name, &property.value)
                && !is_instance_or_nullish(value, name)
            {
                let spelling = match &property.key {
                    PropertyKey::StaticIdentifier(id) => id.name.to_string(),
                    PropertyKey::PrivateIdentifier(id) => format!("#{}", id.name),
                    _ => continue,
                };
                let singleton = (name.to_string(), spelling);
                if self.singletons.contains(&singleton) {
                    self.replaced.insert(singleton);
                }
            }
        }
        walk::walk_class(self, class);
        self.classes.pop();
    }

    fn visit_assignment_expression(&mut self, assign: &AssignmentExpression<'a>) {
        if matches!(
            assign.operator,
            AssignmentOperator::Assign
                | AssignmentOperator::LogicalNullish
                | AssignmentOperator::LogicalOr
        ) && let Some(target) = assign.left.as_simple_assignment_target()
            && let Some((class, _)) = self.written_singleton(target)
            && is_instance_or_nullish(&assign.right, &class)
        {
            self.visit_expression(&assign.right);
        } else {
            walk::walk_assignment_expression(self, assign);
        }
    }

    fn visit_simple_assignment_target(&mut self, target: &SimpleAssignmentTarget<'a>) {
        if let Some(singleton) = self.written_singleton(target) {
            self.replaced.insert(singleton);
        }
        walk::walk_simple_assignment_target(self, target);
    }
}

fn is_instance_or_nullish(value: &Expression<'_>, class: &str) -> bool {
    let value = value.get_inner_expression();
    matches!(value, Expression::NullLiteral(_))
        || matches!(value, Expression::Identifier(id) if id.name == "undefined")
        || is_self_construction_expression(value, Some(class))
}
