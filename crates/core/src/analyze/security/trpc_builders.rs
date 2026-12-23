//! The proof that an imported procedure builder comes from a tRPC module.
//!
//! Real projects build their procedures in one module and import them in the
//! routers: `withPermission("read").input(schema).mutation(...)`. Other
//! libraries have the same chain, so extraction only marks the input of such a
//! procedure. The mark counts when the import leads to a `const` that a known
//! procedure builds, or to a module that imports `initTRPC`.

use rustc_hash::{FxHashMap, FxHashSet};

use fallow_security::{catalogue, import_source_matches};
use fallow_types::extract::{
    ExportName, ImportedName, ModuleInfo, TRPC_BUILDER_INPUT, TRPC_IMPORTED_BUILDER_INPUT,
};

use crate::discover::FileId;
use crate::graph::{ExportNamespace, ImportedNameRef, ModuleGraph};

const TRPC_PACKAGE: &str = "@trpc/server";
const TRPC_INIT: &str = "initTRPC";
/// The catalogue path of the input of a tRPC procedure.
const TRPC_INPUT_SOURCE: &str = "trpc.procedure-input";

/// The most modules between a procedure and its `initTRPC` call.
const MAX_BUILDER_STEPS: usize = 16;

/// The id and the title of a source kind.
type SourceKind = (&'static str, &'static str);

pub(super) struct TrpcBuilders<'a> {
    pub(super) graph: &'a ModuleGraph,
    pub(super) modules_by_id: &'a FxHashMap<FileId, &'a ModuleInfo>,
}

impl TrpcBuilders<'_> {
    /// The locals of `module` that hold the input of a procedure with a proven
    /// builder, and their source kind.
    pub(super) fn input_locals<'m>(
        &self,
        module: &'m ModuleInfo,
        declared_deps: &FxHashSet<String>,
    ) -> Option<(SourceKind, Vec<&'m str>)> {
        let mut proven: FxHashMap<&str, bool> = FxHashMap::default();
        let locals: Vec<&str> = module
            .tainted_bindings()
            .iter()
            .filter(|binding| {
                if binding.source_path == TRPC_BUILDER_INPUT {
                    return true;
                }
                binding
                    .source_path
                    .strip_prefix(TRPC_IMPORTED_BUILDER_INPUT)
                    .is_some_and(|import| {
                        *proven
                            .entry(import)
                            .or_insert_with(|| self.import_is_trpc_builder(module.file_id, import))
                    })
            })
            .map(|binding| binding.local.as_str())
            .collect();
        if locals.is_empty() {
            return None;
        }
        let kind = catalogue().matching_source_for_deps_with_receivers(
            TRPC_INPUT_SOURCE,
            declared_deps,
            &FxHashSet::default(),
        )?;
        Some((kind, locals))
    }

    /// Follow `import` of `file` to the module that declares the builder. Each
    /// step reads one `const` or one re-export chain.
    fn import_is_trpc_builder(&self, file: FileId, import: &str) -> bool {
        let mut file = file;
        let mut import = import;
        for _ in 0..MAX_BUILDER_STEPS {
            let Some((origin, export)) = self.import_origin(file, import) else {
                return false;
            };
            let Some(module) = self.modules_by_id.get(&origin) else {
                return false;
            };
            let builder = export
                .and_then(|name| exported_local(module, name))
                .and_then(|local| {
                    module
                        .trpc_builders()
                        .iter()
                        .find(|(name, _)| name == local)
                });
            let Some((_, source)) = builder else {
                return initializes_trpc(module);
            };
            let Some(next) = source.strip_prefix(TRPC_IMPORTED_BUILDER_INPUT) else {
                return true;
            };
            (file, import) = (origin, next);
        }
        false
    }

    /// The module that declares the value import `local` of `file`, and the name
    /// of its export. A namespace import has no name.
    fn import_origin(&self, file: FileId, local: &str) -> Option<(FileId, Option<&ExportName>)> {
        let (target, symbol) = self
            .graph
            .outgoing_symbol_edges(file)
            .flat_map(|(target, symbols)| symbols.iter().map(move |symbol| (target, symbol)))
            .find(|(_, symbol)| !symbol.is_type_only && symbol.local_name == local)?;
        let name = match symbol.imported_name {
            ImportedNameRef::Named(name) => name,
            ImportedNameRef::Default => "default",
            ImportedNameRef::Namespace => return Some((target, None)),
            ImportedNameRef::SideEffect => return None,
        };
        let origin = self
            .graph
            .resolve_export_origin(target, name, ExportNamespace::Value)?;
        Some((origin.file_id(), Some(&origin.export().name)))
    }
}

/// The local name behind the export `name` of `module`.
fn exported_local<'m>(module: &'m ModuleInfo, name: &ExportName) -> Option<&'m str> {
    module
        .exports
        .iter()
        .find(|export| !export.is_type_only() && export.name == *name)?
        .local_name()
}

/// Whether `module` takes `initTRPC` from the tRPC package.
fn initializes_trpc(module: &ModuleInfo) -> bool {
    module.imports.iter().any(|import| {
        !import.is_type_only
            && import_source_matches(&import.source, TRPC_PACKAGE)
            && match import.imported_name() {
                ImportedName::Named(name) => name == TRPC_INIT,
                ImportedName::Namespace => true,
                ImportedName::Default | ImportedName::SideEffect => false,
            }
    }) || module.require_calls.iter().any(|require| {
        import_source_matches(&require.source, TRPC_PACKAGE)
            && (require.local_name.is_some()
                || require
                    .destructured_names
                    .iter()
                    .any(|name| name == TRPC_INIT))
    })
}
