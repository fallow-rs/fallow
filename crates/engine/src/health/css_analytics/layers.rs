//! Project-wide CSS cascade-layer resolution across local `@import` chains.
//!
//! Each stylesheet records its own declared layers, directly populated layers,
//! and top-level `@import` edges. During finalization, local `@import` chains
//! propagate named or anonymous cascade-layer contexts into imported
//! stylesheets, and declared ancestor layers match populated descendants
//! without materializing quadratic prefix sets.

use std::path::Path;

use fallow_config::ResolvedConfig;
use fallow_types::discover::{DiscoveredFile, FileId};
use fallow_types::extract::{CssAnalytics, CssImportLayer, CssLayerImport, ModuleInfo};
use rustc_hash::{FxHashMap, FxHashSet};

use super::super::runtime_filter::relative_to_root;

/// Maximum local `@import` chain depth explored for layer context propagation.
const MAX_IMPORT_LAYER_DEPTH: usize = 16;

/// Maximum distinct import contexts retained per stylesheet.
const MAX_CONTEXTS_PER_FILE: usize = 128;

/// Maximum DFS visits during layer context propagation across a project.
const MAX_PROPAGATION_VISITS: usize = 4096;

/// Maximum cumulative bytes of materialized qualified layer names per project.
const MAX_MATERIALIZED_LAYER_BYTES: usize = 1024 * 1024;

#[derive(Clone, Default, Debug)]
struct FileLayerFacts {
    declared_layers: Vec<String>,
    populated_layers: Vec<String>,
    layer_imports: Vec<CssLayerImport>,
}

/// Effective cascade-layer context in which a stylesheet is loaded.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum LayerImportContext {
    /// Loaded at top level (root stylesheet or unlayered import from root).
    Root,
    /// Loaded inside a named cascade layer path (CSS-serialized segments joined by `.`).
    Named(String),
    /// Loaded inside an anonymous `@import ... layer;` cascade layer.
    Anonymous,
}

impl LayerImportContext {
    fn apply_edge(&self, edge: &CssImportLayer) -> Self {
        match (self, edge) {
            (Self::Anonymous, _) | (_, CssImportLayer::Anonymous) => Self::Anonymous,
            (Self::Root, CssImportLayer::Unlayered) => Self::Root,
            (Self::Root, CssImportLayer::Named(name)) => Self::Named(name.clone()),
            (Self::Named(prefix), CssImportLayer::Unlayered) => Self::Named(prefix.clone()),
            (Self::Named(prefix), CssImportLayer::Named(name)) => {
                Self::Named(format!("{prefix}.{name}"))
            }
        }
    }
}

/// Panda reads one complete order statement before it generates CSS (#7849).
/// The extracted layer set also contains blocks and separate statements.
pub(super) fn panda_layer_markers(
    root: &Path,
    path: &Path,
    source: &str,
    analytics: &CssAnalytics,
) -> Vec<String> {
    if analytics.declared_layers.len() < 5
        || path.extension().is_none_or(|ext| ext != "css")
        || !source.contains("@layer")
    {
        return Vec::new();
    }
    let Some(required) = crate::core_backend::panda_postcss_layers(root, path) else {
        return Vec::new();
    };
    let css = super::blank_comments(source, super::BlockComments::Blank);
    for (statement, end) in super::keyframe_hints::statements(&css) {
        if end == b';'
            && let Some(list) = statement.trim_start().strip_prefix("@layer")
            && list.starts_with(char::is_whitespace)
            && let Some(names) = panda_order(list, &required)
        {
            return names;
        }
    }
    Vec::new()
}

/// A sublayer can supply a missing name. Prefer the name itself so that
/// unrelated sublayers in the same list still get a check.
fn panda_order(list: &str, required: &[String; 5]) -> Option<Vec<String>> {
    let names = list.split(',').map(str::trim);
    required
        .iter()
        .map(|name| {
            names
                .clone()
                .find(|&item| item == name)
                .or_else(|| {
                    names.clone().find(|item| {
                        item.strip_prefix(name)
                            .is_some_and(|rest| rest.starts_with('.'))
                    })
                })
                .map(str::to_owned)
        })
        .collect()
}

/// Project-level inputs needed to find stylesheets directly imported outside CSS.
#[derive(Clone, Copy)]
pub(super) struct LayerResolutionInputs<'a> {
    pub(super) files: &'a [DiscoveredFile],
    pub(super) modules: &'a [ModuleInfo],
    pub(super) config: &'a ResolvedConfig,
}

/// Project-wide per-stylesheet cascade-layer facts and local `@import` graph.
#[derive(Clone, Default, Debug)]
pub(super) struct LayerGraph {
    files: FxHashMap<String, FileLayerFacts>,
    file_order: Vec<String>,
}

impl LayerGraph {
    pub(super) fn record(&mut self, analytics: &CssAnalytics, rel: &str, panda_layers: &[String]) {
        if analytics.declared_layers.is_empty()
            && analytics.populated_layers.is_empty()
            && analytics.layer_imports.is_empty()
        {
            return;
        }
        let entry = self.files.entry(rel.to_owned()).or_insert_with(|| {
            self.file_order.push(rel.to_owned());
            FileLayerFacts::default()
        });
        entry.declared_layers.extend(
            analytics
                .declared_layers
                .iter()
                .filter(|name| !panda_layers.contains(name))
                .cloned(),
        );
        entry
            .populated_layers
            .extend(analytics.populated_layers.iter().cloned());
        entry
            .layer_imports
            .extend(analytics.layer_imports.iter().cloned());
    }

    /// Return `(layer_name, declarer_path)` for every cascade layer declared
    /// in top-level or named-import scope that has neither a direct population
    /// nor any populated descendant sublayer.
    pub(super) fn resolve_unused_layers(
        &self,
        inputs: LayerResolutionInputs<'_>,
    ) -> Vec<(String, String)> {
        if self.files.is_empty() {
            return Vec::new();
        }
        let direct_roots = direct_non_css_imported_stylesheets(
            inputs.files,
            inputs.modules,
            inputs.config,
            &self.files,
        );
        self.resolve_unused_layers_with_roots(&direct_roots)
    }

    fn resolve_unused_layers_with_roots(
        &self,
        direct_roots: &FxHashSet<String>,
    ) -> Vec<(String, String)> {
        let resolved_edges = self.build_resolved_edges();
        let file_contexts = self.propagate_contexts(&resolved_edges, direct_roots);
        let MaterializedLayers {
            declared,
            declarers,
            populated,
            bytes: _,
        } = self.materialize_layers(&file_contexts);

        let mut sorted_populated: Vec<&str> = populated.iter().map(String::as_str).collect();
        sorted_populated.sort_unstable();

        declared
            .into_iter()
            .filter(|name| {
                !populated.contains(name) && !has_populated_descendant(&sorted_populated, name)
            })
            .map(|name| {
                let path = declarers.get(&name).cloned().unwrap_or_default();
                (name, path)
            })
            .collect()
    }

    fn build_resolved_edges(&self) -> FxHashMap<&str, Vec<(&str, &CssImportLayer)>> {
        let mut edges: FxHashMap<&str, Vec<(&str, &CssImportLayer)>> = FxHashMap::default();
        for (rel, facts) in &self.files {
            for import in &facts.layer_imports {
                if let Some(target) = resolve_local_css_import(rel, &import.url, &self.files) {
                    edges
                        .entry(rel.as_str())
                        .or_default()
                        .push((target, &import.layer));
                }
            }
        }
        edges
    }

    fn propagate_contexts<'a>(
        &'a self,
        edges: &FxHashMap<&'a str, Vec<(&'a str, &'a CssImportLayer)>>,
        direct_roots: &FxHashSet<String>,
    ) -> FxHashMap<&'a str, Vec<LayerImportContext>> {
        let mut has_css_importer: FxHashSet<&str> = FxHashSet::default();
        for targets in edges.values() {
            for &(target, _) in targets {
                has_css_importer.insert(target);
            }
        }

        let mut walker = ContextWalker::default();
        let mut reachable: FxHashSet<&'a str> = FxHashSet::default();

        for rel in &self.file_order {
            if !has_css_importer.contains(rel.as_str()) || direct_roots.contains(rel) {
                mark_graph_reachable(rel.as_str(), edges, &mut reachable);
                walker.walk(rel.as_str(), &LayerImportContext::Root, edges);
            }
        }

        // Only files unreachable from any root (pure isolated CSS `@import`
        // cycles) get a deterministic root seed; depth-truncated descendants of
        // a root are already in `reachable` and are never promoted to `Root`.
        for rel in &self.file_order {
            if !reachable.contains(rel.as_str()) {
                mark_graph_reachable(rel.as_str(), edges, &mut reachable);
                walker.walk(rel.as_str(), &LayerImportContext::Root, edges);
            }
        }

        walker.contexts
    }

    fn materialize_layers(
        &self,
        file_contexts: &FxHashMap<&str, Vec<LayerImportContext>>,
    ) -> MaterializedLayers {
        let mut out = MaterializedLayers::default();
        for rel in &self.file_order {
            let (Some(facts), Some(contexts)) =
                (self.files.get(rel), file_contexts.get(rel.as_str()))
            else {
                continue;
            };
            for ctx in contexts {
                out.record_context(rel, facts, ctx);
            }
        }
        out
    }
}

#[derive(Default)]
struct MaterializedLayers {
    declared: FxHashSet<String>,
    declarers: FxHashMap<String, String>,
    populated: FxHashSet<String>,
    bytes: usize,
}

impl MaterializedLayers {
    fn record_context(&mut self, rel: &str, facts: &FileLayerFacts, ctx: &LayerImportContext) {
        let prefix = match ctx {
            LayerImportContext::Anonymous => return,
            LayerImportContext::Root => None,
            LayerImportContext::Named(prefix) => Some(prefix.as_str()),
        };
        for name in &facts.declared_layers {
            let qualified = qualify_layer(prefix, name);
            if self.try_insert_declared(qualified, rel) == InsertOutcome::CapReached {
                return;
            }
        }
        for name in &facts.populated_layers {
            let qualified = qualify_layer(prefix, name);
            if self.try_insert_populated(qualified) == InsertOutcome::CapReached {
                return;
            }
        }
    }

    fn try_insert_declared(&mut self, name: String, rel: &str) -> InsertOutcome {
        if self.declared.contains(&name) {
            return InsertOutcome::Recorded;
        }
        let next = self.bytes.saturating_add(name.len());
        if next > MAX_MATERIALIZED_LAYER_BYTES {
            return InsertOutcome::CapReached;
        }
        self.bytes = next;
        self.declarers
            .entry(name.clone())
            .or_insert_with(|| rel.to_owned());
        self.declared.insert(name);
        InsertOutcome::Recorded
    }

    fn try_insert_populated(&mut self, name: String) -> InsertOutcome {
        if self.populated.contains(&name) {
            return InsertOutcome::Recorded;
        }
        let next = self.bytes.saturating_add(name.len());
        if next > MAX_MATERIALIZED_LAYER_BYTES {
            return InsertOutcome::CapReached;
        }
        self.bytes = next;
        self.populated.insert(name);
        InsertOutcome::Recorded
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InsertOutcome {
    Recorded,
    CapReached,
}

fn qualify_layer(prefix: Option<&str>, name: &str) -> String {
    match prefix {
        Some(prefix) => format!("{prefix}.{name}"),
        None => name.to_owned(),
    }
}

#[derive(Default)]
struct ContextWalker<'a> {
    contexts: FxHashMap<&'a str, Vec<LayerImportContext>>,
    fully_explored: FxHashSet<(&'a str, LayerImportContext)>,
    active_stack: Vec<&'a str>,
    visits: usize,
}

impl<'a> ContextWalker<'a> {
    fn walk(
        &mut self,
        file: &'a str,
        context: &LayerImportContext,
        edges: &FxHashMap<&'a str, Vec<(&'a str, &'a CssImportLayer)>>,
    ) {
        if self.visits >= MAX_PROPAGATION_VISITS
            || self.fully_explored.contains(&(file, context.clone()))
        {
            return;
        }
        self.visits += 1;

        let entry = self.contexts.entry(file).or_default();
        if !entry.contains(context) {
            if entry.len() >= MAX_CONTEXTS_PER_FILE {
                return;
            }
            entry.push(context.clone());
        }
        if self.active_stack.len() >= MAX_IMPORT_LAYER_DEPTH {
            return;
        }
        let Some(targets) = edges.get(file) else {
            self.fully_explored.insert((file, context.clone()));
            return;
        };

        self.active_stack.push(file);
        let mut skipped_cycle = false;
        for &(target, edge) in targets {
            if self.active_stack.contains(&target) {
                skipped_cycle = true;
                continue;
            }
            let next_ctx = context.apply_edge(edge);
            self.walk(target, &next_ctx, edges);
        }
        self.active_stack.pop();

        if !skipped_cycle && self.visits < MAX_PROPAGATION_VISITS {
            self.fully_explored.insert((file, context.clone()));
        }
    }
}

fn mark_graph_reachable<'a>(
    start: &'a str,
    edges: &FxHashMap<&'a str, Vec<(&'a str, &'a CssImportLayer)>>,
    reachable: &mut FxHashSet<&'a str>,
) {
    let mut stack = vec![start];
    while let Some(node) = stack.pop() {
        if !reachable.insert(node) {
            continue;
        }
        if let Some(targets) = edges.get(node) {
            for &(target, _) in targets {
                if !reachable.contains(target) {
                    stack.push(target);
                }
            }
        }
    }
}

/// Return `true` when any sorted CSS-serialized populated layer path is a
/// descendant of `layer`. Because literal dots in identifiers are CSS-escaped
/// (`\.`), an unescaped `.` always separates cascade-layer hierarchy segments.
fn has_populated_descendant(sorted_populated: &[&str], layer: &str) -> bool {
    let mut prefix = String::with_capacity(layer.len() + 1);
    prefix.push_str(layer);
    prefix.push('.');
    let idx = sorted_populated.partition_point(|&entry| entry < prefix.as_str());
    sorted_populated
        .get(idx)
        .is_some_and(|entry| entry.starts_with(prefix.as_str()))
}

fn direct_non_css_imported_stylesheets(
    files: &[DiscoveredFile],
    modules: &[ModuleInfo],
    config: &ResolvedConfig,
    known_files: &FxHashMap<String, FileLayerFacts>,
) -> FxHashSet<String> {
    let mut roots: FxHashSet<String> = FxHashSet::default();
    if known_files.is_empty() || modules.is_empty() {
        return roots;
    }
    let path_by_id: FxHashMap<FileId, &Path> = files
        .iter()
        .map(|file| (file.id, file.path.as_path()))
        .collect();
    for module in modules {
        let Some(path) = path_by_id.get(&module.file_id) else {
            continue;
        };
        if is_stylesheet_extension(path) {
            continue;
        }
        let Some(importer_rel) = relative_to_root(path, &config.root) else {
            continue;
        };
        for import in &module.imports {
            if !import.is_type_only
                && import.style == fallow_types::extract::StyleImport::None
                && let Some(target) =
                    resolve_local_css_import(&importer_rel, &import.source, known_files)
            {
                roots.insert(target.to_owned());
            }
        }
        for import in &module.dynamic_imports {
            if let Some(target) =
                resolve_local_css_import(&importer_rel, &import.source, known_files)
            {
                roots.insert(target.to_owned());
            }
        }
    }
    roots
}

fn is_stylesheet_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("css")
                || ext.eq_ignore_ascii_case("scss")
                || ext.eq_ignore_ascii_case("sass")
                || ext.eq_ignore_ascii_case("less")
        })
}

fn resolve_local_css_import<'a>(
    importer_rel: &str,
    raw_url: &str,
    known_files: &'a FxHashMap<String, FileLayerFacts>,
) -> Option<&'a str> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("//")
        || trimmed.contains("://")
        || trimmed.starts_with("data:")
    {
        return None;
    }
    let without_suffix = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
    if without_suffix.is_empty() {
        return None;
    }
    let normalized = if let Some(rooted) = without_suffix.strip_prefix('/') {
        normalize_rel_path(rooted)?
    } else {
        let base_dir = importer_rel.rsplit_once('/').map_or("", |(dir, _)| dir);
        let joined = if base_dir.is_empty() {
            without_suffix.to_owned()
        } else {
            format!("{base_dir}/{without_suffix}")
        };
        normalize_rel_path(&joined)?
    };
    known_files
        .get_key_value(&normalized)
        .map(|(key, _)| key.as_str())
}

fn normalize_rel_path(path: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph_from(files: &[(&str, &str)]) -> LayerGraph {
        let mut graph = LayerGraph::default();
        for &(rel, source) in files {
            let analytics = fallow_extract::css_metrics::compute_css_analytics(source)
                .expect("standard CSS parses");
            graph.record(&analytics, rel, &[]);
        }
        graph
    }

    fn unused_sorted(graph: &LayerGraph, direct_roots: &[&str]) -> Vec<(String, String)> {
        let roots: FxHashSet<String> = direct_roots.iter().map(|&s| s.to_owned()).collect();
        let mut out = graph.resolve_unused_layers_with_roots(&roots);
        out.sort();
        out
    }

    #[test]
    fn ancestor_layer_is_credited_by_populated_sublayer_without_crediting_siblings() {
        let graph = graph_from(&[(
            "app.css",
            "@layer vendor, vendor.unused, empty;\n\
             @import \"./vendor.css\" layer(vendor.reset);\n",
        )]);
        assert_eq!(
            unused_sorted(&graph, &[]),
            vec![
                ("empty".to_string(), "app.css".to_string()),
                ("vendor.unused".to_string(), "app.css".to_string()),
            ]
        );
    }

    #[test]
    fn escaped_dot_ident_does_not_credit_sublayer_or_parent() {
        let graph = graph_from(&[(
            "app.css",
            "@layer vendor, vendor.reset, vendor\\.reset;\n\
             @import \"./x.css\" layer(vendor\\.reset);\n",
        )]);
        assert_eq!(
            unused_sorted(&graph, &[]),
            vec![
                ("vendor".to_string(), "app.css".to_string()),
                ("vendor.reset".to_string(), "app.css".to_string()),
            ]
        );
    }

    #[test]
    fn chained_local_import_propagates_named_layer_context_without_leaking_to_root() {
        let graph = graph_from(&[
            (
                "app.css",
                "@layer vendor.reset, reset;\n\
                 @import \"./vendor.css\" layer(vendor);\n",
            ),
            ("vendor.css", "@import \"./reset.css\" layer(reset);\n"),
            ("reset.css", "h1 { color: red; }\n"),
        ]);
        assert_eq!(
            unused_sorted(&graph, &[]),
            vec![("reset".to_string(), "app.css".to_string())]
        );
    }

    #[test]
    fn anonymous_import_isolates_imported_layers_from_top_level() {
        let graph = graph_from(&[
            (
                "app.css",
                "@layer reset;\n\
                 @import \"./mid.css\" layer;\n",
            ),
            ("mid.css", "@import \"./leaf.css\";\n"),
            ("leaf.css", "@layer reset { h1 { color: red; } }\n"),
        ]);
        assert_eq!(
            unused_sorted(&graph, &[]),
            vec![("reset".to_string(), "app.css".to_string())]
        );
    }

    #[test]
    fn direct_root_import_coexists_with_layered_css_import() {
        let graph = graph_from(&[
            (
                "app.css",
                "@layer vendor.reset, reset, empty;\n\
                 @import \"./vendor.css\" layer(vendor);\n",
            ),
            ("vendor.css", "@layer reset { h1 { color: red; } }\n"),
        ]);
        // When `vendor.css` is also imported directly from JS/TS, it populates
        // both `vendor.reset` (via `app.css`) and top-level `reset` (directly).
        assert_eq!(
            unused_sorted(&graph, &["vendor.css"]),
            vec![("empty".to_string(), "app.css".to_string())]
        );
    }

    #[test]
    fn cyclic_css_imports_terminate_and_preserve_unused_layers() {
        let graph = graph_from(&[
            (
                "a.css",
                "@layer empty;\n\
                 @import \"./b.css\" layer(x);\n",
            ),
            ("b.css", "@import \"./a.css\" layer(y);\n"),
        ]);
        assert_eq!(
            unused_sorted(&graph, &[]),
            vec![("empty".to_string(), "a.css".to_string())]
        );
    }

    #[test]
    fn mutual_import_diamond_is_order_independent() {
        let files_ab = [
            (
                "app.css",
                "@layer vendor.reset, reset, empty;\n\
                 @import \"./a.css\";\n\
                 @import \"./b.css\";\n",
            ),
            (
                "a.css",
                "@import \"./b.css\";\n\
                 @layer reset { h1 { color: red; } }\n",
            ),
            ("b.css", "@import \"./a.css\" layer(vendor);\n"),
        ];
        let files_ba = [
            (
                "app.css",
                "@layer vendor.reset, reset, empty;\n\
                 @import \"./b.css\";\n\
                 @import \"./a.css\";\n",
            ),
            files_ab[1],
            files_ab[2],
        ];
        let expected = vec![("empty".to_string(), "app.css".to_string())];
        assert_eq!(unused_sorted(&graph_from(&files_ab), &[]), expected);
        assert_eq!(unused_sorted(&graph_from(&files_ba), &[]), expected);
    }

    #[test]
    fn depth_capped_descendant_is_not_promoted_to_root() {
        let mut owned: Vec<(String, String)> = Vec::new();
        owned.push((
            "f0.css".to_string(),
            "@layer leaked;\n@import \"./f1.css\" layer(l0);\n".to_string(),
        ));
        for i in 1..=MAX_IMPORT_LAYER_DEPTH {
            owned.push((
                format!("f{i}.css"),
                format!("@import \"./f{}.css\" layer(l{i});\n", i + 1),
            ));
        }
        owned.push((
            format!("f{}.css", MAX_IMPORT_LAYER_DEPTH + 1),
            "@layer leaked { h1 { color: red; } }\n".to_string(),
        ));
        let refs: Vec<(&str, &str)> = owned
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        assert_eq!(
            unused_sorted(&graph_from(&refs), &[]),
            vec![("leaked".to_string(), "f0.css".to_string())]
        );
    }

    #[test]
    fn sfc_style_import_does_not_promote_layered_target_to_root() {
        let graph = graph_from(&[
            (
                "Card.vue",
                "@layer reset;\n\
                 @import \"./vendor.css\" layer(vendor);\n",
            ),
            ("vendor.css", "@layer reset { h1 { color: red; } }\n"),
        ]);
        let root = std::path::PathBuf::from("/proj");
        let files = vec![
            DiscoveredFile {
                id: FileId(0),
                path: root.join("Card.vue"),
                size_bytes: 0,
            },
            DiscoveredFile {
                id: FileId(1),
                path: root.join("vendor.css"),
                size_bytes: 0,
            },
        ];
        let mut module = ModuleInfo::empty(FileId(0));
        module.imports.push(
            fallow_types::extract::ImportInfo::new(
                "./vendor.css".to_string(),
                fallow_types::extract::ImportedName::SideEffect,
                String::new(),
            )
            .with_style(fallow_types::extract::StyleImport::Sass),
        );
        let config = fallow_config::FallowConfig::default().resolve(
            root,
            fallow_config::OutputFormat::Human,
            1,
            true,
            true,
            None,
        );
        let direct = direct_non_css_imported_stylesheets(&files, &[module], &config, &graph.files);
        assert!(
            direct.is_empty(),
            "style import must not mark root: {direct:?}"
        );
    }
}
