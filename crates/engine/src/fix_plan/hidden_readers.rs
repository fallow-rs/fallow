//! The readers of an unused export that the dead-code report does not show.
//!
//! The analysis counts only the reads of reachable files and of resolved
//! imports. An unreachable file stays in the project, and an unresolved path
//! alias can name a project file. The removal of the export breaks both.

use std::path::{Path, PathBuf};

use fallow_graph::graph::{ModuleNode, ReferenceKind};
use fallow_types::discover::FileId;
use fallow_types::extract::ImportedName;
use fallow_types::path_util::display_relative;
use fallow_types::results::{AnalysisResults, UnresolvedImportFact, UnusedExport};
use rustc_hash::{FxHashMap, FxHashSet};

use super::star_forwards::StarGraph;
use crate::module_graph::RetainedModuleGraph;

/// One unused export that a file still reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HiddenReader {
    /// Absolute path of the module that declares or forwards the export.
    pub source_path: PathBuf,
    /// The name of the export.
    pub export_name: String,
    /// Absolute path of the file that reads the export.
    pub reader: PathBuf,
    /// The specifier of the import when it has no target. `None` when the
    /// import resolves and the reader is unreachable.
    pub unresolved_specifier: Option<String>,
}

impl HiddenReader {
    /// Whether this record keeps the export `name` of the file at `path`.
    pub(super) fn keeps(&self, path: &Path, name: &str) -> bool {
        self.source_path == path && self.export_name == name
    }

    /// Why the export stays, for a human preview.
    pub(super) fn reason(&self, root: &Path) -> String {
        let reader = display_relative(root, &self.reader);
        match &self.unresolved_specifier {
            Some(specifier) => {
                format!("the unresolved import `{specifier}` in {reader} can name it")
            }
            None => format!("the unreachable file {reader} imports it"),
        }
    }

    /// Why the export stays, with the next step.
    pub(super) fn help(&self, root: &Path) -> String {
        let step = if self.unresolved_specifier.is_some() {
            "Correct or remove that import"
        } else {
            "Remove that import or delete that file"
        };
        format!(
            "Preserved because {}. {step}, then run `fallow fix --dry-run` and review the new preview.",
            self.reason(root)
        )
    }
}

/// Find the hidden reader of each unused export in `results`. Each export has
/// one record at most.
pub(super) fn hidden_readers(
    graph: &RetainedModuleGraph,
    results: &AnalysisResults,
) -> Vec<HiddenReader> {
    let stars = StarGraph::new(graph.as_graph());
    let aliases = AliasReads::new(graph, &results.unresolved_import_facts);
    let values = results.unused_exports.iter().map(|f| (&f.export, false));
    let types = results.unused_types.iter().map(|f| (&f.export, true));
    values
        .chain(types)
        .filter_map(|(export, is_type)| {
            let module = stars.module_at(&export.path)?;
            unreachable_reader(graph, module, export)
                .or_else(|| aliases.reader(&stars, module, export, is_type))
        })
        .collect()
}

/// The first unreachable file that reads `export`. A re-export is not a
/// reader: the fixer checks each re-export on its own.
fn unreachable_reader(
    graph: &RetainedModuleGraph,
    module: &ModuleNode,
    export: &UnusedExport,
) -> Option<HiddenReader> {
    let graph = graph.as_graph();
    module
        .exports
        .iter()
        .filter(|symbol| symbol.name.matches_str(&export.export_name))
        .flat_map(|symbol| &symbol.references)
        .filter(|reference| {
            !matches!(
                reference.kind,
                ReferenceKind::ReExport | ReferenceKind::SideEffectImport
            )
        })
        .filter_map(|reference| graph.module(reference.from_file))
        .find(|reader| !reader.is_reachable() && reader.file_id != module.file_id)
        .map(|reader| HiddenReader {
            source_path: export.path.clone(),
            export_name: export.export_name.clone(),
            reader: reader.path.clone(),
            unresolved_specifier: None,
        })
}

/// What the unresolved imports can read from one module.
#[derive(Default)]
struct ModuleReads<'a> {
    all: Option<&'a UnresolvedImportFact>,
    named: FxHashMap<&'a str, &'a UnresolvedImportFact>,
}

/// The unresolved imports, by each module that their specifier can name.
struct AliasReads<'a> {
    by_module: FxHashMap<FileId, ModuleReads<'a>>,
    /// The `export * as ns from` edges, by source module.
    namespaces: FxHashMap<FileId, Vec<(FileId, &'a str)>>,
}

impl<'a> AliasReads<'a> {
    fn new(graph: &'a RetainedModuleGraph, facts: &'a [UnresolvedImportFact]) -> Self {
        let mut by_target: FxHashMap<&str, ModuleReads<'a>> = FxHashMap::default();
        for fact in facts.iter().filter(|fact| fact.can_be_alias) {
            let name = match &fact.imported {
                ImportedName::Named(name) => Some(name.as_str()),
                ImportedName::Default => Some("default"),
                ImportedName::Namespace => None,
                ImportedName::SideEffect => continue,
            };
            let reads = by_target.entry(alias_target(&fact.specifier)).or_default();
            match name {
                Some(name) => {
                    reads.named.entry(name).or_insert(fact);
                }
                None => {
                    reads.all.get_or_insert(fact);
                }
            }
        }
        let mut reads = Self {
            by_module: FxHashMap::default(),
            namespaces: FxHashMap::default(),
        };
        if by_target.is_empty() {
            return reads;
        }
        let graph = graph.as_graph();
        for node in graph.modules() {
            for target in module_targets(&node.path) {
                if let Some(found) = by_target.get(target) {
                    let entry = reads.by_module.entry(node.file_id).or_default();
                    entry.all = entry.all.or(found.all);
                    for (&name, &fact) in &found.named {
                        entry.named.entry(name).or_insert(fact);
                    }
                }
            }
            for edge in &node.re_exports {
                if edge.imports_star() && !edge.exports_star() {
                    reads
                        .namespaces
                        .entry(edge.source_file)
                        .or_default()
                        .push((node.file_id, edge.exported_name(graph)));
                }
            }
        }
        reads
    }

    /// An unresolved import that can read `export`, directly or through the
    /// `export *` barrels that forward it.
    fn reader(
        &self,
        stars: &StarGraph<'_>,
        module: &ModuleNode,
        export: &UnusedExport,
        is_type: bool,
    ) -> Option<HiddenReader> {
        if self.by_module.is_empty() {
            return None;
        }
        let start = (module.file_id, export.export_name.as_str(), is_type);
        let mut seen = FxHashSet::from_iter([(start.0, start.1)]);
        let mut pending = vec![start];
        while let Some((module, name, is_type)) = pending.pop() {
            if let Some(reads) = self.by_module.get(&module)
                && let Some(fact) = reads.named.get(name).copied().or(reads.all)
            {
                return Some(HiddenReader {
                    source_path: export.path.clone(),
                    export_name: export.export_name.clone(),
                    reader: fact.path.clone(),
                    unresolved_specifier: Some(fact.specifier.clone()),
                });
            }
            for barrel in stars.star_barrels(module, name, is_type) {
                if seen.insert((barrel, name)) {
                    pending.push((barrel, name, is_type));
                }
            }
            for &(barrel, namespace) in self.namespaces.get(&module).into_iter().flatten() {
                if seen.insert((barrel, namespace)) {
                    pending.push((barrel, namespace, false));
                }
            }
        }
        None
    }
}

/// The file or directory name that an alias specifier ends in. The part
/// before it has no meaning without the alias config, so it is not compared.
fn alias_target(specifier: &str) -> &str {
    let path = specifier.split('?').next().unwrap_or(specifier);
    path.trim_start_matches(['@', '~', '#', '$'])
        .rsplit('/')
        .map(strip_script_extension)
        .find(|part| !part.is_empty() && *part != "index")
        .unwrap_or("index")
}

/// The names under which an alias specifier can end in this file.
fn module_targets(path: &Path) -> impl Iterator<Item = &str> {
    let file = path.file_name().and_then(|name| name.to_str());
    let stem = path.file_stem().and_then(|name| name.to_str());
    let base = stem.map(|stem| stem.strip_suffix(".d").unwrap_or(stem));
    let directory = path
        .parent()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .filter(|_| base == Some("index"));
    let stem = stem.filter(|_| stem != base);
    [file, stem, base, directory].into_iter().flatten()
}

fn strip_script_extension(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs")) => stem,
        _ => name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_alias_matches_the_file_or_directory_that_it_ends_in() {
        for (specifier, path, expected) in [
            ("@/format", "/p/src/format.ts", true),
            ("@/lib/format.js", "/p/src/shared/format.ts", true),
            ("@/format", "/p/src/format/index.ts", true),
            ("@/format/index", "/p/src/format/index.ts", true),
            ("#format", "/p/src/format.ts", true),
            ("~/api.client", "/p/src/api.client.ts", true),
            ("@/Card.vue", "/p/src/Card.vue", true),
            ("@/types", "/p/src/types.d.ts", true),
            ("@/", "/p/src/index.ts", true),
            ("@/format", "/p/src/other.ts", false),
            ("@/format", "/p/format/other.ts", false),
            ("@/form", "/p/src/format.ts", false),
        ] {
            assert_eq!(
                module_targets(Path::new(path)).any(|name| name == alias_target(specifier)),
                expected,
                "{specifier} {path}"
            );
        }
    }
}
