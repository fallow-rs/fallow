//! Duplicate-export tests for aliased-import wrappers and star re-export
//! overlays.

use std::path::PathBuf;

use rustc_hash::FxHashMap;

use fallow_types::extract::{ImportedName, ReExportInfo};
use oxc_span::Span;

use super::adapter::WALK_STEPS;
use super::find_duplicate_exports;
use super::tests::{build_duplicate_graph, test_config};
use crate::discover::{DiscoveredFile, EntryPoint, EntryPointSource, FileId};
use crate::extract::{ExportInfo, ImportInfo};
use crate::graph::ModuleGraph;
use crate::resolve::{ResolveResult, ResolvedImport, ResolvedModule, ResolvedReExport};
use crate::results::DuplicateExport;
use crate::suppress::SuppressionContext;

/// Add a declared `export * from` edge for each `(module, source)` pair.
fn add_star_re_exports(graph: &mut ModuleGraph, pairs: &[(usize, u32)]) {
    for &(module, source) in pairs {
        graph.add_test_re_export(
            module,
            FileId(source),
            ("*", "*"),
            false,
            oxc_span::Span::new(1, 30),
        );
    }
}

fn find(graph: &ModuleGraph) -> Vec<DuplicateExport> {
    let suppressions = SuppressionContext::empty();
    let config = test_config();
    find_duplicate_exports(graph, &config, &suppressions, &FxHashMap::default(), &[])
}

#[test]
fn duplicate_exports_direct_import_still_flagged() {
    let graph = build_duplicate_graph(
        &[
            ("/src/entry.ts", true),
            ("/src/a.ts", false),
            ("/src/b.ts", false),
        ],
        &[
            (1, "helper", false),
            (2, "helper", false),
            (2, "other", false),
        ],
        &[(0, 1, "helper", false), (1, 2, "other", false)],
    );
    let suppressions = SuppressionContext::empty();
    let config = test_config();
    let result = find_duplicate_exports(&graph, &config, &suppressions, &FxHashMap::default(), &[]);
    assert_eq!(
        result.len(),
        1,
        "directly connected files should still be flagged"
    );
}

fn duplicate_location_paths(duplicate: &DuplicateExport) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = duplicate
        .locations
        .iter()
        .map(|location| location.path.clone())
        .collect();
    paths.sort();
    paths
}

#[test]
fn duplicate_exports_flag_aliased_import_wrapper() {
    let graph = build_duplicate_graph(
        &[
            ("/src/entry.ts", true),
            ("/src/wrapper.ts", false),
            ("/src/core.ts", false),
        ],
        &[(1, "helper", false), (2, "helper", false)],
        &[
            (0, 1, "helper", false),
            (0, 2, "helper", false),
            (1, 2, "helper", false),
        ],
    );
    let result = find(&graph);
    assert_eq!(
        result.len(),
        1,
        "a wrapper that imports `helper` under an alias declares a second `helper`"
    );
    assert_eq!(
        duplicate_location_paths(&result[0]),
        vec![
            PathBuf::from("/src/core.ts"),
            PathBuf::from("/src/wrapper.ts")
        ]
    );
}

#[test]
fn duplicate_exports_skip_star_re_export_overlay() {
    let mut graph = build_duplicate_graph(
        &[
            ("/src/entry.ts", true),
            ("/src/overlay.ts", false),
            ("/src/core.ts", false),
        ],
        &[(1, "helper", false), (2, "helper", false)],
        &[(0, 1, "helper", false), (1, 2, "helper", false)],
    );
    add_star_re_exports(&mut graph, &[(1, 2)]);
    assert!(
        find(&graph).is_empty(),
        "an overlay that star re-exports `core.ts` and replaces `helper` is not an independent origin"
    );
}

#[test]
fn duplicate_exports_flag_wrapper_that_star_re_exports_another_module() {
    let mut graph = build_duplicate_graph(
        &[
            ("/src/entry.ts", true),
            ("/src/wrapper.ts", false),
            ("/src/core.ts", false),
            ("/src/unrelated.ts", false),
        ],
        &[
            (1, "helper", false),
            (2, "helper", false),
            (3, "other", false),
        ],
        &[(0, 1, "helper", false), (1, 2, "helper", false)],
    );
    add_star_re_exports(&mut graph, &[(1, 3)]);
    assert_eq!(
        find(&graph).len(),
        1,
        "a star re-export of a different module does not make the wrapper an overlay"
    );
}

#[test]
fn duplicate_exports_synthesized_star_edge_is_not_an_overlay() {
    let mut graph = build_duplicate_graph(
        &[
            ("/src/entry.ts", true),
            ("/src/wrapper.ts", false),
            ("/src/core.ts", false),
        ],
        &[(1, "helper", false), (2, "helper", false)],
        &[
            (0, 1, "helper", false),
            (0, 2, "helper", false),
            (1, 2, "helper", false),
        ],
    );
    graph.add_test_re_export(1, FileId(2), ("*", "*"), false, oxc_span::Span::default());
    assert_eq!(
        find(&graph).len(),
        1,
        "a star edge without a declaration span does not make the wrapper an overlay"
    );
}

#[test]
fn duplicate_exports_namespace_re_export_is_not_an_overlay() {
    let mut graph = build_duplicate_graph(
        &[
            ("/src/entry.ts", true),
            ("/src/wrapper.ts", false),
            ("/src/core.ts", false),
        ],
        &[(1, "helper", false), (2, "helper", false)],
        &[
            (0, 1, "helper", false),
            (0, 2, "helper", false),
            (1, 2, "helper", false),
        ],
    );
    graph.add_test_re_export(
        1,
        FileId(2),
        ("*", "core"),
        false,
        oxc_span::Span::new(1, 30),
    );
    assert_eq!(
        find(&graph).len(),
        1,
        "`export * as core from` does not re-export the full surface of `core.ts`"
    );
}

#[test]
fn duplicate_exports_overlay_keeps_independent_pair() {
    let mut graph = build_duplicate_graph(
        &[
            ("/src/entry.ts", true),
            ("/src/overlay.ts", false),
            ("/src/core.ts", false),
            ("/src/other.ts", false),
        ],
        &[
            (1, "helper", false),
            (2, "helper", false),
            (3, "helper", false),
        ],
        &[
            (0, 1, "helper", false),
            (1, 2, "helper", false),
            (0, 2, "helper", false),
            (0, 3, "helper", false),
        ],
    );
    add_star_re_exports(&mut graph, &[(1, 2)]);
    let result = find(&graph);
    assert_eq!(result.len(), 1);
    assert_eq!(
        duplicate_location_paths(&result[0]),
        vec![
            PathBuf::from("/src/core.ts"),
            PathBuf::from("/src/other.ts")
        ]
    );
}

#[test]
fn duplicate_exports_type_only_star_re_export_overlay() {
    let mut graph = build_duplicate_graph(
        &[
            ("/src/entry.ts", true),
            ("/src/overlay.ts", false),
            ("/src/core.ts", false),
        ],
        &[(1, "Props", true), (2, "Props", true)],
        &[(0, 1, "Props", true), (1, 2, "Props", true)],
    );
    add_star_re_exports(&mut graph, &[(1, 2)]);
    assert!(
        find(&graph).is_empty(),
        "a type overlay that star re-exports `core.ts` is not an independent origin"
    );
}

#[test]
fn duplicate_exports_keep_mutual_star_re_export_overlays() {
    let mut graph = build_duplicate_graph(
        &[
            ("/src/entry.ts", true),
            ("/src/a.ts", false),
            ("/src/b.ts", false),
        ],
        &[(1, "helper", false), (2, "helper", false)],
        &[
            (0, 1, "helper", false),
            (0, 2, "helper", false),
            (1, 2, "helper", false),
            (2, 1, "helper", false),
        ],
    );
    add_star_re_exports(&mut graph, &[(1, 2), (2, 1)]);
    let result = find(&graph);
    assert_eq!(
        result.len(),
        1,
        "two modules that overlay each other have no origin to derive from"
    );
    assert_eq!(
        duplicate_location_paths(&result[0]),
        vec![PathBuf::from("/src/a.ts"), PathBuf::from("/src/b.ts")]
    );
}

#[test]
fn duplicate_exports_skip_overlay_cycle_that_reaches_origin() {
    let mut graph = build_duplicate_graph(
        &[
            ("/src/entry.ts", true),
            ("/src/a.ts", false),
            ("/src/b.ts", false),
            ("/src/core.ts", false),
        ],
        &[
            (1, "helper", false),
            (2, "helper", false),
            (3, "helper", false),
        ],
        &[
            (0, 1, "helper", false),
            (0, 2, "helper", false),
            (1, 2, "helper", false),
            (2, 1, "helper", false),
            (2, 3, "helper", false),
        ],
    );
    add_star_re_exports(&mut graph, &[(1, 2), (2, 1), (2, 3)]);
    assert!(
        find(&graph).is_empty(),
        "overlays whose links reach `core.ts` derive their export from it"
    );
}

/// A project where `entry.ts` imports `v0` from `index.ts`, a barrel.
struct Barrel {
    modules: Vec<ResolvedModule>,
}

const ENTRY: usize = 0;
const BARREL: usize = 1;

impl Barrel {
    fn new() -> Self {
        let mut barrel = Self {
            modules: Vec::new(),
        };
        barrel.module("entry", &[]);
        barrel.module("index", &[]);
        barrel.import(ENTRY, BARREL, "v0", "v0", Span::new(1, 4));
        barrel
    }

    fn module(&mut self, stem: &str, names: &[String]) -> usize {
        let index = self.modules.len();
        self.modules.push(ResolvedModule {
            file_id: FileId(u32::try_from(index).expect("few test modules")),
            path: PathBuf::from(format!("/src/{stem}.ts")),
            exports: exports(names).into(),
            ..Default::default()
        });
        index
    }

    fn import(&mut self, importer: usize, source: usize, imported: &str, local: &str, span: Span) {
        let target = ResolveResult::InternalModule(self.modules[source].file_id);
        let info = ImportInfo::new(
            format!("./{source}"),
            ImportedName::Named(imported.to_string()),
            local.to_string(),
        )
        .with_spans(span, Span::default(), Span::default());
        self.modules[importer]
            .resolved_imports
            .push(ResolvedImport { info, target });
    }

    fn re_export(&mut self, source: usize, imported: &str, exported: &str) {
        let target = ResolveResult::InternalModule(self.modules[source].file_id);
        let info = ReExportInfo {
            source: format!("./{source}"),
            imported_name: imported.to_string(),
            exported_name: exported.to_string(),
            is_type_only: false,
            span: Span::new(1, 30),
            ..Default::default()
        };
        self.modules[BARREL]
            .re_exports
            .push(ResolvedReExport { info, target });
    }

    /// The findings and the walk steps of one `duplicate-export` run.
    fn analyze(&self) -> (usize, usize) {
        let files: Vec<DiscoveredFile> = self
            .modules
            .iter()
            .map(|module| DiscoveredFile {
                id: module.file_id,
                path: module.path.clone(),
                size_bytes: 0,
            })
            .collect();
        let entry_points = [EntryPoint {
            path: self.modules[ENTRY].path.clone(),
            source: EntryPointSource::ManualEntry,
        }];
        let graph = ModuleGraph::build(&self.modules, &entry_points, &files);
        let before = WALK_STEPS.get();
        let findings = find(&graph).len();
        (findings, WALK_STEPS.get() - before)
    }
}

fn exports(names: &[String]) -> Vec<ExportInfo> {
    names
        .iter()
        .map(|name| ExportInfo::named(name.clone(), false, Span::new(10, 20)))
        .collect()
}

fn barrel_names(count: usize) -> Vec<String> {
    (0..count).map(|index| format!("v{index}")).collect()
}

/// One `export { vI } from "./vI"` line for each name, and one `export *`.
fn named_re_exports_and_one_star(count: usize) -> Barrel {
    let mut barrel = Barrel::new();
    for name in barrel_names(count) {
        let source = barrel.module(&name, std::slice::from_ref(&name));
        barrel.re_export(source, &name, &name);
    }
    let extra = barrel.module("extra", &["extra".to_string()]);
    barrel.re_export(extra, "*", "*");
    barrel
}

/// The barrel star re-exports `core.ts` and replaces each of its names, so it is
/// an overlay of `core.ts` for each name.
fn overlay_of_each_name(count: usize) -> Barrel {
    let mut barrel = Barrel::new();
    let names = barrel_names(count);
    let core = barrel.module("core", &names);
    barrel.modules[BARREL].exports = exports(&names).into();
    for name in &names {
        barrel.import(BARREL, core, name, &format!("core_{name}"), Span::new(1, 4));
    }
    barrel.re_export(core, "*", "*");
    barrel
}

#[test]
fn duplicate_exports_walk_a_barrel_in_linear_work() {
    type Shape = fn(usize) -> Barrel;
    let shapes: [Shape; 2] = [named_re_exports_and_one_star, overlay_of_each_name];
    for (shape, build) in shapes.into_iter().enumerate() {
        let (small_findings, small) = build(100).analyze();
        let (large_findings, large) = build(400).analyze();

        assert_eq!((small_findings, large_findings), (0, 0), "shape {shape}");
        // Linear work grows by 4, quadratic work by 16.
        assert!(
            small > 0 && large <= 5 * small,
            "shape {shape}: {small} -> {large} steps"
        );
    }
}

#[test]
fn only_an_aliased_static_import_of_a_star_source_makes_an_overlay() {
    let import = Span::new(1, 4);
    for (local, span, star, findings) in [
        ("core_v0", import, "*", 0),
        // The same local name does not replace the binding.
        ("v0", import, "*", 1),
        // `import.meta.glob("./core.ts", { import: "v0" })` has no span.
        ("core_v0", Span::default(), "*", 1),
        // `export * as ns` does not forward the names.
        ("core_v0", import, "ns", 1),
    ] {
        let mut barrel = Barrel::new();
        let names = ["v0".to_string()];
        let core = barrel.module("core", &names);
        barrel.modules[BARREL].exports = exports(&names).into();
        barrel.import(ENTRY, core, "v0", "from_core", import);
        barrel.import(BARREL, core, "v0", local, span);
        barrel.re_export(core, "*", star);

        assert_eq!(barrel.analyze().0, findings, "{local} {span:?} {star}");
    }
}
