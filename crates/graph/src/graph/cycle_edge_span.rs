//! The source position of one edge of an import cycle.

use fallow_types::discover::FileId;

use super::{ModuleGraph, ModuleNode};

impl ModuleGraph {
    /// Start of the multi-line import or `export ... from` statement that
    /// holds the binding at `offset`. An offset outside every recorded
    /// statement, such as a binding of a one-line statement, a dynamic
    /// `import()` or a `require()` call, stays unchanged.
    pub(super) fn statement_start(&self, file: FileId, offset: u32) -> u32 {
        let after = self
            .statement_spans
            .partition_point(|entry| (entry.file.0, entry.span.start) <= (file.0, offset));
        after
            .checked_sub(1)
            .map(|idx| &self.statement_spans[idx])
            .filter(|entry| entry.file == file && offset < entry.span.end)
            .map_or(offset, |entry| entry.span.start)
    }
}

impl ModuleNode {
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
    /// lazy `import()` on a mixed edge is not part of the cycle. A binding
    /// inside a multi-line statement gives the start of the statement, so a
    /// suppression comment above the statement covers the finding.
    /// Returns `None` if no edge exists or the edge has no symbols.
    #[must_use]
    pub fn find_import_span_start(&self, source: FileId, target: FileId) -> Option<u32> {
        let idx = source.0 as usize;
        if idx >= self.modules.len() {
            return None;
        }
        let module = &self.modules[idx];
        for edge in self.edges.range(module.edge_range()) {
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
                return Some(self.statement_start(source, start));
            }
        }
        None
    }
}
