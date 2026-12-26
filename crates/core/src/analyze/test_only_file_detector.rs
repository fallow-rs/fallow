//! Report non-test source files reachable only from test-side files.

use std::collections::VecDeque;
use std::path::Path;

use fallow_config::Severity;
use fallow_types::output_dead_code::{TestImporters, TestOnlyFileFinding};
use fallow_types::results::TestOnlyFile;
use fixedbitset::FixedBitSet;
use rustc_hash::FxHashSet;

use crate::discover::FileId;
use crate::graph::{ModuleGraph, ModuleNode};
use crate::suppress::Rule;
use crate::test_side::TestSideMatcher;

use super::DeadCodeDetectorInput;
use super::predicates::{is_config_file, is_html_file};
use super::test_only_export_detector::is_colocated;

/// Find non-test, non-production-entry source files that are reachable in the
/// full graph, not reachable from any production entry point, and reached by
/// at least one test-side file.
///
/// Empty in `--production` mode (where such files are already reported as
/// `unused-file`) and when the rule is `off` for every path.
pub(super) fn run_test_only_file_detector(
    input: DeadCodeDetectorInput<'_>,
) -> Vec<TestOnlyFileFinding> {
    let config = input.config;
    if config.production() {
        return Vec::new();
    }
    if config.rules.test_only_files == Severity::Off
        && !config.overrides.iter().any(|override_config| {
            override_config
                .rules
                .test_only_files
                .is_some_and(|severity| severity != Severity::Off)
        })
    {
        return Vec::new();
    }

    let graph = input.graph;
    let matcher = TestSideMatcher::with_support_reach(config, graph);
    let support_reach = graph.support_reachable();
    let is_explicit_test_side = |module: &ModuleNode| {
        matcher.is_test_side_path(module)
            || (graph.test_entry_points.contains(&module.file_id)
                && !module.is_runtime_reachable()
                && !support_reach.contains(module.file_id.0 as usize))
    };

    let prod_reachable = compute_production_reachable(
        graph,
        input.public_api_entry_points,
        &support_reach,
        &is_explicit_test_side,
    );

    let mut findings: Vec<TestOnlyFileFinding> = graph
        .modules()
        .iter()
        .filter(|module| module.is_reachable() && !module.is_entry_point())
        .filter(|module| !prod_reachable.contains(module.file_id.0 as usize))
        .filter(|module| !is_explicit_test_side(module))
        .filter(|module| !is_config_file(&module.path) && !is_html_file(&module.path))
        .filter(|module| {
            !crate::graph::is_declaration_file_path(&module.path)
                && !graph.is_ambient_script_entry_point(module.file_id)
        })
        .filter(|module| {
            config.resolve_rules_for_path(&module.path).test_only_files != Severity::Off
        })
        .filter_map(|module| {
            let importer_paths = collect_reaching_test_importers(
                graph,
                module.file_id,
                &prod_reachable,
                &is_explicit_test_side,
            );
            if importer_paths.is_empty() {
                return None;
            }
            if input
                .suppressions
                .is_file_suppressed(module.file_id, Rule::TestOnlyFile)
            {
                return None;
            }
            let colocated_only = importer_paths
                .iter()
                .all(|importer| is_colocated(&module.path, importer));
            let test_importers = TestImporters::from_files(
                importer_paths
                    .iter()
                    .map(|path| path.to_path_buf())
                    .collect(),
            )?;
            Some(TestOnlyFileFinding::with_actions(TestOnlyFile {
                path: module.path.clone(),
                test_importers,
                colocated_only,
            }))
        })
        .collect();

    fallow_types::sort_rows(&mut findings, |a, b| a.file.path.cmp(&b.file.path));
    findings
}

/// Compute the set of modules reachable from all non-test entry points
/// (runtime entries, plugin/config entries, manual entries, `publicPackages`
/// entries, and support entries) without traversing through explicit test-side
/// files.
fn compute_production_reachable(
    graph: &ModuleGraph,
    public_api_entry_points: &FxHashSet<FileId>,
    support_reach: &FixedBitSet,
    is_explicit_test_side: &impl Fn(&ModuleNode) -> bool,
) -> FixedBitSet {
    let count = graph.module_count();
    let mut visited = FixedBitSet::with_capacity(count);
    let mut queue = VecDeque::new();

    let mut seed = |file_id: FileId| {
        let idx = file_id.0 as usize;
        if idx >= count || visited.contains(idx) {
            return;
        }
        let Some(module) = graph.module(file_id) else {
            return;
        };
        if is_explicit_test_side(module) {
            return;
        }
        visited.insert(idx);
        queue.push_back(file_id);
    };

    for &ep in &graph.entry_points {
        seed(ep);
    }
    for &ep in &graph.runtime_entry_points {
        seed(ep);
    }
    for &ep in public_api_entry_points {
        seed(ep);
    }
    for idx in support_reach.ones() {
        if let Ok(raw) = u32::try_from(idx) {
            seed(FileId(raw));
        }
    }

    while let Some(file_id) = queue.pop_front() {
        for target in graph.edges_for(file_id) {
            let target_idx = target.0 as usize;
            if target_idx >= count || visited.contains(target_idx) {
                continue;
            }
            let Some(target_module) = graph.module(target) else {
                continue;
            };
            if is_explicit_test_side(target_module) {
                continue;
            }
            visited.insert(target_idx);
            queue.push_back(target);
        }
    }

    visited
}

/// Walk reverse dependencies from `start` through non-production-reachable
/// modules to collect all explicit test-side files that reach `start`.
fn collect_reaching_test_importers<'graph>(
    graph: &'graph ModuleGraph,
    start: FileId,
    prod_reachable: &FixedBitSet,
    is_explicit_test_side: &impl Fn(&ModuleNode) -> bool,
) -> Vec<&'graph Path> {
    let mut visited = FxHashSet::default();
    visited.insert(start);
    let mut queue = VecDeque::new();
    queue.push_back(start);
    let mut importers = Vec::new();

    while let Some(curr) = queue.pop_front() {
        for &dep_id in graph.reverse_deps(curr) {
            if !visited.insert(dep_id) {
                continue;
            }
            let Some(dep_module) = graph.module(dep_id) else {
                continue;
            };
            if !dep_module.is_reachable() {
                continue;
            }
            if is_explicit_test_side(dep_module) {
                importers.push(dep_module.path.as_path());
            } else if !prod_reachable.contains(dep_id.0 as usize) {
                queue.push_back(dep_id);
            }
        }
    }

    importers
}
