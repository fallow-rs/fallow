//! The source position of one edge of an import cycle.

use fallow_types::discover::FileId;

use super::{ModuleGraph, ModuleNode};
use crate::resolve::ResolvedModule;

impl ModuleNode {
    /// Collect the spans of the import and `export ... from` statements of a
    /// module, sorted by start and without duplicates. A statement with more than
    /// one binding appears once.
    pub(super) fn binding_statement_spans(resolved: &ResolvedModule) -> Box<[oxc_span::Span]> {
        let mut spans: Vec<oxc_span::Span> = resolved
            .resolved_imports
            .iter()
            .map(|import| import.info.statement_span)
            .chain(resolved.re_exports.iter().map(|re| re.info.statement_span))
            .filter(|span| !span.is_empty())
            .collect();
        spans.sort_unstable_by_key(|span| (span.start, span.end));
        spans.dedup();
        spans.into_boxed_slice()
    }

    /// Start of the import or `export ... from` statement that holds the
    /// binding at `offset`. An offset outside every recorded statement, such
    /// as a dynamic `import()` or a `require()` call, stays unchanged.
    pub(super) fn statement_start(&self, offset: u32) -> u32 {
        let after = self
            .statement_spans
            .partition_point(|span| span.start <= offset);
        after
            .checked_sub(1)
            .map(|idx| self.statement_spans[idx])
            .filter(|span| offset < span.end)
            .map_or(offset, |span| span.start)
    }

    pub(super) fn re_export_span_start(&self, target: FileId, type_only: bool) -> Option<u32> {
        self.re_exports
            .iter()
            .find(|re| {
                re.source_file == target && re.is_type_only == type_only && !re.span.is_empty()
            })
            .map(|re| re.span.start)
    }
}

impl ModuleGraph {
    /// Find the byte offset of the import statement from `source` to `target`.
    ///
    /// Mixed imports to the same target are stored as one edge. Prefer the
    /// first eager value import, then the first value-carrying import, so
    /// runtime-cycle diagnostics and line suppressions anchor on the import
    /// that actually participates in the cycle. With lazy edges skipped, a
    /// lazy `import()` on a mixed edge is not part of the cycle. The offset is
    /// the start of the statement that holds the chosen binding, so a
    /// suppression comment above a multi-line statement covers the finding.
    /// Returns `None` if no edge exists or the edge has no symbols.
    #[must_use]
    pub fn find_import_span_start(&self, source: FileId, target: FileId) -> Option<u32> {
        let idx = source.0 as usize;
        if idx >= self.modules.len() {
            return None;
        }
        let module = &self.modules[idx];
        for edge in &self.edges[module.edge_range.clone()] {
            if edge.target == target {
                let symbol = edge
                    .symbols
                    .iter()
                    .find(|s| s.is_eager_value())
                    .or_else(|| edge.symbols.iter().find(|s| !s.is_type_only))
                    .or_else(|| edge.symbols.first())?;
                let start = if symbol.import_span.is_empty() {
                    module
                        .re_export_span_start(target, symbol.is_type_only)
                        .unwrap_or(symbol.import_span.start)
                } else {
                    symbol.import_span.start
                };
                return Some(module.statement_start(start));
            }
        }
        None
    }
}
