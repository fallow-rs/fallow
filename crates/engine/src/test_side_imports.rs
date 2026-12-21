//! The imports of the files that production mode leaves out (issue #5251).
//!
//! A production run excludes test, story, fixture and bench files, the
//! `production.ignore` globs, and the files that only a support entry seeds.
//! Its graph has no edge from these files, so an export that only they import
//! reads as unused. The scan builds the graph of the same project without
//! production mode, and reads the references of the asked exports from the
//! test-side files of that graph. [`TestSideMatcher`] decides which files count
//! as test-side importers, including unseeded test files that match test
//! patterns when no test runner plugin is active.
//!
//! The scan keeps its persisted caches in a subfolder of the cache directory.
//! The graph cache holds one graph, so with a shared folder each production
//! run would replace the graph of the other mode.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use fallow_config::{ResolvedConfig, ResolvedConfigFlags};
use fallow_graph::graph::{ExportNamespace, ImportedNameRef, ModuleGraph, ModuleNode};
use fallow_types::discover::FileId;
use fallow_types::output_dead_code::TestImporters;
use fallow_types::results::AnalysisResults;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::EngineResult;
use crate::core_backend::TestSideMatcher;
use crate::run_beside::spawn_helper;
use crate::session::AnalysisSession;

/// The subfolder of the cache directory that the scan uses.
const SCAN_CACHE_DIR: &str = "test-side-scan";

/// One test-side file that references an export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TestSideImporter {
    /// Absolute path of the referencing file.
    pub path: PathBuf,
    /// True when the file uses the export as a value, false for a type-only
    /// use.
    pub value: bool,
}

/// The test-side importers of the exports that a scan was asked about.
#[derive(Debug, Default)]
pub struct TestSideImports {
    importers: FxHashMap<(PathBuf, String), Vec<TestSideImporter>>,
}

impl TestSideImports {
    /// The importers of `export_name` in `path`, sorted by path. Empty when no
    /// test-side file references the export, or when the scan was not asked
    /// about it.
    #[must_use]
    pub(crate) fn importers(&self, path: &Path, export_name: &str) -> &[TestSideImporter] {
        self.importers
            .get(&(path.to_path_buf(), export_name.to_string()))
            .map_or(&[], Vec::as_slice)
    }
}

/// Find the test-side importers of each export in `targets`, in a graph of
/// the project of `config` without production mode. Each target is the
/// absolute path of the declaring file and the export name.
///
/// # Errors
///
/// Returns an error when the scan analysis fails.
pub fn scan(
    config: &ResolvedConfig,
    targets: &[(PathBuf, String)],
) -> EngineResult<TestSideImports> {
    if targets.is_empty() {
        return Ok(TestSideImports::default());
    }
    // The scan is a second analysis of the same root. Its diagnostics, and
    // its warnings on stderr, are about the non-production view, so they must
    // not reach the report of the production run. Both guards are per thread,
    // and a scoped thread runs no other work. A worker of the thread pool
    // could pick up a task of a parallel analysis, such as the duplication
    // pass of a combined run, while it waits. The thread gets the stack size
    // of a pool worker, because the analysis recurses on deep inputs.
    std::thread::scope(|scope| {
        let helper = spawn_helper(scope, "fallow-test-side-scan", || {
            fallow_types::diagnostic_scope::with_scratch_diagnostics(|| {
                tracing::subscriber::with_default(
                    tracing::subscriber::NoSubscriber::default(),
                    || scan_on_this_thread(config, targets),
                )
            })
        })
        .map_err(|error| {
            crate::EngineError::new(format!(
                "failed to start the test-side import scan: {error}"
            ))
        })?;
        helper.join()
    })
}

fn scan_on_this_thread(
    config: &ResolvedConfig,
    targets: &[(PathBuf, String)],
) -> EngineResult<TestSideImports> {
    let mut scan_config = config.clone();
    scan_config.runtime = scan_config.runtime.without(ResolvedConfigFlags::PRODUCTION);
    scan_config.runtime = scan_config.runtime.with(ResolvedConfigFlags::QUIET);
    scan_config.cache_dir = config.cache_dir.join(SCAN_CACHE_DIR);
    let session = AnalysisSession::from_config_without_run(scan_config)?;
    let graph = session.build_module_graph()?;
    let matcher = TestSideMatcher::for_production_safety(config, graph.as_graph());
    Ok(collect_importers(graph.as_graph(), &matcher, targets))
}

/// Collect all test-side module ids for the production safety scan, including
/// non-runtime-reachable helpers reached from test roots via resolved edges.
fn collect_test_side_ids(graph: &ModuleGraph, matcher: &TestSideMatcher) -> FxHashSet<FileId> {
    let mut test_side = FxHashSet::default();
    let mut queue = VecDeque::new();
    for module in graph.modules() {
        if matcher.is_production_test_importer(module) && test_side.insert(module.file_id) {
            queue.push_back(module.file_id);
        }
    }
    while let Some(current) = queue.pop_front() {
        let Some(module) = graph.module(current) else {
            continue;
        };
        let neighbors = graph
            .edges_for(current)
            .into_iter()
            .chain(module.re_exports.iter().map(|re| re.source_file));
        for target_id in neighbors {
            if test_side.contains(&target_id) {
                continue;
            }
            let Some(target) = graph.module(target_id) else {
                continue;
            };
            if target.is_runtime_reachable() {
                continue;
            }
            if test_side.insert(target_id) {
                queue.push_back(target_id);
            }
        }
    }
    test_side
}

/// Record `importer` against each target `(file_id, export_name)` reached
/// directly or through barrel re-exports from `start`.
fn record_retained_binding<'g>(
    graph: &'g ModuleGraph,
    target_file_ids: &FxHashSet<FileId>,
    start: (FileId, &'g str),
    importer: (&'g Path, bool),
    retained: &mut FxHashMap<(FileId, &'g str), FxHashMap<&'g Path, bool>>,
) {
    let (from_path, is_value) = importer;
    let mut visited: FxHashSet<(FileId, &'g str)> = FxHashSet::default();
    let mut stack = vec![start];
    while let Some((file_id, export_name)) = stack.pop() {
        if !visited.insert((file_id, export_name)) {
            continue;
        }
        if target_file_ids.contains(&file_id) {
            *retained
                .entry((file_id, export_name))
                .or_default()
                .entry(from_path)
                .or_default() |= is_value;
        }
        let Some(module) = graph.module(file_id) else {
            continue;
        };
        for re_export in &module.re_exports {
            if re_export.exports_star() {
                stack.push((re_export.source_file, export_name));
            } else if re_export.exported_name(graph) == export_name {
                let source_name = re_export.imported_name(graph);
                if source_name != "*" {
                    stack.push((re_export.source_file, source_name));
                }
            }
        }
    }
}

/// Collect retained named/default imports and named re-exports from test-side
/// modules so unread bindings and re-exports still protect ESM linkage.
fn collect_retained_test_importers<'g>(
    graph: &'g ModuleGraph,
    test_side_ids: &FxHashSet<FileId>,
    target_file_ids: &FxHashSet<FileId>,
) -> FxHashMap<(FileId, &'g str), FxHashMap<&'g Path, bool>> {
    let mut retained: FxHashMap<(FileId, &'g str), FxHashMap<&'g Path, bool>> =
        FxHashMap::default();
    for &test_id in test_side_ids {
        let Some(from_module) = graph.module(test_id) else {
            continue;
        };
        let from_path = from_module.path.as_path();
        for (target_id, symbols) in graph.outgoing_symbol_edges(test_id) {
            for sym in symbols {
                let imported_name = match sym.imported_name {
                    ImportedNameRef::Named(name) => name,
                    ImportedNameRef::Default => "default",
                    ImportedNameRef::Namespace | ImportedNameRef::SideEffect => continue,
                };
                record_retained_binding(
                    graph,
                    target_file_ids,
                    (target_id, imported_name),
                    (from_path, !sym.is_type_only),
                    &mut retained,
                );
            }
        }
        for re_export in &from_module.re_exports {
            if re_export.imports_star() {
                continue;
            }
            record_retained_binding(
                graph,
                target_file_ids,
                (re_export.source_file, re_export.imported_name(graph)),
                (from_path, !re_export.is_type_only),
                &mut retained,
            );
        }
    }
    retained
}

/// Read the test-side references of each target export from `graph`, a
/// graph that has the test edges.
#[must_use]
fn collect_importers(
    graph: &ModuleGraph,
    matcher: &TestSideMatcher,
    targets: &[(PathBuf, String)],
) -> TestSideImports {
    let modules: FxHashMap<&Path, &ModuleNode> = graph
        .modules()
        .iter()
        .map(|module| (module.path.as_path(), module))
        .collect();
    let target_file_ids: FxHashSet<FileId> = targets
        .iter()
        .filter_map(|(path, _)| modules.get(path.as_path()).map(|module| module.file_id))
        .collect();
    let test_side_ids = collect_test_side_ids(graph, matcher);
    let retained = collect_retained_test_importers(graph, &test_side_ids, &target_file_ids);

    let mut importers: FxHashMap<(PathBuf, String), Vec<TestSideImporter>> = FxHashMap::default();
    for (path, export_name) in targets {
        let Some(module) = modules.get(path.as_path()) else {
            continue;
        };
        let Some(export) = module
            .exports
            .iter()
            .find(|export| export.name.matches_str(export_name))
        else {
            continue;
        };
        let mut found: FxHashMap<&Path, bool> = FxHashMap::default();
        for reference in &export.references {
            if !test_side_ids.contains(&reference.from_file) {
                continue;
            }
            let Some(from) = graph.module(reference.from_file) else {
                continue;
            };
            *found.entry(from.path.as_path()).or_default() |=
                reference.namespace == ExportNamespace::Value;
        }
        if let Some(retained_for_export) = retained.get(&(module.file_id, export_name.as_str())) {
            for (&from_path, &is_value) in retained_for_export {
                *found.entry(from_path).or_default() |= is_value;
            }
        }
        if found.is_empty() {
            continue;
        }
        let mut list: Vec<TestSideImporter> = found
            .into_iter()
            .map(|(path, value)| TestSideImporter {
                path: path.to_path_buf(),
                value,
            })
            .collect();
        list.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        importers.insert((path.clone(), export_name.clone()), list);
    }
    TestSideImports { importers }
}

/// Set `test_importers` on each unused-export and unused-type finding of a
/// production run that a test-side file imports. Does nothing outside
/// production mode or when the run has no such finding.
///
/// # Errors
///
/// Returns an error when the scan analysis fails.
pub(crate) fn attach_test_importers(
    results: &mut AnalysisResults,
    config: &ResolvedConfig,
) -> EngineResult<()> {
    if !config.production()
        || (results.unused_exports.is_empty() && results.unused_types.is_empty())
    {
        return Ok(());
    }
    let targets: Vec<(PathBuf, String)> = results
        .unused_exports
        .iter()
        .map(|finding| &finding.export)
        .chain(results.unused_types.iter().map(|finding| &finding.export))
        .map(|export| (export.path.clone(), export.export_name.clone()))
        .collect();
    let imports = scan(config, &targets)?;
    let importers_of = |export: &fallow_types::results::UnusedExport| {
        TestImporters::from_files(
            imports
                .importers(&export.path, &export.export_name)
                .iter()
                .map(|importer| importer.path.clone())
                .collect(),
        )
    };
    for finding in &mut results.unused_exports {
        finding.test_importers = importers_of(&finding.export);
    }
    for finding in &mut results.unused_types {
        finding.test_importers = importers_of(&finding.export);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use fallow_config::{FallowConfig, OutputFormat};

    use super::{TestSideImporter, scan};

    fn write_file(root: &Path, rel: &str, content: &str) {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent directory");
        }
        std::fs::write(path, content).expect("write fixture file");
    }

    fn write_runnerless_fixture(root: &Path) {
        write_file(
            root,
            "package.json",
            r#"{"name":"runnerless-scan","type":"module","main":"src/index.js"}"#,
        );
        write_file(
            root,
            "src/index.js",
            "import { usedInProd } from \"./lib.js\";\nconsole.log(usedInProd());\n",
        );
        write_file(
            root,
            "src/lib.js",
            "export const usedInProd = () => 1;\n\
             export const usedInTest = () => 2;\n\
             export const unreadImport = () => 3;\n\
             export const reExported = () => 4;\n\
             export const fromTestDir = () => 5;\n\
             export const viaHelper = () => 6;\n\
             export const orphanOnly = () => 7;\n\
             export const toolsOnly = () => 8;\n\
             export const dead = () => 9;\n",
        );
        write_file(
            root,
            "src/lib.test.js",
            "import test from \"node:test\";\n\
             import { usedInTest, unreadImport } from \"./lib.js\";\n\
             import { helper } from \"../tests/helper.js\";\n\
             export { reExported } from \"./lib.js\";\n\
             test(\"ok\", () => { usedInTest(); helper(); });\n",
        );
        write_file(
            root,
            "test/foo.js",
            "import test from \"node:test\";\n\
             import { fromTestDir } from \"../src/lib.js\";\n\
             test(\"dir\", () => { fromTestDir(); });\n",
        );
        write_file(
            root,
            "tests/helper.js",
            "import { viaHelper as value } from \"../src/lib.js\";\n\
             export const helper = () => value();\n",
        );
        write_file(
            root,
            "tests/orphan-helper.js",
            "import { orphanOnly } from \"../src/lib.js\";\nexport const h = () => orphanOnly();\n",
        );
        write_file(
            root,
            "tools/unused-helper.js",
            "import { toolsOnly } from \"../src/lib.js\";\nexport const t = () => toolsOnly();\n",
        );
    }

    #[test]
    fn scan_finds_importers_from_unseeded_test_files_and_skips_orphan_helpers() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let root = dir.path();
        write_runnerless_fixture(root);

        let config = FallowConfig::default().resolve(
            root.to_path_buf(),
            OutputFormat::Json,
            1,
            true,
            true,
            None,
        );
        let lib_path = root.join("src/lib.js");
        let imports = scan(
            &config,
            &[
                (lib_path.clone(), "usedInTest".to_string()),
                (lib_path.clone(), "unreadImport".to_string()),
                (lib_path.clone(), "reExported".to_string()),
                (lib_path.clone(), "fromTestDir".to_string()),
                (lib_path.clone(), "viaHelper".to_string()),
                (lib_path.clone(), "orphanOnly".to_string()),
                (lib_path.clone(), "toolsOnly".to_string()),
                (lib_path.clone(), "dead".to_string()),
            ],
        )
        .expect("test-side import scan succeeds");

        let lib_test = vec![TestSideImporter {
            path: root.join("src/lib.test.js"),
            value: true,
        }];
        assert_eq!(imports.importers(&lib_path, "usedInTest"), lib_test);
        assert_eq!(imports.importers(&lib_path, "unreadImport"), lib_test);
        assert_eq!(imports.importers(&lib_path, "reExported"), lib_test);
        assert_eq!(
            imports.importers(&lib_path, "fromTestDir"),
            &[TestSideImporter {
                path: root.join("test/foo.js"),
                value: true,
            }]
        );
        assert_eq!(
            imports.importers(&lib_path, "viaHelper"),
            &[TestSideImporter {
                path: root.join("tests/helper.js"),
                value: true,
            }]
        );
        assert!(imports.importers(&lib_path, "orphanOnly").is_empty());
        assert!(imports.importers(&lib_path, "toolsOnly").is_empty());
        assert!(imports.importers(&lib_path, "dead").is_empty());
    }
}
