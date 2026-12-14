//! Compressed sparse rows of importers, indexed by target file.

use fallow_types::discover::FileId;

use super::{Edge, ModuleGraph};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct ReverseDeps {
    offsets: Vec<u32>,
    sources: Vec<FileId>,
}

impl ReverseDeps {
    pub(super) fn build(module_count: usize, edges: &[Edge]) -> Self {
        // Each edge adds at most one source. This bound covers every count and prefix sum.
        assert!(
            u32::try_from(edges.len()).is_ok(),
            "the reverse index supports at most u32::MAX edges"
        );
        let mut offsets = vec![0_u32; module_count + 1];
        let cursors = &mut offsets[1..];
        for edge in edges {
            if let Some(count) = cursors.get_mut(edge.target.0 as usize) {
                *count += 1;
            }
        }

        // Each cursor starts at the first free slot of its row. The second pass
        // advances it to the row end, which is the start of the next row.
        let mut total = 0;
        for cursor in cursors.iter_mut() {
            let count = *cursor;
            *cursor = total;
            total += count;
        }
        let mut sources = vec![FileId(0); total as usize];
        for edge in edges {
            if let Some(cursor) = cursors.get_mut(edge.target.0 as usize) {
                sources[*cursor as usize] = edge.source;
                *cursor += 1;
            }
        }
        Self { offsets, sources }
    }

    fn get(&self, index: usize) -> Option<&[FileId]> {
        let &[start, end] = self.offsets.get(index..)?.first_chunk::<2>()?;
        self.sources.get(start as usize..end as usize)
    }

    pub(super) fn is_valid(&self, module_count: usize, edge_count: usize) -> bool {
        self.offsets.len() == module_count + 1
            && self.offsets.first() == Some(&0)
            && self.offsets.is_sorted()
            && self
                .offsets
                .last()
                .is_some_and(|&end| end as usize == self.sources.len())
            && self.sources.len() == edge_count
            && self.sources.iter().all(|id| (id.0 as usize) < module_count)
    }
}

impl ModuleGraph {
    /// Return the importers of `file_id` in edge order, or an empty slice for an unknown file.
    #[must_use]
    pub fn reverse_deps(&self, file_id: FileId) -> &[FileId] {
        self.reverse_deps
            .get(file_id.0 as usize)
            .unwrap_or_default()
    }

    /// Replace the reverse index with the supplied (source, target) pairs for a test.
    #[cfg(any(test, feature = "testing"))]
    pub fn set_reverse_deps_for_test(&mut self, pairs: &[(u32, u32)]) {
        self.reverse_deps = ReverseDeps::build(self.module_count(), &test_edges(pairs));
    }
}

#[cfg(any(test, feature = "testing"))]
fn test_edges(pairs: &[(u32, u32)]) -> Vec<Edge> {
    pairs
        .iter()
        .map(|&(source, target)| Edge {
            source: FileId(source),
            target: FileId(target),
            symbols: Vec::new(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_isolated_rows_have_distinct_bounds() {
        let empty = ReverseDeps::build(0, &[]);
        assert!(empty.is_valid(0, 0));
        assert_eq!(empty.get(0), None);

        let isolated = ReverseDeps::build(3, &[]);
        assert!(isolated.is_valid(3, 0));
        assert_eq!(isolated.get(0), Some(&[][..]));
        assert_eq!(isolated.get(2), Some(&[][..]));
        assert_eq!(isolated.get(3), None);
        assert_eq!(isolated.get(usize::MAX), None);
    }

    #[test]
    fn rows_preserve_edge_order_and_duplicates_across_the_cache() {
        let edges = test_edges(&[(2, 1), (0, 3), (0, 1), (3, 4), (2, 1), (1, 3)]);
        let index = ReverseDeps::build(4, &edges);
        assert_eq!(index.get(1), Some(&[FileId(2), FileId(0), FileId(2)][..]));
        assert_eq!(index.get(2), Some(&[][..]));
        assert_eq!(index.get(3), Some(&[FileId(0), FileId(1)][..]));
        assert_eq!(index.get(4), None);
        let bytes = postcard::to_allocvec(&index).expect("encode reverse index");
        let decoded: ReverseDeps = postcard::from_bytes(&bytes).expect("decode reverse index");
        assert_eq!(decoded, index);
    }

    #[test]
    fn high_in_degree_keeps_every_importer() {
        let pairs: Vec<_> = (0..=65_536).rev().map(|i| (i, 1)).collect();
        let index = ReverseDeps::build(pairs.len(), &test_edges(&pairs));
        assert!(index.is_valid(pairs.len(), pairs.len()));
        let row = index.get(1).expect("target row");
        assert!(row.iter().copied().eq((0..=65_536).rev().map(FileId)));
    }

    #[test]
    fn cache_rejects_invalid_row_boundaries_and_sources() {
        for offsets in [vec![1, 1, 1], vec![0, 2, 1], vec![0, 0, 0], vec![0, 1]] {
            let index = ReverseDeps {
                offsets,
                sources: vec![FileId(0)],
            };
            assert!(!index.is_valid(2, 1));
        }
        let index = ReverseDeps::build(2, &test_edges(&[(2, 1)]));
        assert!(!index.is_valid(2, 1));
    }
}
