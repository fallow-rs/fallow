//! The modules that read an enum member.
//!
//! The production fix safety scan asks which test-side files read a member
//! that production code does not read. The credit rules are the rules of the
//! unused-member check, applied to one reading module at a time, so the scan
//! can name the reader.

use std::collections::VecDeque;

use super::*;

/// One enum member of an exported enum.
pub struct EnumMemberTarget<'a> {
    /// The file that declares the enum.
    pub file_id: FileId,
    /// An export name of the enum.
    pub export_name: &'a str,
    /// The name of the member.
    pub member_name: &'a str,
}

/// The modules that `is_reader` accepts and that read each target, sorted by
/// file ID, in the order of `targets`.
///
/// A read of the whole enum, such as `Object.values(Kind)`, reads each member.
/// A read through one export name of an enum counts for each of its names.
#[must_use]
pub fn enum_member_readers(
    graph: &ModuleGraph,
    resolved_modules: &[ResolvedModule],
    is_reader: impl Fn(FileId) -> bool + Sync,
    targets: &[EnumMemberTarget<'_>],
) -> Vec<Vec<FileId>> {
    let mut targets_by_file: FxHashMap<FileId, Vec<usize>> = FxHashMap::default();
    for (index, target) in targets.iter().enumerate() {
        targets_by_file
            .entry(target.file_id)
            .or_default()
            .push(index);
    }
    let modules: FxHashMap<FileId, &ResolvedModule> = resolved_modules
        .iter()
        .map(|module| (module.file_id, module))
        .collect();
    let target_keys: Vec<Vec<ExportKey>> = targets
        .iter()
        .map(|target| enum_export_keys(modules.get(&target.file_id).copied(), target))
        .collect();
    let sources = files_that_forward(graph, targets_by_file.keys().copied());
    let reads: Vec<(FileId, Vec<usize>)> = resolved_modules
        .par_iter()
        .filter(|module| is_reader(module.file_id))
        .filter_map(|reader| {
            let reached = reached_sources(graph, reader.file_id, &sources);
            if reached.is_empty() {
                return None;
            }
            let read_modules: Vec<&ResolvedModule> = reached
                .iter()
                .filter(|file_id| **file_id != reader.file_id)
                .filter_map(|file_id| modules.get(file_id).copied())
                .chain(std::iter::once(reader))
                .collect();
            let reads = EnumReads::collect(graph, &read_modules);
            let indexes = reached
                .iter()
                .filter_map(|file_id| targets_by_file.get(file_id))
                .flatten()
                .copied()
                .filter(|&index| reads.credit(&target_keys[index], targets[index].member_name))
                .collect();
            Some((reader.file_id, indexes))
        })
        .collect();

    let mut found = vec![Vec::new(); targets.len()];
    for (reader, indexes) in reads {
        for index in indexes {
            found[index].push(reader);
        }
    }
    for files in &mut found {
        files.sort_unstable_by_key(|file_id| file_id.0);
    }
    found
}

/// The keys of each export name of the enum that `target` names.
fn enum_export_keys(
    declaring: Option<&ResolvedModule>,
    target: &EnumMemberTarget<'_>,
) -> Vec<ExportKey> {
    let exports = declaring.map_or(&[][..], |module| &module.exports);
    let local_name = exports
        .iter()
        .find(|export| export.name.matches_str(target.export_name))
        .and_then(crate::extract::ExportInfo::local_name);
    let mut keys = vec![ExportKey::new(target.file_id, target.export_name)];
    for export in exports {
        if local_name.is_some() && export.local_name() == local_name {
            push_export_key(
                &mut keys,
                ExportKey::new(target.file_id, export.name.to_string()),
            );
        }
    }
    keys
}

/// `files` and each module that forwards their exports through a re-export.
fn files_that_forward(
    graph: &ModuleGraph,
    files: impl Iterator<Item = FileId>,
) -> FxHashSet<FileId> {
    let mut forwarded_by: FxHashMap<FileId, Vec<FileId>> = FxHashMap::default();
    for module in graph.modules() {
        for edge in &module.re_exports {
            forwarded_by
                .entry(edge.source_file)
                .or_default()
                .push(module.file_id);
        }
    }
    let mut queue: VecDeque<FileId> = files.collect();
    let mut reached: FxHashSet<FileId> = queue.iter().copied().collect();
    while let Some(file_id) = queue.pop_front() {
        for &barrel in forwarded_by.get(&file_id).into_iter().flatten() {
            if reached.insert(barrel) {
                queue.push_back(barrel);
            }
        }
    }
    reached
}

/// The modules of `sources` that `reader` imports, and the modules that those
/// modules re-export from.
fn reached_sources(
    graph: &ModuleGraph,
    reader: FileId,
    sources: &FxHashSet<FileId>,
) -> FxHashSet<FileId> {
    let mut reached = FxHashSet::default();
    let mut pending = graph.edges_for(reader);
    while let Some(file_id) = pending.pop() {
        if !sources.contains(&file_id) || !reached.insert(file_id) {
            continue;
        }
        if let Some(module) = graph.module(file_id) {
            pending.extend(module.re_exports.iter().map(|edge| edge.source_file));
        }
    }
    reached
}

struct EnumReads {
    members: FxHashMap<ExportKey, FxHashSet<String>>,
    whole: FxHashSet<ExportKey>,
}

impl EnumReads {
    fn collect(graph: &ModuleGraph, modules: &[&ResolvedModule]) -> Self {
        let indexes = MemberPassIndexes::build(modules);
        let MemberAccessCollections {
            accessed_members: mut members,
            whole_object_used_exports: mut whole,
            ..
        } = collect_direct_member_accesses(graph, modules, &indexes);
        credit_class_field_enums(&indexes, &mut whole);
        propagate_accesses_through_re_exports(graph, &mut members);
        propagate_whole_object_through_re_exports(graph, &mut whole);
        Self { members, whole }
    }

    fn credit(&self, keys: &[ExportKey], member_name: &str) -> bool {
        keys.iter().any(|key| {
            self.whole.contains(key)
                || self
                    .members
                    .get(key)
                    .is_some_and(|accessed| enum_member_credited(accessed, member_name))
        })
    }
}

/// Count an enum that a class field holds (`kinds = Kind`) as a read of the
/// whole enum. The unused-member check follows the reads of the field through
/// `this` and the component template only. A removal needs proof for each
/// other read too, such as `new Box().kinds`.
fn credit_class_field_enums(indexes: &MemberPassIndexes<'_>, whole: &mut FxHashSet<ExportKey>) {
    for &(resolved, namespace_use) in &indexes.facts.namespace_member_uses {
        if namespace_use.class_field && namespace_use.whole && namespace_use.path.is_empty() {
            whole.extend(
                indexes
                    .local_keys(resolved.file_id)
                    .get(namespace_use.object.as_str())
                    .into_iter()
                    .flatten()
                    .cloned(),
            );
        }
    }
}
