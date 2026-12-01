//! Export names of one module that name the same local class.
//!
//! `export class Widget {}` together with `export default Widget` gives two
//! exports, and the extractor copies the class members to each of them. One
//! class declaration has one set of members. The member pass therefore treats
//! the names as one class: a use through one name credits every name, and the
//! pass reports each unused member once (issue #5618). The report uses the
//! first name that the scan checks, and a named export comes before `default`.

use super::*;

pub(super) struct ClassExportAliases {
    /// The export keys of each class with more than one export name, with
    /// the named exports before `default`.
    groups: Vec<Vec<ExportKey>>,
    /// The index in `groups` of each grouped key.
    group_of: FxHashMap<ExportKey, usize>,
}

fn has_class_members(export: &crate::extract::ExportInfo) -> bool {
    export.members.iter().any(|member| {
        matches!(
            member.kind,
            MemberKind::ClassMethod | MemberKind::ClassProperty
        )
    })
}

impl ClassExportAliases {
    pub(super) fn build(resolved_modules: &[ResolvedModule]) -> Self {
        let mut groups: Vec<Vec<ExportKey>> = Vec::new();
        let mut group_of = FxHashMap::default();
        for resolved in resolved_modules {
            let mut by_local: FxHashMap<&str, Vec<&crate::extract::ExportInfo>> =
                FxHashMap::default();
            for export in resolved.exports.iter() {
                if export.is_type_only || !has_class_members(export) {
                    continue;
                }
                if let Some(local_name) = export.local_name.as_deref() {
                    by_local.entry(local_name).or_default().push(export);
                }
            }
            for mut exports in by_local.into_values() {
                if exports.len() < 2 {
                    continue;
                }
                exports.sort_by_key(|export| export.name.matches_str("default"));
                let keys: Vec<ExportKey> = exports
                    .iter()
                    .map(|export| ExportKey::new(resolved.file_id, export.name.to_string()))
                    .collect();
                for key in &keys {
                    group_of.insert(key.clone(), groups.len());
                }
                groups.push(keys);
            }
        }
        Self { groups, group_of }
    }

    /// Whether the report of the class of `key` uses another name. The
    /// report uses the first name of the group that `is_scanned` accepts, so
    /// a class that only its default export makes used keeps its findings.
    fn reports_under_other_name(
        &self,
        key: &ExportKey,
        is_scanned: impl Fn(&ExportKey) -> bool,
    ) -> bool {
        self.group_of.get(key).is_some_and(|&index| {
            self.groups[index]
                .iter()
                .find(|candidate| is_scanned(candidate))
                .is_some_and(|reported| reported != key)
        })
    }

    /// Give every name of a class the member accesses of all its names.
    pub(super) fn unify_accesses(&self, accessed: &mut FxHashMap<ExportKey, FxHashSet<String>>) {
        for keys in &self.groups {
            let union: FxHashSet<String> = keys
                .iter()
                .filter_map(|key| accessed.get(key))
                .flatten()
                .cloned()
                .collect();
            if union.is_empty() {
                continue;
            }
            for key in keys {
                accessed
                    .entry(key.clone())
                    .or_default()
                    .extend(union.iter().cloned());
            }
        }
    }

    /// Put every name of a class in `keys` when one of its names is there.
    pub(super) fn unify_keys(&self, keys: &mut FxHashSet<ExportKey>) {
        for group in &self.groups {
            if group.iter().any(|key| keys.contains(key)) {
                keys.extend(group.iter().cloned());
            }
        }
    }
}

impl MemberReportContext<'_, '_> {
    /// Whether the members of the class of `export_key` are reported under
    /// another export name of the same class.
    pub(super) fn reported_under_other_alias(
        &self,
        module: &crate::graph::ModuleNode,
        export_key: &ExportKey,
        store_only_scan: bool,
    ) -> bool {
        let is_scanned = |key: &ExportKey| {
            module.exports.iter().any(|export| {
                export.name.matches_str(&key.export_name)
                    && !self.export_member_scan_skipped(
                        module,
                        export,
                        &key.export_name,
                        store_only_scan,
                    )
            })
        };
        self.prepared
            .class_aliases
            .reports_under_other_name(export_key, is_scanned)
    }
}
