//! Bounds checks of a module graph that a cache file supplies.

use fallow_types::discover::FileId;

use super::ModuleGraph;
use super::types::ReferencePathNode;

// Serde derives the wire format on ModuleGraph. The decoder checks offsets
// and provenance before a caller can index the graph. File identity belongs
// to the reuse check because a new file order can still reuse resolver data.
impl serde::Serialize for ModuleGraph {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Self::serialize(self, serializer)
    }
}

impl<'de> serde::Deserialize<'de> for ModuleGraph {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let graph = Self::deserialize(deserializer)?;
        if !graph.has_valid_module_storage() {
            return Err(serde::de::Error::custom("invalid module graph"));
        }
        Ok(graph)
    }
}

impl ModuleGraph {
    fn has_valid_module_storage(&self) -> bool {
        let mut next = 0;
        self.modules.iter().all(|module| {
            let range = module.edge_range();
            if range.start != next || range.start > range.end || range.end > self.edges.len() {
                return false;
            }
            next = range.end;
            module.re_exports.iter().all(|edge| {
                self.edges.arena.contains(edge.imported_name)
                    && self.edges.arena.contains(edge.exported_name)
            }) && module
                .exports
                .iter()
                .all(|export| export.has_valid_extras(self.reference_paths.len()))
        })
    }

    /// True when every `FileId`, edge range and reference path id of the
    /// graph is in bounds, and each re-export cycle names its members by the
    /// paths of their modules. A graph that a cache file supplies can break
    /// these invariants, and the detectors index with them without a check.
    #[must_use]
    pub(crate) fn has_valid_structure(&self) -> bool {
        let module_count = self.modules.len();
        let in_range = |id: &FileId| (id.0 as usize) < module_count;
        let path_count = self.reference_paths.len();
        let path_in_range = |index: usize| index < path_count;
        let modules_valid = self.modules.iter().enumerate().all(|(index, module)| {
            module.file_id.0 as usize == index
                && module
                    .re_exports
                    .iter()
                    .all(|edge| in_range(&edge.source_file))
                && module.exports.iter().all(|export| {
                    export
                        .references
                        .iter()
                        .all(|reference| in_range(&reference.from_file))
                })
        });
        let paths_valid = self.reference_paths.iter().all(|node| {
            node.parent()
                .is_none_or(|parent| path_in_range(parent.index()))
                && match node {
                    ReferencePathNode::Hop { target, .. } => in_range(target),
                    ReferencePathNode::Route { graph, .. } => {
                        (graph.0 as usize) < self.reference_routes.graphs.len()
                    }
                }
        });
        let usage_valid = [
            &self.package_usage,
            &self.type_only_package_usage,
            &self.asset_package_usage,
        ]
        .into_iter()
        .flat_map(|usage| usage.values().flatten())
        .all(in_range);
        let cycles_valid = self.re_export_cycles.iter().all(|cycle| {
            cycle.files.len() == cycle.file_ids.len()
                && cycle.file_ids.iter().zip(&cycle.files).all(|(id, path)| {
                    self.modules
                        .get(id.0 as usize)
                        .is_some_and(|module| module.path == *path)
                })
        });
        let escapes_valid = self
            .namespace_escapes
            .iter()
            .all(|escape| in_range(&escape.consumer) && in_range(&escape.target));
        modules_valid
            && self.has_valid_module_storage()
            && self
                .modules
                .last()
                .map_or(0, |module| module.edge_range().end)
                == self.edges.len()
            && self
                .statement_spans
                .iter()
                .all(|entry| in_range(&entry.file))
            && self
                .statement_spans
                .is_sorted_by_key(|entry| (entry.file.0, entry.span.start))
            && paths_valid
            && usage_valid
            && cycles_valid
            && escapes_valid
            && self.eager_package_imports.keys().all(in_range)
            && self.external_files.keys().all(in_range)
            && self
                .edges
                .headers
                .iter()
                .all(|edge| in_range(&edge.source) && in_range(&edge.target))
            && self.reverse_deps.is_valid(module_count, self.edges.len())
            && self
                .entry_points
                .iter()
                .chain(&self.runtime_entry_points)
                .chain(&self.test_entry_points)
                .chain(&self.support_entry_points)
                .chain(&self.ambient_script_entry_points)
                .all(in_range)
    }
}
