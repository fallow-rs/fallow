//! The test entry points that reach each file, with the replacement mask of
//! each entry point applied.

use rustc_hash::FxHashMap;

use fallow_types::discover::FileId;

use super::ModuleGraph;
use super::reachability::{ProfileWorklist, TestReachabilityProfile};

impl ModuleGraph {
    /// The test entry points that reach each file of `files`, sorted by id.
    ///
    /// Each test entry point has its own traversal with its own `vi.mock`
    /// replacement mask, so a test that replaces the file, or a module on
    /// each import path to it, does not reach it. The traversal is the same
    /// profiled pass that sets [`ModuleGraph::is_test_reachable`], with one
    /// profile for each test entry point. A file is test-reachable exactly
    /// when its list is not empty. When the profile count of the graph build
    /// exceeded its safety cap, the masks are off, as in that build.
    ///
    /// The query runs one pass over the graph for each 64 test entry points.
    #[must_use]
    pub fn test_entry_points_reaching(&self, files: &[FileId]) -> FxHashMap<FileId, Vec<FileId>> {
        let roots: Vec<FileId> = self.test_entry_points.iter().copied().collect();
        self.entry_points_reaching(&roots, files)
    }

    /// The entry points of `roots` that reach each file of `files`, with the
    /// same traversal as [`Self::test_entry_points_reaching`]. Only test
    /// entry points of `roots` count. The query runs one pass over the graph
    /// for each 64 roots.
    #[must_use]
    pub(super) fn entry_points_reaching(
        &self,
        roots: &[FileId],
        files: &[FileId],
    ) -> FxHashMap<FileId, Vec<FileId>> {
        let mut reaching: FxHashMap<FileId, Vec<FileId>> =
            files.iter().map(|&file| (file, Vec::new())).collect();
        let total_capacity = self.modules.len();
        let mut roots: Vec<FileId> = roots
            .iter()
            .copied()
            .filter(|root| {
                (root.0 as usize) < total_capacity && self.test_entry_points.contains(root)
            })
            .collect();
        if files.is_empty() || roots.is_empty() {
            return reaching;
        }
        roots.sort_unstable_by_key(|root| root.0);
        roots.dedup();
        let mut masks = self.test_reachability_index.root_masks();
        for batch in roots.chunks(u64::BITS as usize) {
            let profiles: Vec<TestReachabilityProfile> = batch
                .iter()
                .map(|&root| TestReachabilityProfile {
                    masked_targets: masks.remove(&root).unwrap_or_default(),
                    roots: vec![root],
                })
                .collect();
            let (_, index, _) = ProfileWorklist::new(&profiles, total_capacity).run(self);
            for (&file, entries) in &mut reaching {
                let Some(&word) = index
                    .profiles_for(&index.reachable_profiles, file)
                    .and_then(|words| words.first())
                else {
                    continue;
                };
                entries.extend(
                    batch
                        .iter()
                        .enumerate()
                        .filter(|&(bit, _)| word & (1_u64 << bit) != 0)
                        .map(|(_, &root)| root),
                );
            }
        }
        reaching
    }
}
