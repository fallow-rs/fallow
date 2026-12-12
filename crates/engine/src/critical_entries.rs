//! Eager closures of selected entry modules on one revision.
//!
//! The review brief compares the eager closure of each selected entry on the
//! base revision with the eager closure on the head revision. Each revision
//! gives one [`CriticalEntrySide`]. A side names modules by root-relative
//! path, never by `FileId`, so a side from a temporary base worktree joins the
//! head side by path.
//!
//! The eager closure is [`ModuleGraph::entry_load_closure`]: the modules that
//! load through static, value-carrying imports. Type-only imports, `import()`,
//! worker loads and declaration files are not in it. The closure says nothing
//! about package code or about execution time.

use std::path::Path;

use fallow_graph::graph::{ModuleGraph, is_declaration_file_path};
use fallow_types::discover::FileId;
use rustc_hash::FxHashMap;

use crate::module_graph::{RetainedModuleGraph, relative_key_path};

/// How one selector matched the modules of one revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CriticalEntryMatch {
    /// No module has the selected path.
    Missing,
    /// More than one module matches the selector without its extension. The
    /// paths are sorted.
    Ambiguous(Vec<String>),
    /// One module matches the selector.
    Found(FoundEntry),
}

/// The module that one selector matched, with its eager closure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundEntry {
    /// Root-relative path of the module.
    pub path: String,
    /// Whether a runtime entry point loads the module at runtime. A route
    /// over type-only imports does not count.
    pub reachable: bool,
    /// Root-relative paths of the eager closure, the entry included, sorted.
    pub eager: Vec<String>,
    /// The import that first reached each module of `eager`, at the same
    /// index. `None` for the entry. Empty when the side did not ask for the
    /// import tree.
    pub reached_by: Vec<Option<EagerLink>>,
}

/// The import that reached one module of an eager closure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EagerLink {
    /// Index of the importing module in [`FoundEntry::eager`].
    pub importer: u32,
    /// Byte offset of the import in the importer, when the edge has one.
    pub span_start: Option<u32>,
}

impl FoundEntry {
    /// The import chain from the entry to the module at `index` of `eager`,
    /// as indices into `eager`, the entry first. `None` without an import
    /// tree, or when the tree has a gap.
    #[must_use]
    pub fn chain_to(&self, index: usize) -> Option<Vec<usize>> {
        if self.reached_by.len() != self.eager.len() {
            return None;
        }
        let mut chain = vec![index];
        let mut cursor = index;
        while let Some(link) = self.reached_by.get(cursor)?.as_ref() {
            cursor = link.importer as usize;
            if chain.len() > self.eager.len() {
                return None;
            }
            chain.push(cursor);
        }
        chain.reverse();
        Some(chain)
    }
}

/// The match of each selector on one revision, in selector order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CriticalEntrySide {
    /// One match for each selector, in selector order.
    pub entries: Vec<CriticalEntryMatch>,
}

impl CriticalEntrySide {
    /// Move the eager paths of renamed files onto their head paths and drop
    /// the import tree, whose indices no longer hold. The matched path of
    /// each entry stays the path of this side.
    pub fn remap_eager_paths(&mut self, renames: &FxHashMap<String, String>) {
        for entry in &mut self.entries {
            if let CriticalEntryMatch::Found(found) = entry {
                for path in &mut found.eager {
                    if let Some(renamed) = renames.get(path.as_str()) {
                        path.clone_from(renamed);
                    }
                }
                found.eager.sort_unstable();
                found.eager.dedup();
                found.reached_by.clear();
            }
        }
    }
}

/// The canonical spelling of a selector: forward slashes, no leading `./`
/// and no trailing `/`.
#[must_use]
pub fn normalize_critical_entry(selector: &str) -> String {
    let mut text = selector.trim().replace('\\', "/");
    while let Some(rest) = text.strip_prefix("./") {
        text = rest.to_string();
    }
    text.trim_end_matches('/').to_string()
}

/// Match each selector against the modules of `graph` and compute the eager
/// closure of each module that matches. With `import_tree`, each closure
/// also keeps the import that first reached each module, for the witness of
/// the review brief.
///
/// A selector matches the module with the same root-relative path. When no
/// module has that path, the selector matches each module whose path without
/// its extension equals the selector. A declaration file never matches,
/// because it never loads.
#[must_use]
pub fn critical_entry_side(
    graph: &RetainedModuleGraph,
    root: &Path,
    selectors: &[String],
    import_tree: bool,
) -> CriticalEntrySide {
    let graph = graph.as_graph();
    let index = PathIndex::new(graph, root);
    let loaded = graph.runtime_loaded_modules();
    let entries = selectors
        .iter()
        .map(|selector| match index.lookup(selector) {
            Lookup::None => CriticalEntryMatch::Missing,
            Lookup::Many(paths) => CriticalEntryMatch::Ambiguous(paths),
            Lookup::One(id) => {
                let reachable = loaded
                    .binary_search_by_key(&id.0, |member| member.0)
                    .is_ok();
                CriticalEntryMatch::Found(found(graph, &index, id, reachable, import_tree))
            }
        })
        .collect();
    CriticalEntrySide { entries }
}

/// Root-relative paths of the runtime entry points of `graph`, sorted. A
/// declaration file is not in the list, because nothing loads it.
#[must_use]
pub fn runtime_entry_paths(graph: &RetainedModuleGraph, root: &Path) -> Vec<String> {
    let graph = graph.as_graph();
    let mut paths: Vec<String> = graph
        .runtime_entry_points
        .iter()
        .filter_map(|&id| graph.module(id))
        .filter(|module| !is_declaration_file_path(&module.path))
        .map(|module| relative_key_path(&module.path, root))
        .collect();
    paths.sort_unstable();
    paths.dedup();
    paths
}

/// The 1-based line of `byte_offset` in the file at the root-relative `path`.
/// `None` when the file cannot be read.
#[must_use]
pub fn line_of_offset(root: &Path, path: &str, byte_offset: u32) -> Option<u32> {
    let source = std::fs::read_to_string(root.join(path)).ok()?;
    let offsets = fallow_types::extract::compute_line_offsets(&source);
    Some(fallow_types::extract::byte_offset_to_line_col(&offsets, byte_offset).0)
}

fn found(
    graph: &ModuleGraph,
    index: &PathIndex,
    id: FileId,
    reachable: bool,
    import_tree: bool,
) -> FoundEntry {
    let mut members: Vec<(&str, FileId)> = graph
        .entry_load_closure(id)
        .eager
        .into_iter()
        .map(|member| (index.path_of(member), member))
        .collect();
    members.sort_unstable_by(|a, b| a.0.cmp(b.0));
    let reached_by = if import_tree {
        let position: FxHashMap<FileId, u32> = members
            .iter()
            .enumerate()
            .map(|(at, &(_, member))| (member, u32::try_from(at).unwrap_or(u32::MAX)))
            .collect();
        let mut links = vec![None; members.len()];
        for hop in graph.eager_import_tree(id) {
            if let (Some(&target), Some(&importer)) =
                (position.get(&hop.to), position.get(&hop.from))
            {
                links[target as usize] = Some(EagerLink {
                    importer,
                    span_start: hop.import_span_start,
                });
            }
        }
        links
    } else {
        Vec::new()
    };
    FoundEntry {
        path: index.path_of(id).to_string(),
        reachable,
        eager: members
            .into_iter()
            .map(|(path, _)| path.to_string())
            .collect(),
        reached_by,
    }
}

enum Lookup {
    None,
    One(FileId),
    Many(Vec<String>),
}

/// Root-relative path of each module, and the reverse map.
struct PathIndex {
    paths: Vec<String>,
    by_path: FxHashMap<String, FileId>,
}

impl PathIndex {
    fn new(graph: &ModuleGraph, root: &Path) -> Self {
        let paths: Vec<String> = graph
            .modules()
            .iter()
            .map(|module| relative_key_path(&module.path, root))
            .collect();
        let by_path = graph
            .modules()
            .iter()
            .zip(&paths)
            .filter(|(module, _)| !is_declaration_file_path(&module.path))
            .map(|(module, path)| (path.clone(), module.file_id))
            .collect();
        Self { paths, by_path }
    }

    fn path_of(&self, id: FileId) -> &str {
        self.paths.get(id.0 as usize).map_or("", String::as_str)
    }

    fn lookup(&self, selector: &str) -> Lookup {
        if let Some(&id) = self.by_path.get(selector) {
            return Lookup::One(id);
        }
        let mut matches: Vec<(&String, FileId)> = self
            .by_path
            .iter()
            .filter(|(path, _)| path_stem(path) == Some(selector))
            .map(|(path, &id)| (path, id))
            .collect();
        matches.sort_unstable_by(|a, b| a.0.cmp(b.0));
        match matches.as_slice() {
            [] => Lookup::None,
            [(_, id)] => Lookup::One(*id),
            many => Lookup::Many(many.iter().map(|(path, _)| (*path).clone()).collect()),
        }
    }
}

/// The path without the extension of its last segment. `None` when the last
/// segment has no extension.
#[must_use]
pub fn path_stem(path: &str) -> Option<&str> {
    let name_start = path.rfind('/').map_or(0, |slash| slash + 1);
    let dot = path[name_start..].rfind('.')?;
    (dot > 0).then(|| &path[..name_start + dot])
}

#[cfg(test)]
mod tests {
    use super::{EagerLink, FoundEntry, normalize_critical_entry, path_stem};

    #[test]
    fn a_selector_loses_its_leading_dot_slash_and_trailing_slash() {
        assert_eq!(normalize_critical_entry("./src/main.ts"), "src/main.ts");
        assert_eq!(normalize_critical_entry(".\\src\\main.ts"), "src/main.ts");
        assert_eq!(normalize_critical_entry("src/app/"), "src/app");
    }

    #[test]
    fn only_the_last_segment_loses_its_extension() {
        assert_eq!(path_stem("src/main.ts"), Some("src/main"));
        assert_eq!(path_stem("src.v2/main"), None);
        assert_eq!(path_stem("src/.env"), None);
    }

    #[test]
    fn a_chain_follows_the_import_tree_back_to_the_entry() {
        let link = |importer| {
            Some(EagerLink {
                importer,
                span_start: None,
            })
        };
        let found = FoundEntry {
            path: "a.ts".to_string(),
            reachable: true,
            eager: vec!["a.ts".into(), "b.ts".into(), "c.ts".into()],
            reached_by: vec![None, link(2), link(0)],
        };
        assert_eq!(found.chain_to(1), Some(vec![0, 2, 1]));
        assert_eq!(found.chain_to(0), Some(vec![0]));
    }
}
