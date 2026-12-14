//! Each edge ends at an exclusive offset in the shared array of import symbols.

use std::ops::Range;

use fallow_types::discover::FileId;
use serde::Deserialize;

use super::ImportedSymbol;

/// A module import. The first edge starts at zero. Each subsequent edge starts
/// at the previous end, even when the source module changes.
#[derive(Debug, serde::Serialize, Deserialize)]
pub struct Edge {
    pub(super) source: FileId,
    pub(super) target: FileId,
    pub(super) symbol_end: u32,
}

const _: () = assert!(std::mem::size_of::<Edge>() <= 12);

#[derive(Debug, serde::Serialize, Deserialize)]
pub(super) struct EdgeTable {
    pub(super) headers: Vec<Edge>,
    pub(super) edge_symbols: Vec<ImportedSymbol>,
}

pub(super) struct EdgeRef<'a> {
    pub(super) source: FileId,
    pub(super) target: FileId,
    pub(super) symbols: &'a [ImportedSymbol],
}

impl EdgeTable {
    pub(super) fn with_capacity(symbol_count: usize) -> Self {
        assert!(
            u32::try_from(symbol_count).is_ok(),
            "the graph supports at most u32::MAX import symbols"
        );
        Self {
            headers: Vec::new(),
            edge_symbols: Vec::with_capacity(symbol_count),
        }
    }

    pub(super) fn deserialize_checked<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        let table = Self::deserialize(deserializer)?;
        let mut end = 0;
        for edge in &table.headers {
            if edge.symbol_end <= end {
                return Err(serde::de::Error::custom("invalid edge symbol order"));
            }
            end = edge.symbol_end;
        }
        if end as usize != table.edge_symbols.len() {
            return Err(serde::de::Error::custom("invalid edge symbol count"));
        }
        Ok(table)
    }

    pub(super) const fn len(&self) -> usize {
        self.headers.len()
    }

    pub(super) fn at(&self, index: usize) -> EdgeRef<'_> {
        let edge = &self.headers[index];
        let start = if index == 0 {
            0
        } else {
            self.headers[index - 1].symbol_end
        };
        EdgeRef {
            source: edge.source,
            target: edge.target,
            symbols: &self.edge_symbols[start as usize..edge.symbol_end as usize],
        }
    }

    pub(super) fn range(&self, range: Range<usize>) -> impl Iterator<Item = EdgeRef<'_>> {
        range.map(|index| self.at(index))
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = EdgeRef<'_>> {
        self.range(0..self.len())
    }

    pub(super) fn append_module(
        &mut self,
        source: FileId,
        pending: &mut Vec<(FileId, ImportedSymbol)>,
    ) {
        // A stable sort preserves import order and duplicate bindings within each target.
        pending.sort_by_key(|(target, _)| target.0);
        let mut imports = pending.drain(..).peekable();
        while let Some((target, symbol)) = imports.next() {
            self.edge_symbols.push(symbol);
            while let Some((_, symbol)) = imports.next_if(|(next, _)| *next == target) {
                self.edge_symbols.push(symbol);
            }
            let Ok(symbol_end) = u32::try_from(self.edge_symbols.len()) else {
                panic!("the graph supports at most u32::MAX import symbols");
            };
            self.headers.push(Edge {
                source,
                target,
                symbol_end,
            });
        }
    }
}
