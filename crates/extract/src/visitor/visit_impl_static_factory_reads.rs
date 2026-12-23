//! Reads directly on the result of a static factory (issue #7325):
//! `Store.create().value`, `(await Store.load()).value` and
//! `const { value } = Store.create()`.

use fallow_types::extract::{AsyncStaticFactoryFact, FactoryCallMemberAccessFact, MemberKind};
use oxc_ast::ast::*;
use rustc_hash::FxHashSet;

use super::super::{ModuleInfoExtractor, destructured_static_keys, join_dot};
use crate::SemanticFact;
use crate::js_text::JsText;

/// A read of `member` on the result of `object.method()`.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(in crate::visitor) struct StaticFactoryRead {
    /// `Store`, or `ns.Store` for a namespace import.
    object: String,
    method: String,
    member: String,
    awaited: bool,
    /// A nested scope declares the root of `object`.
    is_shadowed: bool,
}

impl ModuleInfoExtractor {
    /// Record `Store.create().member` and `(await Store.create()).member`.
    pub(super) fn record_static_factory_read(&mut self, receiver: &Expression<'_>, member: &str) {
        if let Some(read) = self.static_factory_read(receiver) {
            self.static_factory_reads.push(StaticFactoryRead {
                member: member.to_string(),
                ..read
            });
        }
    }

    /// Record `const { member } = Store.create()`. A rest element or a computed
    /// key can read any property, so such a pattern records nothing.
    pub(super) fn record_static_factory_pattern(
        &mut self,
        pattern: &ObjectPattern<'_>,
        init: &Expression<'_>,
    ) {
        if let Some(read) = self.static_factory_read(init)
            && let Some(keys) = destructured_static_keys(pattern)
        {
            self.static_factory_reads
                .extend(keys.into_iter().map(|member| StaticFactoryRead {
                    member,
                    ..read.clone()
                }));
        }
    }

    /// The call `Store.create()` or `ns.Store.create()` in `expression`, with an
    /// empty member name.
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
            member: String::new(),
            awaited,
            is_shadowed,
        })
    }

    /// Record the `async` static methods of a class at module scope.
    pub(super) fn record_async_static_methods(&mut self, class: &Class<'_>) {
        let Some(id) = class.id.as_ref().filter(|_| self.is_module_scope()) else {
            return;
        };
        for element in &class.body.body {
            if let ClassElement::MethodDefinition(method) = element
                && method.r#static
                && method.value.r#async
                && let Some(name) = method.key.static_name()
            {
                self.async_static_methods
                    .push((id.name.to_string(), name.text().into_owned()));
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
        let reads = std::mem::take(&mut self.static_factory_reads);
        // `Store.create().save()` is a fluent chain, which has its own fact.
        let mut seen: FxHashSet<StaticFactoryRead> = self
            .semantic_facts
            .iter()
            .filter_map(|fact| match fact {
                SemanticFact::FluentChainMemberAccess(chain) => Some(StaticFactoryRead {
                    object: chain.root_object.clone(),
                    method: chain.root_method.clone(),
                    member: chain.steps.first()?.clone(),
                    awaited: false,
                    is_shadowed: false,
                }),
                _ => None,
            })
            .collect();
        for read in reads {
            // A call on another object is not a call of a static method.
            let is_class = read.object.contains('.')
                || self.imports_factory_local(&read.object)
                || (!read.is_shadowed && self.local_class_exports.contains_key(&read.object));
            let read = StaticFactoryRead {
                is_shadowed: false,
                ..read
            };
            if !is_class || !seen.insert(read.clone()) {
                continue;
            }
            let access = FactoryCallMemberAccessFact {
                callee_object: read.object,
                callee_method: read.method,
                member: read.member,
            };
            self.semantic_facts.push(if read.awaited {
                SemanticFact::FactoryCallMemberAccess(access)
            } else {
                SemanticFact::UnawaitedFactoryCallMemberAccess(access)
            });
        }
    }
}
