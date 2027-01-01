use std::path::Path;

use crate::editor::{
    EditorAnalysisResults as AnalysisResults, EditorDuplicationReport as DuplicationReport,
};
use fallow_output::PackageBaselineStatus;
use fallow_types::finding_meta::diagnostic_finding_metas;
use ls_types::notification;
use serde::{Deserialize, Serialize};

/// Custom notification sent to the client after every analysis completes.
/// Carries summary stats so the extension can update the status bar, context
/// keys, and other UI without running a separate CLI process.
#[expect(
    clippy::empty_enums,
    reason = "a notification is a marker type, as in `lsp-types`, so no code constructs it"
)]
pub enum AnalysisComplete {}

impl notification::Notification for AnalysisComplete {
    type Params = AnalysisCompleteParams;
    const METHOD: &'static str = "fallow/analysisComplete";
}

/// Whether the server applied or dropped the requested changed-since scope.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ChangedSinceScopeState {
    /// Analysis findings were filtered to the requested ref.
    Applied,
    /// Analysis fell back to full scope because the requested ref was unusable.
    Dropped,
}

/// Structured status for a requested changed-since scope.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChangedSinceScopeStatus {
    /// Git ref requested by the client.
    pub requested_ref: String,
    /// Whether the server applied or dropped the scope.
    pub state: ChangedSinceScopeState,
    /// Concise explanation when the scope was dropped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisCompleteParams {
    pub total_findings: usize,
    pub unused_files: usize,
    pub unused_exports: usize,
    pub unused_types: usize,
    pub private_type_leaks: usize,
    pub unused_dependencies: usize,
    pub unused_dev_dependencies: usize,
    pub unused_optional_dependencies: usize,
    pub unused_enum_members: usize,
    pub unused_class_members: usize,
    pub unused_namespace_members: usize,
    pub unused_protected_class_members: usize,
    pub unused_frozen_object_members: usize,
    pub namespace_escapes: usize,
    pub test_only_exports: usize,
    #[serde(default)]
    pub test_only_files: usize,
    #[serde(default)]
    pub unconsumed_workspace_exports: usize,
    #[serde(default)]
    pub unused_package_imports: usize,
    #[serde(default)]
    pub missing_package_targets: usize,
    pub low_signal_tests: usize,
    pub missing_unique_constraints: usize,
    pub unused_store_members: usize,
    pub unprovided_injects: usize,
    #[serde(default)]
    pub writes_outside_transaction: usize,
    pub unrendered_components: usize,
    pub unused_component_props: usize,
    #[serde(default)]
    pub absent_component_props: usize,
    #[serde(default)]
    pub constant_parameters: usize,
    #[serde(default)]
    pub unused_return_keys: usize,
    #[serde(default)]
    pub unused_argument_keys: usize,
    #[serde(default)]
    pub absent_component_slots: usize,
    #[serde(default)]
    pub absent_component_listeners: usize,
    pub unused_component_emits: usize,
    pub unused_component_inputs: usize,
    pub unused_component_outputs: usize,
    pub unused_svelte_events: usize,
    pub unused_effect_layers: usize,
    pub unused_tagged_errors: usize,
    pub unproduced_catch_tags: usize,
    pub unused_server_actions: usize,
    pub unused_load_data_keys: usize,
    pub unresolved_imports: usize,
    pub unlisted_dependencies: usize,
    pub unlisted_binaries: usize,
    pub duplicate_exports: usize,
    #[serde(default)]
    pub duplicate_export_aliases: usize,
    pub type_only_dependencies: usize,
    pub test_only_dependencies: usize,
    pub dev_dependencies_in_production: usize,
    pub circular_dependencies: usize,
    pub re_export_cycles: usize,
    pub package_cycles: usize,
    pub boundary_violations: usize,
    pub boundary_coverage_violations: usize,
    pub boundary_call_violations: usize,
    pub stale_suppressions: usize,
    pub unused_catalog_entries: usize,
    pub empty_catalog_groups: usize,
    pub unresolved_catalog_references: usize,
    pub unused_dependency_overrides: usize,
    pub misconfigured_dependency_overrides: usize,
    pub policy_violations: usize,
    pub invalid_client_exports: usize,
    pub mixed_client_server_barrels: usize,
    pub misplaced_directives: usize,
    pub route_collisions: usize,
    pub dynamic_segment_name_conflicts: usize,
    /// The prop drilling chains at `error` severity. `total_findings` counts
    /// only these, so the three component health fields hold the enforced
    /// findings and not the advisory ones.
    pub enforced_prop_drilling_chains: usize,
    /// The thin wrappers at `error` severity.
    pub enforced_thin_wrappers: usize,
    /// The duplicate prop shapes at `error` severity.
    pub enforced_duplicate_prop_shapes: usize,
    pub duplication_percentage: f64,
    pub clone_groups: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_since_scope: Option<ChangedSinceScopeStatus>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub package_baselines: Vec<PackageBaselineStatus>,
}

#[derive(Clone, Copy)]
pub struct AnalysisCompleteInput<'a> {
    results: &'a AnalysisResults,
    duplication: &'a DuplicationReport,
    changed_since_scope: Option<&'a ChangedSinceScopeStatus>,
    package_baselines: &'a [PackageBaselineStatus],
}

impl<'a> AnalysisCompleteInput<'a> {
    pub const fn new(results: &'a AnalysisResults, duplication: &'a DuplicationReport) -> Self {
        Self {
            results,
            duplication,
            changed_since_scope: None,
            package_baselines: &[],
        }
    }

    pub const fn with_changed_since_scope(
        mut self,
        changed_since_scope: Option<&'a ChangedSinceScopeStatus>,
    ) -> Self {
        self.changed_since_scope = changed_since_scope;
        self
    }

    pub const fn with_package_baselines(
        mut self,
        package_baselines: &'a [PackageBaselineStatus],
    ) -> Self {
        self.package_baselines = package_baselines;
        self
    }
}

pub fn analysis_complete_params(input: AnalysisCompleteInput<'_>) -> AnalysisCompleteParams {
    let AnalysisCompleteInput {
        results,
        duplication,
        changed_since_scope,
        package_baselines,
    } = input;
    AnalysisCompleteParams {
        total_findings: results.total_findings(),
        unused_files: results.unused_files.len(),
        unused_exports: results.unused_exports.len(),
        unused_types: results.unused_types.len(),
        private_type_leaks: results.private_type_leaks.len(),
        unused_dependencies: results.unused_dependencies.len(),
        unused_dev_dependencies: results.unused_dev_dependencies.len(),
        unused_optional_dependencies: results.unused_optional_dependencies.len(),
        unused_enum_members: results.unused_enum_members.len(),
        unused_class_members: results.unused_class_members.len(),
        unused_namespace_members: results.unused_namespace_members.len(),
        unused_protected_class_members: results.unused_protected_class_members.len(),
        unused_frozen_object_members: results.unused_frozen_object_members.len(),
        namespace_escapes: results.namespace_escapes.len(),
        test_only_exports: results.test_only_exports.len(),
        test_only_files: results.test_only_files.len(),
        unconsumed_workspace_exports: results.unconsumed_workspace_exports.len(),
        unused_package_imports: results.unused_package_imports.len(),
        missing_package_targets: results.missing_package_targets.len(),
        low_signal_tests: results.low_signal_tests.len(),
        missing_unique_constraints: results.missing_unique_constraints.len(),
        unused_store_members: results.unused_store_members.len(),
        unprovided_injects: results.unprovided_injects.len(),
        writes_outside_transaction: results.writes_outside_transaction.len(),
        unrendered_components: results.unrendered_components.len(),
        unused_component_props: results.unused_component_props.len(),
        absent_component_props: results.absent_component_props.len(),
        constant_parameters: results.constant_parameters.len(),
        unused_return_keys: results.unused_return_keys.len(),
        unused_argument_keys: results.unused_argument_keys.len(),
        absent_component_slots: results.absent_component_slots.len(),
        absent_component_listeners: results.absent_component_listeners.len(),
        unused_component_emits: results.unused_component_emits.len(),
        unused_component_inputs: results.unused_component_inputs.len(),
        unused_component_outputs: results.unused_component_outputs.len(),
        unused_svelte_events: results.unused_svelte_events.len(),
        unused_effect_layers: results.unused_effect_layers.len(),
        unused_tagged_errors: results.unused_tagged_errors.len(),
        unproduced_catch_tags: results.unproduced_catch_tags.len(),
        unused_server_actions: results.unused_server_actions.len(),
        unused_load_data_keys: results.unused_load_data_keys.len(),
        unresolved_imports: results.unresolved_imports.len(),
        unlisted_dependencies: results.unlisted_dependencies.len(),
        unlisted_binaries: results.unlisted_binaries.len(),
        duplicate_exports: results.duplicate_exports.len(),
        duplicate_export_aliases: results.duplicate_export_aliases.len(),
        type_only_dependencies: results.type_only_dependencies.len(),
        test_only_dependencies: results.test_only_dependencies.len(),
        dev_dependencies_in_production: results.dev_dependencies_in_production.len(),
        circular_dependencies: results.circular_dependencies.len(),
        re_export_cycles: results.re_export_cycles.len(),
        package_cycles: results.package_cycles.len(),
        boundary_violations: results.boundary_violations.len(),
        boundary_coverage_violations: results.boundary_coverage_violations.len(),
        boundary_call_violations: results.boundary_call_violations.len(),
        stale_suppressions: results.stale_suppressions.len(),
        unused_catalog_entries: results.unused_catalog_entries.len(),
        empty_catalog_groups: results.empty_catalog_groups.len(),
        unresolved_catalog_references: results.unresolved_catalog_references.len(),
        unused_dependency_overrides: results.unused_dependency_overrides.len(),
        misconfigured_dependency_overrides: results.misconfigured_dependency_overrides.len(),
        policy_violations: results.policy_violations.len(),
        invalid_client_exports: results.invalid_client_exports.len(),
        mixed_client_server_barrels: results.mixed_client_server_barrels.len(),
        misplaced_directives: results.misplaced_directives.len(),
        route_collisions: results.route_collisions.len(),
        dynamic_segment_name_conflicts: results.dynamic_segment_name_conflicts.len(),
        enforced_prop_drilling_chains: results.enforced_prop_drilling_count(),
        enforced_thin_wrappers: results.enforced_thin_wrapper_count(),
        enforced_duplicate_prop_shapes: results.enforced_duplicate_prop_shape_count(),
        duplication_percentage: duplication.stats.duplication_percentage,
        clone_groups: duplication.stats.clone_groups,
        changed_since_scope: changed_since_scope.cloned(),
        package_baselines: package_baselines.to_vec(),
    }
}

#[cfg(test)]
pub fn analysis_complete_params_for_test(
    results: &AnalysisResults,
    duplication: &DuplicationReport,
) -> AnalysisCompleteParams {
    analysis_complete_params(AnalysisCompleteInput::new(results, duplication))
}

#[cfg(test)]
pub fn analysis_complete_params_with_scope_for_test(
    results: &AnalysisResults,
    duplication: &DuplicationReport,
    changed_since_scope: Option<&ChangedSinceScopeStatus>,
) -> AnalysisCompleteParams {
    analysis_complete_params(
        AnalysisCompleteInput::new(results, duplication)
            .with_changed_since_scope(changed_since_scope),
    )
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RuleInfo {
    pub code: String,
    pub label: String,
}

pub fn diagnostic_rules() -> Vec<RuleInfo> {
    diagnostic_finding_metas()
        .map(|meta| RuleInfo {
            code: meta.code.to_string(),
            label: meta.label.to_string(),
        })
        .collect()
}

pub fn config_load_error_detail(
    project_root: &Path,
    explicit_config_path: Option<&Path>,
    err: impl std::fmt::Display,
) -> String {
    match explicit_config_path {
        Some(path) => format!(
            "fallow.configPath '{}' failed to load for {}: {err} (this analysis refresh was skipped; existing diagnostics remain unchanged)",
            path.display(),
            project_root.display()
        ),
        None => format!("config error for {}: {err}", project_root.display()),
    }
}
