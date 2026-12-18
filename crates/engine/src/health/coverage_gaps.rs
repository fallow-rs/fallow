use crate::{discover::FileId, source::ModuleInfo, suppress};
use fallow_graph::graph::{
    EffectiveExportResolution, ExportNamespace, ExportSymbol, ModuleGraph, ModuleNode,
    is_declaration_file_path,
};
use fallow_output::{CoverageGapSummary, CoverageGaps, UntestedExport, UntestedFile};
use fallow_types::extract::{ExportName, ImportedName, SemanticFact};
use fallow_types::sort_rows;

use crate::module_graph::StaticTestCoverage;

pub struct CoverageGapData {
    pub report: CoverageGaps,
    pub runtime_paths: Vec<std::path::PathBuf>,
}

pub(super) fn build_coverage_summary(
    runtime_files: usize,
    covered_files: usize,
    untested_files: usize,
    untested_exports: usize,
    mocked_seams: usize,
) -> CoverageGapSummary {
    let file_coverage_pct = if runtime_files == 0 {
        100.0
    } else {
        ((covered_files as f64 / runtime_files as f64) * 1000.0).round() / 10.0
    };

    CoverageGapSummary {
        runtime_files,
        covered_files,
        file_coverage_pct,
        untested_files,
        untested_exports,
        mocked_seams,
    }
}

/// Whether a path is a stylesheet excluded from runtime coverage gaps.
fn is_excluded_coverage_extension(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| matches!(ext, "css" | "scss" | "less" | "sass"))
}

/// Whether the module opted out of coverage-gap reporting via a file suppression.
fn module_is_coverage_suppressed(
    module: Option<&ModuleInfo>,
    rule: fallow_types::suppress::Rule,
) -> bool {
    module.is_some_and(|m| suppress::is_file_suppressed(&m.suppressions, rule))
}

/// Whether a module declares no runtime code, so no test can run it.
///
/// A declaration file qualifies. Other modules qualify when they export at
/// least one name, no export is a value export (see [`is_value_export`]), every
/// star re-export is type-only, and they have no runtime statement or
/// declaration, function, CommonJS export, side-effect import, dynamic import,
/// or `require()` call. A module with no exports can run side effects, so it
/// does not qualify. Each named re-export also has an entry in `node.exports`.
fn declares_only_types(graph: &ModuleGraph, node: &ModuleNode, module: &ModuleInfo) -> bool {
    let is_ts_source = node
        .path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| matches!(ext, "ts" | "tsx"));
    if is_declaration_file_path(&node.path)
        || (is_ts_source
            && module.declaration_scope.is_ambient_script()
            && module.parse_error_count == 0
            && !module.parse_panicked())
    {
        return true;
    }
    let exports_something = !node.exports.is_empty() || !node.re_exports.is_empty();
    exports_something
        && node
            .exports
            .iter()
            .all(|export| !is_value_export(graph, node.file_id, Some(module), export))
        && node
            .re_exports
            .iter()
            .all(|re_export| re_export.is_type_only || !re_export.exports_star())
        && !module.has_cjs_exports()
        && !module
            .semantic_facts
            .contains(&SemanticFact::TopLevelRuntimeStatement)
        && module.complexity.is_empty()
        && module.dynamic_imports.is_empty()
        && module.dynamic_import_patterns.is_empty()
        && module.require_calls.is_empty()
        && module
            .imports
            .iter()
            .all(|import| !matches!(import.imported_name(), ImportedName::SideEffect))
}

fn is_erased_ambient_export(module: Option<&ModuleInfo>, export: &ExportSymbol) -> bool {
    module.is_some_and(|module| {
        module
            .semantic_facts
            .contains(&SemanticFact::AmbientValueExport(export.span.start))
    })
}

/// Whether an export can carry runtime code.
///
/// A re-export without the `type` keyword is not type-only in the graph, but
/// TypeScript erases it when its name resolves only to a type alias or an
/// interface (issue #5361). Such an export has a type binding and no value
/// binding. An export with no binding in either namespace, for example a
/// re-export from an unresolved package, stays a value export.
/// An `export declare` value declaration occupies value space in the graph,
/// but TypeScript erases it at emit time, so it carries no runtime code.
fn is_value_export(
    graph: &ModuleGraph,
    file_id: FileId,
    module: Option<&ModuleInfo>,
    export: &ExportSymbol,
) -> bool {
    if export.is_type_only || is_erased_ambient_export(module, export) {
        return false;
    }
    let name = match &export.name {
        ExportName::Named(name) => name.as_str(),
        ExportName::Default => "default",
    };
    let resolves_in = |namespace| {
        !matches!(
            graph.resolve_export(file_id, name, namespace),
            EffectiveExportResolution::Missing
        )
    };
    resolves_in(ExportNamespace::Value) || !resolves_in(ExportNamespace::Type)
}

/// Untested value exports of one module: those with no test-reachable
/// reference and not already flagged unused. The flag marks an export that
/// only tests which mock its module reference.
fn untested_exports(
    test_coverage: StaticTestCoverage<'_>,
    file_id: FileId,
    value_exports: &[&ExportSymbol],
    module: &ModuleInfo,
    path: &std::path::Path,
    unused_exports: &rustc_hash::FxHashSet<(&std::path::Path, String)>,
) -> Vec<(UntestedExport, bool)> {
    let mut exports = Vec::new();
    for &export in value_exports {
        if unused_exports.contains(&(path, export.name.to_string())) {
            continue;
        }

        let has_test_dependency = test_coverage.covers_any_reference(file_id, export);
        if has_test_dependency {
            continue;
        }

        let (line, col) =
            fallow_types::extract::byte_offset_to_line_col(&module.line_offsets, export.span.start);
        let mocked_only = test_coverage.is_mocked_only(file_id, export);
        exports.push((
            UntestedExport {
                path: path.to_path_buf(),
                export_name: export.name.to_string(),
                line,
                col,
            },
            mocked_only,
        ));
    }
    exports
}

/// Accumulated coverage-gap scan results before sorting and wrapping.
struct CoverageGapScan {
    runtime_files: usize,
    covered_files: usize,
    runtime_paths: Vec<std::path::PathBuf>,
    /// The files of `runtime_paths`, by id. Mocked seams start at them.
    runtime_ids: Vec<FileId>,
    files: Vec<UntestedFile>,
    exports: Vec<(UntestedExport, bool)>,
}

/// Walk runtime-reachable modules, collecting untested files and exports.
///
/// When `changed_files` is `Some`, modules outside that set are skipped before
/// export inspection. Subsequent path filtering applies the same changed-file
/// predicate, so the filtered report is identical.
fn scan_runtime_files(
    graph: &ModuleGraph,
    test_coverage: StaticTestCoverage<'_>,
    file_paths: &rustc_hash::FxHashMap<FileId, &std::path::PathBuf>,
    module_by_id: &rustc_hash::FxHashMap<FileId, &ModuleInfo>,
    unused_exports: &rustc_hash::FxHashSet<(&std::path::Path, String)>,
    changed_files: Option<&rustc_hash::FxHashSet<std::path::PathBuf>>,
) -> CoverageGapScan {
    let mut scan = CoverageGapScan {
        runtime_files: 0,
        covered_files: 0,
        runtime_paths: Vec::new(),
        runtime_ids: Vec::new(),
        files: Vec::new(),
        exports: Vec::new(),
    };

    for node in graph.modules() {
        if !node.is_runtime_reachable() {
            continue;
        }

        let Some(path) = file_paths.get(&node.file_id) else {
            continue;
        };

        if changed_files.is_some_and(|changed| !changed.contains(*path)) {
            continue;
        }

        if is_excluded_coverage_extension(path) {
            continue;
        }

        let module = module_by_id.get(&node.file_id).copied();
        let skip_file =
            module_is_coverage_suppressed(module, fallow_types::suppress::Rule::UntestedFile);
        let skip_export =
            module_is_coverage_suppressed(module, fallow_types::suppress::Rule::UntestedExport);
        if skip_file && skip_export {
            continue;
        }
        if module.is_some_and(|module| declares_only_types(graph, node, module)) {
            continue;
        }

        let value_exports: Vec<&ExportSymbol> = node
            .exports
            .iter()
            .filter(|export| is_value_export(graph, node.file_id, module, export))
            .collect();

        if !skip_file {
            scan.runtime_paths.push((*path).clone());
            scan.runtime_ids.push(node.file_id);
            scan.runtime_files += 1;
            if test_coverage.covers_file(node.file_id) {
                scan.covered_files += 1;
            } else {
                scan.files.push(UntestedFile {
                    path: (*path).clone(),
                    value_export_count: value_exports.len(),
                });
            }
        }
        if skip_export {
            continue;
        }
        let Some(module) = module else {
            continue;
        };

        scan.exports.extend(untested_exports(
            test_coverage,
            node.file_id,
            &value_exports,
            module,
            path,
            unused_exports,
        ));
    }

    scan
}

/// Sort, wrap, and summarize the scan results into the final report data.
fn build_coverage_gap_data(
    scan: CoverageGapScan,
    seam_coverage: Option<StaticTestCoverage<'_>>,
    seam_scope: Option<&rustc_hash::FxHashSet<std::path::PathBuf>>,
    root: &std::path::Path,
) -> CoverageGapData {
    let mocked_seams = seam_coverage
        .map(|coverage| {
            let importers: Vec<FileId> = scan
                .runtime_ids
                .iter()
                .zip(&scan.runtime_paths)
                .filter(|(_, path)| seam_scope.is_none_or(|scope| scope.contains(*path)))
                .map(|(&id, _)| id)
                .collect();
            super::mocked_seams::collect(coverage, &importers, root)
        })
        .unwrap_or_default();
    let CoverageGapScan {
        runtime_files,
        covered_files,
        runtime_paths,
        runtime_ids: _,
        mut files,
        mut exports,
    } = scan;

    sort_rows(&mut files, |a, b| a.path.cmp(&b.path));
    sort_rows(&mut exports, |(a, _), (b, _)| {
        a.path
            .cmp(&b.path)
            .then_with(|| a.export_name.cmp(&b.export_name))
            .then_with(|| a.line.cmp(&b.line))
    });

    let untested_file_count = files.len();
    let untested_export_count = exports.len();
    let wrapped_files: Vec<fallow_output::UntestedFileFinding> = files
        .into_iter()
        .map(|file| fallow_output::UntestedFileFinding::with_actions(file, root))
        .collect();
    let wrapped_exports: Vec<fallow_output::UntestedExportFinding> = exports
        .into_iter()
        .map(|(export, mocked_only)| {
            fallow_output::UntestedExportFinding::with_reach_actions(export, root, mocked_only)
        })
        .collect();

    CoverageGapData {
        report: CoverageGaps {
            summary: build_coverage_summary(
                runtime_files,
                covered_files,
                untested_file_count,
                untested_export_count,
                mocked_seams.len(),
            ),
            files: wrapped_files,
            exports: wrapped_exports,
            mocked_seams,
        },
        runtime_paths,
    }
}

/// Compute coverage gaps for every runtime file.
fn compute_coverage_gaps(input: &CoverageGapInput<'_>) -> CoverageGapData {
    scan_and_build(input, None)
}

/// Inputs for [`compute_coverage_gaps_for_paths`].
pub(super) struct CoverageGapInput<'a> {
    pub(super) graph: &'a ModuleGraph,
    pub(super) test_coverage: StaticTestCoverage<'a>,
    pub(super) file_paths: &'a rustc_hash::FxHashMap<FileId, &'a std::path::PathBuf>,
    pub(super) module_by_id: &'a rustc_hash::FxHashMap<FileId, &'a ModuleInfo>,
    pub(super) unused_exports: &'a rustc_hash::FxHashSet<(&'a std::path::Path, String)>,
    pub(super) root: &'a std::path::Path,
    /// Compute the mocked seams. Only a run that reports coverage gaps
    /// needs them.
    pub(super) mocked_seams: bool,
    /// The files whose seams the run reports, when it scopes the report to
    /// changed files after the scan. `None` reports every file.
    pub(super) seam_scope: Option<&'a rustc_hash::FxHashSet<std::path::PathBuf>>,
}

/// Compute coverage gaps restricted to `changed_files`.
pub(super) fn compute_coverage_gaps_for_paths(
    input: &CoverageGapInput<'_>,
    changed_files: &rustc_hash::FxHashSet<std::path::PathBuf>,
) -> CoverageGapData {
    scan_and_build(input, Some(changed_files))
}

fn scan_and_build(
    input: &CoverageGapInput<'_>,
    changed_files: Option<&rustc_hash::FxHashSet<std::path::PathBuf>>,
) -> CoverageGapData {
    let scan = scan_runtime_files(
        input.graph,
        input.test_coverage,
        input.file_paths,
        input.module_by_id,
        input.unused_exports,
        changed_files,
    );
    build_coverage_gap_data(
        scan,
        input.mocked_seams.then_some(input.test_coverage),
        changed_files.or(input.seam_scope),
        input.root,
    )
}

/// The module index and the coverage gaps that file scoring reads.
pub(super) struct FileScoreCoverageSetup<'a> {
    pub(super) module_by_id:
        rustc_hash::FxHashMap<crate::discover::FileId, &'a crate::source::ModuleInfo>,
    pub(super) coverage: CoverageGapData,
}

/// Index the modules by id and compute the coverage gaps of the project.
pub(super) fn prepare_file_score_coverage_setup<'a>(
    input: &super::scoring::FileScoreComputeInput<'a>,
    results: &crate::results::AnalysisResults,
    graph: &ModuleGraph,
    test_coverage: StaticTestCoverage<'_>,
) -> FileScoreCoverageSetup<'a> {
    let module_by_id: rustc_hash::FxHashMap<_, _> =
        input.modules.iter().map(|m| (m.file_id, m)).collect();
    let unused_exports: rustc_hash::FxHashSet<(&std::path::Path, String)> = results
        .unused_exports
        .iter()
        .map(|export| {
            (
                export.export.path.as_path(),
                export.export.export_name.clone(),
            )
        })
        .collect();
    let coverage = compute_coverage_gaps(&CoverageGapInput {
        graph,
        test_coverage,
        file_paths: input.file_paths,
        module_by_id: &module_by_id,
        unused_exports: &unused_exports,
        root: input.root,
        mocked_seams: input.mocked_seams,
        seam_scope: input.changed_files,
    });
    FileScoreCoverageSetup {
        module_by_id,
        coverage,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use fallow_graph::resolve::ResolvedModule;
    use fallow_types::discover::DiscoveredFile;

    use super::*;

    fn analyze_module(path: &str, source: &str) -> (ModuleGraph, ModuleInfo) {
        let file_id = FileId(0);
        let path = PathBuf::from(path);
        let module = fallow_extract::parse_source_to_module(file_id, &path, source, 0, false);
        let resolved = ResolvedModule {
            file_id,
            path: path.clone(),
            exports: std::sync::Arc::clone(&module.exports),
            ..Default::default()
        };
        let files = [DiscoveredFile {
            id: file_id,
            path,
            size_bytes: source.len() as u64,
            metadata: None,
        }];
        let graph = ModuleGraph::build(&[resolved], &[], &files);
        (graph, module)
    }

    #[test]
    fn ambient_value_exports_do_not_count_as_runtime_coverage_gaps() {
        let (ambient_graph, ambient_module) = analyze_module(
            "/p/src/ambient.ts",
            "export declare function f(): void;\n\
             export declare const c: number;\n\
             export declare class Cls {}\n\
             export declare enum Mode { A }\n",
        );
        let ambient_node = ambient_graph.module(FileId(0)).expect("ambient node");
        assert!(
            declares_only_types(&ambient_graph, ambient_node, &ambient_module),
            "a module with only erased `export declare` declarations has no runtime code"
        );
        assert!(
            ambient_node.exports.iter().all(|export| !is_value_export(
                &ambient_graph,
                FileId(0),
                Some(&ambient_module),
                export
            )),
            "erased ambient declarations must not count as runtime value exports"
        );

        let (mixed_graph, mixed_module) = analyze_module(
            "/p/src/mixed.ts",
            "export declare function f(): void;\n\
             export function g(): void {}\n",
        );
        let mixed_node = mixed_graph.module(FileId(0)).expect("mixed node");
        assert!(
            !declares_only_types(&mixed_graph, mixed_node, &mixed_module),
            "a module with a runtime function still counts as a runtime file"
        );
        let runtime_names: Vec<String> = mixed_node
            .exports
            .iter()
            .filter(|export| is_value_export(&mixed_graph, FileId(0), Some(&mixed_module), export))
            .map(|export| export.name.to_string())
            .collect();
        assert_eq!(runtime_names, ["g"]);
    }
}
