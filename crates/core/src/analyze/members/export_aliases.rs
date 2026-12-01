//! Export names of one module that name the same local class.
//!
//! `export class Widget {}` together with `export default Widget` gives two
//! exports, and the extractor copies the class members to each of them. One
//! class declaration has one set of members. The member pass therefore treats
//! the names as one class: a use through one name credits every name, and the
//! pass reports each unused member once, under the first named export
//! (issue #5618).

use super::*;

pub(super) struct ClassExportAliases {
    /// The export keys of each class with more than one export name. The
    /// first key of a group is the name that the report uses.
    groups: Vec<Vec<ExportKey>>,
    /// Every key of a group except the first.
    secondary: FxHashSet<ExportKey>,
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
        let mut groups = Vec::new();
        let mut secondary = FxHashSet::default();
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
                if let Some(named) = exports
                    .iter()
                    .position(|export| !export.name.matches_str("default"))
                {
                    exports.swap(0, named);
                }
                let keys: Vec<ExportKey> = exports
                    .iter()
                    .map(|export| ExportKey::new(resolved.file_id, export.name.to_string()))
                    .collect();
                secondary.extend(keys[1..].iter().cloned());
                groups.push(keys);
            }
        }
        Self { groups, secondary }
    }

    /// Whether `key` is a second name of a class. The pass reports the
    /// members of the class under its first name only.
    pub(super) fn is_secondary(&self, key: &ExportKey) -> bool {
        self.secondary.contains(key)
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
