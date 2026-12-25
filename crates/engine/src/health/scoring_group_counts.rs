use super::super::subset_filter::SubsetFilter;
use super::AnalysisCountsSnapshot;
use crate::vital_signs::AnalysisCounts;
use rustc_hash::{FxHashMap, FxHashSet};
use std::path::Path;

impl AnalysisCountsSnapshot {
    /// Partition analysis counts across all groups in one pass over each
    /// snapshot list.
    ///
    /// Matches [`Self::counts_for`] for every group bucket: a cycle counts once
    /// per group that owns at least one cycle member, and an unused dependency
    /// counts for each group that owns at least one file under the dependency's
    /// workspace directory.
    pub(crate) fn counts_by_group(
        &self,
        path_to_group: &FxHashMap<&Path, usize>,
        group_count: usize,
        defaults: &AnalysisCounts,
    ) -> Vec<AnalysisCounts> {
        let mut out = vec![
            AnalysisCounts {
                total_exports: 0,
                dead_files: 0,
                dead_exports: 0,
                unused_deps: 0,
                circular_deps: 0,
                total_deps: defaults.total_deps,
            };
            group_count
        ];
        if group_count == 0 {
            return out;
        }
        for path in &self.unused_file_paths {
            if let Some(&group_idx) = path_to_group.get(path.as_path()) {
                out[group_idx].dead_files += 1;
            }
        }
        for path in &self.unused_export_paths {
            if let Some(&group_idx) = path_to_group.get(path.as_path()) {
                out[group_idx].dead_exports += 1;
            }
        }
        for (path, &count) in &self.module_export_counts {
            if let Some(&group_idx) = path_to_group.get(path.as_path()) {
                out[group_idx].total_exports += count;
            }
        }
        count_cycle_groups(&self.circular_dep_groups, path_to_group, &mut out);
        count_unused_dep_groups(&self.unused_dep_package_paths, path_to_group, &mut out);
        out
    }
}

fn count_cycle_groups(
    cycles: &[Vec<std::path::PathBuf>],
    path_to_group: &FxHashMap<&Path, usize>,
    out: &mut [AnalysisCounts],
) {
    let mut cycle_groups: Vec<usize> = Vec::new();
    for cycle in cycles {
        cycle_groups.clear();
        for path in cycle {
            if let Some(&group_idx) = path_to_group.get(path.as_path()) {
                cycle_groups.push(group_idx);
            }
        }
        cycle_groups.sort_unstable();
        cycle_groups.dedup();
        for &group_idx in &cycle_groups {
            out[group_idx].circular_deps += 1;
        }
    }
}

fn count_unused_dep_groups(
    dep_package_paths: &[std::path::PathBuf],
    path_to_group: &FxHashMap<&Path, usize>,
    out: &mut [AnalysisCounts],
) {
    if dep_package_paths.is_empty() {
        return;
    }
    let dep_roots: FxHashSet<&Path> = dep_package_paths
        .iter()
        .filter_map(|dep_path| dep_path.parent())
        .collect();
    if dep_roots.is_empty() {
        return;
    }
    let groups_by_root = index_groups_by_workspace_root(path_to_group, &dep_roots);
    for dep_path in dep_package_paths {
        let Some(workspace_root) = dep_path.parent() else {
            continue;
        };
        let Some(groups) = groups_by_root.get(workspace_root) else {
            continue;
        };
        for &group_idx in groups {
            out[group_idx].unused_deps += 1;
        }
    }
}

fn index_groups_by_workspace_root<'a>(
    path_to_group: &FxHashMap<&'a Path, usize>,
    dep_roots: &FxHashSet<&'a Path>,
) -> FxHashMap<&'a Path, FxHashSet<usize>> {
    let mut groups_by_root: FxHashMap<&'a Path, FxHashSet<usize>> = FxHashMap::default();
    for (&path, &group_idx) in path_to_group {
        for ancestor in path.ancestors() {
            if dep_roots.contains(ancestor) {
                groups_by_root
                    .entry(ancestor)
                    .or_default()
                    .insert(group_idx);
            }
        }
    }
    groups_by_root
}

/// Return true when an unused dependency's `package.json` path belongs to
/// the subset.
///
/// For [`SubsetFilter::Paths`] the dep's containing workspace
/// (its `package.json` parent directory) is considered in scope when at
/// least one source file in the subset lives under that directory.
pub(super) fn dep_in_subset(subset: &SubsetFilter<'_>, dep_path: &Path) -> bool {
    match subset {
        SubsetFilter::Full => true,
        SubsetFilter::Paths(set) => {
            let Some(workspace_root) = dep_path.parent() else {
                return false;
            };
            set.iter().any(|p| p.starts_with(workspace_root))
        }
    }
}
