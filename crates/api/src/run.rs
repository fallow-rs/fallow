//! Resolution of programmatic analysis requests.

#[cfg(test)]
use fallow_engine::programmatic::AnalysisOptions;
pub(crate) use fallow_engine::programmatic::run::{
    AUDIT_NO_ANALYSIS_MESSAGE, COMBINED_EMPTY_MESSAGE, NamedAuditBase, RouteSettings, host_env,
    programmatic_error, resolve_route_run, resolve_route_run_raw, run_inputs, runnable,
};
pub use fallow_engine::programmatic::run::{
    AnalysisSlot, CommandKind, EnvSnapshot, EnvVar, HostInputs, ProgrammaticEntry, ResolveError,
    ResolvedRun, Runnable, SelectionInput, SessionAdjustments, Surface, resolve_programmatic_run,
    resolve_run,
};
#[cfg(feature = "testing")]
pub use fallow_engine::programmatic::run::{parity, testing};

/// The head run of an audit with `options`, resolved through the steps of
/// the audit runner. The base ref is `HEAD`, because the run does not depend
/// on it. A parity row of a surface that calls the audit runner uses it.
///
/// # Errors
///
/// Returns the errors of the audit runner.
#[cfg(feature = "testing")]
pub fn resolve_audit_head_run(
    options: &crate::AuditOptions,
) -> Result<ResolvedRun, fallow_output::ProgrammaticError> {
    let folded = crate::runtime::analysis_options_for_audit(options, "HEAD");
    crate::runtime::resolve_audit_run(options, &folded)
}

/// Select the named base before the analysis fallback.
pub(crate) fn named_audit_base(options: &crate::AuditOptions) -> Option<NamedAuditBase> {
    options.base.clone().map(NamedAuditBase::Base).or_else(|| {
        options
            .analysis
            .changed_since
            .clone()
            .map(NamedAuditBase::ChangedSince)
    })
}

#[cfg(test)]
#[path = "run_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "run_parity_tests.rs"]
mod parity_tests;
