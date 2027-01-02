mod absent_component_listener;
mod absent_component_prop;
mod absent_component_slot;
mod constant_parameter;
pub(crate) mod contract_consumers;
mod cycle_allow;
mod cycle_finding;
mod structural_cycle_detectors;
use structural_cycle_detectors::{run_package_cycle_detector, run_re_export_cycle_detector};
mod boundary;
mod boundary_calls;
mod boundary_coverage;
mod build_output_entries;
mod bundle_externalization;
mod class_member_rules;
mod component_callers;
mod component_health;
mod dependency_detectors;
mod deprecated_exports;
mod duplicate_export_aliases;
mod duplicate_prop_shape;
mod dynamic_segment_name_conflict;
mod effect;
mod finding_confidence;
mod gitignored_targets;
mod graph_confidence;
mod iconify;
mod ignore_list_effect;
mod import_and_duplicate_detectors;
mod inline_loaders;
mod invalid_client_exports;
mod jsx_runtime_credits;
mod low_signal_tests;
mod members;
mod misplaced_directive;
mod missing_unique_constraint;
mod mixed_barrel;
mod namespace_escape_detector;
mod package_cycles;
mod package_json_utils;
mod parallel_detector_results;
mod plugin_slices;
mod policy;
pub use cycle_allow::runtime_cycles;
pub use policy::RawCustomPolicyFinding;
mod package_imports;
mod post_detect;
mod predicates;
mod production_excluded_imports;
mod production_only_suppressions;
mod prop_drilling;
mod public_packages;
mod re_export_cycles;
mod react_intel;
mod react_resolve;
mod render_fan_in;
mod route_collision;
mod route_tree;
mod security;
mod semantic_scope;
mod server_only;
mod setup_detect;
mod test_only_export_detector;
mod test_only_file_detector;
mod unconsumed_workspace_exports;
use parallel_detector_results::collect_parallel_dead_code_detector_results;
mod thin_wrapper;
mod unconfigured_check;
mod unlisted_binaries;
mod unprovided_inject;
mod unrendered_component;
mod unused_catalog;
mod unused_component_emit;
mod unused_component_input;
mod unused_component_output;
mod unused_component_prop;
pub(crate) mod unused_deps;
mod unused_exports;
mod unused_files;
mod unused_load_data_key;
mod unused_overrides;
mod unused_server_action;
mod unused_svelte_event;
mod unused_type_findings;
mod workspace_index;
mod write_outside_transaction;
use workspace_index::source_walked_workspaces_for_graph as walked_workspaces;

mod member_detectors;
use member_detectors::run_member_detectors;

#[cfg(test)]
mod test_support;

pub(crate) use jsx_runtime_credits::push_runtime_trace_credits;
pub use predicates::is_builtin_module;
pub(crate) use predicates::is_implicit_dependency;
#[cfg(test)]
pub(crate) use unused_deps::matches_virtual_prefix;
pub use unused_deps::peer_dependency_hosts;
pub(crate) use unused_deps::{cli_tool_own_config, peer_closure_seeds};

use rustc_hash::{FxHashMap, FxHashSet};

use fallow_config::{PackageJson, ResolvedConfig, Severity, WorkspaceDiagnosticKind};

use crate::discover::FileId;
use crate::extract::ModuleInfo;
use crate::graph::ModuleGraph;
use crate::resolve::ResolvedModule;
use fallow_types::output_dead_code::{
    BoundaryCallViolationFinding, BoundaryCoverageViolationFinding, BoundaryViolationFinding,
    CircularDependencyFinding, DeprecatedExportInUseFinding, DevDependencyInProductionFinding,
    DuplicateExportAliasFinding, DuplicateExportFinding, DynamicSegmentNameConflictFinding,
    EmptyCatalogGroupFinding, InvalidClientExportFinding, MisplacedDirectiveFinding,
    MixedClientServerBarrelFinding, PackageCycleFinding, PolicyViolationFinding,
    PrivateTypeLeakFinding, PropDrillingChainFinding, ReExportCycleFinding, RouteCollisionFinding,
    TestOnlyDependencyFinding, TypeOnlyDependencyFinding, UnlistedDependencyFinding,
    UnproducedCatchTagFinding, UnprovidedInjectFinding, UnrenderedComponentFinding,
    UnresolvedCatalogReferenceFinding, UnresolvedImportFinding, UnusedCatalogEntryFinding,
    UnusedClassMemberFinding, UnusedComponentEmitFinding, UnusedComponentInputFinding,
    UnusedComponentOutputFinding, UnusedComponentPropFinding, UnusedDependencyFinding,
    UnusedDevDependencyFinding, UnusedEffectLayerFinding, UnusedEnumMemberFinding,
    UnusedExportFinding, UnusedFileFinding, UnusedFrozenObjectMemberFinding,
    UnusedLoadDataKeyFinding, UnusedNamespaceMemberFinding, UnusedOptionalDependencyFinding,
    UnusedProtectedClassMemberFinding, UnusedStoreMemberFinding, UnusedSvelteEventFinding,
    UnusedTaggedErrorFinding,
};

use crate::results::{
    AnalysisResults, CircularDependency, StaleSuppression, UnusedDependency, UnusedMember,
};
use crate::suppress::{Rule, SuppressionContext};
use unconfigured_check::record_unconfigured_check;

use class_member_rules::ClassMemberRules;
use component_health::{populate_duplicate_prop_shape_findings, populate_thin_wrapper_findings};
use dependency_detectors::{
    DependencyDetectorInput, DependencyDetectorResults, run_dependency_detectors,
};
use dynamic_segment_name_conflict::find_dynamic_segment_name_conflicts;
use invalid_client_exports::find_invalid_client_exports;
pub use members::{EnumMemberTarget, enum_member_readers, removed_member_exemptions};
use members::{UnusedMemberScanInput, find_unused_members_with_public_api_entry_points};
use misplaced_directive::find_misplaced_directives;
use mixed_barrel::find_mixed_client_server_barrels;
use prop_drilling::find_prop_drilling_chains;
use re_export_cycles::find_re_export_cycles;
use react_intel::compute_react_component_intel;
use render_fan_in::compute_render_fan_in;
use route_collision::find_route_collisions;
use setup_detect::{SetupAndDetectInput, build_dead_code_run_context, run_setup_and_detect};
use unprovided_inject::{UnprovidedInjectInput, find_unprovided_injects};
use unrendered_component::{
    LitUnrenderedInput, find_unrendered_angular_components, find_unrendered_components,
    find_unrendered_lit_elements,
};
pub use unused_catalog::pnpm_catalog_files;
use unused_catalog::{
    find_empty_catalog_groups, find_unresolved_catalog_references, find_unused_catalog_entries,
    gather_pnpm_catalog_states,
};
use unused_component_emit::find_unused_component_emits;
use unused_component_input::find_unused_component_inputs;
use unused_component_output::find_unused_component_outputs;
use unused_component_prop::{
    ReactPropScanInput, find_unused_component_props, find_unused_react_props,
};
use unused_deps::{
    UnlistedDependencyInput, UnresolvedImportInput, UnresolvedImports,
    find_dev_dependencies_in_production, find_test_only_dependencies, find_type_only_dependencies,
    find_unlisted_dependencies, find_unresolved_imports, find_unused_dependencies_with_peers,
};
use unused_exports::{
    UnusedExportInput, collect_export_usages, find_private_type_leaks,
    find_unused_exports_with_input,
};
use unused_files::find_unused_file_scan_with_exists_check;
use unused_load_data_key::find_unused_load_data_keys;
use unused_overrides::populate_pnpm_override_findings;
use unused_server_action::reclassify_unused_server_actions;
use unused_svelte_event::find_unused_svelte_events;
use unused_type_findings::populate_unused_type_findings;
mod effect_findings;
use effect_findings::populate_effect_findings;

/// Pre-computed line offset tables indexed by `FileId`, built during parse and
/// carried through the cache. Eliminates redundant file reads during analysis.
#[doc(hidden)]
pub type LineOffsetsMap<'a> = FxHashMap<FileId, &'a [u32]>;

struct SecurityDetectionContext<'a, 'm> {
    graph: &'a ModuleGraph,
    modules: &'a [ModuleInfo],
    resolved_modules: &'a [ResolvedModule],
    config: &'a ResolvedConfig,
    workspaces: &'a [fallow_config::WorkspaceInfo],
    suppressions: &'a crate::suppress::SuppressionContext<'m>,
    line_offsets_by_file: &'a LineOffsetsMap<'m>,
    declared_deps: &'a FxHashSet<String>,
    request_receivers: &'a FxHashSet<String>,
    plugin_result: Option<&'a crate::plugins::AggregatedPluginResult>,
}

/// Convert a byte offset to (line, col) using pre-computed line offsets.
/// Falls back to `(1, byte_offset)` when no line table is available.
#[doc(hidden)]
fn byte_offset_to_line_col(
    line_offsets_map: &LineOffsetsMap<'_>,
    file_id: FileId,
    byte_offset: u32,
) -> (u32, u32) {
    line_offsets_map
        .get(&file_id)
        .map_or((1, byte_offset), |offsets| {
            fallow_types::extract::byte_offset_to_line_col(offsets, byte_offset)
        })
}

fn cycle_edge_line_col(
    graph: &ModuleGraph,
    line_offsets_map: &LineOffsetsMap<'_>,
    cycle: &[FileId],
    edge_index: usize,
) -> Option<(u32, u32)> {
    if cycle.is_empty() {
        return None;
    }

    let from = cycle[edge_index];
    let to = cycle[(edge_index + 1) % cycle.len()];
    graph
        .find_import_span_start(from, to)
        .map(|span_start| byte_offset_to_line_col(line_offsets_map, from, span_start))
}

fn is_circular_dependency_suppressed(
    graph: &ModuleGraph,
    line_offsets_map: &LineOffsetsMap<'_>,
    suppressions: &crate::suppress::SuppressionContext<'_>,
    cycle: &[FileId],
) -> bool {
    if cycle
        .iter()
        .any(|&id| suppressions.is_file_suppressed(id, Rule::CircularDependency))
    {
        return true;
    }

    let mut line_suppressed = false;
    for edge_index in 0..cycle.len() {
        let from = cycle[edge_index];
        if let Some((line, _)) = cycle_edge_line_col(graph, line_offsets_map, cycle, edge_index)
            && suppressions.is_suppressed(from, line, Rule::CircularDependency)
        {
            line_suppressed = true;
        }
    }
    line_suppressed
}

/// Read source content from disk, returning empty string on failure.
///
/// Two callers use it: the same-file export usage scan for
/// `ignoreExportsUsedInFile`, and LSP Code Lens reference resolution when the
/// referencing file is not in the line offsets map.
fn read_source(path: &std::path::Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

/// Check whether any two files in a cycle belong to different workspace packages.
/// Uses longest-prefix-match to assign each file to a workspace root.
/// Files outside all workspace roots (e.g., root-level shared code) are ignored,
/// only cycles between two distinct named workspaces are flagged.
fn is_cross_package_cycle(
    files: &[std::path::PathBuf],
    workspaces: &[fallow_config::WorkspaceInfo],
) -> bool {
    if workspaces.is_empty() {
        return false;
    }
    let workspace_index = workspace_index::WorkspaceRootIndex::from_workspaces(workspaces);

    let mut seen_workspace: Option<&std::path::Path> = None;
    for file in files {
        if let Some(ws) = workspace_index.deepest_ancestor(file) {
            match &seen_workspace {
                None => seen_workspace = Some(ws),
                Some(prev) if *prev != ws => return true,
                _ => {}
            }
        }
    }
    false
}

fn add_package_public_api_entry_points(
    public_api_entry_points: &mut FxHashSet<FileId>,
    graph: &ModuleGraph,
    path_to_file_id: &FxHashMap<&std::path::Path, FileId>,
    package_root: &std::path::Path,
    package_json: &PackageJson,
    canonical_project_root: &std::path::Path,
) {
    if package_json.private.unwrap_or(false) {
        return;
    }

    let resolver = graph.package_entry_resolver(package_root);
    let file_id_for = |path: &std::path::Path| {
        resolver.file_id(path, |candidate| path_to_file_id.get(candidate).copied())
    };
    let is_discovered = |path: &std::path::Path| file_id_for(path).is_some();
    let output_map = crate::discover::LazyTsconfigOutputMap::new(package_root);
    for entry in package_json.entry_points() {
        let Some(entry_point) = crate::discover::resolve_entry_path_with_discovered_and_output_map(
            package_root,
            &entry,
            canonical_project_root,
            crate::discover::EntryPointSource::PackageJsonExports,
            &is_discovered,
            &output_map,
        ) else {
            continue;
        };

        if let Some(file_id) = file_id_for(&entry_point.path) {
            public_api_entry_points.insert(file_id);
        }
    }
}

/// The modules with the file stem `index`.
///
/// The package loop reads only these modules. A test of each module for each
/// package costs packages times modules.
fn index_modules(graph: &ModuleGraph) -> Vec<&crate::graph::ModuleNode> {
    graph
        .modules()
        .iter()
        .filter(|module| module.path.file_stem().is_some_and(|stem| stem == "index"))
        .collect()
}

fn is_below_package_src(path: &std::path::Path, package_root: &std::path::Path) -> bool {
    let Ok(relative) = path.strip_prefix(package_root) else {
        return false;
    };

    matches!(
        relative.components().next(),
        Some(std::path::Component::Normal(segment)) if segment == "src"
    )
}

fn add_exportless_package_source_indexes(
    public_api_entry_points: &mut FxHashSet<FileId>,
    index_modules: &[&crate::graph::ModuleNode],
    package_root: &std::path::Path,
    package_json: &PackageJson,
) {
    if package_json.private.unwrap_or(false) || package_json.exports.is_some() {
        return;
    }

    let mut roots = vec![package_root.to_path_buf()];
    if let Ok(canonical) = dunce::canonicalize(package_root)
        && canonical != package_root
    {
        roots.push(canonical);
    }

    for module in index_modules {
        if roots
            .iter()
            .any(|root| is_below_package_src(&module.path, root))
        {
            public_api_entry_points.insert(module.file_id);
        }
    }
}

/// Compute the public API entries used by core detectors: the non-private root
/// package plus workspace packages selected by `publicPackages`. Each package
/// contributes its manifest entries and the no-`exports` source-index fallback.
fn public_api_package_entry_points(
    graph: &ModuleGraph,
    config: &ResolvedConfig,
    root_pkg: Option<&PackageJson>,
    workspaces: &[fallow_config::WorkspaceInfo],
) -> FxHashSet<FileId> {
    let packages = public_packages::SurfaceBuilder::new(graph, config);
    let mut public_api_entry_points = FxHashSet::default();
    if let Some(pkg) = root_pkg {
        packages.add_entry_points(&mut public_api_entry_points, &config.root, pkg);
    }
    for workspace in workspaces.iter().filter(|workspace| {
        fallow_config::workspace_is_public(&workspace.name, &config.public_packages)
    }) {
        if let Some(pkg) = fallow_config::load_dir_package_json(&workspace.root) {
            packages.add_entry_points(&mut public_api_entry_points, &workspace.root, &pkg);
        }
    }
    public_api_entry_points
}

/// The cycles of `graph`, without the cycles that
/// `circularDependencies.allow` accepts and the suppressed cycles. The
/// allow-list runs first, so an inline suppression of an accepted cycle is
/// stale.
fn find_circular_dependencies(
    graph: &ModuleGraph,
    config: &ResolvedConfig,
    line_offsets_map: &LineOffsetsMap<'_>,
    suppressions: &crate::suppress::SuppressionContext<'_>,
    workspaces: &[fallow_config::WorkspaceInfo],
) -> Vec<CircularDependency> {
    let mut dependencies: Vec<CircularDependency> =
        cycle_allow::find_unaccepted_cycles(graph, config)
            .into_iter()
            .filter_map(|cycle| {
                if is_circular_dependency_suppressed(graph, line_offsets_map, suppressions, &cycle)
                {
                    return None;
                }
                Some(cycle_finding::circular_dependency_from_cycle(
                    graph,
                    line_offsets_map,
                    &cycle,
                ))
            })
            .collect();

    if !workspaces.is_empty() {
        for dep in &mut dependencies {
            dep.is_cross_package = is_cross_package_cycle(&dep.files, workspaces);
        }
    }

    dependencies
}

/// Thin wrapper around [`find_circular_dependencies`] that gates on
/// `Severity::Off` and wraps the bare results in typed envelopes.
/// Extracted from the rayon-join tree to keep nesting under the clippy
/// `excessive_nesting` threshold (7).
fn run_circular_dep_detector(
    graph: &ModuleGraph,
    config: &ResolvedConfig,
    line_offsets_by_file: &LineOffsetsMap<'_>,
    suppressions: &crate::suppress::SuppressionContext<'_>,
    workspaces: &[fallow_config::WorkspaceInfo],
) -> Vec<CircularDependencyFinding> {
    if config.rules.circular_dependencies == Severity::Off {
        cycle_allow::record_all_matched(config);
        return Vec::new();
    }
    find_circular_dependencies(
        graph,
        config,
        line_offsets_by_file,
        suppressions,
        workspaces,
    )
    .into_iter()
    .map(CircularDependencyFinding::with_actions)
    .collect()
}

/// Thin wrapper around
/// [`boundary_coverage::find_boundary_coverage_violations`] that gates on the
/// `boundary-coverage` severity. Extracted alongside
/// [`run_circular_dep_detector`].
fn run_boundary_coverage_detector(
    graph: &ModuleGraph,
    config: &ResolvedConfig,
    suppressions: &crate::suppress::SuppressionContext<'_>,
) -> Vec<BoundaryCoverageViolationFinding> {
    if config.rules.boundary_coverage == Severity::Off {
        return Vec::new();
    }
    boundary_coverage::find_boundary_coverage_violations(graph, config, suppressions)
        .into_iter()
        .map(BoundaryCoverageViolationFinding::with_actions)
        .collect()
}

/// Thin wrapper around [`boundary_calls::find_boundary_call_violations`] that
/// gates on the `boundary-call-violation` severity. Extracted alongside
/// [`run_circular_dep_detector`].
fn run_boundary_call_detector(
    graph: &ModuleGraph,
    modules: &[ModuleInfo],
    config: &ResolvedConfig,
    suppressions: &crate::suppress::SuppressionContext<'_>,
    line_offsets_by_file: &LineOffsetsMap<'_>,
) -> Vec<BoundaryCallViolationFinding> {
    if config.rules.boundary_call_violation == Severity::Off {
        return Vec::new();
    }
    boundary_calls::find_boundary_call_violations(
        graph,
        modules,
        config,
        suppressions,
        line_offsets_by_file,
    )
    .into_iter()
    .map(BoundaryCallViolationFinding::with_actions)
    .collect()
}

/// Gate [`policy::find_policy_violations`] on master severity and configured
/// `rulePacks`, `bannedDependencies`, or code-config `customRules`.
fn run_policy_detector(input: DeadCodeDetectorInput<'_>) -> Vec<PolicyViolationFinding> {
    if input.config.rules.policy_violation == Severity::Off {
        return Vec::new();
    }
    if input.config.rule_packs.is_empty()
        && input.config.banned_dependencies.is_empty()
        && !input.config.has_custom_rules()
    {
        record_unconfigured_check(
            input.config,
            WorkspaceDiagnosticKind::RulePacksNotConfigured,
        );
        return Vec::new();
    }
    let mut findings: Vec<PolicyViolationFinding> =
        policy::find_policy_violations(policy::PolicyAnalysisInput {
            graph: input.graph,
            modules: input.modules,
            resolved_modules: input.resolved_modules,
            config: input.config,
            workspaces: input.workspaces,
            pkg: input.pkg,
            declared_deps: input.declared_deps,
            suppressions: input.suppressions,
            line_offsets_by_file: input.line_offsets_by_file,
        })
        .into_iter()
        .map(|violation| policy::policy_finding(violation, input.config))
        .collect();
    findings.extend(policy::resolve_custom_policy_findings(
        input.graph,
        input.config,
        input.suppressions,
        input.custom_findings,
    ));
    findings
}

/// Run the boundary-coverage, boundary-call, and rule-pack policy detectors
/// in parallel. Extracted so the main `find_dead_code_full` join tree stays
/// within the nesting budget.
fn run_boundary_aux_detectors(
    input: DeadCodeDetectorInput<'_>,
) -> (
    Vec<BoundaryCoverageViolationFinding>,
    (
        Vec<BoundaryCallViolationFinding>,
        Vec<PolicyViolationFinding>,
    ),
) {
    rayon::join(
        || run_boundary_coverage_detector(input.graph, input.config, input.suppressions),
        || {
            rayon::join(
                || {
                    run_boundary_call_detector(
                        input.graph,
                        input.modules,
                        input.config,
                        input.suppressions,
                        input.line_offsets_by_file,
                    )
                },
                || run_policy_detector(input),
            )
        },
    )
}

/// Re-export cycles and package cycles, computed on one worker.
/// Source text by absolute path, see
/// [`crate::DeadCodeDetectorOptions::source_overrides`].
type SourceOverrides = FxHashMap<std::path::PathBuf, String>;

type StructuralCycleResults = (Vec<ReExportCycleFinding>, Vec<PackageCycleFinding>);

/// Collect export usage counts for Code Lens (LSP feature). Skipped in CLI
/// mode since the field is `#[serde(skip)]` in all output formats.
fn run_export_usages_collector(
    graph: &ModuleGraph,
    line_offsets_by_file: &LineOffsetsMap<'_>,
    collect_usages: bool,
) -> Vec<crate::results::ExportUsage> {
    if collect_usages {
        collect_export_usages(graph, line_offsets_by_file)
    } else {
        Vec::new()
    }
}

/// Find all dead code, with optional resolved module data, plugin context, and workspace info.
#[expect(
    clippy::too_many_arguments,
    reason = "each analysis input stays a separate borrowed argument"
)]
pub(crate) fn find_dead_code_full(
    graph: &ModuleGraph,
    config: &ResolvedConfig,
    resolved_modules: &[ResolvedModule],
    plugin_result: Option<&crate::plugins::AggregatedPluginResult>,
    workspaces: &[fallow_config::WorkspaceInfo],
    modules: &[ModuleInfo],
    options: crate::DeadCodeDetectorOptions<'_>,
    excluded: &FxHashSet<FileId>,
    source_diagnostics: &[fallow_config::WorkspaceDiagnostic],
    contract_credits: Option<&contract_consumers::ContractConsumerCredits>,
) -> AnalysisResults {
    let _span = tracing::info_span!("find_dead_code").entered();
    let crate::DeadCodeDetectorOptions {
        collect_usages,
        custom_findings,
        source_overrides,
    } = options;
    // The detectors read each workspace manifest many times. The guard keeps
    // the text of each manifest for this pass, so each one is read once.
    let _manifest_reads = fallow_config::begin_manifest_read_pass();

    // Drop analysis-stage diagnostics from a previous pass (watch-mode rerun,
    // engine-session rerun) BEFORE the detectors re-record this pass's, so a
    // fixed pnpm-workspace.yaml or a new text bun.lock does not leave a stale
    // entry (issue #2366).
    fallow_config::clear_analysis_stage_diagnostics(config);
    // The config pattern records restart here for the same reason: a long-lived
    // process keeps one resolved config, and their diagnostics describe this
    // pass only. The engine reads `ignoreFindings` right after this pass.
    config.begin_dead_code_pass(workspaces);
    fallow_config::record_workspace_diagnostics(
        config,
        production_excluded_imports::diagnostics(config, resolved_modules, workspaces, excluded),
    );

    let run_context = build_dead_code_run_context(graph, config, workspaces, modules);
    let class_member_rules = ClassMemberRules::new(config, plugin_result);
    let expanded_contract_credits = contract_credits
        .filter(|credits| !credits.is_empty())
        .map(|credits| credits.expand_re_exports(graph));
    let contract_credits = expanded_contract_credits.as_ref().or(contract_credits);

    let detect_input = SetupAndDetectInput {
        graph,
        config,
        resolved_modules,
        plugin_result,
        workspaces,
        modules,
        suppressions: &run_context.suppressions,
        line_offsets_by_file: &run_context.line_offsets_by_file,
        pkg: run_context.pkg.as_ref(),
        public_api_entry_points: &run_context.public_api_entry_points,
        declared_deps: &run_context.declared_deps,
        class_member_rules: &class_member_rules,
        collect_usages,
        excluded,
        custom_findings,
        source_overrides,
        contract_credits,
    };
    // The override read and ignore-list checks can walk disk or parse a
    // lockfile, so pool workers run them beside the detectors. Base snapshots
    // compare finding keys only, so they skip the ignore-list check. The
    // detectors stay on this thread, as they record diagnostics.
    let mut override_read = None;
    let setup_detect::SetupAndDetectOutput {
        mut results,
        incomplete_peer_manifests,
    } = rayon::in_place_scope(|scope| {
        scope.spawn(|_| {
            override_read = unused_overrides::read_override_state_if_needed(config, workspaces);
        });
        if config.analysis_snapshot != fallow_config::AnalysisSnapshot::Base {
            scope.spawn(|_| {
                ignore_list_effect::record(graph, config);
            });
        }
        run_setup_and_detect(&detect_input)
    });

    let post_diags = populate_post_detection_findings(&mut PostDetectionInput {
        graph,
        modules,
        resolved_modules,
        config,
        workspaces,
        declared_deps: &run_context.declared_deps,
        public_api_entry_points: &run_context.public_api_entry_points,
        suppressions: &run_context.suppressions,
        line_offsets_by_file: &run_context.line_offsets_by_file,
        class_member_rules: &class_member_rules,
        plugin_result,
        collect_usages,
        excluded,
        override_read,
        source_overrides,
        results: &mut results,
    });
    public_packages::record_candidate_diagnostics(config, post_diags.public_packages);
    build_output_entries::record_diagnostics(config, post_diags.build_output_entries);

    // Run last so reclassified findings also receive caveats. Read diagnostics
    // because skipped files have no `ModuleInfo`. The skips come from the walk
    // of this analysis: the registry holds those of the walk that ended last,
    // and a combined run can walk two file sets at the same time (issue
    // #7022). Skip on `Base` snapshots, which compare finding keys only.
    if config.analysis_snapshot != fallow_config::AnalysisSnapshot::Base {
        let mut diagnostics = fallow_config::registry_diagnostics_to_fold(config);
        diagnostics.extend_from_slice(source_diagnostics);
        let confidence =
            graph_confidence::GraphConfidenceContext::for_run(graph, modules, &diagnostics, config)
                .with_incomplete_peer_manifests(incomplete_peer_manifests);
        confidence.annotate(&mut results);
        results.unread_sources = confidence.unread_sources(&config.root);
        finding_confidence::annotate(&mut results, graph, modules, &config.root);
    }

    results.sort_with(|tasks| {
        use rayon::prelude::*;
        tasks.into_par_iter().for_each(|task| task());
    });

    results
}

/// Shared context for the post-detector populate sequence of `find_dead_code_full`.
struct PostDetectionInput<'a, 'm> {
    graph: &'a ModuleGraph,
    modules: &'a [ModuleInfo],
    resolved_modules: &'a [ResolvedModule],
    config: &'a ResolvedConfig,
    workspaces: &'a [fallow_config::WorkspaceInfo],
    declared_deps: &'a FxHashSet<String>,
    public_api_entry_points: &'a FxHashSet<FileId>,
    suppressions: &'a SuppressionContext<'m>,
    line_offsets_by_file: &'a LineOffsetsMap<'m>,
    class_member_rules: &'a ClassMemberRules,
    plugin_result: Option<&'a crate::plugins::AggregatedPluginResult>,
    /// Whether the editor/LSP usages path is active; gates in-process-only
    /// intel (`react_component_intel`) off the bare `fallow` / `audit` hot path.
    collect_usages: bool,
    excluded: &'a FxHashSet<FileId>,
    override_read: Option<unused_overrides::OverrideStateRead>,
    source_overrides: Option<&'a SourceOverrides>,
    results: &'a mut AnalysisResults,
}

/// Run the post-detector populate/reclassify phases: server-action
/// reclassification, security, catalog/override, framework-convention findings,
/// and stale-suppression accounting.
fn populate_post_detection_findings(
    input: &mut PostDetectionInput<'_, '_>,
) -> post_detect::PostDetectDiagnostics {
    public_packages::filter_public_workspace_results(input);

    // Reclassify the server-action subset of unused exports BEFORE stale
    // detection so a `// fallow-ignore-next-line unused-server-action` marker is
    // recorded as consumed. Gate-off keeps the findings as plain unused-exports.
    if input.config.rules.unused_server_actions != Severity::Off {
        reclassify_unused_server_actions(
            input.graph,
            input.modules,
            input.declared_deps,
            input.suppressions,
            input.results,
        );
    }
    // The export pass also runs for `unused-server-action` alone. The exports
    // that are not server actions then have no rule that reports them.
    if input.config.rules.unused_exports == Severity::Off {
        input.results.unused_exports.clear();
    }

    let post_diags = post_detect::run_parallel_post_detection(input);
    populate_stale_suppression_findings(input);
    post_diags
}

fn populate_configured_security_findings_into(
    input: &mut PostDetectionInput<'_, '_>,
    base_results: &AnalysisResults,
) {
    let request_receivers: FxHashSet<String> = input
        .config
        .security
        .request_receivers
        .iter()
        .cloned()
        .collect();
    let ctx = SecurityDetectionContext {
        graph: input.graph,
        modules: input.modules,
        resolved_modules: input.resolved_modules,
        config: input.config,
        workspaces: input.workspaces,
        suppressions: input.suppressions,
        line_offsets_by_file: input.line_offsets_by_file,
        declared_deps: input.declared_deps,
        request_receivers: &request_receivers,
        plugin_result: input.plugin_result,
    };
    populate_security_findings(&ctx, base_results, input.results);
}

/// Append stale-suppression and missing-reason findings, then record the
/// suppression accounting metadata onto the results.
fn populate_stale_suppression_findings(input: &mut PostDetectionInput<'_, '_>) {
    if input.config.rules.stale_suppressions != Severity::Off {
        production_only_suppressions::append_stale(input);
    }
    if input.config.rules.require_suppression_reason != Severity::Off {
        input
            .results
            .stale_suppressions
            .extend(input.suppressions.find_missing_reasons(input.graph));
    }
    input.results.suppression_count = input.suppressions.used_count();
    input.results.active_suppressions = input
        .suppressions
        .all_suppressions(input.graph, input.config);
}

/// Run the framework-convention detectors that share the resolved-graph and
/// dep-gate context: Next.js RSC directives, Vue/Svelte DI and components, and
/// the App Router route tree. Extracted from `find_dead_code_full` to keep that
/// orchestrator under the unit-size ceiling; each callee is individually
/// rule-gated.
struct FrameworkSpecificFindingsInput<'a> {
    graph: &'a ModuleGraph,
    modules: &'a [ModuleInfo],
    resolved_modules: &'a [ResolvedModule],
    config: &'a ResolvedConfig,
    workspaces: &'a [fallow_config::WorkspaceInfo],
    declared_deps: &'a FxHashSet<String>,
    public_api_entry_points: &'a FxHashSet<FileId>,
    suppressions: &'a SuppressionContext<'a>,
    line_offsets_by_file: &'a LineOffsetsMap<'a>,
    /// Mirror of `PostDetectionInput::collect_usages`; gates the LSP-only
    /// `react_component_intel` computation.
    collect_usages: bool,
    results: &'a mut AnalysisResults,
}

fn populate_client_boundary_findings(input: &mut FrameworkSpecificFindingsInput<'_>) {
    populate_invalid_client_export_findings(input);
    populate_mixed_client_server_barrel_findings(input);
    populate_misplaced_directive_findings(input);
}

fn populate_component_contract_findings(input: &mut FrameworkSpecificFindingsInput<'_>) {
    populate_unprovided_inject_findings(input);
    populate_unrendered_component_findings(input);
    populate_unused_component_prop_findings(input);
    absent_component_prop::populate(input);
    absent_component_slot::populate(input);
    absent_component_listener::populate(input);
    populate_unused_component_emit_findings(input);
    populate_unused_component_input_findings(input);
    populate_unused_component_output_findings(input);
    populate_unused_svelte_event_findings(input);
    populate_effect_findings(input);
    populate_unused_load_data_key_findings(input);
}

fn populate_react_health_findings(input: &mut FrameworkSpecificFindingsInput<'_>) {
    populate_prop_drilling_findings(input);
    populate_thin_wrapper_findings(input);
    populate_render_fan_in(input);
    populate_react_component_intel(input);
    populate_duplicate_prop_shape_findings(input);
}

/// Populate descriptive React component render fan-in (not rule-gated, gated on
/// React declaration, `#[serde(skip)]` and read by health vital signs only).
/// Skip on `Base` snapshots, which do not expose vital signs.
fn populate_render_fan_in(input: &mut FrameworkSpecificFindingsInput<'_>) {
    if input.config.analysis_snapshot == fallow_config::AnalysisSnapshot::Base {
        return;
    }
    input.results.render_fan_in = compute_render_fan_in(
        input.graph,
        input.modules,
        input.resolved_modules,
        input.declared_deps,
        &input.config.root,
    );
}

/// Populate the descriptive per-component React intelligence carrier (render
/// sites, props, hooks). Like [`populate_render_fan_in`] this is NOT rule-gated:
/// it is a descriptive ambient-editor signal computed whenever React is declared
/// (the dep gate lives inside [`compute_react_component_intel`]). The field is
/// `#[serde(skip)]` on [`AnalysisResults`], so it never serializes under bare
/// `fallow` / `audit`; it is read in-process by the LSP code-lens / hover layer
/// only. Gated on `collect_usages` (the editor/LSP path) so bare `fallow` /
/// `audit` (the CI hot path) never pay for the render aggregation + prop-drilling
/// chain traversal that nothing on those paths reads.
fn populate_react_component_intel(input: &mut FrameworkSpecificFindingsInput<'_>) {
    if !input.collect_usages {
        return;
    }
    input.results.react_component_intel = compute_react_component_intel(
        input.graph,
        input.modules,
        input.resolved_modules,
        input.declared_deps,
        &input.config.root,
        input.line_offsets_by_file,
    );
}

/// Populate `unused_load_data_keys` when the rule is enabled. Gated on the
/// project declaring `@sveltejs/kit` inside the detector (see
/// [`find_unused_load_data_keys`]). Runs as a sequential populate because it
/// needs the run's `declared_deps` for the dep gate.
fn populate_unused_load_data_key_findings(input: &mut FrameworkSpecificFindingsInput<'_>) {
    if input.config.rules.unused_load_data_keys == Severity::Off {
        return;
    }
    let result = find_unused_load_data_keys(
        input.graph,
        input.modules,
        input.declared_deps,
        input.suppressions,
        input.line_offsets_by_file,
        &input.config.root,
    );
    if result.global_abstain {
        input.results.unused_load_data_keys_global_abstain = true;
        tracing::debug!(
            "unused-load-data-key: abstained project-wide (a whole-object use of \
             page.data / $page.data was seen; any key could be read reflectively)"
        );
    }
    input.results.unused_load_data_keys = result
        .findings
        .into_iter()
        .map(UnusedLoadDataKeyFinding::with_actions)
        .collect();
}

/// Populate `invalid_client_exports` when the rule is enabled. Gated on the project
/// declaring `next` inside the detector (see [`find_invalid_client_exports`]).
fn populate_invalid_client_export_findings(input: &mut FrameworkSpecificFindingsInput<'_>) {
    if input.config.rules.invalid_client_export == Severity::Off {
        return;
    }
    input.results.invalid_client_exports = find_invalid_client_exports(
        input.graph,
        input.modules,
        &route_tree::collect_pkg_roots(input.config, input.workspaces),
        input.declared_deps,
        input.suppressions,
        input.line_offsets_by_file,
    )
    .into_iter()
    .map(InvalidClientExportFinding::with_actions)
    .collect();
}

/// Populate `mixed_client_server_barrels` when the rule is enabled. Gated on the
/// project declaring `next` inside the detector (see
/// [`find_mixed_client_server_barrels`]).
fn populate_mixed_client_server_barrel_findings(input: &mut FrameworkSpecificFindingsInput<'_>) {
    if input.config.rules.mixed_client_server_barrel == Severity::Off {
        return;
    }
    input.results.mixed_client_server_barrels = find_mixed_client_server_barrels(
        input.graph,
        input.modules,
        input.resolved_modules,
        input.declared_deps,
        input.suppressions,
        input.line_offsets_by_file,
    )
    .into_iter()
    .map(MixedClientServerBarrelFinding::with_actions)
    .collect();
}

/// Populate `misplaced_directives` when the rule is enabled. Gated on the
/// project declaring `next` inside the detector (see
/// [`find_misplaced_directives`]).
fn populate_misplaced_directive_findings(input: &mut FrameworkSpecificFindingsInput<'_>) {
    if input.config.rules.misplaced_directive == Severity::Off {
        return;
    }
    input.results.misplaced_directives = find_misplaced_directives(
        input.graph,
        input.modules,
        input.declared_deps,
        input.suppressions,
        input.line_offsets_by_file,
    )
    .into_iter()
    .map(MisplacedDirectiveFinding::with_actions)
    .collect();
}

/// Populate `unprovided_injects` when the rule is enabled. Gated on the project
/// declaring `vue` / `@vue/runtime-core` / `svelte` inside the detector (see
/// [`find_unprovided_injects`]).
fn populate_unprovided_inject_findings(input: &mut FrameworkSpecificFindingsInput<'_>) {
    if input.config.rules.unprovided_injects == Severity::Off {
        return;
    }
    input.results.unprovided_injects = find_unprovided_injects(UnprovidedInjectInput {
        graph: input.graph,
        resolved_modules: input.resolved_modules,
        modules: input.modules,
        declared_deps: input.declared_deps,
        public_api_entry_points: input.public_api_entry_points,
        suppressions: input.suppressions,
        line_offsets_by_file: input.line_offsets_by_file,
    })
    .into_iter()
    .map(UnprovidedInjectFinding::with_actions)
    .collect();
}

/// Populate `unrendered_components` when the rule is enabled. Gated on the
/// project declaring `vue` / `svelte` inside the detector (see
/// [`find_unrendered_components`]).
fn populate_unrendered_component_findings(input: &mut FrameworkSpecificFindingsInput<'_>) {
    if input.config.rules.unrendered_components == Severity::Off {
        return;
    }
    input.results.unrendered_components = find_unrendered_components(
        input.graph,
        input.resolved_modules,
        input.modules,
        input.declared_deps,
        input.public_api_entry_points,
        input.suppressions,
    )
    .into_iter()
    .map(UnrenderedComponentFinding::with_actions)
    .collect();
    // Angular arm: a separate detection arm (selector-based) producing the SAME
    // finding kind / result type with `framework: "angular"`, appended to the
    // same vector. Gated on `@angular/core` inside the detector. Mirrors how the
    // Vue Options-API arm extends the existing rule (no new Rule).
    input.results.unrendered_components.extend(
        find_unrendered_angular_components(
            input.graph,
            input.modules,
            input.declared_deps,
            input.public_api_entry_points,
            input.line_offsets_by_file,
            input.suppressions,
        )
        .into_iter()
        .map(UnrenderedComponentFinding::with_actions),
    );
    // Lit arm: a registered custom element (`@customElement` /
    // `customElements.define`) rendered as a tag in no `html` template. SAME
    // finding kind / result type with `framework: "lit"`, gated on a Lit
    // dependency inside the detector. No new Rule.
    input.results.unrendered_components.extend(
        find_unrendered_lit_elements(&LitUnrenderedInput {
            graph: input.graph,
            resolved_modules: input.resolved_modules,
            modules: input.modules,
            declared_deps: input.declared_deps,
            public_api_entry_points: input.public_api_entry_points,
            line_offsets_by_file: input.line_offsets_by_file,
            suppressions: input.suppressions,
            root: &input.config.root,
        })
        .into_iter()
        .map(UnrenderedComponentFinding::with_actions),
    );
}

/// Populate `unused_component_props` when the rule is enabled. Gated on the
/// project declaring the matching framework dependency inside the detector (see
/// [`find_unused_component_props`]).
fn populate_unused_component_prop_findings(input: &mut FrameworkSpecificFindingsInput<'_>) {
    if input.config.rules.unused_component_props == Severity::Off {
        return;
    }
    // Vue/Svelte arm: one component per SFC, flagged from `component_props`.
    let sfc = find_unused_component_props(
        input.graph,
        input.modules,
        input.declared_deps,
        input.line_offsets_by_file,
        input.config.unused_component_props_ignore.as_ref(),
    );
    input.results.unused_component_props_exempted += sfc.exempted;
    input.results.unused_component_props = sfc
        .findings
        .into_iter()
        .map(UnusedComponentPropFinding::with_actions)
        .collect();

    append_react_unused_component_prop_findings(input);

    // Both arms emit into the same vector, so the filter runs once over all of
    // them. The finding's `path` is the absolute graph node path.
    let findings = std::mem::take(&mut input.results.unused_component_props);
    input.results.unused_component_props =
        retain_unsuppressed(input, findings, Rule::UnusedComponentProp, |f| {
            Some((f.prop.path.as_path(), f.prop.line))
        });
}

fn append_react_unused_component_prop_findings(input: &mut FrameworkSpecificFindingsInput<'_>) {
    // React/Preact arm: another producer of the SAME finding kind, emitting into
    // the same vector. Gated on `react` / `react-dom` / `next` / `preact` inside
    // the producer.
    let react = find_unused_react_props(&ReactPropScanInput {
        graph: input.graph,
        modules: input.modules,
        resolved_modules: input.resolved_modules,
        declared_deps: input.declared_deps,
        public_api_entry_points: input.public_api_entry_points,
        line_offsets_by_file: input.line_offsets_by_file,
        config: input.config,
    });
    input.results.unused_component_props_exempted += react.exempted;
    if react.components_scanned > 0 {
        // Observability: make a silent dep-gate or silent abstain visible (a
        // scanned-but-zero-finding run is a clean bill, not a no-op). Surfaced at
        // info level so `RUST_LOG=fallow_core=info` shows it.
        tracing::info!(
            components_scanned = react.components_scanned,
            unused_props = react.findings.len(),
            "React detected, {} component(s) scanned for unused props",
            react.components_scanned
        );
    }
    input.results.unused_component_props.extend(
        react
            .findings
            .into_iter()
            .map(UnusedComponentPropFinding::with_actions),
    );
}

/// Populate `unused_component_emits` when the rule is enabled. Gated on the
/// project declaring `vue` / `@vue/runtime-core` / `nuxt` inside the detector
/// (see [`find_unused_component_emits`]). A line-level or file-level
/// `unused-component-emit` suppression drops the finding.
fn populate_unused_component_emit_findings(input: &mut FrameworkSpecificFindingsInput<'_>) {
    if input.config.rules.unused_component_emits == Severity::Off {
        return;
    }
    let findings = find_unused_component_emits(
        input.graph,
        input.modules,
        input.declared_deps,
        input.line_offsets_by_file,
    );
    input.results.unused_component_emits =
        retain_unsuppressed(input, findings, Rule::UnusedComponentEmit, |f| {
            Some((f.path.as_path(), f.line))
        })
        .into_iter()
        .map(UnusedComponentEmitFinding::with_actions)
        .collect();
}

/// Populate `prop_drilling_chains` when the rule is enabled. The rule defaults to
/// `off` (opt-in health signal), so this is dormant by default: the located
/// per-chain records and the small capped health penalty appear only once the
/// user sets `prop-drilling` to `warn`/`error`. Gated on the project declaring
/// `react` / `react-dom` / `next` / `preact` inside the detector (see
/// [`find_prop_drilling_chains`]).
fn populate_prop_drilling_findings(input: &mut FrameworkSpecificFindingsInput<'_>) {
    if input.config.rules.prop_drilling == Severity::Off
        && !input.config.overrides.iter().any(|override_config| {
            override_config
                .rules
                .prop_drilling
                .is_some_and(|severity| severity != Severity::Off)
        })
    {
        return;
    }
    // A chain is anchored at its source hop: the prop declaration where the
    // drilling starts.
    let findings = collect_prop_drilling_findings(input);
    input.results.prop_drilling_chains =
        retain_unsuppressed(input, findings, Rule::PropDrilling, |f| {
            f.chain
                .hops
                .first()
                .map(|source| (source.file.as_path(), source.line))
        });
}

fn collect_prop_drilling_findings(
    input: &FrameworkSpecificFindingsInput<'_>,
) -> Vec<PropDrillingChainFinding> {
    let scan = find_prop_drilling_chains(
        input.graph,
        input.modules,
        input.resolved_modules,
        input.declared_deps,
        input.line_offsets_by_file,
    );
    if scan.components_scanned > 0 {
        // Observability: a scanned-but-zero run is a clean bill, not a no-op.
        tracing::info!(
            components_scanned = scan.components_scanned,
            prop_drilling_chains = scan.chains.len(),
            "React detected, {} component(s) scanned for prop drilling",
            scan.components_scanned
        );
    }
    scan.chains
        .into_iter()
        .map(PropDrillingChainFinding::with_actions)
        .collect()
}

/// Build the raw (as-discovered) module-path -> `FileId` index.
///
/// The package entry resolver checks this index for both forms of an entry path.
/// After a miss, it can build a canonical index for the package to find symlinked modules.
/// This avoids filesystem probes for every module when the raw index is sufficient.
fn graph_file_ids_by_path(graph: &ModuleGraph) -> FxHashMap<&std::path::Path, FileId> {
    graph
        .modules()
        .iter()
        .map(|node| (node.path.as_path(), node.file_id))
        .collect()
}

/// Drop the findings that a line-level or file-level suppression of `kind`
/// covers. A match marks the suppression as consumed, so it is not reported
/// as stale. A finding without a location stays.
fn retain_unsuppressed<T>(
    input: &FrameworkSpecificFindingsInput<'_>,
    findings: Vec<T>,
    kind: Rule,
    location: impl Fn(&T) -> Option<(&std::path::Path, u32)>,
) -> Vec<T> {
    if findings.is_empty() {
        return findings;
    }
    let path_to_id = graph_file_ids_by_path(input.graph);
    findings
        .into_iter()
        .filter(|finding| {
            location(finding).is_none_or(|(path, line)| {
                !path_line_is_suppressed(&path_to_id, input.suppressions, path, line, kind)
            })
        })
        .collect()
}

fn path_line_is_suppressed(
    path_to_id: &FxHashMap<&std::path::Path, FileId>,
    suppressions: &SuppressionContext<'_>,
    path: &std::path::Path,
    line: u32,
    kind: Rule,
) -> bool {
    let Some(&file_id) = path_to_id.get(path) else {
        return false;
    };
    suppressions.is_suppressed(file_id, line, kind)
}

/// Populate `unused_component_inputs` when the rule is enabled. Gated on the
/// project declaring `@angular/core` inside the detector (see
/// [`find_unused_component_inputs`]). A line-level or file-level
/// `unused-component-input` suppression drops the finding.
fn populate_unused_component_input_findings(input: &mut FrameworkSpecificFindingsInput<'_>) {
    if input.config.rules.unused_component_inputs == Severity::Off {
        return;
    }
    let findings = find_unused_component_inputs(
        input.graph,
        input.modules,
        input.declared_deps,
        input.line_offsets_by_file,
    );
    input.results.unused_component_inputs =
        retain_unsuppressed(input, findings, Rule::UnusedComponentInput, |f| {
            Some((f.path.as_path(), f.line))
        })
        .into_iter()
        .map(UnusedComponentInputFinding::with_actions)
        .collect();
}

/// Populate `unused_component_outputs` when the rule is enabled. Gated on the
/// project declaring `@angular/core` inside the detector (see
/// [`find_unused_component_outputs`]). A line-level or file-level
/// `unused-component-output` suppression drops the finding.
fn populate_unused_component_output_findings(input: &mut FrameworkSpecificFindingsInput<'_>) {
    if input.config.rules.unused_component_outputs == Severity::Off {
        return;
    }
    let findings = find_unused_component_outputs(
        input.graph,
        input.modules,
        input.declared_deps,
        input.line_offsets_by_file,
    );
    input.results.unused_component_outputs =
        retain_unsuppressed(input, findings, Rule::UnusedComponentOutput, |f| {
            Some((f.path.as_path(), f.line))
        })
        .into_iter()
        .map(UnusedComponentOutputFinding::with_actions)
        .collect();
}

/// Populate `unused_svelte_events` when the rule is enabled. Gated on the
/// project declaring `svelte` inside the detector (see
/// [`find_unused_svelte_events`]). A line-level or file-level
/// `unused-svelte-event` suppression drops the finding.
fn populate_unused_svelte_event_findings(input: &mut FrameworkSpecificFindingsInput<'_>) {
    if input.config.rules.unused_svelte_events == Severity::Off {
        return;
    }
    let findings = find_unused_svelte_events(
        input.graph,
        input.modules,
        input.declared_deps,
        input.line_offsets_by_file,
    );
    input.results.unused_svelte_events =
        retain_unsuppressed(input, findings, Rule::UnusedSvelteEvent, |f| {
            Some((f.path.as_path(), f.line))
        })
        .into_iter()
        .map(UnusedSvelteEventFinding::with_actions)
        .collect();
}

#[derive(Clone, Copy)]
struct DeadCodeDetectorInput<'a> {
    graph: &'a ModuleGraph,
    config: &'a ResolvedConfig,
    resolved_modules: &'a [ResolvedModule],
    workspaces: &'a [fallow_config::WorkspaceInfo],
    modules: &'a [ModuleInfo],
    suppressions: &'a SuppressionContext<'a>,
    line_offsets_by_file: &'a LineOffsetsMap<'a>,
    plugin_result: Option<&'a crate::plugins::AggregatedPluginResult>,
    pkg: Option<&'a PackageJson>,
    user_class_members: &'a [fallow_config::UsedClassMemberRule],
    semantic_framework_candidates: &'a [fallow_config::UsedClassMemberRule],
    public_api_entry_points: &'a FxHashSet<FileId>,
    virtual_prefixes: &'a [&'a str],
    generated_patterns: &'a [&'a str],
    generated_type_prefixes: &'a [&'a str],
    declared_deps: &'a FxHashSet<String>,
    collect_usages: bool,
    custom_findings: &'a [crate::RawCustomPolicyFinding],
    source_overrides: Option<&'a SourceOverrides>,
    contract_credits: Option<&'a contract_consumers::ContractConsumerCredits>,
}

struct ParallelDeadCodeDetectorResults {
    unused_files: Vec<UnusedFileFinding>,
    suppressed_unused_files: Vec<std::path::PathBuf>,
    export_results: AnalysisResults,
    member_results: AnalysisResults,
    dependency_results: AnalysisResults,
    incomplete_peer_manifests: FxHashSet<std::path::PathBuf>,
    unresolved_imports: UnresolvedImports,
    duplicate_exports: Vec<DuplicateExportFinding>,
    duplicate_export_aliases: Vec<DuplicateExportAliasFinding>,
    boundary_violations: Vec<BoundaryViolationFinding>,
    boundary_coverage_violations: Vec<BoundaryCoverageViolationFinding>,
    boundary_call_violations: Vec<BoundaryCallViolationFinding>,
    policy_violations: Vec<PolicyViolationFinding>,
    circular_dependencies: Vec<CircularDependencyFinding>,
    re_export_cycles: Vec<ReExportCycleFinding>,
    package_cycles: Vec<PackageCycleFinding>,
    export_usages: Vec<crate::results::ExportUsage>,
}

impl ParallelDeadCodeDetectorResults {
    fn into_analysis_results(self) -> AnalysisResults {
        AnalysisResults {
            unused_files: self.unused_files,
            unused_exports: self.export_results.unused_exports,
            unused_types: self.export_results.unused_types,
            private_type_leaks: self.export_results.private_type_leaks,
            deprecated_exports_in_use: self.export_results.deprecated_exports_in_use,
            stale_suppressions: self.export_results.stale_suppressions,
            signature_backed_types: self.export_results.signature_backed_types,
            unused_enum_members: self.member_results.unused_enum_members,
            unused_class_members: self.member_results.unused_class_members,
            unused_store_members: self.member_results.unused_store_members,
            unused_namespace_members: self.member_results.unused_namespace_members,
            unused_protected_class_members: self.member_results.unused_protected_class_members,
            unused_frozen_object_members: self.member_results.unused_frozen_object_members,
            unused_dependencies: self.dependency_results.unused_dependencies,
            unused_dev_dependencies: self.dependency_results.unused_dev_dependencies,
            unused_optional_dependencies: self.dependency_results.unused_optional_dependencies,
            unlisted_dependencies: self.dependency_results.unlisted_dependencies,
            unlisted_binaries: self.dependency_results.unlisted_binaries,
            type_only_dependencies: self.dependency_results.type_only_dependencies,
            test_only_dependencies: self.dependency_results.test_only_dependencies,
            dev_dependencies_in_production: self.dependency_results.dev_dependencies_in_production,
            unresolved_imports: self
                .unresolved_imports
                .findings
                .into_iter()
                .map(UnresolvedImportFinding::with_actions)
                .collect(),
            unresolved_import_facts: self.unresolved_imports.facts,
            duplicate_exports: self.duplicate_exports,
            duplicate_export_aliases: self.duplicate_export_aliases,
            boundary_violations: self.boundary_violations,
            boundary_coverage_violations: self.boundary_coverage_violations,
            boundary_call_violations: self.boundary_call_violations,
            policy_violations: self.policy_violations,
            circular_dependencies: self.circular_dependencies,
            re_export_cycles: self.re_export_cycles,
            package_cycles: self.package_cycles,
            export_usages: self.export_usages,
            cascade: fallow_types::results::CascadeState {
                suppressed_unused_files: self.suppressed_unused_files,
                suppressed_unused_exports: self.export_results.cascade.suppressed_unused_exports,
                ..fallow_types::results::CascadeState::default()
            },
            ..AnalysisResults::default()
        }
    }
}

fn run_parallel_dead_code_detectors(
    input: DeadCodeDetectorInput<'_>,
) -> (AnalysisResults, FxHashSet<std::path::PathBuf>) {
    let mut parallel = collect_parallel_dead_code_detector_results(input);
    let incomplete_peer_manifests = std::mem::take(&mut parallel.incomplete_peer_manifests);
    (parallel.into_analysis_results(), incomplete_peer_manifests)
}

fn run_file_and_export_detectors(
    input: DeadCodeDetectorInput<'_>,
) -> (
    (Vec<UnusedFileFinding>, Vec<std::path::PathBuf>),
    AnalysisResults,
) {
    rayon::join(
        || {
            run_unused_file_detector(
                input.graph,
                input.config,
                input.suppressions,
                input.plugin_result,
            )
        },
        || {
            run_export_detectors(
                input.graph,
                input.modules,
                input.config,
                input.plugin_result,
                input.suppressions,
                input.line_offsets_by_file,
                input.contract_credits,
                input.declared_deps,
            )
        },
    )
}

fn run_member_and_dependency_detectors(
    input: DeadCodeDetectorInput<'_>,
) -> (AnalysisResults, DependencyDetectorResults) {
    rayon::join(
        || {
            run_member_detectors(MemberDetectorInput {
                graph: input.graph,
                resolved_modules: input.resolved_modules,
                modules: input.modules,
                config: input.config,
                suppressions: input.suppressions,
                line_offsets_by_file: input.line_offsets_by_file,
                user_class_members: input.user_class_members,
                semantic_framework_candidates: input.semantic_framework_candidates,
                public_api_entry_points: input.public_api_entry_points,
                declared_deps: input.declared_deps,
                source_overrides: input.source_overrides,
            })
        },
        || {
            run_dependency_detectors(DependencyDetectorInput {
                graph: input.graph,
                pkg: input.pkg,
                config: input.config,
                plugin_result: input.plugin_result,
                workspaces: input.workspaces,
                resolved_modules: input.resolved_modules,
                modules: input.modules,
                line_offsets_by_file: input.line_offsets_by_file,
                source_overrides: input.source_overrides,
            })
        },
    )
}

type BoundaryAuxResults = (
    Vec<BoundaryCoverageViolationFinding>,
    (
        Vec<BoundaryCallViolationFinding>,
        Vec<PolicyViolationFinding>,
    ),
);

type BoundaryCycleUsageResults = (
    (Vec<BoundaryViolationFinding>, BoundaryAuxResults),
    (
        Vec<CircularDependencyFinding>,
        (StructuralCycleResults, Vec<crate::results::ExportUsage>),
    ),
);

fn run_boundary_cycle_and_usage_detectors(
    input: DeadCodeDetectorInput<'_>,
) -> BoundaryCycleUsageResults {
    rayon::join(
        || run_boundary_detectors(input),
        || run_cycle_and_usage_detectors(input),
    )
}

fn run_boundary_detectors(
    input: DeadCodeDetectorInput<'_>,
) -> (Vec<BoundaryViolationFinding>, BoundaryAuxResults) {
    rayon::join(
        || {
            run_boundary_violation_detector(
                input.graph,
                input.config,
                input.suppressions,
                input.line_offsets_by_file,
            )
        },
        || run_boundary_aux_detectors(input),
    )
}

fn run_cycle_and_usage_detectors(
    input: DeadCodeDetectorInput<'_>,
) -> (
    Vec<CircularDependencyFinding>,
    (StructuralCycleResults, Vec<crate::results::ExportUsage>),
) {
    rayon::join(
        || {
            run_circular_dep_detector(
                input.graph,
                input.config,
                input.line_offsets_by_file,
                input.suppressions,
                input.workspaces,
            )
        },
        || {
            rayon::join(
                || {
                    (
                        run_re_export_cycle_detector(input),
                        run_package_cycle_detector(input),
                    )
                },
                || {
                    run_export_usages_collector(
                        input.graph,
                        input.line_offsets_by_file,
                        input.collect_usages,
                    )
                },
            )
        },
    )
}

fn run_boundary_violation_detector(
    graph: &ModuleGraph,
    config: &ResolvedConfig,
    suppressions: &SuppressionContext<'_>,
    line_offsets_by_file: &LineOffsetsMap<'_>,
) -> Vec<BoundaryViolationFinding> {
    if config.rules.boundary_violation == Severity::Off {
        return Vec::new();
    }
    if config.boundaries.is_empty() {
        record_unconfigured_check(config, WorkspaceDiagnosticKind::BoundariesNotConfigured);
        return Vec::new();
    }
    boundary::find_boundary_violations(graph, config, suppressions, line_offsets_by_file)
        .into_iter()
        .map(BoundaryViolationFinding::with_actions)
        .collect()
}

fn populate_pnpm_catalog_findings(
    config: &ResolvedConfig,
    workspaces: &[fallow_config::WorkspaceInfo],
    results: &mut AnalysisResults,
) {
    let need_unused = config.rules.unused_catalog_entries != Severity::Off;
    let need_empty_groups = config.rules.empty_catalog_groups != Severity::Off;
    let need_unresolved_refs = config.rules.unresolved_catalog_references != Severity::Off;
    let check_comments = config.rules.stale_suppressions != Severity::Off;
    let Some(states) = (need_unused || need_empty_groups || need_unresolved_refs || check_comments)
        .then(|| gather_pnpm_catalog_states(config, workspaces))
    else {
        return;
    };

    if check_comments {
        results.stale_suppressions.extend(
            states
                .iter()
                .flat_map(|state| state.unknown_targets(&config.root)),
        );
    }
    if need_unused {
        results.unused_catalog_entries = find_unused_catalog_entries(&states)
            .into_iter()
            .map(UnusedCatalogEntryFinding::with_actions)
            .collect();
    }
    if need_empty_groups {
        results.empty_catalog_groups = find_empty_catalog_groups(&states)
            .into_iter()
            .map(EmptyCatalogGroupFinding::with_actions)
            .collect();
    }
    if need_unresolved_refs {
        results.unresolved_catalog_references = find_unresolved_catalog_references(
            &states,
            &config.compiled_ignore_catalog_references,
            &config.root,
        )
        .into_iter()
        .map(UnresolvedCatalogReferenceFinding::with_actions)
        .collect();
    }
}

fn populate_security_findings(
    ctx: &SecurityDetectionContext<'_, '_>,
    base_results: &AnalysisResults,
    results: &mut AnalysisResults,
) {
    let enabled = fallow_security::enabled_security_rules(ctx.config);
    let active = |group| {
        fallow_types::rules::rule_group(group)
            .is_some_and(|rules| rules.iter().any(|rule| enabled.contains(rule)))
    };
    if active("server-leaks") {
        let (security_findings, stats) = security::find_security_findings(ctx);
        results.security_findings = security_findings;
        results.security_unresolved_edge_files = stats.client_files_with_unresolved_edges;
        if stats.client_roots == 0 {
            record_unconfigured_check(
                ctx.config,
                WorkspaceDiagnosticKind::ClientServerLeakNoClientRoots,
            );
        }
    }

    if active("security-sinks") {
        security::populate_tainted_sink_findings(ctx, results);
    }

    fallow_security::retain_enabled_security_findings(&mut results.security_findings, ctx.config);

    if !results.security_findings.is_empty() {
        annotate_security_findings(ctx, base_results, results);
    }
}

fn annotate_security_findings(
    ctx: &SecurityDetectionContext<'_, '_>,
    base_results: &AnalysisResults,
    results: &mut AnalysisResults,
) {
    let (unused_files, unused_exports) = security::reportable_dead_code_for_cross_links(
        ctx.config,
        &results.security_findings,
        &base_results.unused_files,
        &base_results.unused_exports,
    );
    security::annotate_dead_code_cross_links(
        ctx.graph,
        ctx.modules,
        ctx.line_offsets_by_file,
        &unused_files,
        &unused_exports,
        &mut results.security_findings,
    );
    security::rank_security_findings(
        &security::SecurityRankingInput {
            graph: ctx.graph,
            modules: ctx.modules,
            line_offsets_by_file: ctx.line_offsets_by_file,
            declared_deps: ctx.declared_deps,
            request_receivers: ctx.request_receivers,
            boundary_crossings: &security::boundary_crossings_by_file(
                &base_results.boundary_violations,
            ),
            root: &ctx.config.root,
        },
        &mut results.security_findings,
    );
}

fn run_unused_file_detector(
    graph: &ModuleGraph,
    config: &ResolvedConfig,
    suppressions: &crate::suppress::SuppressionContext<'_>,
    plugin_result: Option<&crate::plugins::AggregatedPluginResult>,
) -> (Vec<UnusedFileFinding>, Vec<std::path::PathBuf>) {
    if config.rules.unused_files == Severity::Off {
        return (Vec::new(), Vec::new());
    }
    let verify_exists = !config
        .runtime
        .contains(fallow_config::ResolvedConfigFlags::FRESH_DISCOVERY);
    let unloaded = plugin_result.map(|plugins| &plugins.unloaded_config_files);
    let scan =
        find_unused_file_scan_with_exists_check(graph, suppressions, verify_exists, unloaded);
    let findings = scan
        .files
        .into_iter()
        .map(UnusedFileFinding::with_actions)
        .collect();
    (findings, scan.suppressed)
}

#[expect(
    clippy::too_many_arguments,
    reason = "export detectors share the borrowed analysis context"
)]
fn run_export_detectors(
    graph: &ModuleGraph,
    modules: &[ModuleInfo],
    config: &ResolvedConfig,
    plugin_result: Option<&crate::plugins::AggregatedPluginResult>,
    suppressions: &crate::suppress::SuppressionContext<'_>,
    line_offsets_by_file: &LineOffsetsMap<'_>,
    contract_credits: Option<&contract_consumers::ContractConsumerCredits>,
    declared_deps: &FxHashSet<String>,
) -> AnalysisResults {
    let mut results = AnalysisResults::default();
    let needs_exports = needs_unused_exports(config, declared_deps);
    if !needs_exports && other_export_rules_are_disabled(config) {
        return results;
    }

    let (exports, types, stale_expected, suppressed_exports) =
        find_unused_exports_with_input(UnusedExportInput {
            graph,
            modules,
            config,
            plugin_result,
            suppressions,
            line_offsets_by_file,
            contract_credits,
        });
    if config.rules.unused_exports != Severity::Off {
        results.cascade.suppressed_unused_exports = suppressed_exports;
    }
    populate_unused_type_findings(&mut results, config, graph, modules, types, &exports);
    if needs_exports {
        results.unused_exports = exports
            .into_iter()
            .map(UnusedExportFinding::with_actions)
            .collect();
    }
    populate_private_type_leak_findings(
        &mut results,
        graph,
        modules,
        config,
        suppressions,
        line_offsets_by_file,
    );
    if config.rules.deprecated_exports_in_use != Severity::Off {
        results.deprecated_exports_in_use = deprecated_exports::find_deprecated_exports_in_use(
            graph,
            suppressions,
            line_offsets_by_file,
        )
        .into_iter()
        .map(DeprecatedExportInUseFinding::with_actions)
        .collect();
    }
    populate_expected_stale_suppressions(&mut results, config, stale_expected);
    results
}

fn other_export_rules_are_disabled(config: &ResolvedConfig) -> bool {
    config.rules.unused_types == Severity::Off
        && config.rules.private_type_leaks == Severity::Off
        && config.rules.deprecated_exports_in_use == Severity::Off
}

/// An unused server action starts as an unused export, so in a Next.js project
/// either rule needs the unused-export findings.
fn needs_unused_exports(config: &ResolvedConfig, declared_deps: &FxHashSet<String>) -> bool {
    config.rules.unused_exports != Severity::Off
        || (config.rules.unused_server_actions != Severity::Off && declared_deps.contains("next"))
}

fn populate_private_type_leak_findings(
    results: &mut AnalysisResults,
    graph: &ModuleGraph,
    modules: &[ModuleInfo],
    config: &ResolvedConfig,
    suppressions: &crate::suppress::SuppressionContext<'_>,
    line_offsets_by_file: &LineOffsetsMap<'_>,
) {
    if config.rules.private_type_leaks == Severity::Off {
        return;
    }
    results.private_type_leaks =
        find_private_type_leaks(graph, modules, config, suppressions, line_offsets_by_file)
            .into_iter()
            .map(PrivateTypeLeakFinding::with_actions)
            .collect();
}

fn populate_expected_stale_suppressions(
    results: &mut AnalysisResults,
    config: &ResolvedConfig,
    stale_expected: Vec<StaleSuppression>,
) {
    if config.rules.stale_suppressions != Severity::Off {
        results.stale_suppressions.extend(stale_expected);
    } else if config.rules.require_suppression_reason != Severity::Off {
        results
            .stale_suppressions
            .extend(stale_expected.into_iter().filter(|s| s.missing_reason));
    }
}

#[derive(Clone, Copy)]
struct MemberDetectorInput<'a> {
    graph: &'a ModuleGraph,
    resolved_modules: &'a [ResolvedModule],
    modules: &'a [ModuleInfo],
    config: &'a ResolvedConfig,
    suppressions: &'a crate::suppress::SuppressionContext<'a>,
    line_offsets_by_file: &'a LineOffsetsMap<'a>,
    user_class_members: &'a [fallow_config::UsedClassMemberRule],
    semantic_framework_candidates: &'a [fallow_config::UsedClassMemberRule],
    public_api_entry_points: &'a FxHashSet<FileId>,
    declared_deps: &'a FxHashSet<String>,
    source_overrides: Option<&'a SourceOverrides>,
}

fn lit_is_declared(declared_deps: &FxHashSet<String>) -> bool {
    declared_deps.contains("lit")
        || declared_deps.contains("lit-element")
        || declared_deps.contains("@lit/reactive-element")
}

fn member_rules_are_disabled(config: &ResolvedConfig, store_members_active: bool) -> bool {
    config.rules.unused_enum_members == Severity::Off
        && config.rules.unused_class_members == Severity::Off
        && config.rules.unused_namespace_members == Severity::Off
        && config.rules.unused_protected_class_members == Severity::Off
        && !config.unused_frozen_object_members_enabled()
        && !store_members_active
}

fn store_member_rule_is_active(config: &ResolvedConfig, declared_deps: &FxHashSet<String>) -> bool {
    // Store-member detection activates only when Pinia is a declared dependency,
    // so an unrelated user `defineStore`-named helper in a non-Pinia project
    // never fires. The harvest is intentionally loose at extraction time; this
    // is the activation boundary.
    config.rules.unused_store_members != Severity::Off
        && (declared_deps.contains("pinia") || declared_deps.contains("@pinia/nuxt"))
}

fn populate_unused_enum_member_findings(
    results: &mut AnalysisResults,
    config: &ResolvedConfig,
    enum_members: Vec<UnusedMember>,
) {
    if config.rules.unused_enum_members == Severity::Off {
        return;
    }
    results.unused_enum_members = enum_members
        .into_iter()
        .map(UnusedEnumMemberFinding::with_actions)
        .collect();
}

fn populate_unused_class_member_findings(
    results: &mut AnalysisResults,
    config: &ResolvedConfig,
    class_members: Vec<members::UnusedClassMemberCandidate>,
) {
    if config.rules.unused_class_members == Severity::Off {
        return;
    }
    results.unused_class_members = class_members
        .into_iter()
        .map(|candidate| {
            let finding = UnusedClassMemberFinding::with_actions(candidate.member);
            if candidate.semantic_only {
                finding.semantic_only_candidate()
            } else {
                finding
            }
        })
        .collect();
}

fn populate_unused_store_member_findings(
    results: &mut AnalysisResults,
    store_members_active: bool,
    store_members: Vec<UnusedMember>,
) {
    if !store_members_active {
        return;
    }
    results.unused_store_members = store_members
        .into_iter()
        .map(UnusedStoreMemberFinding::with_actions)
        .collect();
}

#[cfg(test)]
#[path = "analyze_tests.rs"]
mod tests;
