//! The factories that a class field or another module can use: static methods
//! that give an instance of their class, and functions that return the result
//! of another factory (issues #7317 and #7318).
//!
//! Each proof here is strict. Every return must give the same class, and a name
//! counts only when the module binds it once.

use fallow_types::extract::{FactoryReturnExport, FactoryValue};
use oxc_ast::ast::{Class, Program};
use rustc_hash::FxHashSet;

use super::{MemberAccess, ModuleInfoExtractor};

/// The most wrappers between a function and the factory whose result it
/// returns.
const MAX_WRAPPERS: usize = 8;

/// A read of `member` on the result of a call that a class field or a dynamic
/// module namespace gives.
#[derive(Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct HeldCallRead {
    /// `make`, `ns.make` or `Store.create`.
    pub(super) callee: String,
    pub(super) awaited: bool,
    /// The module declares the root of `callee`, so it is not an import.
    pub(super) is_local: bool,
    pub(super) member: String,
}

/// A read `this.member` in the class `class_name`, which inherits `member` from
/// `base`.
#[derive(Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct BaseMemberRead {
    pub(super) class_name: String,
    pub(super) base: String,
    pub(super) member: String,
}

/// A static method that gives an instance of its class.
#[derive(Debug)]
pub(super) struct StaticFactory {
    pub(super) method: String,
    /// The method gives a promise of the instance.
    pub(super) is_async: bool,
    /// The static field that holds the instance: `shared` or `#shared`.
    pub(super) singleton_field: Option<String>,
}

impl ModuleInfoExtractor {
    pub(super) fn record_static_factories(&mut self, class: &Class<'_>) {
        let Some(id) = &class.id else {
            return;
        };
        let factories = super::helpers::static_factories(class, id.name.as_str());
        if !factories.is_empty() {
            self.static_factories.insert(id.name.to_string(), factories);
        }
    }

    /// Drop each static factory whose static field gets another value than an
    /// instance of the class, anywhere in the program.
    pub(super) fn drop_replaced_singletons(&mut self, program: &Program<'_>) {
        let singletons: FxHashSet<(String, String)> = self
            .static_factories
            .iter()
            .flat_map(|(class, factories)| {
                factories
                    .iter()
                    .filter_map(|factory| Some((class.clone(), factory.singleton_field.clone()?)))
            })
            .collect();
        if singletons.is_empty() {
            return;
        }
        for (class, field) in super::helpers::replaced_singletons(program, &singletons) {
            if let Some(factories) = self.static_factories.get_mut(&class) {
                factories.retain(|factory| factory.singleton_field.as_ref() != Some(&field));
            }
        }
    }

    /// Credit the reads on the results that `visit_impl_agreed_values.rs`
    /// proves.
    pub(super) fn resolve_held_call_reads(&mut self) {
        for read in std::mem::take(&mut self.held_call_reads) {
            let HeldCallRead {
                callee,
                awaited,
                is_local,
                member,
            } = read;
            if !is_local {
                self.record_factory_fn_member_fact(callee, member, awaited);
                continue;
            }
            match self.strict_factory_value(&callee) {
                Some((FactoryValue::Class(object), is_async)) if awaited || !is_async => {
                    self.member_accesses.push(MemberAccess { object, member });
                }
                Some((FactoryValue::Call(callee), _)) => {
                    self.record_factory_fn_member_fact(callee, member, awaited);
                }
                _ => {}
            }
        }
    }

    /// Credit `this.member` in an unexported class on the base that declares
    /// the member. The analysis follows the heritage of an exported class
    /// itself.
    pub(super) fn resolve_base_member_reads(&mut self) {
        let reads = std::mem::take(&mut self.base_member_reads);
        if reads.is_empty() {
            return;
        }
        let exported: FxHashSet<&str> = self
            .exports
            .iter()
            .filter_map(|export| export.local_name())
            .collect();
        let accesses: Vec<MemberAccess> = reads
            .into_iter()
            .filter(|read| !exported.contains(read.class_name.as_str()))
            .map(|read| MemberAccess {
                object: read.base,
                member: read.member,
            })
            .collect();
        self.member_accesses.extend(accesses);
    }

    /// What a call of `callee` gives, and whether it gives a promise of it.
    ///
    /// `callee` is a function or a static method of this module, or a wrapper
    /// of one of these or of an import.
    fn strict_factory_value(&self, callee: &str) -> Option<(FactoryValue, bool)> {
        let mut current = callee;
        for _ in 0..=MAX_WRAPPERS {
            let (root, method) = match current.split_once('.') {
                Some((root, method)) => (root, Some(method)),
                None => (current, None),
            };
            if self.is_fixed_import(root) {
                return Some((FactoryValue::Call(current.to_string()), false));
            }
            if !self.name_has_one_fixed_binding(root) {
                return None;
            }
            let proven = if let Some(class) = self.strict_factory_return_functions.get(current) {
                Some((class.as_str(), false))
            } else if let Some(class) = self.strict_async_factory_return_functions.get(current) {
                Some((class.as_str(), true))
            } else {
                self.static_factories
                    .get(root)
                    .into_iter()
                    .flatten()
                    .find(|factory| Some(factory.method.as_str()) == method)
                    .map(|factory| (root, factory.is_async))
            };
            if let Some((class, is_async)) = proven {
                return self
                    .names_one_class(class)
                    .then(|| (FactoryValue::Class(class.to_string()), is_async));
            }
            // A function with more than one return is no wrapper.
            if self.factory_return_functions.contains_key(current)
                || self.factory_return_object_shapes.contains_key(current)
            {
                return None;
            }
            current = self
                .factory_pass_through_functions
                .get(current)
                .or_else(|| self.static_call_wrappers.get(current))?;
        }
        None
    }

    /// The exports of the static factories of the class `local_name`, and of a
    /// function `local_name` that wraps another factory.
    pub(super) fn push_agreed_factory_exports(
        &self,
        local_name: &str,
        export_name: &str,
        out: &mut Vec<FactoryReturnExport>,
    ) {
        if let Some(factories) = self.static_factories.get(local_name) {
            if self.name_has_one_fixed_binding(local_name) {
                out.extend(factories.iter().map(|factory| FactoryReturnExport {
                    export_name: super::join_dot(export_name, &factory.method),
                    value: FactoryValue::Class(local_name.to_string()),
                    is_async: factory.is_async,
                    returns_array: false,
                }));
            }
            return;
        }
        let is_wrapper = self.factory_pass_through_functions.contains_key(local_name)
            || self.static_call_wrappers.contains_key(local_name);
        if is_wrapper && let Some((value, is_async)) = self.strict_factory_value(local_name) {
            out.push(FactoryReturnExport {
                export_name: export_name.to_string(),
                value,
                is_async,
                returns_array: false,
            });
        }
    }

    /// Whether `name` is an import of a value that nothing in the module hides.
    fn is_fixed_import(&self, name: &str) -> bool {
        !self.binding_name_counts.contains_key(name)
            && self
                .imports_for_local(name)
                .any(|import| !import.is_type_only)
    }

    /// Whether the class name `class` can mean only one class in the module.
    fn names_one_class(&self, class: &str) -> bool {
        let root = class.split_once('.').map_or(class, |(root, _)| root);
        self.name_has_one_fixed_binding(root)
            || (!self.binding_name_counts.contains_key(root) && self.has_imported_local(root))
            || fallow_types::extract::parse_import_type_reference(class).is_some()
    }
}
