//! The heritage names of the project ancestors of each class. A scoped
//! `usedClassMembers` rule matches these names as well as the direct heritage
//! clause of the class (issue #5576).

use super::*;

/// The `extends` and `implements` names above the direct heritage clause of a
/// class: the clauses of its unexported local base classes and of each project
/// ancestor class.
#[derive(Debug, Default)]
pub(super) struct AncestorHeritage {
    extends: Vec<String>,
    implements: Vec<String>,
}

impl AncestorHeritage {
    fn is_empty(&self) -> bool {
        self.extends.is_empty() && self.implements.is_empty()
    }

    fn add_local_bases(&mut self, heritage: &fallow_types::extract::ClassHeritageInfo) {
        self.extends
            .extend(heritage.local_base_extends.iter().cloned());
        self.implements
            .extend(heritage.local_base_implements.iter().cloned());
    }

    fn add_class(&mut self, heritage: &fallow_types::extract::ClassHeritageInfo) {
        self.extends.extend(heritage.super_class.iter().cloned());
        self.implements.extend(heritage.implements.iter().cloned());
        self.add_local_bases(heritage);
    }
}

/// Whether a scoped rule matches the direct heritage clause of a class or the
/// heritage of one of its project ancestors. Each constraint of the rule can
/// match on a different level of the chain.
pub(super) fn rule_matches_class_heritage(
    rule: &ScopedUsedClassMemberRule,
    super_class: Option<&str>,
    implemented_interfaces: &[String],
    ancestors: Option<&AncestorHeritage>,
) -> bool {
    let extends_matches = rule.extends.as_deref().is_none_or(|expected| {
        super_class == Some(expected)
            || ancestors.is_some_and(|ancestors| ancestors.extends.iter().any(|n| n == expected))
    });
    let implements_matches = rule.implements.as_deref().is_none_or(|expected| {
        implemented_interfaces.iter().any(|n| n == expected)
            || ancestors.is_some_and(|ancestors| ancestors.implements.iter().any(|n| n == expected))
    });
    extends_matches && implements_matches
}

/// Build the ancestor heritage of each class that has one. The walk follows
/// project classes only: an `extends` target that does not resolve to a
/// project class ends the chain, and a cycle stops the walk.
pub(super) fn build_ancestor_heritage(
    graph: &ModuleGraph,
    modules: &[ModuleInfo],
    indexes: &MemberPassIndexes<'_>,
    parent_to_children: &FxHashMap<ExportKey, Vec<ExportKey>>,
) -> FxHashMap<ExportKey, AncestorHeritage> {
    let mut heritage_by_key: HeritageByKey<'_> = FxHashMap::default();
    for module in modules {
        for heritage in &module.class_heritage {
            heritage_by_key.insert(
                ExportKey::new(module.file_id, heritage.export_name.clone()),
                heritage,
            );
        }
    }
    if heritage_by_key.is_empty() {
        return FxHashMap::default();
    }

    let root_parents = extends_root_parents(graph, modules, indexes);
    let parents_by_child = invert_parent_edges(parent_to_children, &root_parents);

    heritage_by_key
        .iter()
        .filter_map(|(key, heritage)| {
            let ancestors = collect_ancestors(key, heritage, &heritage_by_key, &parents_by_child);
            (!ancestors.is_empty()).then(|| (key.clone(), ancestors))
        })
        .collect()
}

/// The project base classes of each class. See [`invert_parent_edges`].
pub(super) fn project_parents(
    graph: &ModuleGraph,
    modules: &[ModuleInfo],
    indexes: &MemberPassIndexes<'_>,
    parent_to_children: &FxHashMap<ExportKey, Vec<ExportKey>>,
) -> FxHashMap<ExportKey, Vec<ExportKey>> {
    let root_parents = extends_root_parents(graph, modules, indexes);
    invert_parent_edges(parent_to_children, &root_parents)
        .into_iter()
        .map(|(child, parents)| (child.clone(), parents.into_iter().cloned().collect()))
        .collect()
}

type HeritageByKey<'a> = FxHashMap<ExportKey, &'a fallow_types::extract::ClassHeritageInfo>;

/// The resolved parent classes of each class: the `parent_to_children` edges
/// in reverse, plus the parents that an `extends_root` resolves to.
fn invert_parent_edges<'a>(
    parent_to_children: &'a FxHashMap<ExportKey, Vec<ExportKey>>,
    root_parents: &'a FxHashMap<ExportKey, Vec<ExportKey>>,
) -> FxHashMap<&'a ExportKey, Vec<&'a ExportKey>> {
    let mut parents_by_child: FxHashMap<&ExportKey, Vec<&ExportKey>> = FxHashMap::default();
    for (parent, children) in parent_to_children {
        for child in children {
            parents_by_child.entry(child).or_default().push(parent);
        }
    }
    for (child, parents) in root_parents {
        let entry = parents_by_child.entry(child).or_default();
        for parent in parents {
            if !entry.contains(&parent) {
                entry.push(parent);
            }
        }
    }
    parents_by_child
}

/// Walk up the resolved parents of one class and collect their heritage
/// names. The `visited` set stops a cycle.
fn collect_ancestors(
    key: &ExportKey,
    heritage: &fallow_types::extract::ClassHeritageInfo,
    heritage_by_key: &HeritageByKey<'_>,
    parents_by_child: &FxHashMap<&ExportKey, Vec<&ExportKey>>,
) -> AncestorHeritage {
    let mut ancestors = AncestorHeritage::default();
    ancestors.add_local_bases(heritage);
    let Some(parents) = parents_by_child.get(key) else {
        return ancestors;
    };

    let mut visited: FxHashSet<&ExportKey> = FxHashSet::default();
    visited.insert(key);
    let mut stack: Vec<&ExportKey> = parents.clone();
    while let Some(parent) = stack.pop() {
        if !visited.insert(parent) {
            continue;
        }
        if let Some(parent_heritage) = heritage_by_key.get(parent) {
            ancestors.add_class(parent_heritage);
        }
        if let Some(grandparents) = parents_by_child.get(parent) {
            stack.extend(grandparents.iter().copied());
        }
    }
    ancestors
}

/// The project class that each `extends_root` resolves to. An exported class
/// whose base the file declares but does not export has no entry in
/// `parent_to_children`, because the unexported base has no export key.
fn extends_root_parents(
    graph: &ModuleGraph,
    modules: &[ModuleInfo],
    indexes: &MemberPassIndexes<'_>,
) -> FxHashMap<ExportKey, Vec<ExportKey>> {
    let mut parents: FxHashMap<ExportKey, Vec<ExportKey>> = FxHashMap::default();
    for module in modules {
        for heritage in &module.class_heritage {
            let Some(root) = heritage.extends_root.as_deref() else {
                continue;
            };
            let Some(seed_keys) = indexes.local_keys(module.file_id).get(root) else {
                continue;
            };
            let child = ExportKey::new(module.file_id, heritage.export_name.clone());
            for seed_key in seed_keys {
                for parent in export_key_with_origins(graph, seed_key) {
                    let entry = parents.entry(child.clone()).or_default();
                    if !entry.contains(&parent) {
                        entry.push(parent);
                    }
                }
            }
        }
    }
    parents
}
