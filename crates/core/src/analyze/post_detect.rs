//! Parallel execution of independent read-only post-detection passes.
//!
//! Runs after `filter_public_workspace_results` and
//! `reclassify_unused_server_actions` have finalized the core unused-file and
//! unused-export vectors, and before `populate_stale_suppression_findings`
//! reads suppression consumption flags.

use fallow_config::{Severity, WorkspaceDiagnostic};

use super::{
    AnalysisResults, DynamicSegmentNameConflictFinding, FrameworkSpecificFindingsInput,
    PostDetectionInput, RouteCollisionFinding, build_output_entries, constant_parameter,
    find_dynamic_segment_name_conflicts, find_route_collisions, populate_client_boundary_findings,
    populate_component_contract_findings, populate_configured_security_findings_into,
    populate_pnpm_catalog_findings, populate_pnpm_override_findings,
    populate_react_health_findings, public_packages,
};

/// Collected diagnostics from the post-detection diagnostic passes, recorded in
/// deterministic order on the main thread after the parallel wave finishes.
pub(super) struct PostDetectDiagnostics {
    pub(super) public_packages: Vec<WorkspaceDiagnostic>,
    pub(super) build_output_entries: Vec<WorkspaceDiagnostic>,
}

/// Shared read-only inputs for all parallel post-detection workers.
#[derive(Clone, Copy)]
struct SharedPostDetectContext<'a, 'm> {
    graph: &'a crate::graph::ModuleGraph,
    modules: &'a [crate::extract::ModuleInfo],
    resolved_modules: &'a [crate::resolve::ResolvedModule],
    config: &'a fallow_config::ResolvedConfig,
    workspaces: &'a [fallow_config::WorkspaceInfo],
    declared_deps: &'a rustc_hash::FxHashSet<String>,
    public_api_entry_points: &'a rustc_hash::FxHashSet<crate::discover::FileId>,
    suppressions: &'a crate::suppress::SuppressionContext<'m>,
    line_offsets_by_file: &'a super::LineOffsetsMap<'m>,
    class_member_rules: &'a super::ClassMemberRules,
    plugin_result: Option<&'a crate::plugins::AggregatedPluginResult>,
    collect_usages: bool,
    excluded: &'a rustc_hash::FxHashSet<crate::discover::FileId>,
    source_overrides: Option<&'a super::SourceOverrides>,
}

impl<'a, 'm> SharedPostDetectContext<'a, 'm> {
    fn from_input(input: &'a PostDetectionInput<'a, 'm>) -> Self {
        Self {
            graph: input.graph,
            modules: input.modules,
            resolved_modules: input.resolved_modules,
            config: input.config,
            workspaces: input.workspaces,
            declared_deps: input.declared_deps,
            public_api_entry_points: input.public_api_entry_points,
            suppressions: input.suppressions,
            line_offsets_by_file: input.line_offsets_by_file,
            class_member_rules: input.class_member_rules,
            plugin_result: input.plugin_result,
            collect_usages: input.collect_usages,
            excluded: input.excluded,
            source_overrides: input.source_overrides,
        }
    }

    fn run_framework_pass(
        self,
        dispatch: &tracing::Dispatch,
        out: &mut AnalysisResults,
        pass: fn(&mut FrameworkSpecificFindingsInput<'_>),
    ) {
        tracing::dispatcher::with_default(dispatch, || {
            pass(&mut FrameworkSpecificFindingsInput {
                graph: self.graph,
                modules: self.modules,
                resolved_modules: self.resolved_modules,
                config: self.config,
                workspaces: self.workspaces,
                declared_deps: self.declared_deps,
                public_api_entry_points: self.public_api_entry_points,
                suppressions: self.suppressions,
                line_offsets_by_file: self.line_offsets_by_file,
                collect_usages: self.collect_usages,
                results: out,
            });
        });
    }
}

/// Run all independent read-only post-detection passes in parallel, merge their
/// disjoint finding vectors into `input.results`, and return workspace
/// diagnostics for deterministic main-thread recording.
pub(super) fn run_parallel_post_detection(
    input: &mut PostDetectionInput<'_, '_>,
) -> PostDetectDiagnostics {
    let base_results: &AnalysisResults = input.results;
    let override_read = input.override_read.take();
    let dispatch = tracing::dispatcher::get_default(Clone::clone);
    let ctx = SharedPostDetectContext::from_input(input);

    let mut sec_pkg_results = AnalysisResults::default();
    let mut client_results = AnalysisResults::default();
    let mut contract_results = AnalysisResults::default();
    let mut react_results = AnalysisResults::default();
    let mut route_collisions = Vec::new();
    let mut dynamic_segment_name_conflicts = Vec::new();
    let mut public_package_diagnostics = Vec::new();
    let mut build_output_diagnostics = Vec::new();

    let client_slot = &mut client_results;
    let contract_slot = &mut contract_results;
    let react_slot = &mut react_results;
    let route_collisions_slot = &mut route_collisions;
    let dynamic_conflicts_slot = &mut dynamic_segment_name_conflicts;
    let public_diags_slot = &mut public_package_diagnostics;
    let build_diags_slot = &mut build_output_diagnostics;

    rayon::in_place_scope(|scope| {
        let d1 = dispatch.clone();
        scope.spawn(move |_| {
            ctx.run_framework_pass(&d1, client_slot, populate_client_boundary_findings);
        });
        let d2 = dispatch.clone();
        scope.spawn(move |_| {
            ctx.run_framework_pass(&d2, contract_slot, populate_component_contract_findings);
        });
        let d3 = dispatch.clone();
        scope.spawn(move |_| {
            ctx.run_framework_pass(&d3, react_slot, populate_react_health_findings);
        });
        let d4 = dispatch.clone();
        scope.spawn(move |_| {
            tracing::dispatcher::with_default(&d4, || {
                let (collisions, conflicts) = collect_route_tree_findings(ctx);
                *route_collisions_slot = collisions;
                *dynamic_conflicts_slot = conflicts;
            });
        });
        let d5 = dispatch.clone();
        scope.spawn(move |_| {
            tracing::dispatcher::with_default(&d5, || {
                let (pub_diags, build_diags) = collect_post_diagnostics(ctx, base_results);
                *public_diags_slot = pub_diags;
                *build_diags_slot = build_diags;
            });
        });

        run_sec_and_package_passes(ctx, override_read, base_results, &mut sec_pkg_results);
    });

    merge_sec_pkg_results(input.results, sec_pkg_results);
    merge_framework_results(
        input.results,
        client_results,
        contract_results,
        react_results,
        route_collisions,
        dynamic_segment_name_conflicts,
    );

    PostDetectDiagnostics {
        public_packages: public_package_diagnostics,
        build_output_entries: build_output_diagnostics,
    }
}

fn collect_route_tree_findings(
    ctx: SharedPostDetectContext<'_, '_>,
) -> (
    Vec<RouteCollisionFinding>,
    Vec<DynamicSegmentNameConflictFinding>,
) {
    rayon::join(
        || {
            if ctx.config.rules.route_collision == Severity::Off {
                Vec::new()
            } else {
                find_route_collisions(
                    ctx.graph,
                    ctx.config,
                    ctx.workspaces,
                    ctx.declared_deps,
                    ctx.suppressions,
                )
                .into_iter()
                .map(RouteCollisionFinding::with_actions)
                .collect()
            }
        },
        || {
            if ctx.config.rules.dynamic_segment_name_conflict == Severity::Off {
                Vec::new()
            } else {
                find_dynamic_segment_name_conflicts(
                    ctx.graph,
                    ctx.config,
                    ctx.workspaces,
                    ctx.declared_deps,
                    ctx.suppressions,
                )
                .into_iter()
                .map(DynamicSegmentNameConflictFinding::with_actions)
                .collect()
            }
        },
    )
}

fn collect_post_diagnostics(
    ctx: SharedPostDetectContext<'_, '_>,
    base_results: &AnalysisResults,
) -> (Vec<WorkspaceDiagnostic>, Vec<WorkspaceDiagnostic>) {
    rayon::join(
        || {
            public_packages::collect_candidate_diagnostics(
                ctx.graph,
                ctx.config,
                ctx.workspaces,
                base_results,
            )
        },
        || {
            build_output_entries::collect_diagnostics(
                ctx.graph,
                ctx.config,
                ctx.workspaces,
                base_results,
            )
        },
    )
}

/// Security, pnpm catalog, pnpm overrides, and constant-parameter run on the
/// calling thread so security and override diagnostics record in their exact
/// original order.
fn run_sec_and_package_passes(
    ctx: SharedPostDetectContext<'_, '_>,
    override_read: Option<super::unused_overrides::OverrideStateRead>,
    base_results: &AnalysisResults,
    out: &mut AnalysisResults,
) {
    let mut sec_pkg_input = PostDetectionInput {
        graph: ctx.graph,
        modules: ctx.modules,
        resolved_modules: ctx.resolved_modules,
        config: ctx.config,
        workspaces: ctx.workspaces,
        declared_deps: ctx.declared_deps,
        public_api_entry_points: ctx.public_api_entry_points,
        suppressions: ctx.suppressions,
        line_offsets_by_file: ctx.line_offsets_by_file,
        class_member_rules: ctx.class_member_rules,
        plugin_result: ctx.plugin_result,
        collect_usages: ctx.collect_usages,
        excluded: ctx.excluded,
        override_read,
        source_overrides: ctx.source_overrides,
        results: out,
    };
    populate_configured_security_findings_into(&mut sec_pkg_input, base_results);
    populate_pnpm_catalog_findings(
        sec_pkg_input.config,
        sec_pkg_input.workspaces,
        sec_pkg_input.results,
    );
    populate_pnpm_override_findings(
        sec_pkg_input.config,
        sec_pkg_input.override_read.take(),
        sec_pkg_input.results,
    );
    constant_parameter::populate(&mut sec_pkg_input);
}

fn merge_sec_pkg_results(dst: &mut AnalysisResults, src: AnalysisResults) {
    dst.security_findings = src.security_findings;
    dst.security_unresolved_edge_files = src.security_unresolved_edge_files;
    dst.security_unresolved_callee_sites = src.security_unresolved_callee_sites;
    dst.security_unresolved_callee_diagnostics = src.security_unresolved_callee_diagnostics;
    dst.suppressed_security_findings = src.suppressed_security_findings;
    dst.stale_suppressions.extend(src.stale_suppressions);
    dst.unused_catalog_entries = src.unused_catalog_entries;
    dst.empty_catalog_groups = src.empty_catalog_groups;
    dst.unresolved_catalog_references = src.unresolved_catalog_references;
    dst.unused_dependency_overrides = src.unused_dependency_overrides;
    dst.misconfigured_dependency_overrides = src.misconfigured_dependency_overrides;
    dst.constant_parameter_candidates = src.constant_parameter_candidates;
    dst.constant_parameters = src.constant_parameters;
    dst.unused_return_keys = src.unused_return_keys;
    dst.unused_argument_keys = src.unused_argument_keys;
}

fn merge_framework_results(
    dst: &mut AnalysisResults,
    client: AnalysisResults,
    contract: AnalysisResults,
    react: AnalysisResults,
    route_collisions: Vec<RouteCollisionFinding>,
    dynamic_segment_name_conflicts: Vec<DynamicSegmentNameConflictFinding>,
) {
    dst.invalid_client_exports = client.invalid_client_exports;
    dst.mixed_client_server_barrels = client.mixed_client_server_barrels;
    dst.misplaced_directives = client.misplaced_directives;

    dst.unprovided_injects = contract.unprovided_injects;
    dst.unrendered_components = contract.unrendered_components;
    dst.unused_component_props = contract.unused_component_props;
    dst.unused_component_props_exempted += contract.unused_component_props_exempted;
    dst.absent_component_props = contract.absent_component_props;
    dst.absent_component_slots = contract.absent_component_slots;
    dst.absent_component_listeners = contract.absent_component_listeners;
    dst.unused_component_emits = contract.unused_component_emits;
    dst.unused_component_inputs = contract.unused_component_inputs;
    dst.unused_component_outputs = contract.unused_component_outputs;
    dst.unused_svelte_events = contract.unused_svelte_events;
    dst.unused_effect_layers = contract.unused_effect_layers;
    dst.unused_tagged_errors = contract.unused_tagged_errors;
    dst.unproduced_catch_tags = contract.unproduced_catch_tags;
    dst.unused_load_data_keys = contract.unused_load_data_keys;
    dst.unused_load_data_keys_global_abstain |= contract.unused_load_data_keys_global_abstain;

    dst.prop_drilling_chains = react.prop_drilling_chains;
    dst.thin_wrappers = react.thin_wrappers;
    dst.render_fan_in = react.render_fan_in;
    dst.react_component_intel = react.react_component_intel;
    dst.duplicate_prop_shapes = react.duplicate_prop_shapes;

    dst.route_collisions = route_collisions;
    dst.dynamic_segment_name_conflicts = dynamic_segment_name_conflicts;
}
