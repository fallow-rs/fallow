use super::*;

/// Resolve `name` (as seen from `module`) to the modules that DECLARE a
/// named-type property map for it: the module itself when it declares the
/// type, else every re-export-walked import origin whose `type_member_types`
/// carries the origin export name. A name that resolves to no declaring site
/// (a global, a class, a wrong annotation) contributes nothing.
fn typed_property_declaring_sites<'a>(
    graph: &ModuleGraph,
    indexes: &MemberPassIndexes<'a>,
    class_heritage_by_file: &FxHashMap<FileId, &'a [fallow_types::extract::ClassHeritageInfo]>,
    module: &'a ResolvedModule,
    name: &str,
) -> Vec<(&'a ResolvedModule, String)> {
    if module_declares_typed_properties(module, class_heritage_by_file, name) {
        return vec![(module, name.to_string())];
    }
    let Some(seed_keys) = indexes.local_keys(module.file_id).get(name) else {
        return global_declaring_sites(indexes, module, name);
    };
    let mut sites = Vec::new();
    for seed in seed_keys {
        let Some(origin) = walk_re_export_origins(graph, seed.file_id, seed.export_name.as_str())
        else {
            continue;
        };
        let Some(origin_module) = indexes.module_by_id.get(&origin.file_id) else {
            continue;
        };
        // The origin export may be a same-file RENAME (`interface Foo
        // {...}; export { Foo as Bar }`): `origin.export_name` lives in
        // export-name space while `type_member_types.type_name` carries
        // the DECLARED local name, so resolve the export's local name
        // first (falling back to the export name when they coincide).
        let declared_name = origin_module
            .exports
            .iter()
            .find(|export| export.name.matches_str(origin.export_name.as_str()))
            .and_then(|export| export.local_name.as_deref())
            .unwrap_or(origin.export_name.as_str());
        if module_declares_typed_properties(origin_module, class_heritage_by_file, declared_name) {
            sites.push((*origin_module, declared_name.to_string()));
        }
    }
    sites
}

/// The nearest global declaration files that declare `name`, for a type name
/// that `module` neither declares nor imports. See issue #4548.
///
/// The nearest file shares the longest directory prefix with `module`. In a
/// monorepo, each Worker package has its own `worker-configuration.d.ts`, and
/// the `Env` of one package must not credit the classes of another package.
fn global_declaring_sites<'a>(
    indexes: &MemberPassIndexes<'a>,
    module: &ResolvedModule,
    name: &str,
) -> Vec<(&'a ResolvedModule, String)> {
    let Some(candidates) = indexes.global_typed_property_modules.get(name) else {
        return Vec::new();
    };
    let shared_depth = |candidate: &ResolvedModule| {
        candidate
            .path
            .parent()
            .map_or(0, |dir| shared_prefix_depth(dir, &module.path))
    };
    let nearest = candidates
        .iter()
        .map(|candidate| shared_depth(candidate))
        .max();
    candidates
        .iter()
        .filter(|candidate| Some(shared_depth(candidate)) == nearest)
        .map(|candidate| (*candidate, name.to_string()))
        .collect()
}

/// The number of leading path components that `dir` and `path` share.
fn shared_prefix_depth(dir: &std::path::Path, path: &std::path::Path) -> usize {
    dir.components()
        .zip(path.components())
        .take_while(|(left, right)| left == right)
        .count()
}

fn module_declares_typed_properties(
    module: &ResolvedModule,
    class_heritage_by_file: &FxHashMap<FileId, &[fallow_types::extract::ClassHeritageInfo]>,
    name: &str,
) -> bool {
    module
        .type_member_types
        .iter()
        .any(|entry| entry.type_name == name)
        || class_heritage_by_file
            .get(&module.file_id)
            .is_some_and(|heritage| {
                heritage
                    .iter()
                    .any(|class| class.export_name == name && !class.instance_bindings.is_empty())
            })
}

fn typed_property_type(
    module: &ResolvedModule,
    class_heritage_by_file: &FxHashMap<FileId, &[fallow_types::extract::ClassHeritageInfo]>,
    type_name: &str,
    property: &str,
) -> Option<String> {
    module
        .type_member_types
        .iter()
        .find(|entry| entry.type_name == type_name && entry.property == property)
        .map(|entry| entry.property_type.clone())
        .or_else(|| {
            class_heritage_by_file
                .get(&module.file_id)?
                .iter()
                .find(|class| class.export_name == type_name)?
                .instance_bindings
                .iter()
                .find(|(name, _)| name == property)
                .map(|(_, property_type)| property_type.clone())
        })
}

/// Credit member accesses reached through a typed property hop whose named
/// type is not declared in the consumer file (`this.opts.c.optM()` where
/// `opts` is typed by an imported interface / alias). Mirrors
/// `propagate_factory_fn_accesses`'s chain-of-gates shape; a wrong resolution
/// at any link credits nothing (false-negative-preferring):
///
///   1. the fact's `type_name` resolves through the consumer's imports/exports
///      (re-export aware) to a module whose `type_member_types` declares the
///      type, the cross-module over-credit gate;
///   2. each `property_path` segment must be a named-reference-typed property
///      of the current type; a segment whose property type is itself imported
///      re-resolves through THAT declaring module's imports (depth bounded by
///      the segment count, each level deduped);
///   3. the terminal property type resolves through the last declaring
///      module's own imports/exports and must be a class with members
///      (`export_is_class_with_members`, reused via
///      `credit_factory_return_class_member`), OR (issue #1863) an INTERFACE
///      with implementers, in which case the member is credited on the
///      interface's export key so the later `propagate_interface_member_accesses`
///      pass carries it to every implementing class.
///
/// See issues #1785 and #1863.
pub(super) fn propagate_typed_property_accesses(
    graph: &ModuleGraph,
    indexes: &MemberPassIndexes<'_>,
    class_heritage_by_file: &FxHashMap<FileId, &[fallow_types::extract::ClassHeritageInfo]>,
    interface_to_implementers: &FxHashMap<ExportKey, Vec<ExportKey>>,
    accessed_members: &mut FxHashMap<ExportKey, FxHashSet<String>>,
) {
    if indexes.facts.typed_property_accesses.is_empty() {
        return;
    }
    // Phase 1: walk every fact's property path to its terminal
    // (declaring module, terminal type local name, member) triples.
    // Memoize by (file, type_name, property_path) because one file often reads
    // several members from the same typed property chain.
    type TerminalPathCache<'a> = FxHashMap<(FileId, &'a str, &'a str), Vec<(FileId, String)>>;
    let mut terminals: FxHashSet<(FileId, String, String)> = FxHashSet::default();
    let mut path_cache: TerminalPathCache<'_> = FxHashMap::default();
    for &(resolved, fact) in &indexes.facts.typed_property_accesses {
        let resolved_terminals = path_cache
            .entry((
                resolved.file_id,
                fact.type_name.as_str(),
                fact.property_path.as_str(),
            ))
            .or_insert_with(|| {
                typed_property_terminals(
                    graph,
                    indexes,
                    class_heritage_by_file,
                    resolved,
                    &fact.type_name,
                    &fact.property_path,
                )
            });
        for (file, name) in resolved_terminals.iter() {
            terminals.insert((*file, name.clone(), fact.member.clone()));
        }
    }

    // Phase 2: resolve each terminal type name through its declaring module's
    // own imports/exports to a class export and credit the member.
    let mut credit_context = FactoryReturnCreditContext {
        graph,
        indexes,
        accessed_members,
    };
    for (declaring_file_id, terminal_name, member) in terminals {
        if !credit_context
            .indexes
            .module_by_id
            .contains_key(&declaring_file_id)
        {
            continue;
        }
        credit_factory_return_class_member(
            &mut credit_context,
            declaring_file_id,
            terminal_name.as_str(),
            member.as_str(),
        );
        credit_typed_property_interface_terminal(
            &mut credit_context,
            interface_to_implementers,
            declaring_file_id,
            terminal_name.as_str(),
            member.as_str(),
        );
    }
}

/// Credit a typed-property-hop TERMINAL whose type is an INTERFACE (issue #1863).
///
/// `credit_factory_return_class_member` above resolves only class-with-members
/// terminals; an interface terminal (`deps.greeter: GreeterPort` where
/// `GreeterPort` is an interface) is filtered out by `export_is_class_with_members`
/// and would credit nothing. Resolving the interface to its canonical export key
/// (the same `local_keys` + `export_key_with_origins` resolution the
/// `interface_to_implementers` map is keyed by) and inserting the member there
/// makes the property-hop terminal behave exactly like the direct-parameter case:
/// the interface access is carried to every implementing class by the later
/// `propagate_interface_member_accesses` pass, which runs after this one (both
/// sit inside `collect_propagated_member_accesses`, the typed-property pass in
/// `propagate_common_member_accesses` first, then the interface pass). Purely
/// additive; a terminal that is not an interface with implementers credits
/// nothing, so it can only suppress a false positive, never create one.
fn credit_typed_property_interface_terminal(
    context: &mut FactoryReturnCreditContext<'_, '_>,
    interface_to_implementers: &FxHashMap<ExportKey, Vec<ExportKey>>,
    declaring_file_id: FileId,
    terminal_name: &str,
    member: &str,
) {
    let graph = context.graph;
    let indexes = context.indexes;
    let Some(seed_keys) = indexes.local_keys(declaring_file_id).get(terminal_name) else {
        return;
    };
    for seed_key in seed_keys {
        for interface_origin in export_key_with_origins(graph, seed_key) {
            if interface_to_implementers.contains_key(&interface_origin) {
                context
                    .accessed_members
                    .entry(interface_origin)
                    .or_default()
                    .insert(member.to_string());
            }
        }
    }
}

/// Walk a typed property path while keeping each declaring module.
pub(super) fn typed_property_terminals<'a>(
    graph: &ModuleGraph,
    indexes: &MemberPassIndexes<'a>,
    class_heritage_by_file: &FxHashMap<FileId, &'a [fallow_types::extract::ClassHeritageInfo]>,
    resolved: &'a ResolvedModule,
    type_name: &str,
    property_path: &str,
) -> Vec<(FileId, String)> {
    let segments: Vec<&str> = property_path
        .split('.')
        .filter(|segment| !segment.is_empty())
        .collect();
    let mut terminals = Vec::new();
    let mut frontier = vec![(resolved, type_name.to_string())];
    for (idx, segment) in segments.iter().enumerate() {
        let mut next = Vec::new();
        let mut seen = FxHashSet::default();
        for (module, name) in frontier {
            for (declaring, declared_name) in typed_property_declaring_sites(
                graph,
                indexes,
                class_heritage_by_file,
                module,
                &name,
            ) {
                let Some(property_type) =
                    typed_property_type(declaring, class_heritage_by_file, &declared_name, segment)
                else {
                    continue;
                };
                if idx + 1 == segments.len() {
                    terminals.push((declaring.file_id, property_type));
                } else if seen.insert((declaring.file_id, property_type.clone())) {
                    next.push((declaring, property_type));
                }
            }
        }
        frontier = next;
        if frontier.is_empty() {
            break;
        }
    }
    terminals
}
