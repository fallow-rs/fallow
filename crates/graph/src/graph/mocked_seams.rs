//! Import edges that no test runs with the real target.
//!
//! The query reads the test reachability index and adds no stored state. A
//! profile groups the test roots that share one replacement mask. The index
//! keeps, for each file, the profiles that reach it, and, for each replaced
//! module, the profiles that mask it.

use fallow_types::discover::FileId;
use fallow_types::extract::ModuleLoadMechanism;

use super::ModuleGraph;
use super::test_reach::TestMaskingState;

/// One direct import edge `importer -> collaborator` where every test root
/// that reaches the importer replaces the collaborator with a mock.
///
/// Each test that runs the importer then runs it against the mock, so no
/// test checks the importer with the real collaborator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MockedSeam {
    /// The module that holds the import.
    pub importer: FileId,
    /// The module that the import loads and that the tests mock.
    pub collaborator: FileId,
    /// Byte offset of the first import statement of the edge in the importer.
    pub import_start: u32,
    /// The test roots that reach the importer. Each of them mocks the
    /// collaborator. Sorted by id.
    pub mocking_tests: Vec<FileId>,
}

impl ModuleGraph {
    /// Find the import edges that tests run only against a mock.
    ///
    /// An edge `A -> B` counts when all of these are true:
    ///
    /// - `A` is not a test root, a test root reaches `A`, and every test
    ///   root that reaches `A`
    ///   replaces `B` with a closed-factory mock;
    /// - a test root reaches `B`, so `B` has tests of its own;
    /// - the edge loads `B` with an ES import that runs code in a test. A
    ///   replacement mock does not intercept `require()`, and the build
    ///   erases a type-only import.
    ///
    /// `importer_in_scope` selects the importers to check. The result is
    /// empty when no test root declares a closed-factory mock, and when the
    /// profile count passed its safety cap. A factory-less automock or a
    /// `doMock` call records no mask, so the mocked module stays reachable
    /// and the edge does not count.
    #[must_use]
    pub fn mocked_seams(&self, importer_in_scope: &dyn Fn(FileId) -> bool) -> Vec<MockedSeam> {
        if self.test_masking_state() != TestMaskingState::Active {
            return Vec::new();
        }
        let index = &self.test_reachability_index;
        let reach_of = |file| index.profiles_for(&index.reachable_profiles, file);
        let mut seams = Vec::new();
        for row in &index.masked_profiles {
            let collaborator = row.target;
            if !reach_of(collaborator).is_some_and(|words| words.iter().any(|&word| word != 0)) {
                continue;
            }
            for &importer in self.importers_of(collaborator) {
                if importer == collaborator
                    || self.test_entry_points.contains(&importer)
                    || !importer_in_scope(importer)
                {
                    continue;
                }
                let Some(importer_reach) = reach_of(importer) else {
                    continue;
                };
                let reached = importer_reach.iter().any(|&word| word != 0);
                let all_masked = importer_reach
                    .iter()
                    .zip(&row.profiles)
                    .all(|(&reach, &mask)| reach & !mask == 0);
                if !reached || !all_masked {
                    continue;
                }
                let Some(import_start) = self.maskable_edge_start(importer, collaborator) else {
                    continue;
                };
                seams.push(MockedSeam {
                    importer,
                    collaborator,
                    import_start,
                    mocking_tests: index.roots_of_profiles(importer_reach),
                });
            }
        }
        self.narrow_mocking_tests(&mut seams);
        seams.sort_unstable_by_key(|seam| (seam.importer.0, seam.collaborator.0));
        seams
    }

    /// Replace the roots of each seam with the test roots that reach the
    /// importer. A profile groups every root with the same mask, also roots
    /// that never reach the importer. Each root that reaches the importer is
    /// in a profile that reaches it, so it mocks the collaborator.
    fn narrow_mocking_tests(&self, seams: &mut [MockedSeam]) {
        if seams.is_empty() {
            return;
        }
        let roots: Vec<FileId> = seams
            .iter()
            .flat_map(|seam| seam.mocking_tests.iter().copied())
            .collect();
        let importers: Vec<FileId> = seams.iter().map(|seam| seam.importer).collect();
        let reaching = self.entry_points_reaching(&roots, &importers);
        for seam in seams.iter_mut() {
            seam.mocking_tests = reaching.get(&seam.importer).cloned().unwrap_or_default();
        }
    }

    /// The start offset of the first import statement on the edge
    /// `importer -> collaborator`, when a mask applies to that edge.
    ///
    /// A mask applies to an edge whose every symbol loads through ES modules
    /// and that runs target code in a test.
    fn maskable_edge_start(&self, importer: FileId, collaborator: FileId) -> Option<u32> {
        let node = self.modules.get(importer.0 as usize)?;
        let edge = self
            .edges
            .range(node.edge_range.clone())
            .find(|edge| edge.target == collaborator)?;
        let esm_only = edge
            .symbols
            .bindings
            .iter()
            .all(|symbol| !matches!(symbol.mechanism(), ModuleLoadMechanism::CommonJsRequire));
        if !esm_only || !edge.runs_target_code_in_tests() {
            return None;
        }
        // A type-only import has no runtime effect, and the graph stores an
        // empty span for a symbol of a re-export, so both are not the line
        // that loads the module.
        let import_start = edge
            .symbols
            .iter()
            .filter(|symbol| !symbol.is_type_only && !symbol.import_span.is_empty())
            .map(|symbol| symbol.import_span.start)
            .min();
        let re_export_start = || {
            node.re_exports
                .iter()
                .filter(|re_export| {
                    re_export.source_file == collaborator
                        && !re_export.is_type_only
                        && !re_export.span.is_empty()
                })
                .map(|re_export| re_export.span.start)
                .min()
        };
        Some(import_start.or_else(re_export_start).unwrap_or(0))
    }
}

impl super::TestReachabilityIndex {
    /// The test roots of every profile whose bit is set in `words`, sorted
    /// by id.
    fn roots_of_profiles(&self, words: &[u64]) -> Vec<FileId> {
        let mut roots: Vec<FileId> = self
            .profile_roots
            .iter()
            .enumerate()
            .filter(|(profile, _)| {
                words
                    .get(profile / u64::BITS as usize)
                    .is_some_and(|word| word & (1_u64 << (profile % u64::BITS as usize)) != 0)
            })
            .flat_map(|(_, roots)| roots.iter().copied())
            .collect();
        roots.sort_unstable_by_key(|root| root.0);
        roots.dedup();
        roots
    }
}

#[cfg(test)]
#[path = "mocked_seams_tests.rs"]
mod tests;
