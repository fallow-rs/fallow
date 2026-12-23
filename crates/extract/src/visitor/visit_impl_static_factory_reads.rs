//! Reads directly on the result of a static factory (issue #7325):
//! `Store.create().value`, `(await Store.load()).value` and
//! `const { value } = Store.create()`.

use fallow_types::extract::{AsyncStaticFactoryFact, MemberKind, StaticFactoryReadFact};
use oxc_ast::ast::*;
use rustc_hash::FxHashMap;

use super::super::{ModuleInfoExtractor, destructured_static_keys, join_dot};
use crate::SemanticFact;
use crate::js_text::JsText;

/// The reads of `members` on the result of one call `object.method()`.
pub(in crate::visitor) struct StaticFactoryRead {
    /// `Store`, or `ns.Store` for a namespace import.
    object: String,
    method: String,
    members: Vec<String>,
    awaited: bool,
    /// A nested scope declares the root of `object`.
    is_shadowed: bool,
}

impl ModuleInfoExtractor {
    /// Record a read of `member` on `object` when `object` is a subclass
    /// receiver, `await import()`, or the call of a static factory.
    pub(super) fn record_member_read_on_expression(
        &mut self,
        object: &Expression<'_>,
        member: &str,
    ) {
        self.record_subclass_member_access(object, member);
        self.record_awaited_dynamic_import_member(object, member);
        self.record_static_factory_read(object, member);
    }

    /// Record `Store.create().member` and `(await Store.create()).member`.
    fn record_static_factory_read(&mut self, receiver: &Expression<'_>, member: &str) {
        if let Some(mut read) = self.static_factory_read(receiver) {
            read.members.push(member.to_string());
            self.static_factory_reads.push(read);
        }
    }

    /// Record `const { member } = Store.create()`. A rest element or a key
    /// without a static name can read any property, so such a pattern records
    /// nothing.
    pub(super) fn record_static_factory_pattern(
        &mut self,
        pattern: &ObjectPattern<'_>,
        init: &Expression<'_>,
    ) {
        if let Some(mut read) = self.static_factory_read(init)
            && let Some(keys) = destructured_static_keys(pattern)
        {
            read.members = keys;
            self.static_factory_reads.push(read);
        }
    }

    /// The call `Store.create()` or `ns.Store.create()` in `expression`, with no
    /// members.
    fn static_factory_read(&self, expression: &Expression<'_>) -> Option<StaticFactoryRead> {
        let (call, awaited) = match expression.get_inner_expression() {
            Expression::AwaitExpression(inner) => (inner.argument.get_inner_expression(), true),
            call => (call, false),
        };
        let Expression::CallExpression(call) = call else {
            return None;
        };
        let Expression::StaticMemberExpression(callee) = call.callee.get_inner_expression() else {
            return None;
        };
        let (object, is_shadowed) = match callee.object.get_inner_expression() {
            Expression::Identifier(class) => {
                let name = class.name.as_str();
                if self.static_call_root_is_shadowed(name)
                    || self.namespace_import_locals.contains(name)
                {
                    return None;
                }
                (name.to_string(), self.nested_binding_shadows(name))
            }
            Expression::StaticMemberExpression(class) => {
                let Expression::Identifier(namespace) = class.object.get_inner_expression() else {
                    return None;
                };
                let name = namespace.name.as_str();
                if !self.namespace_import_locals.contains(name)
                    || self.namespace_like_binding_is_shadowed(name)
                    || self.nested_binding_shadows(name)
                {
                    return None;
                }
                (join_dot(name, class.property.name.as_str()), false)
            }
            _ => return None,
        };
        Some(StaticFactoryRead {
            object,
            method: callee.property.name.to_string(),
            members: Vec::new(),
            awaited,
            is_shadowed,
        })
    }

    /// Record the `async` static methods of a class declaration at module scope.
    /// The name of a class expression is not a name of the module. Only a default
    /// export can have no name.
    pub(super) fn record_async_static_methods(&mut self, class: &Class<'_>) {
        if class.r#type != ClassType::ClassDeclaration || !self.is_module_scope() {
            return;
        }
        let class_name = class.id.as_ref().map_or("default", |id| id.name.as_str());
        for element in &class.body.body {
            if let ClassElement::MethodDefinition(method) = element
                && method.r#static
                && method.value.r#async
                && let Some(name) = method.key.static_name()
            {
                self.async_static_methods
                    .push((class_name.to_string(), name.text().into_owned()));
            }
        }
    }

    /// Emit the facts for the recorded reads and for the `async` factories.
    pub(in crate::visitor) fn resolve_static_factory_reads(&mut self) {
        for (class, method) in std::mem::take(&mut self.async_static_methods) {
            let gives_instance = self.local_class_exports.get(&class).is_none_or(|local| {
                local.members.iter().any(|member| {
                    member.is_instance_returning_static
                        && member.kind == MemberKind::ClassMethod
                        && member.name == method
                })
            });
            if gives_instance {
                self.semantic_facts.push(SemanticFact::AsyncStaticFactory(
                    AsyncStaticFactoryFact {
                        class_local_name: class,
                        method,
                    },
                ));
            }
        }
        if self.static_factory_reads.is_empty() {
            return;
        }
        // One group for each call and its `await`, so a wide pattern does not
        // store the names of the call again for each key.
        let mut groups: FxHashMap<(String, String, bool), Vec<String>> = FxHashMap::default();
        for read in std::mem::take(&mut self.static_factory_reads) {
            // A call on another object is not a call of a static method.
            if read.object.contains('.')
                || self.imports_factory_local(&read.object)
                || (!read.is_shadowed && self.local_class_exports.contains_key(&read.object))
            {
                groups
                    .entry((read.object, read.method, read.awaited))
                    .or_default()
                    .extend(read.members);
            }
        }
        // `Store.create().save()` is a fluent chain, which has its own fact.
        for fact in &self.semantic_facts {
            if let SemanticFact::FluentChainMemberAccess(chain) = fact
                && let Some(first) = chain.steps.first()
                && let Some(members) =
                    groups.get_mut(&(chain.root_object.clone(), chain.root_method.clone(), false))
            {
                members.retain(|member| member != first);
            }
        }
        let mut groups: Vec<_> = groups.into_iter().collect();
        groups.sort_unstable();
        for ((callee_object, callee_method, awaited), mut members) in groups {
            members.sort_unstable();
            members.dedup();
            if members.is_empty() {
                continue;
            }
            let fact = StaticFactoryReadFact {
                callee_object,
                callee_method,
                members,
            };
            self.semantic_facts.push(if awaited {
                SemanticFact::AwaitedStaticFactoryRead(fact)
            } else {
                SemanticFact::StaticFactoryRead(fact)
            });
        }
    }
}
