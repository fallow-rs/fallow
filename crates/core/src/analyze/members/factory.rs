use super::*;
use fallow_types::extract::FactoryValue;

#[path = "factory_callback.rs"]
mod callback;

const MAX_EXPORTED_OBJECT_INSTANCE_MEMBER_ASSOCIATIONS: usize = 8192;

type FactoryPropertySources<'a> =
    FxHashMap<(FileId, &'a str, &'a str), &'a fallow_types::extract::FactoryPropertySource>;

/// Credit member accesses produced by static-factory call bindings on the
/// originating class export.
pub(super) fn propagate_factory_call_accesses(
    graph: &ModuleGraph,
    indexes: &MemberPassIndexes<'_>,
    accessed_members: &mut FxHashMap<ExportKey, FxHashSet<String>>,
) {
    if !indexes.has_instance_returning_static || indexes.facts.factory_call_accesses.is_empty() {
        return;
    }
    for &(resolved, access) in &indexes.facts.factory_call_accesses {
        let local_to_export_keys = indexes.local_keys(resolved.file_id);
        let Some(seed_keys) = local_to_export_keys.get(access.callee_object.as_str()) else {
            continue;
        };
        for seed_key in seed_keys {
            let Some(origin) =
                walk_re_export_origins(graph, seed_key.file_id, seed_key.export_name.as_str())
            else {
                continue;
            };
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
            && export.members().iter().any(|member| {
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
/// returns. Resolve the callee through re-exports, then resolve the class
/// from the factory's declared or inferred return, or from the single
/// provider of a Svelte context accessor. Each path must lead to a class
/// export with members.
///
/// See issue #1441 (Part A).
pub(super) fn propagate_factory_fn_accesses(
    input: UnusedMemberScanInput<'_>,
    indexes: &MemberPassIndexes<'_>,
    accessed_members: &mut FxHashMap<ExportKey, FxHashSet<String>>,
) {
    if indexes.facts.factory_fn_accesses.is_empty() {
        return;
    }
    let graph = input.graph;
    let contexts = svelte_context_classes(input, indexes);
    if !indexes.has_exported_factory_returns
        && !indexes.has_instance_returning_static
        && contexts.is_empty()
    {
        return;
    }
    // A file reads many members of one factory call, and many files call the
    // same factory. The classes depend only on the seed key and the use, so
    // each pair walks the re-export chain one time.
    let mut classes_by_use: FxHashMap<(ExportKey, bool, bool), Vec<ExportKey>> =
        FxHashMap::default();
    let mut namespace_targets: FxHashMap<(FileId, &str), Vec<FileId>> = FxHashMap::default();
    for &(resolved, access) in &indexes.facts.factory_fn_accesses {
        let seed_keys = callee_seed_keys(
            graph,
            resolved,
            indexes,
            access.callee_name.as_str(),
            &mut namespace_targets,
        );
        if seed_keys.is_empty() {
            continue;
        }
        for seed_key in seed_keys.iter() {
            let classes = classes_by_use
                .entry((seed_key.clone(), access.awaited, access.element))
                .or_insert_with(|| {
                    let mut walk = FactoryWalk::new(graph, indexes, &contexts);
                    walk.follow_key(
                        seed_key,
                        FactoryResultUse {
                            awaited: access.awaited,
                            element: access.element,
                        },
                    );
                    walk.finish()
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

/// Resolve a factory callee name (`fn` or `ns.exportName` for a namespace import)
/// to its seed `ExportKey` targets, caching namespace import targets per file.
///
/// The callee `Ctx.get` of an imported runed context gives the key `Ctx.get` in
/// the module that declares `Ctx`.
fn callee_seed_keys<'a, 'b>(
    graph: &ModuleGraph,
    resolved: &ResolvedModule,
    indexes: &'a MemberPassIndexes<'_>,
    callee_name: &'b str,
    namespace_targets: &mut FxHashMap<(FileId, &'b str), Vec<FileId>>,
) -> std::borrow::Cow<'a, [ExportKey]> {
    if let Some((namespace_local, export_name)) = callee_name.split_once('.') {
        if export_name.contains('.') {
            return std::borrow::Cow::Borrowed(&[]);
        }
        let target_files = namespace_targets
            .entry((resolved.file_id, namespace_local))
            .or_insert_with(|| {
                resolved
                    .all_resolved_imports()
                    .filter_map(|import| {
                        if import.info.local_name() != namespace_local
                            || !matches!(
                                import.info.imported_name(),
                                crate::extract::ImportedName::Namespace
                            )
                        {
                            return None;
                        }
                        import.target.internal_file_id()
                    })
                    .collect()
            });
        if !target_files.is_empty() {
            let keys: Vec<ExportKey> = target_files
                .iter()
                .map(|&file_id| ExportKey::new(file_id, export_name))
                .collect();
            return std::borrow::Cow::Owned(keys);
        }
        let contexts = indexes
            .local_keys(resolved.file_id)
            .get(namespace_local)
            .map_or(&[][..], Vec::as_slice);
        let keys: Vec<ExportKey> = contexts
            .iter()
            .filter_map(|key| walk_re_export_origins(graph, key.file_id, &key.export_name))
            .map(|origin| {
                ExportKey::new(
                    origin.file_id,
                    format!("{}.{export_name}", origin.export_name),
                )
            })
            .collect();
        return std::borrow::Cow::Owned(keys);
    }
    indexes
        .local_keys(resolved.file_id)
        .get(callee_name)
        .map_or(std::borrow::Cow::Borrowed(&[]), |keys| {
            std::borrow::Cow::Borrowed(keys.as_slice())
        })
}

/// A structural interface alone cannot identify its implementing class.
/// Join context readers with their provider by the key's resolved identity.
/// A second provider, including one in a different component, makes that
/// identity insufficient to tell which instance the reader receives.
fn svelte_context_classes(
    input: UnusedMemberScanInput<'_>,
    indexes: &MemberPassIndexes<'_>,
) -> FxHashMap<ExportKey, Vec<ExportKey>> {
    use fallow_types::extract::SvelteContextSite;

    let mut providers = FxHashMap::default();
    let mut readers = Vec::new();
    for module in input.modules {
        for site in module.svelte_context_sites() {
            let file = module.file_id;
            let locals = indexes.local_keys(file);
            let key = match site {
                SvelteContextSite::Provider { key, .. }
                | SvelteContextSite::Accessor { key, .. } => key,
            };
            let Some(origin) = context_key_origin(input.graph, file, locals, key) else {
                continue;
            };
            match site {
                SvelteContextSite::Provider { class, .. } => {
                    let source = class.as_deref().map(|name| (file, name));
                    providers
                        .entry(origin)
                        .and_modify(|previous| *previous = None)
                        .or_insert(source);
                }
                SvelteContextSite::Accessor { name, .. } => {
                    if let Some(exports) = locals.get(name.as_str()) {
                        readers.push((origin, exports));
                    }
                }
            }
        }
    }
    let mut contexts = FxHashMap::default();
    for (key, exports) in readers {
        let Some(Some((file, class))) = providers.get(&key) else {
            continue;
        };
        let classes = factory_return_class_origins(input.graph, indexes, *file, class);
        if !classes.is_empty() {
            for export in exports {
                contexts.insert(export.clone(), classes.clone());
            }
        }
    }
    contexts
}

fn context_key_origin(
    graph: &ModuleGraph,
    file: FileId,
    locals: &FxHashMap<&str, Vec<ExportKey>>,
    key: &str,
) -> Option<ExportKey> {
    let Some(keys) = locals.get(key) else {
        return Some(ExportKey::new(file, key.to_string()));
    };
    let [seed] = keys.as_slice() else { return None };
    walk_re_export_origins(graph, seed.file_id, &seed.export_name)
}

/// The value of each object-factory property that extraction has proven, by the
/// export of the factory and the property path.
fn factory_property_sources<'a>(indexes: &MemberPassIndexes<'a>) -> FactoryPropertySources<'a> {
    indexes
        .facts
        .factory_return_object_sources
        .iter()
        .map(|&(module, fact)| {
            (
                (
                    module.file_id,
                    fact.factory_export_name.as_str(),
                    fact.property_path.as_str(),
                ),
                &fact.source,
            )
        })
        .collect()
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
    let has_callback_work = !indexes.facts.callback_factory_property_accesses.is_empty();
    let has_shape_work = indexes.has_exported_factory_return_object_shapes
        && !indexes.facts.factory_return_object_accesses.is_empty();
    let has_proven_work = !indexes.facts.factory_return_object_sources.is_empty()
        && !indexes
            .facts
            .proven_factory_return_object_accesses
            .is_empty();
    if !has_callback_work && !has_shape_work && !has_proven_work {
        return;
    }
    let sources: FactoryPropertySources<'_> = if has_callback_work || has_proven_work {
        factory_property_sources(indexes)
    } else {
        FxHashMap::default()
    };
    if has_callback_work {
        callback::propagate_callback_factory_accesses(
            graph,
            resolved_modules,
            indexes,
            &sources,
            accessed_members,
        );
    }
    if !has_shape_work && !has_proven_work {
        return;
    }
    let mut classes_by_path = FxHashMap::default();
    let shape_accesses = if has_shape_work {
        indexes.facts.factory_return_object_accesses.as_slice()
    } else {
        &[]
    };
    let proven_accesses = if has_proven_work {
        indexes
            .facts
            .proven_factory_return_object_accesses
            .as_slice()
    } else {
        &[]
    };
    let accesses = shape_accesses
        .iter()
        .map(|&(resolved, access)| (resolved, access, false))
        .chain(
            proven_accesses
                .iter()
                .map(|&(resolved, access)| (resolved, access, true)),
        );
    let mut namespace_targets: FxHashMap<(FileId, &str), Vec<FileId>> = FxHashMap::default();
    for (resolved, access, source_owned) in accesses {
        let seed_keys = callee_seed_keys(
            graph,
            resolved,
            indexes,
            access.callee_name.as_str(),
            &mut namespace_targets,
        );
        if seed_keys.is_empty() {
            continue;
        }
        for seed in seed_keys.iter() {
            let classes = classes_by_path
                .entry((
                    seed.clone(),
                    &*access.property_path,
                    access.awaited,
                    source_owned,
                ))
                .or_insert_with(|| {
                    factory_return_object_property_classes(
                        graph,
                        indexes,
                        seed,
                        access,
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

fn resolve_exported_object_class_origins(
    graph: &ModuleGraph,
    indexes: &MemberPassIndexes<'_>,
    container_origin: &ExportKey,
    property_path: &str,
) -> Vec<ExportKey> {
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
            factory_return_class_origins(graph, indexes, container_origin.file_id, class_local_name)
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
}

/// The modules that each namespace local of `module` holds: `import * as ns`,
/// `const ns = await import()` and `const ns = require()`.
fn namespace_locals(module: &ResolvedModule) -> FxHashMap<&str, Vec<FileId>> {
    let mut locals: FxHashMap<&str, Vec<FileId>> = FxHashMap::default();
    for import in module.all_resolved_imports() {
        if matches!(
            import.info.imported_name(),
            crate::extract::ImportedName::Namespace
        ) && !import.info.local_name().is_empty()
            && let Some(file) = import.target.internal_file_id()
        {
            locals
                .entry(import.info.local_name())
                .or_default()
                .push(file);
        }
    }
    locals
}

/// Credit a member reached through a class instance stored in an exported object.
pub(super) fn propagate_exported_object_instance_accesses(
    graph: &ModuleGraph,
    resolved_modules: &[ResolvedModule],
    indexes: &MemberPassIndexes<'_>,
    accessed_members: &mut FxHashMap<ExportKey, FxHashSet<String>>,
    whole_object_used_exports: &mut FxHashSet<ExportKey>,
) {
    if indexes.exported_object_classes_by_property.is_empty() {
        return;
    }
    let mut origin_cache: FxHashMap<ExportKey, Option<ExportKey>> = FxHashMap::default();
    let mut class_origins_by_property: FxHashMap<(FileId, String, String), Vec<ExportKey>> =
        FxHashMap::default();
    let mut processed_accesses: FxHashSet<(FileId, String, String, String)> = FxHashSet::default();
    let mut abstained_properties: FxHashSet<(FileId, String, String)> = FxHashSet::default();
    let mut emitted_associations = 0usize;
    for consumer in resolved_modules {
        let local_to_export_keys = indexes.local_keys(consumer.file_id);
        let namespaces = namespace_locals(consumer);
        for access in SemanticFactView::new(&consumer.semantic_facts, &consumer.member_accesses)
            .ordinary_member_accesses()
        {
            let Some((container_local, property_path)) = access.object.split_once('.') else {
                continue;
            };
            let namespace_keys: Vec<ExportKey>;
            let (container_keys, property_path) =
                if let Some(files) = namespaces.get(container_local) {
                    // `ns.registry.client.send()`: the first property is the export.
                    let Some((export_name, path)) = property_path.split_once('.') else {
                        continue;
                    };
                    namespace_keys = files
                        .iter()
                        .map(|&file| ExportKey::new(file, export_name))
                        .collect();
                    (namespace_keys.as_slice(), path)
                } else if let Some(keys) = local_to_export_keys.get(container_local) {
                    (keys.as_slice(), property_path)
                } else {
                    continue;
                };
            for container_key in container_keys {
                let Some(container_origin) = origin_cache
                    .entry(container_key.clone())
                    .or_insert_with(|| {
                        walk_re_export_origins(
                            graph,
                            container_key.file_id,
                            container_key.export_name.as_str(),
                        )
                    })
                    .as_ref()
                else {
                    continue;
                };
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
                        resolve_exported_object_class_origins(
                            graph,
                            indexes,
                            container_origin,
                            property_path,
                        )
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

/// Class exports a callee's object-literal factory exposes at `property_path`,
/// resolved through the factory's declaring module and re-export barrels. Empty for
/// any callee that is not an internal exported object-factory declaring that path.
fn factory_return_object_property_classes(
    graph: &ModuleGraph,
    indexes: &MemberPassIndexes<'_>,
    seed_key: &ExportKey,
    access: &fallow_types::extract::FactoryReturnObjectPropertyAccessFact,
    class_heritage_by_file: &FxHashMap<FileId, &[fallow_types::extract::ClassHeritageInfo]>,
    sources: Option<&FactoryPropertySources<'_>>,
) -> Vec<ExportKey> {
    let property_path = &*access.property_path;
    let mut out = Vec::new();
    let Some(factory_origin) =
        walk_re_export_origins(graph, seed_key.file_id, seed_key.export_name.as_str())
    else {
        return out;
    };
    let Some(factory_module) = indexes.module_by_id.get(&factory_origin.file_id) else {
        return out;
    };
    if sources.is_none() {
        let mut walk = FactoryWalk::new(graph, indexes, &NO_CONTEXTS);
        walk.follow_property(&factory_origin, property_path, access.awaited);
        out.extend(walk.finish());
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
                .flat_map(|(file, name)| factory_return_class_origins(graph, indexes, file, &name)),
            ),
            FactoryPropertySource::FunctionReturn { callee_name } => {
                if let Some(seeds) = indexes
                    .local_keys(factory_origin.file_id)
                    .get(callee_name.as_str())
                {
                    for seed in seeds {
                        let mut walk = FactoryWalk::new(graph, indexes, &NO_CONTEXTS);
                        walk.follow_key(seed, PLAIN_CALL);
                        out.extend(walk.finish());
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
                            && export.members().iter().any(|member| {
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
            import.info.local_name().is_empty()
                && import.info.source == source
                && matches!(
                    import.info.imported_name(),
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
            if import.info.local_name() != namespace_local
                || !matches!(
                    import.info.imported_name(),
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

/// The most calls that a factory result is followed through. A longer chain of
/// wrappers gives no class.
const MAX_FACTORY_CALLS: usize = 8;

/// The provider classes of the Svelte context accessors, by accessor export.
type ContextClasses = FxHashMap<ExportKey, Vec<ExportKey>>;

static NO_CONTEXTS: std::sync::LazyLock<ContextClasses> =
    std::sync::LazyLock::new(ContextClasses::default);

/// Follows a factory result to the classes that it can hold, across modules
/// and through wrappers that return the result of another call.
///
/// Each link is an over-credit gate: a callee that is not a proven factory, a
/// cycle, and a chain that is longer than `MAX_FACTORY_CALLS` give no class.
struct FactoryWalk<'a, 'ctx> {
    graph: &'ctx ModuleGraph,
    indexes: &'ctx MemberPassIndexes<'a>,
    contexts: &'ctx ContextClasses,
    /// The factories of the current chain.
    chain: Vec<ExportKey>,
    classes: Vec<ExportKey>,
}

impl<'a, 'ctx> FactoryWalk<'a, 'ctx> {
    const fn new(
        graph: &'ctx ModuleGraph,
        indexes: &'ctx MemberPassIndexes<'a>,
        contexts: &'ctx ContextClasses,
    ) -> Self {
        Self {
            graph,
            indexes,
            contexts,
            chain: Vec::new(),
            classes: Vec::new(),
        }
    }

    /// The classes, each one time, in a stable order.
    fn finish(mut self) -> Vec<ExportKey> {
        self.classes.sort_unstable_by(|left, right| {
            (left.file_id.0, &left.export_name).cmp(&(right.file_id.0, &right.export_name))
        });
        self.classes.dedup();
        self.classes
    }

    /// Follow a call of the export `seed`.
    ///
    /// An `async` factory returns a promise of the class, so it credits the
    /// class only when the consumer awaited the call. A sync factory credits
    /// for both call kinds. A factory with an array return type credits the
    /// class only for a read on an element of the result, and a factory of one
    /// instance only for a read on the result itself.
    fn follow_key(&mut self, seed: &ExportKey, result_use: FactoryResultUse) {
        // A dotted key such as `Ctx.get` already names the declaring module.
        let origin = if seed.export_name.contains('.') {
            Some(seed.clone())
        } else {
            walk_re_export_origins(self.graph, seed.file_id, &seed.export_name)
        };
        let Some(origin) = origin else {
            return;
        };
        if !result_use.element
            && let Some(classes) = self.contexts.get(&origin)
        {
            self.classes.extend(classes.iter().cloned());
            return;
        }
        let Some(module) = self.indexes.module_by_id.get(&origin.file_id) else {
            return;
        };
        let factory_return = module.exported_factory_returns.iter().find(|factory| {
            origin.export_name.as_str() == factory.export_name.as_str()
                && result_use.reads_value_of(factory)
        });
        if let Some(factory_return) = factory_return {
            if !factory_return.is_async || result_use.awaited {
                self.enter(&origin, |walk| {
                    walk.follow_value(origin.file_id, &factory_return.value, result_use);
                });
            }
            return;
        }
        // `Store.create()`, a static method that returns an instance.
        if !result_use.element
            && let Some((class, method)) = origin.export_name.split_once('.')
        {
            let class = ExportKey::new(origin.file_id, class);
            if export_has_instance_factory(self.indexes, &class, method) {
                self.classes.push(class);
            }
        }
    }

    /// Follow the property `path` of the object that the factory `origin`
    /// returns, also through wrappers of that factory.
    fn follow_property(&mut self, origin: &ExportKey, path: &str, awaited: bool) {
        let Some(module) = self.indexes.module_by_id.get(&origin.file_id) else {
            return;
        };
        let mut has_shape = false;
        for shape in module
            .exported_factory_return_object_shapes
            .iter()
            .filter(|shape| shape.export_name == origin.export_name.as_str())
        {
            has_shape = true;
            if shape.is_async && !awaited {
                continue;
            }
            for property in &shape.properties {
                if property.property_path == path {
                    self.follow_value(origin.file_id, &property.value, PLAIN_CALL);
                }
            }
        }
        if has_shape {
            return;
        }
        for factory in module.exported_factory_returns.iter().filter(|factory| {
            factory.export_name == origin.export_name.as_str()
                && !factory.returns_array
                && (awaited || !factory.is_async)
        }) {
            let FactoryValue::Call(callee) = &factory.value else {
                continue;
            };
            let seeds = callee_seed_keys(
                self.graph,
                module,
                self.indexes,
                &callee.name,
                &mut FxHashMap::default(),
            );
            self.enter(origin, |walk| {
                for seed in seeds.iter() {
                    if let Some(next) =
                        walk_re_export_origins(walk.graph, seed.file_id, &seed.export_name)
                    {
                        walk.follow_property(&next, path, awaited || callee.awaited);
                    }
                }
            });
        }
    }

    /// Follow `value`, whose names are local to the module `file`.
    fn follow_value(&mut self, file: FileId, value: &FactoryValue, result_use: FactoryResultUse) {
        match value {
            FactoryValue::Class(name) => {
                self.classes.extend(factory_return_class_origins(
                    self.graph,
                    self.indexes,
                    file,
                    name,
                ));
            }
            FactoryValue::Call(callee) => {
                let Some(module) = self.indexes.module_by_id.get(&file) else {
                    return;
                };
                let result_use = FactoryResultUse {
                    awaited: result_use.awaited || callee.awaited,
                    ..result_use
                };
                let seeds = callee_seed_keys(
                    self.graph,
                    module,
                    self.indexes,
                    &callee.name,
                    &mut FxHashMap::default(),
                );
                for seed in seeds.iter() {
                    self.follow_key(seed, result_use);
                }
            }
        }
    }

    /// Run `follow` inside the factory `origin`, unless the chain has reached
    /// it before or is too long.
    fn enter(&mut self, origin: &ExportKey, follow: impl FnOnce(&mut Self)) {
        if self.chain.len() >= MAX_FACTORY_CALLS || self.chain.contains(origin) {
            return;
        }
        self.chain.push(origin.clone());
        follow(self);
        self.chain.pop();
    }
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
    indexes: &MemberPassIndexes<'_>,
    whole_object_used_exports: &mut FxHashSet<ExportKey>,
) {
    if !indexes.has_exported_factory_returns || indexes.facts.factory_fn_whole_objects.is_empty() {
        return;
    }
    let mut namespace_targets: FxHashMap<(FileId, &str), Vec<FileId>> = FxHashMap::default();
    for &(resolved, fact) in &indexes.facts.factory_fn_whole_objects {
        let seed_keys = callee_seed_keys(
            graph,
            resolved,
            indexes,
            fact.callee_name.as_str(),
            &mut namespace_targets,
        );
        if seed_keys.is_empty() {
            continue;
        }
        let mut walk = FactoryWalk::new(graph, indexes, &NO_CONTEXTS);
        for seed_key in seed_keys.iter() {
            walk.follow_key(seed_key, PLAIN_CALL);
        }
        whole_object_used_exports.extend(walk.finish());
    }
}
