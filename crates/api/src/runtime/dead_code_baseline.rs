//! Applies the dead-code baseline of a typed run, as `fallow dead-code
//! --baseline` does.

use fallow_engine::baseline::{
    BaselineKind, DeadCodeBaselineError, DeadCodeBaselineOutcome, LoadedBaselineFacts,
    apply_dead_code_baseline, compare_with_saved_baseline,
};
use fallow_engine::session::AnalysisSession;
use fallow_output::BaselineScopeReasons;
use fallow_types::path_util::is_absolute_path_any_platform;
use fallow_types::results::AnalysisResults;
use fallow_types::workspace::WorkspaceDiagnostic;

use super::ProgrammaticResult;
use crate::analysis_context::ProgrammaticAnalysisContext;
use crate::{DeadCodeFilters, ProgrammaticError};

/// What the run learned from its dead-code baseline.
pub(super) struct LoadedDeadCodeBaseline {
    /// The `baseline_staleness` object of the envelope.
    pub staleness: fallow_output::BaselineStaleness,
    /// The `baseline-install-state-mismatch` diagnostic, when the file was
    /// saved in another install state than this run.
    pub install_state: Option<WorkspaceDiagnostic>,
}

/// Hide the findings of the dead-code baseline of the run, if it has one.
///
/// `run_reasons` names the channels that narrowed this run. The comparison
/// with the file decides which of them stop the run from judging the file.
/// `reports_category` tells if the run reports one finding category of the
/// file.
///
/// # Errors
///
/// Returns a structured error when the file cannot be read, is not valid, or
/// was saved with an incompatible analysis identity.
pub(super) fn apply_run_dead_code_baseline(
    results: &mut AnalysisResults,
    resolved: &ProgrammaticAnalysisContext,
    session: &AnalysisSession,
    reports_category: impl Fn(&str) -> bool,
    run_reasons: BaselineScopeReasons,
    type_aware_meta: Option<&fallow_types::envelope::TypeAwareMeta>,
) -> ProgrammaticResult<Option<LoadedDeadCodeBaseline>> {
    let Some(baseline) = resolved.baseline(BaselineKind::DeadCode) else {
        return Ok(None);
    };
    let root = session.root();
    let path = if is_absolute_path_any_platform(&baseline.path) {
        baseline.path.clone()
    } else {
        root.join(&baseline.path)
    };
    let content = fallow_engine::saved_file::read_saved_file(root, &path).map_err(|err| {
        ProgrammaticError::new(
            format!("failed to read baseline {}: {err}", path.display()),
            2,
        )
        .with_code("FALLOW_BASELINE_READ_FAILED")
        .with_context("baseline")
    })?;
    let comparison = compare_with_saved_baseline(&content, run_reasons, reports_category);
    let identity = type_aware_meta
        .and_then(|meta| meta.identity.clone())
        .unwrap_or_default();
    let outcome = apply_dead_code_baseline(
        results,
        &content,
        root,
        &identity,
        !comparison.reasons.is_empty(),
    )
    .map_err(|err| match err {
        DeadCodeBaselineError::Parse(message) => ProgrammaticError::new(
            format!("failed to parse baseline {}: {message}", path.display()),
            2,
        )
        .with_code("FALLOW_BASELINE_INVALID")
        .with_context("baseline"),
        DeadCodeBaselineError::IncompatibleIdentity(fields) => ProgrammaticError::new(
            format!(
                "baseline analysis identity is incompatible in: {}.{} Save it again with the same analysis options",
                fields.join(", "),
                fallow_types::semantic::incompatible_identity_advice(&fields),
            ),
            2,
        )
        .with_code("FALLOW_BASELINE_IDENTITY_INCOMPATIBLE")
        .with_context("baseline"),
    })?;
    let (staleness, unrecognised_format, saved_by, legacy_keys) = match outcome {
        DeadCodeBaselineOutcome::Applied {
            staleness,
            legacy_keys,
        } => (staleness, false, None, legacy_keys),
        DeadCodeBaselineOutcome::NotDeadCode {
            staleness,
            saved_by,
        } => (staleness, true, saved_by, false),
    };
    let install_state = fallow_engine::baseline::install_state_diagnostic(
        root,
        &path,
        &content,
        fallow_config::node_modules_state(root),
    );
    Ok(Some(LoadedDeadCodeBaseline {
        staleness: staleness.to_loaded_envelope(
            0,
            LoadedBaselineFacts {
                scope_reasons: comparison.reasons,
                unrecognised_format,
                saved_by,
                legacy_keys,
                source: Some(baseline.source),
            },
        ),
        install_state,
    }))
}

/// Whether `filters` keeps the findings of one dead-code baseline field.
/// Mirrors the filter passes of `dead_code.rs`: a field that no filter
/// clears stays reported.
pub(super) fn reports_baseline_category(filters: &DeadCodeFilters, category: &str) -> bool {
    match category {
        "unused_files" => filters.unused_files,
        "unused_exports" => filters.unused_exports,
        "unused_types" => filters.unused_types,
        "private_type_leaks" => filters.private_type_leaks,
        "deprecated_exports_in_use" => filters.deprecated_exports_in_use,
        "unused_dependencies"
        | "unused_dev_dependencies"
        | "unused_optional_dependencies"
        | "type_only_dependencies"
        | "test_only_dependencies"
        | "dev_dependencies_in_production" => filters.unused_deps,
        "unused_enum_members" => filters.unused_enum_members,
        "unused_class_members" => filters.unused_class_members,
        "unused_namespace_members" => filters.unused_namespace_members,
        "unused_protected_class_members" => filters.unused_protected_class_members,
        "namespace_escapes" => filters.namespace_escapes,
        "test_only_exports" => filters.test_only_exports,
        "low_signal_tests" => filters.low_signal_tests,
        "unused_store_members" => filters.unused_store_members,
        "unlisted_dependencies" => filters.unlisted_deps,
        "unlisted_binaries" => filters.unlisted_binaries,
        "unprovided_injects" => filters.unprovided_injects,
        "unrendered_components" => filters.unrendered_components,
        "absent_component_props" => filters.absent_component_props,
        "constant_parameters" => filters.constant_parameters,
        "unused_component_props" => filters.unused_component_props,
        "unused_component_emits" => filters.unused_component_emits,
        "unused_component_inputs" => filters.unused_component_inputs,
        "unused_component_outputs" => filters.unused_component_outputs,
        "unused_svelte_events" => filters.unused_svelte_events,
        "unused_effect_layers" => filters.unused_effect_layers,
        "unused_tagged_errors" => filters.unused_tagged_errors,
        "unproduced_catch_tags" => filters.unproduced_catch_tags,
        "unused_server_actions" => filters.unused_server_actions,
        "unused_load_data_keys" => filters.unused_load_data_keys,
        "unresolved_imports" => filters.unresolved_imports,
        "duplicate_exports" => filters.duplicate_exports,
        "duplicate_export_aliases" => filters.duplicate_export_aliases,
        "circular_dependencies" => filters.circular_deps,
        "re_export_cycles" => filters.re_export_cycles,
        "package_cycles" => filters.package_cycles,
        "boundary_violations" | "boundary_coverage_violations" | "boundary_call_violations" => {
            filters.boundary_violations
        }
        "policy_violations" => filters.policy_violations,
        "stale_suppressions" => filters.stale_suppressions,
        "unused_catalog_entries" => filters.unused_catalog_entries,
        "empty_catalog_groups" => filters.empty_catalog_groups,
        "unresolved_catalog_references" => filters.unresolved_catalog_references,
        "unused_dependency_overrides" => filters.unused_dependency_overrides,
        "misconfigured_dependency_overrides" => filters.misconfigured_dependency_overrides,
        _ => true,
    }
}
