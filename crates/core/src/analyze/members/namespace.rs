//! Unused members of exported TypeScript namespaces: the credit of the
//! namespace member uses of the semantic pass, and the report filters.

use super::*;
use fallow_types::extract::{HolderValueFact, NamespaceMemberUseFact};

/// Drop a member of a nested namespace that is reported itself: removing
/// `Inner` removes `Inner.x` too, so one finding is enough.
pub(super) fn drop_members_of_unused_namespaces(members: Vec<UnusedMember>) -> Vec<UnusedMember> {
    let reported: FxHashSet<(&Path, &str, &str)> = members
        .iter()
        .map(|m| {
            (
                m.path.as_path(),
                m.parent_name.as_str(),
                m.member_name.as_str(),
            )
        })
        .collect();
    let keep: Vec<bool> = members
        .iter()
        .map(|m| {
            !m.member_name.match_indices('.').any(|(index, _)| {
                reported.contains(&(
                    m.path.as_path(),
                    m.parent_name.as_str(),
                    &m.member_name[..index],
                ))
            })
        })
        .collect();
    members
        .into_iter()
        .zip(keep)
        .filter_map(|(member, keep)| keep.then_some(member))
        .collect()
}

/// Whether the dotted namespace member `name` (`Inner.x`) counts as used: the
/// member itself, or a whole use of the namespace (`*`) or of a namespace
/// above the member (`Inner.*`).
pub(super) fn namespace_member_credited(accessed: &FxHashSet<String>, name: &str) -> bool {
    if accessed.contains(name) || accessed.contains(NAMESPACE_WHOLE_USE) {
        return true;
    }
    name.match_indices('.')
        .map(|(index, _)| &name[..index])
        .chain(std::iter::once(name))
        .any(|prefix| accessed.contains(&format!("{prefix}.{NAMESPACE_WHOLE_USE}")))
}

/// The marker that `accessed_members` holds for a whole use of a namespace,
/// or (as `Inner.*`) of a nested namespace. No member has this name.
const NAMESPACE_WHOLE_USE: &str = "*";

/// Credit the namespace member uses of the semantic pass: a nested chain, a
/// whole use, and a reference inside the namespace body. Also mark the
/// escape of a whole enum.
pub(super) fn credit_namespace_member_uses(
    graph: &ModuleGraph,
    indexes: &MemberPassIndexes<'_>,
    accessed_members: &mut FxHashMap<ExportKey, FxHashSet<String>>,
) {
    for &(resolved, namespace_use) in &indexes.facts.namespace_member_uses {
        let local_to_export_keys = indexes.local_keys(resolved.file_id);
        let mut namespace_files: Vec<FileId> =
            namespace_import_targets(resolved, &namespace_use.object)
                .chain(import_type_targets(resolved, &namespace_use.object))
                .collect();
        if namespace_files.is_empty() && !namespace_use.path.is_empty() {
            // `import { ns }` of a barrel with `export * as ns from './e'`.
            namespace_files.extend(
                local_to_export_keys
                    .get(namespace_use.object.as_str())
                    .into_iter()
                    .flatten()
                    .flat_map(|key| namespace_re_export_targets(graph, key)),
            );
        }
        if namespace_use.path == NamespaceMemberUseFact::MODULE_TYPE_QUERY {
            if !namespace_files.is_empty() {
                credit_whole_modules(
                    graph,
                    &namespace_files,
                    &[NamespaceMemberUseFact::FROZEN_OPAQUE],
                    accessed_members,
                );
            }
            continue;
        }
        let targets: Vec<(ExportKey, &str)> = if namespace_files.is_empty() {
            local_to_export_keys
                .get(namespace_use.object.as_str())
                .into_iter()
                .flatten()
                .map(|key| (key.clone(), namespace_use.path.as_str()))
                .collect()
        } else {
            let mut targets = Vec::new();
            let mut whole_files = Vec::new();
            let hit_limit = walk_namespace_path(
                graph,
                &namespace_files,
                &namespace_use.path,
                &mut targets,
                &mut whole_files,
            );
            // The namespace object itself escapes, or the walk hit the hop limit:
            // credit every export of the target module so live members stay used.
            if namespace_use.whole || hit_limit {
                credit_whole_modules(graph, &whole_files, &EVERY_MEMBER_USE, accessed_members);
            }
            targets
        };
        for (key, path) in targets {
            let credited = accessed_members.entry(key).or_default();
            credit_namespace_path(credited, path, namespace_use.whole);
            // The visitor follows the reads of a class field only when the
            // field holds a direct binding (`levels = Level`). It does not
            // follow `levels = ns.Level`.
            let follows_field = namespace_use.class_field && namespace_files.is_empty();
            if namespace_use.whole && path.is_empty() && !follows_field {
                credited.insert(VALUE_ESCAPE_USE.to_string());
            }
        }
    }
    credit_unbound_imports(graph, indexes, accessed_members);
    credit_augmented_namespace_members(graph, indexes, accessed_members);
}

/// Upper bound on namespace re-export hops followed along one dotted path.
const MAX_NAMESPACE_PATH_SEGMENTS: usize = 64;

/// Follow the dotted `path` from the namespace object of each file of `files`.
/// A segment that names `export * as inner from './x'` continues in the module
/// that `inner` names. `targets` gets each export that the path reaches with
/// the rest of the path. `whole_files` gets each module whose namespace object
/// the full path names. Returns `true` when the walk stopped at
/// `MAX_NAMESPACE_PATH_SEGMENTS`.
pub(super) fn walk_namespace_path<'p>(
    graph: &ModuleGraph,
    files: &[FileId],
    path: &'p str,
    targets: &mut Vec<(ExportKey, &'p str)>,
    whole_files: &mut Vec<FileId>,
) -> bool {
    let mut frontier: Vec<FileId> = files.to_vec();
    frontier.sort_unstable_by_key(|id| id.0);
    frontier.dedup();
    let mut remaining = path;
    let mut depth = 0usize;

    while !frontier.is_empty() {
        if remaining.is_empty() {
            whole_files.extend(frontier);
            return false;
        }
        if depth >= MAX_NAMESPACE_PATH_SEGMENTS {
            // Credit remaining frontier modules as whole namespace escapes when
            // a path hits the hop limit so live members are not dropped.
            whole_files.extend(frontier);
            return true;
        }
        let (export_name, rest) = remaining.split_once('.').unwrap_or((remaining, ""));
        let mut next_seen: FxHashSet<FileId> = FxHashSet::default();
        let mut next_frontier: Vec<FileId> = Vec::new();
        for file_id in frontier {
            let key = ExportKey::new(file_id, export_name);
            let inner = namespace_re_export_targets(graph, &key);
            if inner.is_empty() {
                targets.push((key, rest));
            } else {
                for target in inner {
                    if next_seen.insert(target) {
                        next_frontier.push(target);
                    }
                }
            }
        }
        frontier = next_frontier;
        remaining = rest;
        depth += 1;
    }
    false
}

/// Credit the exports of the import edges that bind no local name:
/// `(await import('./e')).Status.Closed`, or a glob over many modules. The
/// extractor does not record which members such an expression reads, so each
/// member of the export can be in use.
///
/// A glob matches a folder and not one known module. It credits the enums and
/// the static class members, but no namespace member: most of those are types,
/// which code cannot read from a module object.
fn credit_unbound_imports(
    graph: &ModuleGraph,
    indexes: &MemberPassIndexes<'_>,
    accessed_members: &mut FxHashMap<ExportKey, FxHashSet<String>>,
) {
    let mut whole_modules: Vec<FileId> = Vec::new();
    let mut globbed_modules: Vec<FileId> = Vec::new();
    for module in indexes.module_by_id.values() {
        for import in module.all_resolved_imports() {
            if import.info.is_type_only || !import.info.local_name().is_empty() {
                continue;
            }
            let Some(target) = import.target.internal_file_id() else {
                continue;
            };
            if matches!(
                import.info.imported_name(),
                crate::extract::ImportedName::Namespace
            ) {
                whole_modules.push(target);
            } else if let Some(name) = imported_export_name(import.info.imported_name()) {
                credit_export(
                    accessed_members,
                    ExportKey::new(target, name),
                    &EVERY_MEMBER_USE,
                );
            }
        }
        for (_, targets) in &module.resolved_dynamic_patterns {
            globbed_modules.extend(targets);
        }
    }
    credit_whole_modules(graph, &whole_modules, &EVERY_MEMBER_USE, accessed_members);
    credit_whole_modules(
        graph,
        &globbed_modules,
        &[VALUE_ESCAPE_USE],
        accessed_members,
    );
}

/// Credit every member of a class that code constructs directly from an
/// awaited module load: `new (await import('./x')).Cls()`. No binding names
/// the instance, so the reads of its members are not known.
pub(super) fn credit_constructed_loads(
    indexes: &MemberPassIndexes<'_>,
    whole_object_used_exports: &mut FxHashSet<ExportKey>,
) {
    for &(resolved, span_start) in &indexes.facts.constructed_load_members {
        whole_object_used_exports.extend(
            resolved
                .resolved_dynamic_imports
                .iter()
                .filter(|import| import.info.span.start == span_start)
                .filter_map(|import| {
                    let target = import.target.internal_file_id()?;
                    let name = imported_export_name(import.info.imported_name())?;
                    Some(ExportKey::new(target, name))
                }),
        );
    }
}

/// The markers that credit each namespace, enum, and static class member of an
/// export whose whole value leaves the code that the analysis can follow.
const EVERY_MEMBER_USE: [&str; 2] = [NAMESPACE_WHOLE_USE, VALUE_ESCAPE_USE];

fn credit_export(
    accessed_members: &mut FxHashMap<ExportKey, FxHashSet<String>>,
    key: ExportKey,
    markers: &[&str],
) {
    accessed_members
        .entry(key)
        .or_default()
        .extend(markers.iter().map(ToString::to_string));
}

/// Credit each namespace member that a module augmentation merges into:
/// `declare module './x' { namespace Plugins { interface Options {} } }`
/// uses the member `Options` of the namespace `Plugins` of `./x`
/// (issue #6547). The resolve stage records the member as the qualified
/// name `Plugins.Options`.
fn credit_augmented_namespace_members(
    graph: &ModuleGraph,
    indexes: &MemberPassIndexes<'_>,
    accessed_members: &mut FxHashMap<ExportKey, FxHashSet<String>>,
) {
    for module in indexes.module_by_id.values() {
        for augmentation in &module.resolved_augmentations {
            let Some(target) = augmentation.target.internal_file_id() else {
                continue;
            };
            let crate::extract::ImportedName::Named(name) = augmentation.info.imported_name()
            else {
                continue;
            };
            let Some((export_name, path)) = name.split_once('.') else {
                continue;
            };
            let key = ExportKey::new(target, export_name.to_string());
            for origin in export_key_with_origins(graph, &key) {
                credit_namespace_path(accessed_members.entry(origin).or_default(), path, false);
            }
        }
    }
}

/// The marker that `accessed_members` holds when a whole enum or class
/// value leaves its chain (`takesEnum(Shape)`, `{ ref: Size }`,
/// `run(Adapter)`). Code can then read any member of the enum, as with
/// `Object.values(Shape)`, and any static member of the class. A class
/// field alias of a direct binding (`levels = Level`) does not set it: the
/// visitor follows the reads of the field, so only those members count as
/// used. No member has this name.
const VALUE_ESCAPE_USE: &str = "(escape)";

/// The first segment of a chain that reads an instance member through the
/// class value: `Class.prototype.member`.
const PROTOTYPE_SEGMENT: &str = "prototype";

/// Whether the enum member `name` counts as used.
pub(super) fn enum_member_credited(accessed: &FxHashSet<String>, name: &str) -> bool {
    accessed.contains(name)
        || accessed.contains(VALUE_ESCAPE_USE)
        || accessed.contains(NamespaceMemberUseFact::ENUM_VALUES)
}

/// Whether the frozen object member `name` counts as used.
pub(super) fn frozen_object_member_credited(accessed: &FxHashSet<String>, name: &str) -> bool {
    accessed.contains(name)
        || accessed.contains(NAMESPACE_WHOLE_USE)
        || accessed.contains(VALUE_ESCAPE_USE)
        || accessed.contains(NamespaceMemberUseFact::FROZEN_OPAQUE)
}

/// Whether a frozen object map has sufficient positive evidence and no
/// disqualifying escapes or unknown member accesses to report unread keys.
pub(super) fn frozen_object_can_report(
    accessed: Option<&FxHashSet<String>>,
    members: &[MemberInfo],
) -> bool {
    let Some(accessed) = accessed else {
        return false;
    };
    if accessed.contains(NAMESPACE_WHOLE_USE)
        || accessed.contains(VALUE_ESCAPE_USE)
        || accessed.contains(NamespaceMemberUseFact::FROZEN_OPAQUE)
    {
        return false;
    }
    let declared: FxHashSet<&str> = members
        .iter()
        .filter(|member| member.kind == MemberKind::FrozenObjectMember)
        .map(|member| member.name.as_str())
        .collect();
    if !declared.iter().any(|key| accessed.contains(*key)) {
        return false;
    }
    !accessed.iter().any(|entry| {
        if matches!(
            entry.as_str(),
            NAMESPACE_WHOLE_USE
                | VALUE_ESCAPE_USE
                | NamespaceMemberUseFact::FROZEN_OPAQUE
                | NamespaceMemberUseFact::ENUM_VALUES
                | NamespaceMemberUseFact::MODULE_TYPE_QUERY
        ) {
            return false;
        }
        let root = entry.split('.').next().unwrap_or(entry.as_str());
        !declared.contains(root)
    })
}

/// Whether a use of the class value credits `member`. Code that receives
/// the class value can read each static member. Only an instance or
/// `Class.prototype.member` reads an instance member, so an escape does not
/// credit it.
pub(super) fn class_member_credited_by_value_use(
    accessed: &FxHashSet<String>,
    member: &MemberInfo,
) -> bool {
    if member.is_static {
        return accessed.contains(VALUE_ESCAPE_USE);
    }
    accessed.contains(&format!("{PROTOTYPE_SEGMENT}.{}", member.name))
}

/// A read `holder.key.prototype.member` or `holder[name].prototype.member`
/// that the namespace credit recorded on the export of a holder.
struct HolderRead<'a> {
    /// The key, or [`NamespaceMemberUseFact::ANY_KEY`] for a computed key
    /// that can select each value. A string-literal key `'[]'` reads as
    /// [`NamespaceMemberUseFact::ANY_KEY`] too.
    key: &'a str,
    member: &'a str,
}

impl<'a> HolderRead<'a> {
    fn parse(credited: &'a str) -> Option<Self> {
        let mut segments = credited.split('.');
        let (Some(key), Some(PROTOTYPE_SEGMENT), Some(member), None) = (
            segments.next(),
            segments.next(),
            segments.next(),
            segments.next(),
        ) else {
            return None;
        };
        Some(Self { key, member })
    }

    fn selects(&self, key: &str) -> bool {
        self.key == key || self.key == NamespaceMemberUseFact::ANY_KEY
    }
}

/// Credit the instance member reads through an exported object holder on
/// the values of the holder: `transports[name].prototype.handlesUpgrades` in
/// one module, `export default { websocket: WebSocket }` in another. The
/// pass follows one hop: from the holder export (also behind re-exports) to
/// the value binding of each key that the read can select.
pub(super) fn credit_holder_prototype_reads(
    graph: &ModuleGraph,
    indexes: &MemberPassIndexes<'_>,
    accessed_members: &mut FxHashMap<ExportKey, FxHashSet<String>>,
) {
    let holder_facts = &indexes.facts.holder_values;
    if holder_facts.is_empty() {
        return;
    }
    let holder_keys: FxHashSet<ExportKey> = holder_facts
        .iter()
        .map(|(resolved, fact)| ExportKey::new(resolved.file_id, fact.export_name.clone()))
        .collect();

    // A consumer can import the holder through a re-export, so the read can
    // sit on another key than the holder export.
    let mut reads_by_holder: FxHashMap<ExportKey, Vec<(String, String)>> = FxHashMap::default();
    for (key, credited) in accessed_members.iter() {
        let reads: Vec<HolderRead<'_>> = credited
            .iter()
            .filter_map(|credit| HolderRead::parse(credit))
            .collect();
        if reads.is_empty() {
            continue;
        }
        for origin in export_key_with_origins(graph, key) {
            if holder_keys.contains(&origin) {
                reads_by_holder.entry(origin).or_default().extend(
                    reads
                        .iter()
                        .map(|read| (read.key.to_string(), read.member.to_string())),
                );
            }
        }
    }

    for (resolved, fact) in holder_facts {
        let Some(reads) =
            reads_by_holder.get(&ExportKey::new(resolved.file_id, fact.export_name.clone()))
        else {
            continue;
        };
        let members: Vec<&str> = reads
            .iter()
            .filter(|(key, member)| HolderRead { key, member }.selects(&fact.key))
            .map(|(_, member)| member.as_str())
            .collect();
        if members.is_empty() {
            continue;
        }
        for (value_key, path) in holder_value_targets(graph, resolved, indexes, fact) {
            let credited = accessed_members.entry(value_key).or_default();
            for member in &members {
                let read = format!("{PROTOTYPE_SEGMENT}.{member}");
                credited.insert(if path.is_empty() {
                    read
                } else {
                    format!("{path}.{read}")
                });
            }
        }
    }
}

/// The export keys of the value of a holder, each with the member path that
/// remains below the export: the binding itself (`{ ws: Socket }`), or an
/// export of a namespace import (`{ ws: ns.Socket }`). Re-exports resolve to
/// their origins.
fn holder_value_targets<'f>(
    graph: &ModuleGraph,
    resolved: &ResolvedModule,
    indexes: &MemberPassIndexes<'_>,
    fact: &'f HolderValueFact,
) -> Vec<(ExportKey, &'f str)> {
    let direct: Vec<(ExportKey, &str)> = if let Some(keys) = indexes
        .local_keys(resolved.file_id)
        .get(fact.object.as_str())
    {
        keys.iter()
            .map(|key| (key.clone(), fact.path.as_str()))
            .collect()
    } else {
        let (export_name, rest) = fact
            .path
            .split_once('.')
            .unwrap_or((fact.path.as_str(), ""));
        if export_name.is_empty() {
            return Vec::new();
        }
        namespace_import_targets(resolved, &fact.object)
            .map(|file_id| (ExportKey::new(file_id, export_name.to_string()), rest))
            .collect()
    };
    direct
        .into_iter()
        .flat_map(|(key, path)| {
            export_key_with_origins(graph, &key)
                .into_iter()
                .map(move |origin| (origin, path))
        })
        .collect()
}

/// Project files that an inline import type `import("./x").N.a` names. The
/// semantic pass keys such a use by its source, not by a local binding.
fn import_type_targets<'r>(
    resolved: &'r ResolvedModule,
    object: &'r str,
) -> impl Iterator<Item = FileId> + 'r {
    let is_import_type_key = object.starts_with("import(");
    resolved
        .all_resolved_imports()
        .filter(move |import| {
            is_import_type_key
                && import.info.local_name().is_empty()
                && import.info.is_type_only
                && NamespaceMemberUseFact::import_type_object(&import.info.source) == object
        })
        .filter_map(|import| import.target.internal_file_id())
}

/// Add `markers` to each export with members of the target modules, also
/// behind their re-exports. Code that holds a whole module object can read
/// every one of these exports.
fn credit_whole_modules(
    graph: &ModuleGraph,
    files: &[FileId],
    markers: &[&str],
    accessed_members: &mut FxHashMap<ExportKey, FxHashSet<String>>,
) {
    let mut pending = files.to_vec();
    let mut visited: FxHashSet<FileId> = FxHashSet::default();
    while let Some(file_id) = pending.pop() {
        if !visited.insert(file_id) {
            continue;
        }
        let Some(module) = graph.module(file_id) else {
            continue;
        };
        for export in &module.exports {
            if !export.members().is_empty() {
                credit_export(
                    accessed_members,
                    ExportKey::new(file_id, export.name.to_string()),
                    markers,
                );
            }
        }
        for edge in &module.re_exports {
            if edge.imports_star() {
                pending.push(edge.source_file);
            } else {
                credit_export(
                    accessed_members,
                    ExportKey::new(edge.source_file, edge.imported_name(graph).to_owned()),
                    markers,
                );
            }
        }
    }
}

fn credit_namespace_path(credited: &mut FxHashSet<String>, path: &str, whole: bool) {
    for (index, _) in path.match_indices('.') {
        credited.insert(path[..index].to_string());
    }
    if !path.is_empty() {
        credited.insert(path.to_string());
    }
    if whole {
        credited.insert(if path.is_empty() {
            NAMESPACE_WHOLE_USE.to_string()
        } else {
            format!("{path}.{NAMESPACE_WHOLE_USE}")
        });
    }
}
