//! Changed-file fast path for CRAP-only health scoring.
//!
//! When health computes file scores solely to evaluate `--max-crap` over an
//! explicit `changed_files` set (for example `fallow audit`), target-only maps
//! and unchanged-file scoring are skipped while changed-file CRAP scores,
//! scoped coverage gaps, and vital-sign counts stay equivalent to the full path.

use super::*;

/// Compute `FileScoreOutput` when only changed-file CRAP findings, scoped
/// coverage-gap flags, and scoped vital-sign counts are needed.
pub(in crate::health) fn compute_changed_crap_file_scores(
    input: FileScoreComputeInput<'_>,
    mut analysis_output: crate::results::DeadCodeAnalysisArtifacts,
    changed_files: &rustc_hash::FxHashSet<std::path::PathBuf>,
) -> Result<FileScoreOutput, String> {
    let retained_graph = analysis_output.graph.take().ok_or("graph not available")?;
    let test_coverage = input.test_reach.map_or_else(
        || retained_graph.static_test_coverage(),
        super::super::test_reach::TestReachGraph::static_test_coverage,
    );
    let graph = retained_graph.as_graph();
    let results = &analysis_output.results;

    let has_changed_html = changed_files.iter().any(|path| {
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("html"))
    });
    let module_by_id = build_changed_module_index(
        input.modules,
        input.file_paths,
        changed_files,
        has_changed_html,
    );
    let template_inherit = if has_changed_html {
        build_template_inherit_contexts(graph, test_coverage, &module_by_id, input.file_paths)
    } else {
        rustc_hash::FxHashMap::default()
    };

    let dead_code_maps = collect_changed_dead_code_maps(results, changed_files);
    let coverage = super::super::coverage_gaps::compute_coverage_gaps_for_paths(
        &super::super::coverage_gaps::CoverageGapInput {
            graph,
            test_coverage,
            file_paths: input.file_paths,
            module_by_id: &module_by_id,
            unused_exports: &dead_code_maps.exports_set,
            root: input.root,
            mocked_seams: input.mocked_seams,
            seam_scope: None,
        },
        changed_files,
    );
    let loop_ctx = FileScoreLoopCtx {
        graph,
        test_coverage,
        file_paths: input.file_paths,
        module_by_id: &module_by_id,
        unused_files: &dead_code_maps.files,
        unused_exports_by_path: &dead_code_maps.exports_by_path,
        template_inherit: &template_inherit,
        istanbul_coverage: input.istanbul_coverage,
        root: input.root,
        crap_thresholds: input.crap_thresholds,
    };
    let scored = score_changed_modules(&loop_ctx, changed_files);

    let unused_deps = results.unused_dependencies.len()
        + results.unused_dev_dependencies.len()
        + results.unused_optional_dependencies.len();
    let analysis_counts =
        build_file_score_analysis_counts(results, scored.total_exports, unused_deps);
    let analysis_snapshot =
        build_changed_analysis_counts_snapshot(results, changed_files, scored.module_export_counts);
    let template_inherit_provenance =
        build_template_inherit_provenance(template_inherit, input.file_paths);
    let prop_drilling_chains = std::mem::take(&mut analysis_output.results.prop_drilling_chains);
    let render_fan_in = analysis_output.results.render_fan_in.take();

    // Target, hotspot, Istanbul, and shallow-directory fields stay empty here.
    // Keep any new `FileScoreOutput` consumer aligned with the
    // `changed_crap_only` guard in `core_pipeline.rs`.
    Ok(FileScoreOutput {
        scores: scored.scores,
        coverage,
        circular_files: rustc_hash::FxHashSet::default(),
        top_complex_fns: rustc_hash::FxHashMap::default(),
        crap_target_fns: rustc_hash::FxHashMap::default(),
        entry_points: rustc_hash::FxHashSet::default(),
        value_export_counts: rustc_hash::FxHashMap::default(),
        unused_export_names: rustc_hash::FxHashMap::default(),
        cycle_members: rustc_hash::FxHashMap::default(),
        direct_callers: rustc_hash::FxHashMap::default(),
        analysis_counts,
        prop_drilling_chains,
        render_fan_in,
        analysis_snapshot,
        istanbul_matched: 0,
        istanbul_total: 0,
        istanbul_files_joined: 0,
        istanbul_files_total: 0,
        coverage_input_format: None,
        per_function_crap: scored.per_function_crap,
        template_inherit_provenance,
        static_links: None,
        shallow_directories: None,
    })
}

struct ChangedModuleScores {
    scores: Vec<FileHealthScore>,
    per_function_crap: rustc_hash::FxHashMap<std::path::PathBuf, Vec<PerFunctionCrap>>,
    module_export_counts: rustc_hash::FxHashMap<std::path::PathBuf, usize>,
    total_exports: usize,
}

/// Index parsed modules needed for changed-file scoring.
///
/// When any changed file is an HTML template, index all modules so template
/// inheritance can inspect unchanged TypeScript component owners.
fn build_changed_module_index<'a>(
    modules: &'a [crate::source::ModuleInfo],
    file_paths: &rustc_hash::FxHashMap<crate::discover::FileId, &std::path::PathBuf>,
    changed_files: &rustc_hash::FxHashSet<std::path::PathBuf>,
    include_all_for_templates: bool,
) -> rustc_hash::FxHashMap<crate::discover::FileId, &'a crate::source::ModuleInfo> {
    if include_all_for_templates {
        return modules
            .iter()
            .map(|module| (module.file_id, module))
            .collect();
    }
    let mut module_by_id = rustc_hash::FxHashMap::with_capacity_and_hasher(
        changed_files.len(),
        rustc_hash::FxBuildHasher,
    );
    for module in modules {
        if file_paths
            .get(&module.file_id)
            .is_some_and(|path| changed_files.contains(*path))
        {
            module_by_id.insert(module.file_id, module);
        }
    }
    module_by_id
}

struct ChangedDeadCodeMaps<'a> {
    files: rustc_hash::FxHashSet<&'a std::path::Path>,
    exports_by_path: rustc_hash::FxHashMap<&'a std::path::Path, usize>,
    exports_set: rustc_hash::FxHashSet<(&'a std::path::Path, String)>,
}

fn collect_changed_dead_code_maps<'a>(
    results: &'a crate::results::AnalysisResults,
    changed_files: &rustc_hash::FxHashSet<std::path::PathBuf>,
) -> ChangedDeadCodeMaps<'a> {
    let files = results
        .unused_files
        .iter()
        .filter(|file| changed_files.contains(&file.file.path))
        .map(|file| file.file.path.as_path())
        .collect();
    let mut exports_by_path: rustc_hash::FxHashMap<&'a std::path::Path, usize> =
        rustc_hash::FxHashMap::default();
    let mut exports_set = rustc_hash::FxHashSet::default();
    for export in &results.unused_exports {
        if changed_files.contains(&export.export.path) {
            let path = export.export.path.as_path();
            *exports_by_path.entry(path).or_default() += 1;
            exports_set.insert((path, export.export.export_name.clone()));
        }
    }
    ChangedDeadCodeMaps {
        files,
        exports_by_path,
        exports_set,
    }
}

fn score_changed_modules(
    loop_ctx: &FileScoreLoopCtx<'_>,
    changed_files: &rustc_hash::FxHashSet<std::path::PathBuf>,
) -> ChangedModuleScores {
    let mut scores = Vec::with_capacity(changed_files.len());
    let mut per_function_crap = rustc_hash::FxHashMap::with_capacity_and_hasher(
        changed_files.len(),
        rustc_hash::FxBuildHasher,
    );
    let mut module_export_counts = rustc_hash::FxHashMap::with_capacity_and_hasher(
        changed_files.len(),
        rustc_hash::FxBuildHasher,
    );
    let mut total_exports = 0usize;
    let global_crap = loop_ctx.crap_thresholds.resolver.global.crap;

    for node in loop_ctx.graph.modules() {
        total_exports += node.exports.len();
        let Some(path) = loop_ctx.file_paths.get(&node.file_id) else {
            continue;
        };
        if !changed_files.contains(*path) {
            continue;
        }
        let path_owned = (*path).clone();
        module_export_counts.insert(path_owned.clone(), node.exports.len());
        let score = compute_changed_file_score(
            loop_ctx,
            node,
            path_owned,
            global_crap,
            &mut per_function_crap,
        );
        if score.function_count > 0 {
            scores.push(score);
        }
    }
    scores.sort_by(|a, b| compare_file_score_triage(a, b, global_crap));

    ChangedModuleScores {
        scores,
        per_function_crap,
        module_export_counts,
        total_exports,
    }
}

fn compute_changed_file_score(
    ctx: &FileScoreLoopCtx<'_>,
    node: &fallow_graph::graph::ModuleNode,
    path_owned: std::path::PathBuf,
    global_crap: f64,
    per_function_crap: &mut rustc_hash::FxHashMap<std::path::PathBuf, Vec<PerFunctionCrap>>,
) -> FileHealthScore {
    let fan_in = ctx
        .graph
        .reverse_deps
        .get(node.file_id.0 as usize)
        .map_or(0, Vec::len);
    let fan_out = node.edge_range.len();
    let (total_cyclomatic, total_cognitive, function_count, lines) = ctx
        .module_by_id
        .get(&node.file_id)
        .map_or((0, 0, 0, 0), |module| aggregate_complexity(module));
    let (dead_code_ratio, complexity_density, maintainability_index) =
        compute_file_score_metrics(node, &path_owned, ctx, total_cyclomatic, lines, fan_out);
    let relative = path_owned.strip_prefix(ctx.root).unwrap_or(&path_owned);
    let suppressions = ctx
        .module_by_id
        .get(&node.file_id)
        .map_or(&[][..], |module| module.suppressions.as_slice());
    let ceilings = CrapCeilingLookup::new(ctx.crap_thresholds, relative, suppressions);
    let crap = compute_file_score_crap(node, ctx, &path_owned, &ceilings);
    record_per_function_crap(per_function_crap, &path_owned, crap.per_function);
    let crap_effective_threshold = crap
        .signals
        .min_ceiling
        .filter(|ceiling| (*ceiling - global_crap).abs() > f64::EPSILON);

    FileHealthScore {
        path: path_owned,
        fan_in,
        fan_out,
        dead_code_ratio,
        complexity_density,
        maintainability_index,
        total_cyclomatic,
        total_cognitive,
        function_count,
        lines,
        crap_max: crap.max,
        crap_above_threshold: crap.signals.above,
        crap_exempted: crap.signals.exempted,
        crap_suppressed: crap.signals.suppressed,
        crap_unsuppressed_max: (crap.signals.suppressed > 0)
            .then_some(crap.signals.unsuppressed_max),
        crap_unsuppressed_effective_threshold: (crap.signals.suppressed > 0)
            .then_some(crap.signals.unsuppressed_min_ceiling.unwrap_or(global_crap)),
        crap_effective_threshold,
    }
}

fn build_changed_analysis_counts_snapshot(
    results: &crate::results::AnalysisResults,
    changed_files: &rustc_hash::FxHashSet<std::path::PathBuf>,
    module_export_counts: rustc_hash::FxHashMap<std::path::PathBuf, usize>,
) -> AnalysisCountsSnapshot {
    let unused_file_paths = results
        .unused_files
        .iter()
        .filter(|file| changed_files.contains(&file.file.path))
        .map(|file| file.file.path.clone())
        .collect();
    let unused_export_paths = results
        .unused_exports
        .iter()
        .filter(|export| changed_files.contains(&export.export.path))
        .map(|export| export.export.path.clone())
        .chain(
            results
                .unused_types
                .iter()
                .filter(|ty| changed_files.contains(&ty.export.path))
                .map(|ty| ty.export.path.clone()),
        )
        .collect();
    let dep_matches = |dep_path: &std::path::Path| {
        dep_path
            .parent()
            .is_some_and(|dir| changed_files.iter().any(|path| path.starts_with(dir)))
    };
    let unused_dep_package_paths = results
        .unused_dependencies
        .iter()
        .map(|dep| &dep.dep.path)
        .chain(
            results
                .unused_dev_dependencies
                .iter()
                .map(|dep| &dep.dep.path),
        )
        .chain(
            results
                .unused_optional_dependencies
                .iter()
                .map(|dep| &dep.dep.path),
        )
        .filter(|path| dep_matches(path))
        .cloned()
        .collect();
    let circular_dep_groups = results
        .circular_dependencies
        .iter()
        .filter(|cycle| {
            cycle
                .cycle
                .files
                .iter()
                .any(|path| changed_files.contains(path))
        })
        .map(|cycle| cycle.cycle.files.clone())
        .collect();

    AnalysisCountsSnapshot {
        unused_file_paths,
        unused_export_paths,
        unused_dep_package_paths,
        circular_dep_groups,
        module_export_counts,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::health::subset_filter::SubsetFilter;
    use crate::health::threshold_overrides::{GlobalHealthThresholds, ThresholdOverrideResolver};
    use fallow_config::{HealthConfig, ResolvedConfig};
    use fallow_types::discover::FileId;
    use fallow_types::extract::{FunctionComplexity, ModuleInfo};
    use fallow_types::results::{
        AnalysisResults, CircularDependency, UnusedDependency, UnusedExport, UnusedFile,
    };

    fn make_module(id: u32, cyclomatic: u16, lines: usize) -> ModuleInfo {
        let mut module = ModuleInfo::empty(FileId(id));
        module.line_offsets = (0..lines).map(|i| (i * 10) as u32).collect();
        module.complexity.push(FunctionComplexity {
            name: format!("fn_{id}"),
            is_private_member: false,
            context_named: None,
            line: 1,
            col: 0,
            cyclomatic,
            cognitive: cyclomatic,
            line_count: lines as u32,
            param_count: 1,
            react_hook_count: 0,
            react_jsx_max_depth: 0,
            react_prop_count: 0,
            source_hash: None,
            contributions: Vec::new(),
            split_facts: None,
        });
        module
    }

    fn build_fixture_artifacts(
        pkg_a: &std::path::Path,
        pkg_b: &std::path::Path,
        file_a: &std::path::Path,
        file_b: &std::path::Path,
    ) -> crate::results::DeadCodeAnalysisArtifacts {
        let files = vec![
            fallow_types::discover::DiscoveredFile {
                id: FileId(0),
                path: file_a.to_path_buf(),
                size_bytes: 50,
            },
            fallow_types::discover::DiscoveredFile {
                id: FileId(1),
                path: file_b.to_path_buf(),
                size_bytes: 50,
            },
        ];
        let resolved_modules = vec![
            fallow_graph::resolve::ResolvedModule {
                file_id: FileId(0),
                path: file_a.to_path_buf(),
                exports: vec![fallow_types::extract::ExportInfo {
                    name: fallow_types::extract::ExportName::Named("a".to_owned()),
                    local_name: Some("a".to_owned()),
                    is_type_only: false,
                    visibility: fallow_types::extract::VisibilityTag::None,
                    expected_unused_reason: None,
                    span: oxc_span::Span::new(0, 1),
                    members: Vec::new(),
                    is_side_effect_used: false,
                    super_class: None,
                    deprecated: false,
                    deprecated_reason: None,
                }]
                .into(),
                ..Default::default()
            },
            fallow_graph::resolve::ResolvedModule {
                file_id: FileId(1),
                path: file_b.to_path_buf(),
                ..Default::default()
            },
        ];
        let graph = fallow_graph::graph::ModuleGraph::build(&resolved_modules, &[], &files);
        let mut results = AnalysisResults::default();
        results.unused_files.push(
            fallow_types::output_dead_code::UnusedFileFinding::with_actions(UnusedFile {
                path: file_b.to_path_buf(),
            }),
        );
        results.unused_exports.push(
            fallow_types::output_dead_code::UnusedExportFinding::with_actions(UnusedExport {
                path: file_a.to_path_buf(),
                export_name: "a".to_owned(),
                is_type_only: false,
                line: 1,
                col: 0,
                span_start: 0,
                is_re_export: false,
                deprecated: false,
                deprecated_reason: None,
            }),
        );
        for (pkg, name) in [(pkg_a, "unused-a"), (pkg_b, "unused-b")] {
            results.unused_dependencies.push(
                fallow_types::output_dead_code::UnusedDependencyFinding::with_actions(
                    UnusedDependency {
                        package_name: name.to_owned(),
                        location: fallow_types::results::DependencyLocation::Dependencies,
                        path: pkg.join("package.json"),
                        line: 1,
                        used_in_workspaces: Vec::new(),
                        declared_and_imported_in: Vec::new(),
                    },
                ),
            );
        }
        results.circular_dependencies.push(
            fallow_types::output_dead_code::CircularDependencyFinding::with_actions(
                CircularDependency {
                    files: vec![file_a.to_path_buf(), file_b.to_path_buf()],
                    length: 2,
                    line: 1,
                    col: 0,
                    edges: Vec::new(),
                    is_cross_package: false,
                },
            ),
        );
        crate::results::DeadCodeAnalysisArtifacts {
            results,
            timings: None,
            graph: Some(crate::module_graph::RetainedModuleGraph::from(graph)),
            modules: None,
            files: None,
            script_used_packages: rustc_hash::FxHashSet::default(),
            trace_provenance: crate::trace::TraceProvenance::default(),
            file_hashes: rustc_hash::FxHashMap::default(),
        }
    }

    fn counts_tuple(
        c: crate::vital_signs::AnalysisCounts,
    ) -> (usize, usize, usize, usize, usize, usize) {
        (
            c.total_exports,
            c.dead_files,
            c.dead_exports,
            c.unused_deps,
            c.circular_deps,
            c.total_deps,
        )
    }

    fn per_fn_tuples(
        items: Option<&Vec<PerFunctionCrap>>,
    ) -> Vec<(
        u32,
        u32,
        u64,
        Option<u64>,
        fallow_output::CoverageTier,
        fallow_output::CoverageSource,
    )> {
        items
            .into_iter()
            .flatten()
            .map(|entry| {
                (
                    entry.line,
                    entry.col,
                    entry.crap.to_bits(),
                    entry.coverage_pct.map(f64::to_bits),
                    entry.coverage_tier,
                    entry.coverage_source,
                )
            })
            .collect()
    }

    fn assert_outputs_equivalent(
        full: &mut FileScoreOutput,
        fast: &mut FileScoreOutput,
        config: &ResolvedConfig,
        changed: &rustc_hash::FxHashSet<std::path::PathBuf>,
        file_a: &std::path::PathBuf,
        file_b: &std::path::PathBuf,
    ) {
        let ignore_set = globset::GlobSet::empty();
        for output in [&mut *full, &mut *fast] {
            crate::health::filters::filter_coverage_gaps(
                &mut output.coverage.report,
                &mut output.coverage.runtime_paths,
                config,
                Some(changed),
                None,
                &ignore_set,
            );
        }
        assert_eq!(
            serde_json::to_value(&fast.coverage.report).expect("fast coverage json"),
            serde_json::to_value(&full.coverage.report).expect("full coverage json"),
        );
        assert_eq!(
            serde_json::to_value(&fast.scores).expect("fast scores json"),
            serde_json::to_value(&full.scores).expect("full scores json"),
        );
        for path in [file_a, file_b] {
            assert_eq!(
                per_fn_tuples(fast.per_function_crap.get(path)),
                per_fn_tuples(full.per_function_crap.get(path)),
            );
        }
        assert_eq!(
            counts_tuple(fast.analysis_counts),
            counts_tuple(full.analysis_counts)
        );
        let strict_subset: rustc_hash::FxHashSet<_> = std::iter::once(file_a.clone()).collect();
        for subset in [
            SubsetFilter::Paths(changed),
            SubsetFilter::Paths(&strict_subset),
            SubsetFilter::Full,
        ] {
            assert_eq!(
                counts_tuple(
                    fast.analysis_snapshot
                        .counts_for(&subset, &fast.analysis_counts)
                ),
                counts_tuple(
                    full.analysis_snapshot
                        .counts_for(&subset, &full.analysis_counts)
                ),
            );
        }
    }

    #[test]
    fn changed_crap_fast_path_matches_full_file_scores_and_scoped_counts() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().to_path_buf();
        let pkg_a = root.join("packages/a");
        let pkg_b = root.join("packages/b");
        let file_a = pkg_a.join("src/a.ts");
        let file_b = pkg_b.join("src/b.ts");
        std::fs::create_dir_all(pkg_a.join("src")).expect("mkdir a");
        std::fs::create_dir_all(pkg_b.join("src")).expect("mkdir b");
        std::fs::write(
            &file_a,
            "export function a(x: number) { return x > 0 ? 1 : 0; }\n",
        )
        .expect("write a");
        std::fs::write(
            &file_b,
            "export function b(x: number) { return x > 0 ? 1 : 0; }\n",
        )
        .expect("write b");

        let config = ResolvedConfig {
            root: root.clone(),
            health: HealthConfig::default(),
            ..crate::project_config::default_project_config(&root).config
        };
        let modules = vec![make_module(0, 8, 25), make_module(1, 12, 40)];
        let mut file_paths = rustc_hash::FxHashMap::default();
        file_paths.insert(FileId(0), &file_a);
        file_paths.insert(FileId(1), &file_b);
        let mut changed = rustc_hash::FxHashSet::default();
        changed.insert(file_a.clone());
        changed.insert(file_b.clone());

        let resolver = ThresholdOverrideResolver::new(
            &config.health.threshold_overrides,
            GlobalHealthThresholds {
                cyclomatic: 20,
                cognitive: 15,
                crap: 30.0,
                unit_size: 60,
            },
        );
        let full_input = FileScoreComputeInput {
            modules: &modules,
            file_paths: &file_paths,
            changed_files: Some(&changed),
            istanbul_coverage: None,
            root: &root,
            crap_thresholds: CrapScoreThresholds {
                resolver: &resolver,
                enforce_crap: true,
            },
            with_static_links: false,
            test_reach: None,
            mocked_seams: false,
        };
        let mut full = compute_file_scores(
            full_input,
            build_fixture_artifacts(&pkg_a, &pkg_b, &file_a, &file_b),
        )
        .expect("full scores");
        let mut fast = compute_changed_crap_file_scores(
            full_input,
            build_fixture_artifacts(&pkg_a, &pkg_b, &file_a, &file_b),
            &changed,
        )
        .expect("fast scores");

        assert_outputs_equivalent(&mut full, &mut fast, &config, &changed, &file_a, &file_b);
    }
}
