//! Classification of ignoreFindings fields.

use super::*;

/// Compile-time coverage guard for [`AnalysisResults::remove_ignored_dead_code_findings`].
///
/// Every `AnalysisResults` field is destructured without a rest pattern, so a
/// new result family fails to compile here until it is deliberately classified
/// as hideable (a source-owned finding family routed through the ignore filter)
/// or always visible. Without this guard a new family silently escapes
/// `ignoreFindings`, which is the failure mode issue #2017 describes.
pub(super) fn classify_ignore_findings_fields(
    AnalysisResults {
        shared_state: _,
        // Hideable: counted source-owned dead-code families.
        unused_files: _unused_files,
        unused_exports: _unused_exports,
        unused_types: _unused_types,
        private_type_leaks: _private_type_leaks,
        deprecated_exports_in_use: _deprecated_exports_in_use,
        unused_enum_members: _unused_enum_members,
        unused_class_members: _unused_class_members,
        unused_namespace_members: _unused_namespace_members,
        unused_protected_class_members: _unused_protected_class_members,
        unused_frozen_object_members: _unused_frozen_object_members,
        namespace_escapes: _namespace_escapes,
        test_only_exports: _test_only_exports,
        test_only_files: _test_only_files,
        low_signal_tests: _low_signal_tests,
        missing_unique_constraints: _missing_unique_constraints,
        unused_store_members: _unused_store_members,
        unresolved_imports: _unresolved_imports,
        unlisted_dependencies: _unlisted_dependencies,
        unlisted_binaries: _unlisted_binaries,
        duplicate_exports: _duplicate_exports,
        duplicate_export_aliases: _duplicate_export_aliases,
        circular_dependencies: _circular_dependencies,
        re_export_cycles: _re_export_cycles,
        package_cycles: _package_cycles,
        unprovided_injects: _unprovided_injects,
        writes_outside_transaction: _writes_outside_transaction,
        unrendered_components: _unrendered_components,
        unused_component_props: _unused_component_props,
        absent_component_props: _absent_component_props,
        constant_parameters: _constant_parameters,
        unused_return_keys: _unused_return_keys,
        unused_argument_keys: _unused_argument_keys,
        absent_component_slots: _absent_component_slots,
        absent_component_listeners: _absent_component_listeners,
        unused_component_emits: _unused_component_emits,
        unused_component_inputs: _unused_component_inputs,
        unused_component_outputs: _unused_component_outputs,
        unused_svelte_events: _unused_svelte_events,
        unused_effect_layers: _unused_effect_layers,
        unused_tagged_errors: _unused_tagged_errors,
        unproduced_catch_tags: _unproduced_catch_tags,
        unused_server_actions: _unused_server_actions,
        unused_load_data_keys: _unused_load_data_keys,
        // Hideable: uncounted source-owned React health signals.
        prop_drilling_chains: _prop_drilling_chains,
        thin_wrappers: _thin_wrappers,
        duplicate_prop_shapes: _duplicate_prop_shapes,
        // Always visible: manifest-owned package and catalog findings.
        unused_dependencies: _unused_dependencies,
        unconsumed_workspace_exports: _unconsumed_workspace_exports,
        unused_package_imports: _unused_package_imports,
        missing_package_targets: _missing_package_targets,
        unused_dev_dependencies: _unused_dev_dependencies,
        unused_optional_dependencies: _unused_optional_dependencies,
        type_only_dependencies: _type_only_dependencies,
        test_only_dependencies: _test_only_dependencies,
        dev_dependencies_in_production: _dev_dependencies_in_production,
        unused_catalog_entries: _unused_catalog_entries,
        empty_catalog_groups: _empty_catalog_groups,
        unresolved_catalog_references: _unresolved_catalog_references,
        unused_dependency_overrides: _unused_dependency_overrides,
        misconfigured_dependency_overrides: _misconfigured_dependency_overrides,
        // Always visible: architecture, policy, suppression hygiene, and
        // framework-correctness findings.
        boundary_violations: _boundary_violations,
        boundary_coverage_violations: _boundary_coverage_violations,
        boundary_call_violations: _boundary_call_violations,
        policy_violations: _policy_violations,
        stale_suppressions: _stale_suppressions,
        invalid_client_exports: _invalid_client_exports,
        mixed_client_server_barrels: _mixed_client_server_barrels,
        misplaced_directives: _misplaced_directives,
        route_collisions: _route_collisions,
        dynamic_segment_name_conflicts: _dynamic_segment_name_conflicts,
        // Always visible: security candidates and their blind-spot metadata. A
        // path glob must never silence a leak candidate or turn an unresolved
        // blind spot into a clean bill.
        security_findings: _security_findings,
        suppressed_security_findings: _suppressed_security_findings,
        security_unresolved_edge_files: _security_unresolved_edge_files,
        security_unresolved_callee_sites: _security_unresolved_callee_sites,
        security_unresolved_callee_diagnostics: _security_unresolved_callee_diagnostics,
        // Not findings: counters, metadata, and descriptive carriers.
        unused_load_data_keys_global_abstain: _unused_load_data_keys_global_abstain,
        cascade_hidden: _cascade_hidden,
        misplaced_dependencies_hidden: _,
        cascade: _cascade,
        suppression_count: _suppression_count,
        unused_component_props_exempted: _unused_component_props_exempted,
        active_suppressions: _active_suppressions,
        feature_flags: _feature_flags,
        export_usages: _export_usages,
        signature_backed_types: _signature_backed_types,
        analysis_dependency_credits: _analysis_dependency_credits,
        unresolved_import_facts: _unresolved_import_facts,
        unread_sources: _,
        entry_point_summary: _entry_point_summary,
        render_fan_in: _render_fan_in,
        react_component_intel: _react_component_intel,
        generated_files: _,
        semantic_reachable_files: _semantic_reachable_files,
        semantic_test_side_files: _semantic_test_side_files,
        semantic_framework_contracts: _semantic_framework_contracts,
        constant_parameter_candidates: _,
        suppressed_semantic_groups: _,
        has_flow_parse_degradation: _,
    }: &AnalysisResults,
) {
}
