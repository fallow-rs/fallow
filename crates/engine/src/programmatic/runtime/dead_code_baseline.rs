//! Applies the dead-code baseline of a typed run, as `fallow dead-code
//! --baseline` does.

use crate::baseline::{
    BaselineKind, DeadCodeBaselineError, LoadedBaselineFacts, apply_dead_code_baseline,
    compare_with_saved_baseline,
};
use crate::session::AnalysisSession;
use fallow_output::BaselineScopeReasons;
use fallow_types::path_util::is_absolute_path_any_platform;
use fallow_types::results::AnalysisResults;
use fallow_types::workspace::WorkspaceDiagnostic;

use super::ProgrammaticResult;
use crate::programmatic::analysis_context::ProgrammaticAnalysisContext;
use fallow_output::ProgrammaticError;
use fallow_types::finding_filter_set::Selection;
use fallow_types::rules::RuleSet;

/// What the run learned from its dead-code baseline.
pub(super) struct LoadedDeadCodeBaseline {
    pub path: String,
    pub saved_mode: fallow_output::BaselineMode,
    /// Whether this run had less semantic evidence than the saved run.
    pub less_complete: bool,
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
    let content = crate::saved_file::read_saved_file(root, &path).map_err(|err| {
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
    let staleness = apply_dead_code_baseline(
        results,
        &content,
        root,
        &identity,
        fallow_output::BaselineMode::from_reasons(run_reasons),
        !comparison.reasons.is_empty(),
    )
    .map_err(|err| match err {
        DeadCodeBaselineError::Parse(message) => ProgrammaticError::new(
            format!(
                "failed to parse baseline {}: {}",
                path.display(),
                crate::baseline::BaselineFile::with_migration_path(
                    &message,
                    &path,
                    root,
                    resolved.config_path().as_deref(),
                )
            ),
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
    let install_state = crate::baseline::install_state_diagnostic(
        root,
        &path,
        &content,
        fallow_config::node_modules_state(root),
    );
    Ok(Some(LoadedDeadCodeBaseline {
        path: baseline.path.display().to_string(),
        saved_mode: comparison.saved_mode,
        less_complete: staleness.less_complete,
        staleness: staleness.to_loaded_envelope(
            0,
            LoadedBaselineFacts {
                scope_reasons: comparison.reasons,
                unrecognised_format: false,
                saved_by: None,
                legacy_keys: false,
                source: Some(baseline.source),
            },
        ),
        install_state,
    }))
}

/// Use the same rule ownership as result filtering.
pub(super) fn reports_baseline_category(selection: &Selection<RuleSet>, category: &str) -> bool {
    RuleSet::for_result_key(category)
        .is_none_or(|rules| !selection.selected().intersection(rules).is_empty())
}
