//! The module map can name a different class or no single class.
//! Save the class at each read and credit any class the map misses.

use std::borrow::Cow;

use super::{
    BindingTarget, InstanceofGuard, ModuleInfoExtractor, TypedPropertyExpansion, WalkOrderClass,
};
use crate::MemberAccess;

impl ModuleInfoExtractor {
    fn guard_is_visible(&self, guard: &InstanceofGuard) -> bool {
        let root = guard.receiver.split('.').next().unwrap_or_default();
        !self
            .nested_declaration_stack
            .iter()
            .skip(guard.scope)
            .any(|scope| scope.contains(root))
            && !self.is_catch_param_name_since(guard.catch_scope, root)
    }

    /// A guard on `event.detail` also applies to `event.detail.service`.
    pub(super) fn record_guarded_member_access(&mut self, object: &str, member: &str) {
        for guard in &self.instanceof_guards {
            if let Some(suffix) = object.strip_prefix(guard.receiver.as_str())
                && (suffix.is_empty() || suffix.starts_with('.'))
                && self.guard_is_visible(guard)
            {
                self.walk_order_member_accesses.push((
                    None,
                    format!("{}{suffix}", guard.class),
                    member.to_string(),
                ));
            }
        }
    }

    pub(super) fn record_bound_member_snapshot(&mut self, object: &str, member: &str) {
        if let Some(class) = self.walk_order_class_bindings.get(object)
            && !self.walk_read_is_shadowed(object)
        {
            match class {
                WalkOrderClass::Known(name) => self.walk_order_member_accesses.push((
                    Some(object.to_string()),
                    name.clone(),
                    member.to_string(),
                )),
                WalkOrderClass::Destructure(index) => self.pending_typed_destructures[*index]
                    .members
                    .push(member.to_string()),
            }
        }
        self.record_last_class_read(object, Some(member));
    }

    /// `items.forEach((item) => item.run())` gives `item` no class. When
    /// declarations bind the name to more than one class, credit the last one.
    /// Without this credit, Fallow reports used members as unused. A read with
    /// a class gets this credit too. That class can be a guess, for example
    /// for the result of an imported call.
    fn record_last_class_read(&mut self, binding: &str, member: Option<&str>) {
        if let Some(class) = self.last_class_bindings.get(binding)
            && !matches!(
                self.walk_order_class_bindings.get(binding),
                Some(WalkOrderClass::Known(known)) if known == class
            )
            && !self.walk_read_is_shadowed(binding)
        {
            self.last_class_reads.insert((
                binding.to_string(),
                class.clone(),
                member.map(str::to_string),
            ));
        }
    }

    /// The caller already credits the class from the module map. Do not mark
    /// the local name as a whole object here. It can hide an import.
    pub(super) fn record_walk_order_destructure(
        &mut self,
        path: &str,
        keys: &[Option<Cow<'_, str>>],
        has_rest: bool,
    ) {
        let object = self.qualify_this_scope(path);
        for member in keys.iter().flatten() {
            self.record_guarded_member_access(&object, member);
            self.record_bound_member_snapshot(&object, member);
        }
        if has_rest || keys.iter().any(Option::is_none) {
            self.record_whole_object_snapshot(&object);
        }
    }

    fn record_whole_object_snapshot(&mut self, binding: &str) {
        for guard in &self.instanceof_guards {
            if guard.receiver == binding
                && self.guard_is_visible(guard)
                && !self.whole_object_uses.contains(&guard.class)
            {
                self.whole_object_uses.push(guard.class.clone());
            }
        }
        if let Some(class) = self.walk_order_class_bindings.get(binding)
            && !self.walk_read_is_shadowed(binding)
        {
            match class {
                WalkOrderClass::Known(name) => self
                    .walk_order_whole_object_uses
                    .push((binding.to_string(), name.clone())),
                WalkOrderClass::Destructure(index) => {
                    self.pending_typed_destructures[*index].whole = true;
                }
            }
        }
        self.record_last_class_read(binding, None);
    }

    pub(super) fn push_walk_order_whole_object_use(&mut self, binding: String) {
        self.record_whole_object_snapshot(&binding);
        self.push_whole_object_use(binding);
    }

    pub(super) fn resolve_walk_order_uses(&mut self) {
        self.resolve_walk_order_member_accesses();
        self.resolve_walk_order_whole_object_uses();
        self.resolve_last_class_reads();
    }

    fn resolve_last_class_reads(&mut self) {
        for (binding, class, member) in std::mem::take(&mut self.last_class_reads) {
            if !matches!(
                self.binding_target_names.get(&binding),
                Some(BindingTarget::Ambiguous)
            ) {
                continue;
            }
            match member {
                Some(member)
                    if self.svelte_store_bindings.contains(&binding)
                        && crate::sfc_store::is_svelte_store_protocol_method(&member) => {}
                Some(member) => self.member_accesses.push(MemberAccess {
                    object: class,
                    member,
                }),
                None => self.push_whole_object_use(class),
            }
        }
    }

    fn flat_target_misses(&self, binding: &str, class: &str) -> bool {
        self.binding_target_names
            .get(binding)
            .is_some_and(|target| target.class_name() != Some(class))
    }

    fn resolve_walk_order_whole_object_uses(&mut self) {
        for (binding, class) in std::mem::take(&mut self.walk_order_whole_object_uses) {
            if self.flat_target_misses(&binding, &class) {
                self.push_whole_object_use(class);
            }
        }
    }

    /// A guard or a scoped path has no binding in the module map.
    fn resolve_walk_order_member_accesses(&mut self) {
        for (binding, object, member) in std::mem::take(&mut self.walk_order_member_accesses) {
            if let Some(binding) = binding {
                if !self.flat_target_misses(&binding, &object)
                    || (self.svelte_store_bindings.contains(&binding)
                        && crate::sfc_store::is_svelte_store_protocol_method(&member))
                {
                    continue;
                }
                self.member_accesses.push(MemberAccess { object, member });
            } else {
                self.credit_class_path_member(object, member);
            }
        }
    }

    /// Credit a member read on a class path. A path such as `Ctx.admin` also
    /// credits the class of the property `admin` of the type `Ctx`.
    pub(super) fn credit_class_path_member(&mut self, object: String, member: String) {
        match self.expand_typed_property_compound(&object, None) {
            TypedPropertyExpansion::Resolved(terminal, _, _) => {
                self.member_accesses.push(MemberAccess {
                    object: terminal,
                    member: member.clone(),
                });
            }
            TypedPropertyExpansion::CrossModule {
                type_name,
                property_path,
                ..
            } => self.record_typed_property_member_fact(type_name, property_path, member.clone()),
            TypedPropertyExpansion::Opaque => {}
        }
        self.member_accesses.push(MemberAccess { object, member });
    }
}
