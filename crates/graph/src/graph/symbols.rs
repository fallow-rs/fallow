//! Import and re-export bindings share a UTF-8 buffer. Only the builder needs the name index.

use fallow_types::extract::{ImportLoadKind, ImportedName, ModuleLoadMechanism};
use oxc_span::Span;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

use super::ImportedSymbolRef;
use super::import_elision::{BindingUse, MetadataEmit};

/// An index into the exclusive byte ends of one graph. Index zero names the empty string.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub(super) struct SymId(u32);

impl SymId {
    // These two spellings are tested by passes that only borrow module nodes.
    pub(super) const STAR: Self = Self(1);
    pub(super) const DEFAULT: Self = Self(2);
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct SymbolArena {
    bytes: String,
    ends: Vec<u32>,
}

impl Default for SymbolArena {
    fn default() -> Self {
        Self {
            bytes: "*default".to_owned(),
            ends: vec![0, 1, 8],
        }
    }
}

impl SymbolArena {
    pub(super) fn deserialize_checked<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        let arena = Self::deserialize(deserializer)?;
        if !arena.ends.starts_with(&[0, 1, 8])
            || !arena.bytes.starts_with("*default")
            || arena.ends.last().copied().map(|end| end as usize) != Some(arena.bytes.len())
            || !arena.ends.is_sorted()
            || !arena
                .ends
                .iter()
                .all(|&end| arena.bytes.is_char_boundary(end as usize))
        {
            return Err(serde::de::Error::custom("invalid graph symbol offsets"));
        }
        Ok(arena)
    }

    pub(super) fn shrink_to_fit(&mut self) {
        self.bytes.shrink_to_fit();
        self.ends.shrink_to_fit();
    }

    pub(super) fn intern<'a>(
        &mut self,
        name: &'a str,
        index: &mut FxHashMap<&'a str, SymId>,
    ) -> SymId {
        match name {
            "" => return SymId(0),
            "*" => return SymId::STAR,
            "default" => return SymId::DEFAULT,
            _ => {}
        }
        *index.entry(name).or_insert_with(|| {
            let Ok(id) = u32::try_from(self.ends.len()) else {
                panic!("too many distinct graph symbols");
            };
            let Ok(end) = u32::try_from(self.bytes.len().saturating_add(name.len())) else {
                panic!("graph symbol names exceed u32::MAX bytes");
            };
            self.bytes.push_str(name);
            self.ends.push(end);
            SymId(id)
        })
    }

    pub(super) fn contains(&self, id: SymId) -> bool {
        (id.0 as usize) < self.ends.len()
    }

    pub(super) fn get(&self, id: SymId) -> &str {
        let i = id.0 as usize;
        let start = self.ends[i.saturating_sub(1)];
        &self.bytes[start as usize..self.ends[i] as usize]
    }
}

/// The name of an import in the target module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportedNameRef<'a> {
    /// An explicit export name, including the spelling `{ default as x }`.
    Named(&'a str),
    /// The default export.
    Default,
    /// The module namespace.
    Namespace,
    /// An import without a binding.
    SideEffect,
}

impl<'a> From<&'a ImportedName> for ImportedNameRef<'a> {
    fn from(name: &'a ImportedName) -> Self {
        Self::from(name.as_borrowed())
    }
}

impl<'a> From<ImportedName<&'a str>> for ImportedNameRef<'a> {
    fn from(name: ImportedName<&'a str>) -> Self {
        match name {
            ImportedName::Named(name) => Self::Named(name),
            ImportedName::Default => Self::Default,
            ImportedName::Namespace => Self::Namespace,
            ImportedName::SideEffect => Self::SideEffect,
        }
    }
}

impl<'a> ImportedNameRef<'a> {
    /// The name that import summaries and traces display.
    #[must_use]
    pub const fn label(self) -> &'a str {
        match self {
            Self::Named(name) => name,
            Self::Default => "default",
            Self::Namespace => "*",
            Self::SideEffect => "side-effect",
        }
    }
}

/// Each binding uses five words. Separate offsets avoid the alignment of `Span`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub(super) struct EdgeBinding {
    imported: SymId,
    local: SymId,
    span_start: u32,
    span_end: u32,
    flags: u32,
}

const _: () = assert!(std::mem::size_of::<EdgeBinding>() <= 20);

// The low byte holds the name kind, three Boolean flags and the binding use.
// The second byte holds the load kind, and bit 16 marks a module augmentation.
// Postcard needs one byte for common static imports.
const NAME_MASK: u32 = 3;
const NAMED: u32 = 0;
const DEFAULT: u32 = 1;
const NAMESPACE: u32 = 2;
const SIDE_EFFECT: u32 = 3;
const TYPE_ONLY: u32 = 1 << 2;
const TYPE_STAR: u32 = 1 << 3;
const REQUIRE: u32 = 1 << 4;
const USE_SHIFT: u32 = 5;
const LOAD_SHIFT: u32 = 8;
const AUGMENTATION: u32 = 1 << 16;

const USES: [BindingUse; 5] = [
    BindingUse::Value,
    BindingUse::TypeOnly,
    BindingUse::Unread,
    BindingUse::DecoratorMetadata(MetadataEmit::Always),
    BindingUse::DecoratorMetadata(MetadataEmit::WithoutStrictNullChecks),
];

const LOADS: [ImportLoadKind; 7] = [
    ImportLoadKind::Static,
    ImportLoadKind::Dynamic,
    ImportLoadKind::DynamicPattern,
    ImportLoadKind::OutOfThread,
    ImportLoadKind::PathReference,
    ImportLoadKind::AssetReference,
    ImportLoadKind::BuildTime,
];

impl EdgeBinding {
    pub(super) fn new<'a>(
        symbol: ImportedSymbolRef<'a>,
        arena: &mut SymbolArena,
        index: &mut FxHashMap<&'a str, SymId>,
    ) -> Self {
        let (kind, imported) = match symbol.imported_name {
            ImportedNameRef::Named(name) => (NAMED, arena.intern(name, index)),
            ImportedNameRef::Default => (DEFAULT, SymId(0)),
            ImportedNameRef::Namespace => (NAMESPACE, SymId(0)),
            ImportedNameRef::SideEffect => (SIDE_EFFECT, SymId(0)),
        };
        let local = match symbol.imported_name {
            ImportedNameRef::Named(name) if name == symbol.local_name => imported,
            _ => arena.intern(symbol.local_name, index),
        };
        let binding = match symbol.binding_use {
            BindingUse::Value => 0,
            BindingUse::TypeOnly => 1,
            BindingUse::Unread => 2,
            BindingUse::DecoratorMetadata(MetadataEmit::Always) => 3,
            BindingUse::DecoratorMetadata(MetadataEmit::WithoutStrictNullChecks) => 4,
        };
        let mut flags = kind | (binding << USE_SHIFT) | ((symbol.load_kind as u32) << LOAD_SHIFT);
        if symbol.is_type_only {
            flags |= TYPE_ONLY;
        }
        if symbol.is_type_only_star {
            flags |= TYPE_STAR;
        }
        if symbol.mechanism == ModuleLoadMechanism::CommonJsRequire {
            flags |= REQUIRE;
        }
        if symbol.is_augmentation {
            flags |= AUGMENTATION;
        }
        Self {
            imported,
            local,
            span_start: symbol.import_span.start,
            span_end: symbol.import_span.end,
            flags,
        }
    }

    const fn use_index(self) -> usize {
        ((self.flags & 0xff) >> USE_SHIFT) as usize
    }

    const fn load_index(self) -> usize {
        ((self.flags >> LOAD_SHIFT) & 0xff) as usize
    }

    pub(super) fn is_valid(self, arena: &SymbolArena) -> bool {
        (self.imported.0 as usize) < arena.ends.len()
            && (self.local.0 as usize) < arena.ends.len()
            && (self.is_named() || self.imported == SymId(0))
            && self.use_index() < USES.len()
            && self.load_index() < LOADS.len()
            && self.flags & !(0xffff | AUGMENTATION) == 0
            && self.span_start <= self.span_end
    }

    pub(super) const fn is_named(self) -> bool {
        self.flags & NAME_MASK == NAMED
    }

    /// Whether this binding came from a glob pattern that selects a single
    /// named export across every matched module, such as
    /// `import.meta.glob(..., { eager: true, import: 'handlers' })`.
    pub(super) const fn is_pattern_named_selection(self) -> bool {
        self.span_start == 0 && self.span_end == 0 && self.local.0 == 0 && self.is_named()
    }

    pub(super) const fn is_namespace(self) -> bool {
        self.flags & NAME_MASK == NAMESPACE
    }

    pub(super) const fn is_side_effect(self) -> bool {
        self.flags & NAME_MASK == SIDE_EFFECT
    }

    pub(super) const fn load_kind(self) -> ImportLoadKind {
        LOADS[self.load_index()]
    }

    pub(super) const fn is_type_only(self) -> bool {
        self.flags & TYPE_ONLY != 0
    }

    pub(super) const fn mechanism(self) -> ModuleLoadMechanism {
        if self.flags & REQUIRE == 0 {
            ModuleLoadMechanism::EsModule
        } else {
            ModuleLoadMechanism::CommonJsRequire
        }
    }

    pub(super) fn resolve(self, arena: &SymbolArena) -> ImportedSymbolRef<'_> {
        let imported_name = match self.flags & NAME_MASK {
            NAMED => ImportedNameRef::Named(arena.get(self.imported)),
            DEFAULT => ImportedNameRef::Default,
            NAMESPACE => ImportedNameRef::Namespace,
            _ => ImportedNameRef::SideEffect,
        };
        ImportedSymbolRef {
            imported_name,
            local_name: arena.get(self.local),
            import_span: Span::new(self.span_start, self.span_end),
            is_type_only: self.is_type_only(),
            is_type_only_star: self.flags & TYPE_STAR != 0,
            is_augmentation: self.flags & AUGMENTATION != 0,
            mechanism: self.mechanism(),
            binding_use: USES[self.use_index()],
            load_kind: self.load_kind(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::ModuleGraph;
    use crate::graph::tests::build_simple_graph;

    #[test]
    fn bindings_share_names_and_keep_independent_load_and_type_flags() {
        let mut index = FxHashMap::default();
        let mut arena = SymbolArena::default();
        for binding_use in USES {
            for load_kind in LOADS {
                let symbol = ImportedSymbolRef {
                    imported_name: ImportedNameRef::Named("café"),
                    local_name: "alias",
                    import_span: Span::new(1, 21),
                    is_type_only: true,
                    is_type_only_star: true,
                    is_augmentation: false,
                    mechanism: ModuleLoadMechanism::CommonJsRequire,
                    binding_use,
                    load_kind,
                };
                let packed = EdgeBinding::new(symbol, &mut arena, &mut index);
                assert!(packed.is_valid(&arena));
                let view = packed.resolve(&arena);
                assert_eq!(view.imported_name, symbol.imported_name);
                assert_eq!(view.local_name, symbol.local_name);
                assert_eq!(view.import_span, symbol.import_span);
                assert!(view.is_type_only && view.is_type_only_star);
                assert_eq!(view.mechanism, symbol.mechanism);
                assert_eq!(view.binding_use, binding_use);
                assert_eq!(view.load_kind, load_kind);
            }
        }
        assert_eq!(arena.bytes, "*defaultcaféalias");
        assert_eq!(arena.ends, [0, 1, 8, 13, 18]);
    }

    #[test]
    fn graph_decode_checks_both_re_export_names() {
        let mut graph = build_simple_graph();
        let mut names = FxHashMap::default();
        let imported = graph.edges.arena.intern("café", &mut names);
        let exported = graph.edges.arena.intern("alias", &mut names);
        graph.modules[0]
            .re_exports
            .push(crate::graph::ReExportEdge {
                source_file: fallow_types::discover::FileId(1),
                imported_name: imported,
                exported_name: exported,
                is_type_only: true,
                span: Span::new(1, 21),
            });
        let decode = |graph: &ModuleGraph| {
            let bytes = postcard::to_allocvec(graph).expect("encode graph");
            postcard::from_bytes::<ModuleGraph>(&bytes)
        };
        let restored = decode(&graph).expect("valid names");
        let edge = &restored.modules[0].re_exports[0];
        assert_eq!(edge.imported_name(&restored), "café");
        assert_eq!(edge.exported_name(&restored), "alias");
        let invalid = SymId(u32::try_from(graph.edges.arena.ends.len()).unwrap());
        graph.modules[0].re_exports[0].imported_name = invalid;
        assert!(decode(&graph).is_err());
        graph.modules[0].re_exports[0].imported_name = imported;
        graph.modules[0].re_exports[0].exported_name = invalid;
        assert!(decode(&graph).is_err());
    }

    #[test]
    fn graph_decode_rejects_invalid_name_ranges_ids_and_tags() {
        let mut graph = build_simple_graph();
        graph.edges.arena.bytes = "*defaultéa".to_owned();
        graph.edges.arena.ends = vec![0, 1, 8, 10, 11];
        graph.edges.edge_symbols[0].local = SymId(4);
        let decodes = |graph: &ModuleGraph| {
            let bytes = postcard::to_allocvec(graph).expect("encode the graph");
            postcard::from_bytes::<ModuleGraph>(&bytes).is_ok()
        };
        assert!(decodes(&graph));
        for ends in [
            vec![],
            vec![1, 2, 3],
            vec![0, 1, 8, 9, 11],
            vec![0, 1, 8, 12, 11],
            vec![0, 1, 8, 11, 10, 11],
            vec![0, 1, 8, 10],
        ] {
            graph.edges.arena.ends = ends;
            assert!(!decodes(&graph));
        }
        graph.edges.arena.ends = vec![0, 1, 8, 10, 11];
        let valid = graph.edges.edge_symbols[0];
        for invalid in [
            EdgeBinding {
                imported: SymId(5),
                ..valid
            },
            EdgeBinding {
                local: SymId(5),
                ..valid
            },
            EdgeBinding {
                flags: 5 << USE_SHIFT,
                ..valid
            },
            EdgeBinding {
                flags: 7 << LOAD_SHIFT,
                ..valid
            },
            EdgeBinding {
                flags: NAMESPACE,
                ..valid
            },
            EdgeBinding {
                span_start: u32::MAX,
                ..valid
            },
            EdgeBinding {
                flags: 1 << 31,
                ..valid
            },
        ] {
            graph.edges.edge_symbols[0] = invalid;
            assert!(!decodes(&graph));
        }
    }
}
