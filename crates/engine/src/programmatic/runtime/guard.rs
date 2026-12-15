//! Architecture guidance for files before a change.

use super::ProgrammaticResult;
use fallow_config::ResolvedConfig;
use fallow_output::ProgrammaticError;
pub use fallow_types::guard::GuardReport;

/// The resolved project and the files that the caller plans to edit.
pub struct GuardOptions<'a> {
    /// Configuration for the dead-code analysis of the guard run.
    pub config: &'a ResolvedConfig,
    /// Project-relative or absolute paths. Files need not exist yet.
    pub files: &'a [String],
}

/// Collect the architecture rules for each file in request order.
///
/// # Errors
///
/// Returns an input error if a file is outside the project root.
pub fn run_guard(options: &GuardOptions<'_>) -> ProgrammaticResult<GuardReport> {
    crate::guard::build_guard_report(options.config, options.files).map_err(|error| {
        ProgrammaticError::new(error.to_string(), 2)
            .with_code("FALLOW_INVALID_GUARD_TARGET")
            .with_context("guard.files")
    })
}

/// Encode the guard report with the same fields as the CLI.
///
/// # Errors
///
/// Returns the serialization error if a field cannot be encoded.
pub fn serialize_guard_programmatic_json(
    report: &GuardReport,
) -> Result<serde_json::Value, serde_json::Error> {
    let mut value = serde_json::to_value(report)?;
    value["kind"] = "guard".into();
    Ok(fallow_output::wire::into_report(value))
}
