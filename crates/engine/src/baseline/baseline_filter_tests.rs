//! Filter tests on full baseline literals.

use super::*;

#[test]
fn filter_keeps_new_findings_not_in_baseline() {
    let baseline = BaselineData {
        settings: BaselineSettings::dead_code(
            &fallow_types::semantic::SemanticAnalysisIdentity::syntactic(),
            fallow_output::BaselineMode::default(),
        ),
        analysis_identity: install_state::BaselineAnalysisIdentity::default(),
        scope_reasons: Vec::new(),
        identity: BASELINE_KEY_SCHEME.into(),
        unused_files: vec!["unused-file:src/old.ts".to_string()],
        unused_exports: vec![],
        unused_types: vec![],
        private_type_leaks: vec![],
        deprecated_exports_in_use: vec![],
        unused_dependencies: vec![],
        unused_dev_dependencies: vec![],
        circular_dependencies: vec![],
        re_export_cycles: vec![],
        package_cycles: vec![],
        unused_optional_dependencies: vec![],
        unused_enum_members: vec![],
        unused_class_members: vec![],
        unused_namespace_members: vec![],
        unused_protected_class_members: vec![],
        unused_frozen_object_members: vec![],
        namespace_escapes: vec![],
        test_only_exports: vec![],
        test_only_files: vec![],
        unconsumed_workspace_exports: vec![],
        unused_package_imports: vec![],
        missing_package_targets: vec![],
        low_signal_tests: vec![],
        missing_unique_constraints: vec![],
        unused_store_members: vec![],
        unprovided_injects: vec![],
        writes_outside_transaction: vec![],
        unrendered_components: vec![],
        unused_component_props: vec![],
        absent_component_props: vec![],
        constant_parameters: vec![],
        unused_return_keys: vec![],
        unused_component_emits: vec![],
        unused_component_inputs: vec![],
        unused_component_outputs: vec![],
        unused_svelte_events: vec![],
        unused_effect_layers: vec![],
        unused_tagged_errors: vec![],
        unproduced_catch_tags: vec![],
        unused_server_actions: vec![],
        unused_load_data_keys: vec![],
        unresolved_imports: vec![],
        unlisted_dependencies: vec![],
        unlisted_binaries: vec![],
        duplicate_exports: vec![],
        duplicate_export_aliases: vec![],
        type_only_dependencies: vec![],
        test_only_dependencies: vec![],
        dev_dependencies_in_production: vec![],
        boundary_violations: vec![],
        boundary_coverage_violations: vec![],
        boundary_call_violations: vec![],
        policy_violations: vec![],
        stale_suppressions: vec![],
        unused_catalog_entries: vec![],
        empty_catalog_groups: vec![],
        unresolved_catalog_references: vec![],
        unused_dependency_overrides: vec![],
        misconfigured_dependency_overrides: vec![],
        invalid_client_exports: vec![],
        mixed_client_server_barrels: vec![],
        misplaced_directives: vec![],
        route_collisions: vec![],
        dynamic_segment_name_conflicts: vec![],
        prop_drilling_chains: vec![],
        thin_wrappers: vec![],
        duplicate_prop_shapes: vec![],
    };
    let results = AnalysisResults {
        unused_files: vec![
            UnusedFileFinding::with_actions(UnusedFile {
                path: PathBuf::from("src/old.ts"),
            }),
            UnusedFileFinding::with_actions(UnusedFile {
                path: PathBuf::from("src/new-dead.ts"),
            }),
        ],
        ..Default::default()
    };
    let filtered = filter_new_findings(results, &baseline, Path::new(""));
    assert_eq!(filtered.unused_files.len(), 1);
    assert_eq!(
        filtered.unused_files[0].file.path,
        PathBuf::from("src/new-dead.ts")
    );
}

#[test]
fn filter_new_exports_by_file_and_name() {
    let baseline = BaselineData {
        settings: BaselineSettings::dead_code(
            &fallow_types::semantic::SemanticAnalysisIdentity::syntactic(),
            fallow_output::BaselineMode::default(),
        ),
        analysis_identity: install_state::BaselineAnalysisIdentity::default(),
        scope_reasons: Vec::new(),
        identity: BASELINE_KEY_SCHEME.into(),
        unused_files: vec![],
        unused_exports: vec!["unused-export:src/utils.ts:helperA".to_string()],
        unused_types: vec![],
        private_type_leaks: vec![],
        deprecated_exports_in_use: vec![],
        unused_dependencies: vec![],
        unused_dev_dependencies: vec![],
        circular_dependencies: vec![],
        re_export_cycles: vec![],
        package_cycles: vec![],
        unused_optional_dependencies: vec![],
        unused_enum_members: vec![],
        unused_class_members: vec![],
        unused_namespace_members: vec![],
        unused_protected_class_members: vec![],
        unused_frozen_object_members: vec![],
        namespace_escapes: vec![],
        test_only_exports: vec![],
        test_only_files: vec![],
        unconsumed_workspace_exports: vec![],
        unused_package_imports: vec![],
        missing_package_targets: vec![],
        low_signal_tests: vec![],
        missing_unique_constraints: vec![],
        unused_store_members: vec![],
        unprovided_injects: vec![],
        writes_outside_transaction: vec![],
        unrendered_components: vec![],
        unused_component_props: vec![],
        absent_component_props: vec![],
        constant_parameters: vec![],
        unused_return_keys: vec![],
        unused_component_emits: vec![],
        unused_component_inputs: vec![],
        unused_component_outputs: vec![],
        unused_svelte_events: vec![],
        unused_effect_layers: vec![],
        unused_tagged_errors: vec![],
        unproduced_catch_tags: vec![],
        unused_server_actions: vec![],
        unused_load_data_keys: vec![],
        unresolved_imports: vec![],
        unlisted_dependencies: vec![],
        unlisted_binaries: vec![],
        duplicate_exports: vec![],
        duplicate_export_aliases: vec![],
        type_only_dependencies: vec![],
        test_only_dependencies: vec![],
        dev_dependencies_in_production: vec![],
        boundary_violations: vec![],
        boundary_coverage_violations: vec![],
        boundary_call_violations: vec![],
        policy_violations: vec![],
        stale_suppressions: vec![],
        unused_catalog_entries: vec![],
        empty_catalog_groups: vec![],
        unresolved_catalog_references: vec![],
        unused_dependency_overrides: vec![],
        misconfigured_dependency_overrides: vec![],
        invalid_client_exports: vec![],
        mixed_client_server_barrels: vec![],
        misplaced_directives: vec![],
        route_collisions: vec![],
        dynamic_segment_name_conflicts: vec![],
        prop_drilling_chains: vec![],
        thin_wrappers: vec![],
        duplicate_prop_shapes: vec![],
    };
    let results = AnalysisResults {
        unused_exports: vec![
            make_unused_export("helperA", 5, 40),
            make_unused_export("helperB", 10, 80),
        ],
        ..Default::default()
    };
    let filtered = filter_new_findings(results, &baseline, Path::new(""));
    assert_eq!(filtered.unused_exports.len(), 1);
    assert_eq!(filtered.unused_exports[0].export.export_name, "helperB");
}

fn make_unused_export(name: &str, line: u32, span_start: u32) -> UnusedExportFinding {
    UnusedExportFinding::with_actions(UnusedExport {
        path: PathBuf::from("src/utils.ts"),
        export_name: name.to_string(),
        is_type_only: false,
        line,
        col: 0,
        span_start,
        is_re_export: false,
        deprecated: false,
        deprecated_reason: None,
    })
}
