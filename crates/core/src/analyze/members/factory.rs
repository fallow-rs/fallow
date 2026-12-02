use super::*;

#[path = "factory_callback.rs"]
mod callback;

const MAX_EXPORTED_OBJECT_INSTANCE_MEMBER_ASSOCIATIONS: usize = 8192;

type FactoryPropertySources<'a> =
    FxHashMap<(FileId, &'a str, &'a str), &'a fallow_types::extract::FactoryPropertySource>;

/// Credit member accesses produced by static-factory call bindings on the
/// originating class export.
pub(super) fn propagate_factory_call_accesses(
    graph: &ModuleGraph,
    resolved_modules: &[ResolvedModule],
    indexes: &MemberPassIndexes<'_>,
    accessed_members: &mut FxHashMap<ExportKey, FxHashSet<String>>,
) {
    for resolved in resolved_modules {
        let local_to_export_keys = indexes.local_keys(resolved.file_id);
        for access in factory_call_member_accesses(resolved) {
            let Some(seed_keys) = local_to_export_keys.get(access.callee_object.as_str()) else {
                continue;
            };
            for seed_key in seed_keys {
                for origin in
                    walk_re_export_origins(graph, seed_key.file_id, seed_key.export_name.as_str())
                {
                    if !export_has_instance_factory(indexes, &origin, &access.callee_method) {
                        continue;
                    }
                    accessed_members
                        .entry(origin)
                        .or_default()
                        .insert(access.member.clone());
                }
            }
        }
    }
}

/// Whether the class export at `key` has a static method `method` that
/// returns an instance of the class.
pub(super) fn export_has_instance_factory(
    indexes: &MemberPassIndexes<'_>,
    key: &ExportKey,
    method: &str,
) -> bool {
    let Some(module) = indexes.module_by_id.get(&key.file_id) else {
        return false;
    };
    module.exports.iter().any(|export| {
        export.name.matches_str(key.export_name.as_str())
            && export.members.iter().any(|member| {
                member.is_instance_returning_static
                    && member.kind == MemberKind::ClassMethod
                    && member.name == method
            })
    })
}

pub(super) struct FactoryReturnCreditContext<'a, 'ctx> {
    pub(super) graph: &'ctx ModuleGraph,
    pub(super) indexes: &'ctx MemberPassIndexes<'a>,
    pub(super) accessed_members: &'ctx mut FxHashMap<ExportKey, FxHashSet<String>>,
}

pub(super) fn credit_factory_return_class_member(
    context: &mut FactoryReturnCreditContext<'_, '_>,
    factory_origin_file_id: FileId,
    class_local_name: &str,
    member: &str,
) {
    for class_origin in factory_return_class_origins(
        context.graph,
        context.indexes,
        factory_origin_file_id,
        class_local_name,
    ) {
        context
            .accessed_members
            .entry(class_origin)
            .or_default()
            .insert(member.to_string());
    }
}

/// Credit member accesses produced by cross-module free-function factory
/// bindings (`const x = importedFactory(); x.member`) onto the class the factory
/// returns. Each link in the resolution chain is also an over-credit guard, and
/// a wrong credit is a silent false-negative, so every link must hold:
///
///   1. the fact's callee resolves through the consumer's imports/exports to an
///      export key (`local_to_export_keys`);
///   2. that key walks (re-export aware) to an origin module that actually
///      declares an `exported_factory_returns` entry for the export, i.e. an
///      internal exported factory proven to return a single class;
///   3. the entry's `class_local_name` resolves through THAT factory module's own
///      imports/exports to a class export;
///   4. the resolved export is a class with members.
///
/// See issue #1441 (Part A).
pub(super) fn propagate_factory_fn_accesses(
    graph: &ModuleGraph,
    resolved_modules: &[ResolvedModule],
    indexes: &MemberPassIndexes<'_>,
    accessed_members: &mut FxHashMap<ExportKey, FxHashSet<String>>,
) {
    // A file reads many members of one factory call, and many files call the
    // same factory. The classes depend only on the seed key and the use, so
    // each pair walks the re-export chain one time.
    let mut classes_by_use: FxHashMap<(&ExportKey, bool, bool), Vec<ExportKey>> =
        FxHashMap::default();
    for resolved in resolved_modules {
        let local_to_export_keys = indexes.local_keys(resolved.file_id);
        for access in factory_fn_member_accesses(resolved) {
            let Some(seed_keys) = local_to_export_keys.get(access.callee_name.as_str()) else {
                continue;
            };
            for seed_key in seed_keys {
                let classes = classes_by_use
                    .entry((seed_key, access.awaited, access.element))
                    .or_insert_with(|| {
                        factory_return_classes_for_callee(
                            graph,
                            indexes,
                            seed_key,
                            FactoryResultUse {
                                awaited: access.awaited,
                                element: access.element,
                            },
                        )
                    });
                for class_origin in classes.iter() {
                    accessed_members
                        .entry(class_origin.clone())
                        .or_default()
                        .insert(access.member.clone());
                }
            }
        }
    }
}

/// The free-function factory-return member facts of `resolved`.
fn factory_fn_member_accesses(
    resolved: &ResolvedModule,
) -> impl Iterator<Item = &FactoryFnMemberAccessFact> {
    resolved
        .semantic_facts
        .iter()
        .filter_map(|fact| match fact {
            fallow_types::extract::SemanticFact::FactoryFnMemberAccess(access) => Some(access),
            _ => None,
        })
}

/// Credit member accesses produced by cross-module OBJECT-LITERAL factory bindings
/// (`const ui = importedFactory(); ui.orders.member`) onto the class the factory's
/// returned object literal exposes at that property path. Mirrors
/// `propagate_factory_fn_accesses` with an extra property-path lookup dimension;
/// every link (callee resolves to an export, the export's factory module declares
/// an object shape with that path, the path's class resolves to a class-with-members
/// export) is an over-credit gate, so a wrong or unresolvable chain is a silent
/// false-negative, never a false positive. See issue #1858.
pub(super) fn propagate_factory_return_object_accesses(
    graph: &ModuleGraph,
    resolved_modules: &[ResolvedModule],
    indexes: &MemberPassIndexes<'_>,
    class_heritage_by_file: &FxHashMap<FileId, &[fallow_types::extract::ClassHeritageInfo]>,
    accessed_members: &mut FxHashMap<ExportKey, FxHashSet<String>>,
) {
    let sources: FactoryPropertySources<'_> = resolved_modules
        .iter()
        .flat_map(|module| {
            SemanticFactView::new(&module.semantic_facts, &module.member_accesses)
                .factory_return_object_property_sources()
                .map(move |fact| {
                    (
                        (
                            module.file_id,
                            fact.factory_export_name.as_str(),
                            fact.property_path.as_str(),
                        ),
                        &fact.source,
                    )
                })
        })
        .collect();
    callback::propagate_callback_factory_accesses(
        graph,
        resolved_modules,
        indexes,
        &sources,
        accessed_members,
    );
    let mut classes_by_path = FxHashMap::default();
    for resolved in resolved_modules {
        let local_to_export_keys = indexes.local_keys(resolved.file_id);
        let legacy = factory_return_object_property_accesses(resolved);
        let proven = SemanticFactView::new(&resolved.semantic_facts, &resolved.member_accesses)
            .proven_factory_return_object_property_accesses();
        for (access, source_owned) in legacy
            .iter()
            .map(|access| (access, false))
            .chain(proven.map(|access| (access, true)))
        {
            let Some(seed_keys) = local_to_export_keys.get(access.callee_name.as_str()) else {
                continue;
            };
            for seed in seed_keys {
                let classes = classes_by_path
                    .entry((seed.clone(), access.property_path.clone(), source_owned))
                    .or_insert_with(|| {
                        factory_return_object_property_classes(
                            graph,
                            indexes,
                            seed,
                            &access.property_path,
                            class_heritage_by_file,
                            source_owned.then_some(&sources),
                        )
                    });
                for class in classes {
                    accessed_members
                        .entry(class.clone())
                        .or_default()
                        .insert(access.member.clone());
                }
            }
        }
    }
}

/// Credit a member reached through a class instance stored in an exported object.
pub(super) fn propagate_exported_object_instance_accesses(
    graph: &ModuleGraph,
    resolved_modules: &[ResolvedModule],
    indexes: &MemberPassIndexes<'_>,
    accessed_members: &mut FxHashMap<ExportKey, FxHashSet<String>>,
    whole_object_used_exports: &mut FxHashSet<ExportKey>,
) {
    let mut origin_cache: FxHashMap<ExportKey, Vec<ExportKey>> = FxHashMap::default();
    let mut class_origins_by_property: FxHashMap<(FileId, String, String), Vec<ExportKey>> =
        FxHashMap::default();
    let mut processed_accesses: FxHashSet<(FileId, String, String, String)> = FxHashSet::default();
    let mut abstained_properties: FxHashSet<(FileId, String, String)> = FxHashSet::default();
    let mut emitted_associations = 0usize;
    for consumer in resolved_modules {
        let local_to_export_keys = indexes.local_keys(consumer.file_id);
        for access in SemanticFactView::new(&consumer.semantic_facts, &consumer.member_accesses)
            .ordinary_member_accesses()
        {
            let Some((container_local, property_path)) = access.object.split_once('.') else {
                continue;
            };
            let Some(container_keys) = local_to_export_keys.get(container_local) else {
                continue;
            };
            for container_key in container_keys {
                let origins = origin_cache
                    .entry(container_key.clone())
                    .or_insert_with(|| {
                        walk_re_export_origins(
                            graph,
                            container_key.file_id,
                            container_key.export_name.as_str(),
                        )
                    });
                for container_origin in origins {
                    let property_key = (
                        container_origin.file_id,
                        container_origin.export_name.clone(),
                        property_path.to_string(),
                    );
                    if abstained_properties.contains(&property_key) {
                        continue;
                    }
                    let class_origins = class_origins_by_property
                        .entry(property_key.clone())
                        .or_insert_with(|| {
                            let mut origins = indexes
                                .exported_object_classes_by_property
                                .get(&(
                                    container_origin.file_id,
                                    container_origin.export_name.as_str(),
                                    property_path,
                                ))
                                .into_iter()
                                .flatten()
                                .flat_map(|class_local_name| {
                                    factory_return_class_origins(
                                        graph,
                                        indexes,
                                        container_origin.file_id,
                                        class_local_name,
                                    )
                                })
                                .collect::<FxHashSet<_>>()
                                .into_iter()
                                .collect::<Vec<_>>();
                            origins.sort_unstable_by(|left, right| {
                                left.file_id
                                    .0
                                    .cmp(&right.file_id.0)
                                    .then_with(|| left.export_name.cmp(&right.export_name))
                            });
                            origins
                        });
                    if class_origins.is_empty() {
                        continue;
                    }
                    let processed_key = (
                        container_origin.file_id,
                        container_origin.export_name.clone(),
                        property_path.to_string(),
                        access.member.clone(),
                    );
                    if processed_accesses.contains(&processed_key) {
                        continue;
                    }
                    if emitted_associations >= MAX_EXPORTED_OBJECT_INSTANCE_MEMBER_ASSOCIATIONS
                        || emitted_associations.saturating_add(class_origins.len())
                            > MAX_EXPORTED_OBJECT_INSTANCE_MEMBER_ASSOCIATIONS
                    {
                        whole_object_used_exports.extend(class_origins.iter().cloned());
                        abstained_properties.insert(property_key);
                        continue;
                    }
                    processed_accesses.insert(processed_key);
                    emitted_associations += class_origins.len();
                    for class_origin in class_origins {
                        accessed_members
                            .entry(class_origin.clone())
                            .or_default()
                            .insert(access.member.clone());
                    }
                }
            }
        }
    }
}

/// Class exports a callee's object-literal factory exposes at `property_path`,
/// resolved through the factory's declaring module and re-export barrels. Empty for
/// any callee that is not an internal exported object-factory declaring that path.
fn factory_return_object_property_classes(
    graph: &ModuleGraph,
    indexes: &MemberPassIndexes<'_>,
    seed_key: &ExportKey,
    property_path: &str,
    class_heritage_by_file: &FxHashMap<FileId, &[fallow_types::extract::ClassHeritageInfo]>,
    sources: Option<&FactoryPropertySources<'_>>,
) -> Vec<ExportKey> {
    let mut out = Vec::new();
    for factory_origin in
        walk_re_export_origins(graph, seed_key.file_id, seed_key.export_name.as_str())
    {
        let Some(factory_module) = indexes.module_by_id.get(&factory_origin.file_id) else {
            continue;
        };
        for shape in factory_module
            .exported_factory_return_object_shapes
            .iter()
            .filter(|_| sources.is_none())
        {
            if shape.export_name != factory_origin.export_name.as_str() {
                continue;
            }
            for property in &shape.properties {
                if property.property_path == property_path {
                    out.extend(factory_return_class_origins(
                        graph,
                        indexes,
                        factory_origin.file_id,
                        &property.class_local_name,
                    ));
                }
            }
        }
        if let Some(sources) = sources
            && let Some(source) = sources.get(&(
                factory_origin.file_id,
                factory_origin.export_name.as_str(),
                property_path,
            ))
        {
            use fallow_types::extract::FactoryPropertySource;
            match source {
                FactoryPropertySource::CallbackParameterReturn { .. } => {}
                FactoryPropertySource::LocalClass { class_local_name } => {
                    out.extend(factory_return_class_origins(
                        graph,
                        indexes,
                        factory_origin.file_id,
                        class_local_name,
                    ));
                }
                FactoryPropertySource::TypedProperty {
                    type_name,
                    property_path,
                } => out.extend(
                    super::typed_property::typed_property_terminals(
                        graph,
                        indexes,
                        class_heritage_by_file,
                        factory_module,
                        type_name,
                        property_path,
                    )
                    .into_iter()
                    .flat_map(|(file, name)| {
                        factory_return_class_origins(graph, indexes, file, &name)
                    }),
                ),
                FactoryPropertySource::FunctionReturn { callee_name } => {
                    if let Some(seeds) = indexes
                        .local_keys(factory_origin.file_id)
                        .get(callee_name.as_str())
                    {
                        for seed in seeds {
                            for class in
                                factory_return_classes_for_callee(graph, indexes, seed, PLAIN_CALL)
                            {
                                out.push(class);
                            }
                        }
                    }
                }
                FactoryPropertySource::StaticFactoryReturn {
                    callee_object,
                    callee_method,
                } => {
                    out.extend(static_factory_classes(
                        graph,
                        indexes,
                        factory_origin.file_id,
                        callee_object,
                        callee_method,
                    ));
                }
            }
        }
    }
    out.sort_unstable_by(|left, right| {
        left.file_id
            .0
            .cmp(&right.file_id.0)
            .then_with(|| left.export_name.cmp(&right.export_name))
    });
    out.dedup();
    out
}

fn static_factory_classes(
    graph: &ModuleGraph,
    indexes: &MemberPassIndexes<'_>,
    file: FileId,
    object: &str,
    method: &str,
) -> Vec<ExportKey> {
    let Some(seeds) = indexes.local_keys(file).get(object) else {
        return Vec::new();
    };
    seeds
        .iter()
        .flat_map(|seed| export_key_with_origins(graph, seed))
        .filter(|class| {
            indexes
                .module_by_id
                .get(&class.file_id)
                .is_some_and(|module| {
                    module.exports.iter().any(|export| {
                        export.name.matches_str(class.export_name.as_str())
                            && export.members.iter().any(|member| {
                                member.name == method
                                    && member.kind == MemberKind::ClassMethod
                                    && member.is_instance_returning_static
                            })
                    })
                })
        })
        .collect()
}

/// The class exports a proven exported factory returns, resolved from the factory's
/// own module. Shared by the member-credit and whole-object-suppress passes: each
/// link is an over-credit gate, so a callee that is not a proven factory yields
/// nothing.
/// The export keys of the type import `import("<source>").<export_name>` in
/// `module`. The extractor records each such type import as an import of
/// `export_name` without a local name.
fn import_type_seed_keys(
    module: &ResolvedModule,
    source: &str,
    export_name: &str,
) -> Vec<ExportKey> {
    module
        .all_resolved_imports()
        .filter(|import| {
            import.info.local_name.is_empty()
                && import.info.source == source
                && matches!(
                    &import.info.imported_name,
                    crate::extract::ImportedName::Named(name) if name == export_name
                )
        })
        .filter_map(|import| {
            Some(ExportKey::new(
                import.target.internal_file_id()?,
                export_name,
            ))
        })
        .collect()
}

fn factory_return_class_origins(
    graph: &ModuleGraph,
    indexes: &MemberPassIndexes<'_>,
    factory_origin_file_id: FileId,
    class_local_name: &str,
) -> Vec<ExportKey> {
    let factory_local_keys = indexes.local_keys(factory_origin_file_id);
    let mut class_seed_keys = factory_local_keys
        .get(class_local_name)
        .cloned()
        .unwrap_or_default();
    if class_seed_keys.is_empty()
        && let Some((source, export_name)) =
            fallow_types::extract::parse_import_type_reference(class_local_name)
        && let Some(factory_module) = indexes.module_by_id.get(&factory_origin_file_id)
    {
        class_seed_keys.extend(import_type_seed_keys(factory_module, source, export_name));
    }
    if class_seed_keys.is_empty()
        && let Some((namespace_local, export_name)) = class_local_name.split_once('.')
        && !export_name.contains('.')
        && let Some(factory_module) = indexes.module_by_id.get(&factory_origin_file_id)
    {
        class_seed_keys.extend(factory_module.all_resolved_imports().filter_map(|import| {
            if import.info.local_name != namespace_local
                || !matches!(
                    import.info.imported_name,
                    crate::extract::ImportedName::Namespace
                )
            {
                return None;
            }
            Some(ExportKey::new(
                import.target.internal_file_id()?,
                export_name,
            ))
        }));
    }
    class_seed_keys
        .iter()
        .flat_map(|class_seed| export_key_with_origins(graph, class_seed))
        .filter(|class_origin| {
            indexes
                .module_by_id
                .get(&class_origin.file_id)
                .is_some_and(|class_module| {
                    export_is_class_with_members_or_parent(
                        class_module,
                        class_origin.export_name.as_str(),
                    )
                })
        })
        .collect()
}

/// How a consumer uses the result of a factory call.
#[derive(Clone, Copy)]
struct FactoryResultUse {
    /// The consumer awaited the call.
    awaited: bool,
    /// The consumer reads an element of the result, not the result itself.
    element: bool,
}

/// The result of a plain call, not awaited and not indexed.
const PLAIN_CALL: FactoryResultUse = FactoryResultUse {
    awaited: false,
    element: false,
};

impl FactoryResultUse {
    /// Whether this use reads the value that `factory_return` gives: an
    /// element for an array return type, else the result itself.
    const fn reads_value_of(
        self,
        factory_return: &fallow_types::extract::FactoryReturnExport,
    ) -> bool {
        factory_return.returns_array == self.element
    }
}

/// The classes a callee's proven exported factory returns, resolved across modules.
/// Empty for any callee that is not an internal exported factory with a strict,
/// value-proven return: each link of the chain is an over-credit gate.
///
/// An `async` factory returns a promise of the class, so it credits the class only
/// when the consumer awaited the call. A sync factory credits for both call kinds.
/// A factory with an array return type credits the class only for a read on an
/// element of the result, and a factory of one instance only for a read on the
/// result itself.
fn factory_return_classes_for_callee(
    graph: &ModuleGraph,
    indexes: &MemberPassIndexes<'_>,
    seed_key: &ExportKey,
    result_use: FactoryResultUse,
) -> Vec<ExportKey> {
    let mut origins = Vec::new();
    for factory_origin in
        walk_re_export_origins(graph, seed_key.file_id, seed_key.export_name.as_str())
    {
        let Some(factory_module) = indexes.module_by_id.get(&factory_origin.file_id) else {
            continue;
        };
        let Some(factory_return) =
            factory_module
                .exported_factory_returns
                .iter()
                .find(|factory_return| {
                    factory_origin.export_name.as_str() == factory_return.export_name.as_str()
                        && result_use.reads_value_of(factory_return)
                })
        else {
            continue;
        };
        if factory_return.is_async && !result_use.awaited {
            continue;
        }
        origins.extend(factory_return_class_origins(
            graph,
            indexes,
            factory_origin.file_id,
            factory_return.class_local_name.as_str(),
        ));
    }
    origins
}

/// Suppress a class whose factory-returned instance is consumed opaquely
/// (`const { a, ...rest } = importedFactory()`, a computed destructure key).
///
/// The consumer can read any property, so no set of member accesses describes what
/// is used. Crediting only the keys the pattern names would leave every other live
/// member reported as dead. Mark the export wholly used instead; the member scan
/// then skips it, exactly as it does for a class whose instance escapes.
pub(super) fn propagate_factory_fn_whole_object_uses(
    graph: &ModuleGraph,
    resolved_modules: &[ResolvedModule],
    indexes: &MemberPassIndexes<'_>,
    whole_object_used_exports: &mut FxHashSet<ExportKey>,
) {
    for resolved in resolved_modules {
        let local_to_export_keys = indexes.local_keys(resolved.file_id);
        for fact in factory_fn_whole_objects(resolved) {
            let Some(seed_keys) = local_to_export_keys.get(fact.callee_name.as_str()) else {
                continue;
            };
            let classes = seed_keys.iter().flat_map(|seed_key| {
                factory_return_classes_for_callee(graph, indexes, seed_key, PLAIN_CALL)
            });
            whole_object_used_exports.extend(classes);
        }
    }
}
