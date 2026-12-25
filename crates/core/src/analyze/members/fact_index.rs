//! Single-pass index of the semantic facts that member propagation reads.
//!
//! Member propagation runs many independent passes over the resolved modules.
//! Indexing the relevant `SemanticFact` variants once in `MemberPassIndexes::build`
//! lets each pass visit only the facts it consumes, with no repeated full-slice
//! scans and no intermediate `Vec` clones.

use fallow_types::extract::{
    CallbackFactoryPropertyAccessFact, ClassThisMemberAccessFact, ClassThisWholeObjectUseFact,
    ComputedEnumKeyUseFact, ExportedFactoryPassThroughFact, ExportedObjectInstancePropertyFact,
    FactoryCallMemberAccessFact, FactoryFnMemberAccessFact, FactoryFnWholeObjectFact,
    FactoryReturnObjectPropertyAccessFact, FactoryReturnObjectPropertySourceFact,
    FluentChainMemberAccessFact, FluentChainNewMemberAccessFact, HolderValueFact,
    InstanceExportBindingFact, MemberNameProbeFact, NamespaceMemberUseFact,
    QualifiedClassMemberAccessFact, SemanticFact, StaticFactoryReadFact, StringEnumMemberValueFact,
    TypeAliasSurfaceTargetFact, TypedPropertyMemberAccessFact,
};

use crate::resolve::ResolvedModule;
use fallow_types::discover::FileId;
use rustc_hash::{FxHashMap, FxHashSet};

#[derive(Default)]
pub(super) struct MemberFactIndex<'a> {
    pub(super) has_angular_template_members: bool,
    pub(super) has_playwright_fixture_uses: bool,
    pub(super) has_playwright_fixture_definitions: bool,
    pub(super) factory_call_accesses: Vec<(&'a ResolvedModule, &'a FactoryCallMemberAccessFact)>,
    /// The reads directly on a static method call, and whether an `await`
    /// comes first.
    pub(super) static_factory_reads: Vec<(&'a ResolvedModule, &'a StaticFactoryReadFact, bool)>,
    /// `(file, class, method)` for each static factory that gives a promise.
    pub(super) async_static_factories: FxHashSet<(FileId, &'a str, &'a str)>,
    pub(super) factory_fn_accesses: Vec<(&'a ResolvedModule, &'a FactoryFnMemberAccessFact)>,
    pub(super) factory_fn_whole_objects: Vec<(&'a ResolvedModule, &'a FactoryFnWholeObjectFact)>,
    /// Exported functions that forward an imported factory call, keyed by `(file, export_name)`.
    pub(super) exported_factory_pass_throughs:
        FxHashMap<(FileId, &'a str), &'a ExportedFactoryPassThroughFact>,
    pub(super) factory_return_object_accesses: Vec<(
        &'a ResolvedModule,
        &'a FactoryReturnObjectPropertyAccessFact,
    )>,
    pub(super) proven_factory_return_object_accesses: Vec<(
        &'a ResolvedModule,
        &'a FactoryReturnObjectPropertyAccessFact,
    )>,
    pub(super) factory_return_object_sources: Vec<(
        &'a ResolvedModule,
        &'a FactoryReturnObjectPropertySourceFact,
    )>,
    pub(super) callback_factory_property_accesses:
        Vec<(&'a ResolvedModule, &'a CallbackFactoryPropertyAccessFact)>,
    pub(super) typed_property_accesses:
        Vec<(&'a ResolvedModule, &'a TypedPropertyMemberAccessFact)>,
    pub(super) fluent_chain_accesses: Vec<(&'a ResolvedModule, &'a FluentChainMemberAccessFact)>,
    pub(super) fluent_chain_new_accesses:
        Vec<(&'a ResolvedModule, &'a FluentChainNewMemberAccessFact)>,
    pub(super) instance_export_bindings: Vec<(&'a ResolvedModule, &'a InstanceExportBindingFact)>,
    pub(super) class_this_member_accesses: Vec<(&'a ResolvedModule, &'a ClassThisMemberAccessFact)>,
    pub(super) class_this_whole_object_uses:
        Vec<(&'a ResolvedModule, &'a ClassThisWholeObjectUseFact)>,
    pub(super) type_alias_surface_targets:
        Vec<(&'a ResolvedModule, &'a TypeAliasSurfaceTargetFact)>,
    pub(super) string_enum_member_values: Vec<(&'a ResolvedModule, &'a StringEnumMemberValueFact)>,
    pub(super) computed_enum_key_uses: Vec<(&'a ResolvedModule, &'a ComputedEnumKeyUseFact)>,
    pub(super) member_name_probes: Vec<(&'a ResolvedModule, &'a MemberNameProbeFact)>,
    pub(super) namespace_member_uses: Vec<(&'a ResolvedModule, &'a NamespaceMemberUseFact)>,
    pub(super) holder_values: Vec<(&'a ResolvedModule, &'a HolderValueFact)>,
    pub(super) qualified_class_member_accesses:
        Vec<(&'a ResolvedModule, &'a QualifiedClassMemberAccessFact)>,
    /// The span start of each awaited module load whose member is constructed
    /// directly, as in `new (await import('./x')).Cls()`.
    pub(super) constructed_load_members: Vec<(&'a ResolvedModule, u32)>,
}

impl<'a> MemberFactIndex<'a> {
    /// Index every member-propagation fact of `module` in one scan and pass
    /// each exported object-instance property fact to `on_exported_object_instance`.
    pub(super) fn push_module(
        &mut self,
        module: &'a ResolvedModule,
        mut on_exported_object_instance: impl FnMut(&'a ExportedObjectInstancePropertyFact),
    ) {
        for fact in module.semantic_facts.iter() {
            match fact {
                SemanticFact::AngularTemplateMemberAccess(_) => {
                    self.has_angular_template_members = true;
                }
                SemanticFact::PlaywrightFixtureUse(_) => {
                    self.has_playwright_fixture_uses = true;
                }
                SemanticFact::PlaywrightFixtureDefinition(_)
                | SemanticFact::PlaywrightConditionalFixtureDefinition(_)
                | SemanticFact::PlaywrightFixtureAlias(_)
                | SemanticFact::PlaywrightTestBinding(_)
                | SemanticFact::PlaywrightFixtureType(_) => {
                    self.has_playwright_fixture_definitions = true;
                }
                SemanticFact::FactoryCallMemberAccess(_)
                | SemanticFact::StaticFactoryRead(_)
                | SemanticFact::AwaitedStaticFactoryRead(_)
                | SemanticFact::AsyncStaticFactory(_)
                | SemanticFact::FactoryFnMemberAccess(_)
                | SemanticFact::FactoryFnWholeObject(_)
                | SemanticFact::FactoryReturnObjectPropertyAccess(_)
                | SemanticFact::ProvenFactoryReturnObjectPropertyAccess(_)
                | SemanticFact::FactoryReturnObjectPropertySource(_)
                | SemanticFact::CallbackFactoryPropertyAccess(_)
                | SemanticFact::ExportedFactoryPassThrough(_) => {
                    self.push_factory_fact(module, fact);
                }
                SemanticFact::TypedPropertyMemberAccess(access) => {
                    self.typed_property_accesses.push((module, access));
                }
                SemanticFact::FluentChainMemberAccess(access) => {
                    self.fluent_chain_accesses.push((module, access));
                }
                SemanticFact::FluentChainNewMemberAccess(access) => {
                    self.fluent_chain_new_accesses.push((module, access));
                }
                SemanticFact::InstanceExportBinding(binding) => {
                    self.instance_export_bindings.push((module, binding));
                }
                SemanticFact::ClassThisMemberAccess(access) => {
                    self.class_this_member_accesses.push((module, access));
                }
                SemanticFact::ClassThisWholeObjectUse(whole) => {
                    self.class_this_whole_object_uses.push((module, whole));
                }
                SemanticFact::TypeAliasSurfaceTarget(target) => {
                    self.type_alias_surface_targets.push((module, target));
                }
                SemanticFact::StringEnumMemberValue(value) => {
                    self.string_enum_member_values.push((module, value));
                }
                SemanticFact::ComputedEnumKeyUse(use_fact) => {
                    self.computed_enum_key_uses.push((module, use_fact));
                }
                SemanticFact::MemberNameProbe(probe) => {
                    self.member_name_probes.push((module, probe));
                }
                SemanticFact::NamespaceMemberUse(ns_use) => {
                    self.namespace_member_uses.push((module, ns_use));
                }
                SemanticFact::HolderValue(holder) => {
                    self.holder_values.push((module, holder.as_ref()));
                }
                SemanticFact::QualifiedClassMemberAccess(access) => {
                    self.qualified_class_member_accesses.push((module, access));
                }
                SemanticFact::NewDynamicImportMember(span_start) => {
                    self.constructed_load_members.push((module, *span_start));
                }
                SemanticFact::ExportedObjectInstanceProperty(property) => {
                    on_exported_object_instance(property);
                }
                _ => {}
            }
        }
    }

    fn push_factory_fact(&mut self, module: &'a ResolvedModule, fact: &'a SemanticFact) {
        match fact {
            SemanticFact::FactoryCallMemberAccess(access) => {
                self.factory_call_accesses.push((module, access));
            }
            SemanticFact::StaticFactoryRead(read) => {
                self.static_factory_reads.push((module, read, false));
            }
            SemanticFact::AwaitedStaticFactoryRead(read) => {
                self.static_factory_reads.push((module, read, true));
            }
            SemanticFact::AsyncStaticFactory(factory) => {
                self.async_static_factories.insert((
                    module.file_id,
                    &factory.class_local_name,
                    &factory.method,
                ));
            }
            SemanticFact::FactoryFnMemberAccess(access) => {
                self.factory_fn_accesses.push((module, access));
            }
            SemanticFact::FactoryFnWholeObject(whole) => {
                self.factory_fn_whole_objects.push((module, whole));
            }
            SemanticFact::FactoryReturnObjectPropertyAccess(access) => {
                self.factory_return_object_accesses.push((module, access));
            }
            SemanticFact::ProvenFactoryReturnObjectPropertyAccess(access) => {
                self.proven_factory_return_object_accesses
                    .push((module, access));
            }
            SemanticFact::FactoryReturnObjectPropertySource(source) => {
                self.factory_return_object_sources
                    .push((module, source.as_ref()));
            }
            SemanticFact::CallbackFactoryPropertyAccess(access) => {
                self.callback_factory_property_accesses
                    .push((module, access.as_ref()));
            }
            SemanticFact::ExportedFactoryPassThrough(pass_through) => {
                self.exported_factory_pass_throughs.insert(
                    (module.file_id, pass_through.export_name.as_str()),
                    pass_through,
                );
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use fallow_types::discover::FileId;
    use fallow_types::extract::{
        AngularTemplateMemberAccessFact, FactoryCallMemberAccessFact,
        PlaywrightFixtureDefinitionFact, PlaywrightFixtureUseFact,
    };

    use super::*;

    #[test]
    fn push_module_indexes_member_facts_in_one_pass() {
        let module = ResolvedModule {
            file_id: FileId(7),
            path: PathBuf::from("src/app.ts"),
            semantic_facts: Arc::from([
                SemanticFact::AngularTemplateMemberAccess(AngularTemplateMemberAccessFact {
                    member: "onClick".to_string(),
                }),
                SemanticFact::PlaywrightFixtureUse(PlaywrightFixtureUseFact {
                    test_name: "test".to_string(),
                    fixture_name: "page".to_string(),
                    member: "goto".to_string(),
                }),
                SemanticFact::FactoryCallMemberAccess(FactoryCallMemberAccessFact {
                    callee_object: "Client".to_string(),
                    callee_method: "create".to_string(),
                    member: "send".to_string(),
                }),
                SemanticFact::ExportedObjectInstanceProperty(ExportedObjectInstancePropertyFact {
                    export_name: "registry".to_string(),
                    property_path: "client".to_string(),
                    class_local_name: "Client".to_string(),
                }),
            ]),
            ..Default::default()
        };

        let mut index = MemberFactIndex::default();
        let mut exported_props = Vec::new();
        index.push_module(&module, |prop| {
            exported_props.push((
                prop.export_name.as_str(),
                prop.property_path.as_str(),
                prop.class_local_name.as_str(),
            ));
        });

        assert!(index.has_angular_template_members);
        assert!(index.has_playwright_fixture_uses);
        assert!(!index.has_playwright_fixture_definitions);
        assert_eq!(index.factory_call_accesses.len(), 1);
        assert_eq!(index.factory_call_accesses[0].0.file_id, FileId(7));
        assert_eq!(index.factory_call_accesses[0].1.member, "send");
        assert_eq!(exported_props, vec![("registry", "client", "Client")]);
        assert!(index.typed_property_accesses.is_empty());
        assert!(index.fluent_chain_accesses.is_empty());

        let def_module = ResolvedModule {
            file_id: FileId(8),
            path: PathBuf::from("src/fixtures.ts"),
            semantic_facts: Arc::from([SemanticFact::PlaywrightFixtureDefinition(
                PlaywrightFixtureDefinitionFact {
                    test_name: "test".to_string(),
                    fixture_name: "app".to_string(),
                    type_name: "AppPage".to_string(),
                },
            )]),
            ..Default::default()
        };
        index.push_module(&def_module, |_| {});
        assert!(index.has_playwright_fixture_definitions);
    }

    #[test]
    fn push_module_leaves_flags_false_for_empty_module() {
        let module = ResolvedModule {
            file_id: FileId(1),
            path: PathBuf::from("src/empty.ts"),
            ..Default::default()
        };

        let mut index = MemberFactIndex::default();
        let mut exported_count = 0usize;
        index.push_module(&module, |_| exported_count += 1);

        assert!(!index.has_angular_template_members);
        assert!(!index.has_playwright_fixture_uses);
        assert!(!index.has_playwright_fixture_definitions);
        assert_eq!(exported_count, 0);
        assert!(index.factory_call_accesses.is_empty());
    }
}
