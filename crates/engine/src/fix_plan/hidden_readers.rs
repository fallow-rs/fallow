//! The readers of an unused export that the dead-code report does not show.
//!
//! The analysis counts only the reads of reachable files and of resolved
//! imports. An unreachable file stays in the project, and an unresolved path
//! alias can name a project file. The removal of the export breaks both.

use std::path::{Path, PathBuf};

use fallow_graph::graph::{
    EffectiveExportResolution, ExportNamespace, ModuleGraph, ModuleNode, ReferenceKind,
};
use fallow_types::discover::FileId;
use fallow_types::path_util::display_relative;
use fallow_types::results::{AnalysisResults, UnresolvedImportFact, UnresolvedRead};
use rustc_hash::{FxHashMap, FxHashSet};

use super::star_forwards::StarGraph;
use crate::module_graph::RetainedModuleGraph;

/// The hidden readers, by the path and the name of the unused export.
#[derive(Debug, Default)]
pub struct HiddenReaders(FxHashMap<PathBuf, FxHashMap<String, HiddenReader>>);

impl HiddenReaders {
    /// A set without readers.
    #[must_use]
    pub const fn new() -> Self {
        Self(FxHashMap::with_hasher(rustc_hash::FxBuildHasher))
    }

    /// Add the readers of another project.
    pub fn extend(&mut self, other: Self) {
        for (path, readers) in other.0 {
            self.0.entry(path).or_default().extend(readers);
        }
    }

    /// The reader that keeps the export `name` of the file at `path`.
    pub(super) fn get(&self, path: &Path, name: &str) -> Option<&HiddenReader> {
        self.0.get(path)?.get(name)
    }

    /// The path and the name of each export with a hidden reader.
    pub(super) fn exports(&self) -> impl Iterator<Item = (PathBuf, String)> {
        self.0
            .iter()
            .flat_map(|(path, readers)| readers.keys().map(|name| (path.clone(), name.clone())))
    }
}

/// A file that still reads an unused export.
#[derive(Debug, Clone)]
pub(super) struct HiddenReader {
    /// Absolute path of the file that reads the export.
    reader: PathBuf,
    /// The specifier of the import when it has no target. `None` when the
    /// import resolves and the reader is unreachable.
    unresolved_specifier: Option<String>,
}

impl HiddenReader {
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

/// Find the hidden reader of each unused export in `results`.
pub(super) fn hidden_readers(
    graph: &RetainedModuleGraph,
    results: &AnalysisResults,
) -> HiddenReaders {
    let graph = graph.as_graph();
    let stars = StarGraph::new(graph);
    let unreachable = unreachable_readers(graph);
    let aliases = AliasReads::new(graph, &results.unresolved_import_facts);
    let values = results.unused_exports.iter().map(|f| (&f.export, false));
    let types = results.unused_types.iter().map(|f| (&f.export, true));
    let mut readers = HiddenReaders::new();
    for (export, is_type) in values.chain(types) {
        let Some(module) = stars.module_at(&export.path) else {
            continue;
        };
        let unreachable = unreachable
            .get(&module.file_id)
            .and_then(|readers| readers.get(&export.export_name))
            .map(|&reader| HiddenReader {
                reader: reader.to_path_buf(),
                unresolved_specifier: None,
            });
        if let Some(reader) =
            unreachable.or_else(|| aliases.reader(&stars, module, &export.export_name, is_type))
        {
            readers
                .0
                .entry(export.path.clone())
                .or_default()
                .insert(export.export_name.clone(), reader);
        }
    }
    readers
}

/// The first unreachable file that reads each export. A re-export is not a
/// reader: the fixer checks each re-export on its own. A module can read its
/// own export through a barrel.
fn unreachable_readers(graph: &ModuleGraph) -> FxHashMap<FileId, FxHashMap<String, &Path>> {
    let mut readers: FxHashMap<FileId, FxHashMap<String, &Path>> = FxHashMap::default();
    for module in graph.modules() {
        for symbol in &module.exports {
            let reader = symbol
                .references
                .iter()
                .filter(|reference| {
                    !matches!(
                        reference.kind,
                        ReferenceKind::ReExport | ReferenceKind::SideEffectImport
                    )
                })
                .filter_map(|reference| graph.module(reference.from_file))
                .find(|reader| !reader.is_reachable());
            if let Some(reader) = reader {
                readers
                    .entry(module.file_id)
                    .or_default()
                    .entry(symbol.name.to_string())
                    .or_insert(&reader.path);
            }
        }
    }
    readers
}

/// What the unresolved imports can read from one module.
#[derive(Default)]
struct ModuleReads<'a> {
    /// Reads each export.
    all: Option<&'a UnresolvedImportFact>,
    /// Reads each export except `default`.
    star: Option<&'a UnresolvedImportFact>,
    named: FxHashMap<&'a str, &'a UnresolvedImportFact>,
}

impl<'a> ModuleReads<'a> {
    fn add(&mut self, other: &Self) {
        self.all = self.all.or(other.all);
        self.star = self.star.or(other.star);
        for (&name, &fact) in &other.named {
            self.named.entry(name).or_insert(fact);
        }
    }

    fn of(&self, name: &str) -> Option<&'a UnresolvedImportFact> {
        let star = self.star.filter(|_| name != "default");
        self.named.get(name).copied().or(self.all).or(star)
    }
}

/// What one file reads through one unresolved specifier.
#[derive(Default)]
struct ImportReads<'a> {
    reads: ModuleReads<'a>,
    /// The names that the target must export.
    required: Vec<&'a str>,
    /// The names that the code reads at run time. A type does not supply them.
    values: FxHashSet<&'a str>,
}

/// A re-export that gives an export of its source module another reader.
struct Forward<'a> {
    barrel: FileId,
    /// The export that the edge reads. `None` for `export * as ns from`.
    imported: Option<&'a str>,
    exported: &'a str,
}

/// The unresolved imports, by each module that their specifier can name.
struct AliasReads<'a> {
    by_module: FxHashMap<FileId, ModuleReads<'a>>,
    /// The re-exports with a name, by source module.
    forwards: FxHashMap<FileId, Vec<Forward<'a>>>,
}

impl<'a> AliasReads<'a> {
    fn new(graph: &'a ModuleGraph, facts: &'a [UnresolvedImportFact]) -> Self {
        // The same specifier can name another module in another package, so the
        // reads of each file stay separate.
        let mut by_import: FxHashMap<(&Path, &str), ImportReads<'a>> = FxHashMap::default();
        for fact in facts.iter().filter(|fact| fact.can_be_alias) {
            let found = by_import.entry((&fact.path, &fact.specifier)).or_default();
            match &fact.read {
                UnresolvedRead::Value(name) => {
                    found.required.push(name);
                    found.values.insert(name);
                    found.reads.named.entry(name).or_insert(fact);
                }
                UnresolvedRead::Name(name) => {
                    found.required.push(name);
                    found.reads.named.entry(name).or_insert(fact);
                }
                UnresolvedRead::Member(name) => {
                    found.reads.named.entry(name).or_insert(fact);
                }
                UnresolvedRead::Star => {
                    found.reads.star.get_or_insert(fact);
                }
                UnresolvedRead::Namespace => {
                    found.reads.all.get_or_insert(fact);
                }
                UnresolvedRead::SideEffect => {}
            }
        }
        let mut reads = Self {
            by_module: FxHashMap::default(),
            forwards: FxHashMap::default(),
        };
        if by_import.is_empty() {
            return reads;
        }
        let specifiers: FxHashSet<&str> = by_import.keys().map(|&(_, spec)| spec).collect();
        let targets: FxHashMap<&str, AliasTarget<'_>> = alias_targets(
            specifiers.into_iter(),
            graph
                .modules()
                .iter()
                .map(|node| (node.file_id, node.path.as_path())),
        )
        .into_iter()
        .map(|target| (target.specifier, target))
        .collect();
        // The first import in this order names the reader in the preview.
        let mut imports: Vec<_> = by_import.iter().collect();
        imports.sort_unstable_by_key(|&(key, _)| key);
        for ((_, specifier), found) in imports {
            for module in targets[specifier].modules(graph, found) {
                reads.by_module.entry(module).or_default().add(&found.reads);
            }
        }
        for node in graph.modules() {
            for edge in &node.re_exports {
                if !edge.exports_star() {
                    reads
                        .forwards
                        .entry(edge.source_file)
                        .or_default()
                        .push(Forward {
                            barrel: node.file_id,
                            imported: (!edge.imports_star()).then(|| edge.imported_name(graph)),
                            exported: edge.exported_name(graph),
                        });
                }
            }
        }
        reads
    }

    /// An unresolved import that can read the export `name`, directly or through
    /// the re-exports that forward it.
    fn reader(
        &self,
        stars: &StarGraph<'_>,
        module: &ModuleNode,
        name: &str,
        is_type: bool,
    ) -> Option<HiddenReader> {
        if self.by_module.is_empty() {
            return None;
        }
        let start = (module.file_id, name, is_type);
        let mut seen = FxHashSet::from_iter([(start.0, start.1)]);
        let mut pending = vec![start];
        while let Some((module, name, is_type)) = pending.pop() {
            if let Some(reads) = self.by_module.get(&module)
                && let Some(fact) = reads.of(name)
            {
                return Some(HiddenReader {
                    reader: fact.path.clone(),
                    unresolved_specifier: Some(fact.specifier.clone()),
                });
            }
            for barrel in stars.star_barrels(module, name, is_type) {
                if seen.insert((barrel, name)) {
                    pending.push((barrel, name, is_type));
                }
            }
            for forward in self.forwards.get(&module).into_iter().flatten() {
                if forward.imported.is_none_or(|imported| imported == name)
                    && seen.insert((forward.barrel, forward.exported))
                {
                    // A namespace object is a value, also when it holds a type.
                    let is_type = is_type && forward.imported.is_some();
                    pending.push((forward.barrel, forward.exported, is_type));
                }
            }
        }
        None
    }
}

/// The modules that one alias specifier can name.
///
/// The alias config is not known, so the first segment has no meaning. A
/// module that matches all other segments is the most probable target. The
/// alias can also map a directory to one with another name, so the last segment
/// can be the only one that matches.
struct AliasTarget<'s> {
    specifier: &'s str,
    /// The path below the first segment, without a script extension.
    parts: Vec<&'s str>,
    /// The last segment as written, when it has a script extension.
    file_name: Option<&'s str>,
    /// The modules that match all segments.
    full: Vec<FileId>,
    /// The modules that match the last segment. They include `full`.
    last: Vec<FileId>,
}

impl AliasTarget<'_> {
    /// The modules that can be the target of the import `found`.
    ///
    /// The modules that match the full path are sufficient only when one of
    /// them exports all names that the code reads. Else each module that
    /// matches the last segment counts. A module with none of the names that a
    /// static import needs is not the target. A member read can be optional, or
    /// can belong to another variable, so it excludes no module.
    fn modules(&self, graph: &ModuleGraph, found: &ImportReads<'_>) -> Vec<FileId> {
        let exports = |module: FileId, name: &str| {
            let has = |namespace| {
                graph.resolve_export(module, name, namespace) != EffectiveExportResolution::Missing
            };
            has(ExportNamespace::Value)
                || (!found.values.contains(name) && has(ExportNamespace::Type))
        };
        let is_sufficient =
            |&module: &FileId| found.reads.named.keys().all(|name| exports(module, name));
        let required = &found.required;
        let is_possible = |&module: &FileId| {
            required.is_empty() || required.iter().any(|name| exports(module, name))
        };
        let modules = if self.full.iter().any(is_sufficient) {
            &self.full
        } else {
            &self.last
        };
        modules.iter().copied().filter(is_possible).collect()
    }
}

/// Match each alias specifier with the paths of the modules.
fn alias_targets<'s>(
    specifiers: impl Iterator<Item = &'s str>,
    modules: impl Iterator<Item = (FileId, &'s Path)>,
) -> Vec<AliasTarget<'s>> {
    let mut targets: Vec<AliasTarget<'_>> = specifiers
        .map(|specifier| {
            let mut parts = alias_parts(specifier);
            let last = parts.pop().unwrap_or("index");
            let stem = strip_script_extension(last);
            parts.push(stem);
            AliasTarget {
                specifier,
                parts,
                file_name: (stem != last).then_some(last),
                full: Vec::new(),
                last: Vec::new(),
            }
        })
        .collect();
    let mut by_last: FxHashMap<&str, Vec<usize>> = FxHashMap::default();
    for (position, target) in targets.iter().enumerate() {
        for name in target
            .parts
            .last()
            .copied()
            .into_iter()
            .chain(target.file_name)
        {
            by_last.entry(name).or_default().push(position);
        }
    }
    for (id, path) in modules {
        for (name, directory, is_index) in module_names(path) {
            for &position in by_last.get(name).into_iter().flatten() {
                let target = &mut targets[position];
                // `format.ts` names a file, and not `format/index.ts`.
                if is_index && target.file_name.is_some_and(|file_name| file_name != name) {
                    continue;
                }
                let parents = &target.parts[..target.parts.len().saturating_sub(1)];
                if directory.is_some_and(|directory| ends_with_parts(directory, parents)) {
                    push_once(&mut target.full, id);
                }
                push_once(&mut target.last, id);
            }
        }
    }
    targets
}

/// Add a module. One module can match a specifier under more than one name.
fn push_once(modules: &mut Vec<FileId>, id: FileId) {
    if modules.last() != Some(&id) {
        modules.push(id);
    }
}

/// The path segments of an alias specifier below its first segment, without a
/// query and a fragment. A specifier with one segment gives that segment
/// without its sigil.
fn alias_parts(specifier: &str) -> Vec<&str> {
    let end = specifier
        .char_indices()
        .skip(1)
        .find(|(_, char)| matches!(char, '?' | '#'))
        .map_or(specifier.len(), |(position, _)| position);
    let mut parts: Vec<&str> = specifier[..end]
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    if parts.len() > 1 {
        parts.remove(0);
    } else {
        parts = parts
            .iter()
            .map(|part| part.trim_start_matches(['@', '~', '#', '$']))
            .filter(|part| !part.is_empty())
            .collect();
    }
    let mut path = Vec::with_capacity(parts.len());
    for part in parts {
        match part {
            "." => {}
            ".." => {
                path.pop();
            }
            part => path.push(part),
        }
    }
    if path.is_empty() {
        path.push("index");
    }
    path
}

/// The last segments under which an import can name this file, each with the
/// directory that holds it. An index file also has the name of its directory,
/// and the last field is then true.
fn module_names(path: &Path) -> impl Iterator<Item = (&str, Option<&Path>, bool)> {
    let directory = path.parent();
    let file = path.file_name().and_then(|name| name.to_str());
    let stem = path.file_stem().and_then(|name| name.to_str());
    let base = stem.map(|stem| stem.strip_suffix(".d").unwrap_or(stem));
    let index = directory
        .filter(|_| base.is_some_and(|base| base.split('.').next() == Some("index")))
        .and_then(|directory| Some((directory.file_name()?.to_str()?, directory.parent(), true)));
    let stem = stem.filter(|_| stem != base);
    // An alias can add a suffix: `config` can name `config.production.js`.
    let variants = base
        .into_iter()
        .flat_map(|base| base.match_indices('.').map(|(end, _)| &base[..end]))
        .filter(|name| !name.is_empty());
    [file, stem, base]
        .into_iter()
        .flatten()
        .chain(variants)
        .map(move |name| (name, directory, false))
        .chain(index)
}

fn ends_with_parts(directory: &Path, parts: &[&str]) -> bool {
    directory.ends_with(parts.iter().collect::<PathBuf>())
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
    fn an_alias_names_the_modules_that_its_path_can_end_in() {
        let paths = [
            "/p/src/format.ts",
            "/p/src/lib/format.ts",
            "/p/src/index.ts",
            "/p/src/ui/card/index.ts",
            "/p/src/Card.vue",
            "/p/src/api.client.ts",
            "/p/src/types.d.ts",
            "/p/src/env/index.app.test.ts",
        ];
        for (specifier, expected) in [
            ("@/format", &[0, 1][..]),
            ("@/lib/format.js", &[1]),
            ("@/shared/format", &[0, 1]),
            ("$lib/format", &[0, 1]),
            ("#format", &[0, 1]),
            ("@/format.js#part", &[0, 1]),
            ("@app/index", &[2, 3, 7]),
            ("@/card", &[3]),
            ("@/ui/card/index", &[3]),
            ("@/", &[2, 3, 7]),
            ("@/Card.vue", &[4]),
            ("~/api.client?raw", &[5]),
            ("@/types", &[6]),
            ("@/api", &[5]),
            ("@/env", &[7]),
            ("@/index.app", &[7]),
            ("@/form", &[]),
            ("@/format/other", &[]),
            ("@/ui/card/.", &[3]),
            ("@/ui/card/sub/..", &[3]),
            ("@/ui/card.ts", &[]),
        ] {
            let modules = (0..).map(FileId).zip(paths.map(Path::new));
            let targets = alias_targets(std::iter::once(specifier), modules);
            let AliasTarget { full, last, .. } = &targets[0];
            let modules = if full.is_empty() { last } else { full };
            let found: Vec<u32> = modules.iter().map(|id| id.0).collect();
            assert_eq!(found, expected, "{specifier}");
        }
    }
}
