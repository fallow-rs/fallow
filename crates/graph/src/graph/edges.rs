//! Each edge ends at an exclusive offset in the shared array of import symbols.

use std::ops::Range;

use fallow_types::discover::FileId;
use rustc_hash::FxHashMap;
use serde::Deserialize;

use super::ImportedSymbolRef;
use super::symbols::{EdgeBinding, SymId, SymbolArena};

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
    pub(super) edge_symbols: Vec<EdgeBinding>,
    #[serde(deserialize_with = "SymbolArena::deserialize_checked")]
    pub(super) arena: SymbolArena,
}

pub(super) struct EdgeRef<'a> {
    pub(super) source: FileId,
    pub(super) target: FileId,
    pub(super) symbols: EdgeSymbols<'a>,
}

/// A borrowed range of bindings on one edge.
#[derive(Debug, Clone, Copy)]
pub struct EdgeSymbols<'a> {
    pub(super) bindings: &'a [EdgeBinding],
    arena: &'a SymbolArena,
}

impl<'a> EdgeSymbols<'a> {
    /// The number of bindings on this edge.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.bindings.len()
    }

    /// Whether this edge has no bindings.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.bindings.is_empty()
    }

    /// The first binding in source order.
    #[must_use]
    pub fn first(&self) -> Option<ImportedSymbolRef<'a>> {
        self.iter().next()
    }

    /// Visit the bindings in source order.
    pub fn iter(&self) -> EdgeSymbolIter<'a> {
        (*self).into_iter()
    }
}

impl<'a> IntoIterator for EdgeSymbols<'a> {
    type Item = ImportedSymbolRef<'a>;
    type IntoIter = EdgeSymbolIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        EdgeSymbolIter {
            bindings: self.bindings.iter(),
            arena: self.arena,
        }
    }
}

impl<'a> IntoIterator for &EdgeSymbols<'a> {
    type Item = ImportedSymbolRef<'a>;
    type IntoIter = EdgeSymbolIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// A view of each binding in the graph, in source order.
pub struct EdgeSymbolIter<'a> {
    bindings: std::slice::Iter<'a, EdgeBinding>,
    arena: &'a SymbolArena,
}

impl<'a> Iterator for EdgeSymbolIter<'a> {
    type Item = ImportedSymbolRef<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        self.bindings
            .next()
            .map(|binding| binding.resolve(self.arena))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.bindings.size_hint()
    }
}

impl ExactSizeIterator for EdgeSymbolIter<'_> {}

impl EdgeTable {
    pub(super) fn with_capacity(symbol_count: usize) -> Self {
        assert!(
            u32::try_from(symbol_count).is_ok(),
            "the graph supports at most u32::MAX import symbols"
        );
        Self {
            headers: Vec::new(),
            edge_symbols: Vec::with_capacity(symbol_count),
            arena: SymbolArena::default(),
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
        if !table
            .edge_symbols
            .iter()
            .all(|symbol| symbol.is_valid(&table.arena))
        {
            return Err(serde::de::Error::custom("invalid edge binding"));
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
            symbols: EdgeSymbols {
                bindings: &self.edge_symbols[start as usize..edge.symbol_end as usize],
                arena: &self.arena,
            },
        }
    }

    pub(super) fn range(&self, range: Range<usize>) -> impl Iterator<Item = EdgeRef<'_>> {
        range.map(|index| self.at(index))
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = EdgeRef<'_>> {
        self.range(0..self.len())
    }

    pub(super) fn append_module<'a>(
        &mut self,
        source: FileId,
        pending: &mut Vec<(FileId, ImportedSymbolRef<'a>)>,
        index: &mut FxHashMap<&'a str, SymId>,
    ) {
        // A stable sort preserves import order and duplicate bindings within each target.
        pending.sort_by_key(|(target, _)| target.0);
        let mut imports = pending.drain(..).peekable();
        while let Some((target, symbol)) = imports.next() {
            self.edge_symbols
                .push(EdgeBinding::new(symbol, &mut self.arena, index));
            while let Some((_, symbol)) = imports.next_if(|(next, _)| *next == target) {
                self.edge_symbols
                    .push(EdgeBinding::new(symbol, &mut self.arena, index));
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
