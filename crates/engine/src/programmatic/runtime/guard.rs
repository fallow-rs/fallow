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

/// Resolve a guard request for an embedded host.
pub fn report(
    analysis: &crate::programmatic::AnalysisOptions,
    files: &[String],
) -> ProgrammaticResult<serde_json::Value> {
    use crate::programmatic::run::{ProgrammaticEntry, resolve_programmatic_run};
    let run = resolve_programmatic_run(analysis, &ProgrammaticEntry::DeadCode)?;
    let crate::resolved_run::AnalysisSlot::Runs(slot) =
        run.analysis(fallow_config::PlannedAnalysis::DeadCode)
    else {
        return Err(ProgrammaticError::new(
            "Guard requires dead-code analysis.",
            2,
        ));
    };
    let report = run_guard(&GuardOptions {
        config: slot.config(),
        files,
    })?;
    serialize_guard_programmatic_json(&report)
        .map_err(|error| ProgrammaticError::new(error.to_string(), 2))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::programmatic::AnalysisOptions;
    use crate::thread_pool::MAX_THREADS;

    #[test]
    fn guard_report_rejects_threads_above_ceiling() {
        let project = tempfile::tempdir().expect("temp project");
        std::fs::write(project.path().join("package.json"), r#"{"name":"guard"}"#)
            .expect("package.json");
        let options = AnalysisOptions {
            root: Some(project.path().to_path_buf()),
            threads: Some(MAX_THREADS + 1),
            ..AnalysisOptions::default()
        };
        let err = report(&options, &["src/a.ts".to_string()])
            .expect_err("guard report must reject threads above MAX_THREADS");
        assert_eq!(err.code.as_deref(), Some("FALLOW_INVALID_THREADS"));
        assert_eq!(err.context.as_deref(), Some("analysis.threads"));
        assert_eq!(err.exit_code, 2);
    }
}
