//! Process exit codes for public CLI workflows: the non-default codes and the
//! one table that maps a gate verdict to an exit code.
//!
//! Keep command-specific producers and the machine-readable capability
//! manifest on these constants so agents never receive a stale copied ladder.
//!
//! The codes 0, 1 and 2 belong to the shared report contract in
//! `fallow-report-protocol`. The CLI gets the codes 1 and 2 from
//! [`exit_gate_failed`] and [`exit_invalid_input`]. An error document gets
//! its code from [`ErrorExitCode`].

use crate::{GateName, GateStatus};
pub use fallow_report_protocol::exit_code::{EXIT_GATE_FAILED, EXIT_INVALID_INPUT, EXIT_OK};
use std::process::ExitCode;

/// Exit code 1: an enforced gate failed. The run found problems, the tool did
/// not fail.
pub fn exit_gate_failed() -> ExitCode {
    ExitCode::from(EXIT_GATE_FAILED)
}

/// Exit code 2: the input was not valid, or the run could not complete.
pub fn exit_invalid_input() -> ExitCode {
    ExitCode::from(EXIT_INVALID_INPUT)
}

/// The wait timed out.
pub const WAIT_TIMEOUT_EXIT_CODE: u8 = EXIT_GATE_FAILED;
/// The upload did not complete.
pub const UPLOAD_INCOMPLETE_EXIT_CODE: u8 = EXIT_GATE_FAILED;
/// A required resource, license or account is unavailable.
pub const RESOURCE_UNAVAILABLE_EXIT_CODE: u8 = 3;
/// The runtime coverage sidecar is missing or could not start.
pub const RUNTIME_COVERAGE_SIDECAR_EXIT_CODE: u8 = 4;
/// The runtime coverage sidecar rejected its input.
pub const RUNTIME_COVERAGE_INPUT_EXIT_CODE: u8 = 5;
/// The runtime coverage sidecar failed internally.
pub const RUNTIME_COVERAGE_INTERNAL_EXIT_CODE: u8 = 6;
/// A network request failed.
pub const NETWORK_EXIT_CODE: u8 = 7;
/// The security gate failed.
pub const SECURITY_GATE_EXIT_CODE: u8 = 8;
/// The coverage upload failed validation.
pub const COVERAGE_UPLOAD_VALIDATION_EXIT_CODE: u8 = 10;
/// The coverage upload exceeded the size limit.
pub const COVERAGE_UPLOAD_PAYLOAD_TOO_LARGE_EXIT_CODE: u8 = 11;
/// The server rejected the coverage upload credentials.
pub const COVERAGE_UPLOAD_AUTH_REJECTED_EXIT_CODE: u8 = 12;
/// The server could not process the coverage upload.
pub const COVERAGE_UPLOAD_SERVER_ERROR_EXIT_CODE: u8 = 13;

/// The exit code of an error document that `crate::host::error_emit::emit_error` and
/// its variants write.
///
/// The field is private, so a call site cannot give a literal integer. A call
/// site names one of the `ErrorExitCode` constants of this module, for example
/// [`INVALID_INPUT`]. For exit code 2, `crate::host::error_emit::emit_input_error` is the
/// short form. Only a code that a lower layer already decided goes through
/// [`ErrorExitCode::passthrough`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ErrorExitCode(u8);

/// Exit code 2: the input was not valid, or the run could not complete.
pub const INVALID_INPUT: ErrorExitCode = ErrorExitCode(EXIT_INVALID_INPUT);
/// Exit code 3: a required resource, license or account is not available.
pub const RESOURCE_UNAVAILABLE: ErrorExitCode = ErrorExitCode(RESOURCE_UNAVAILABLE_EXIT_CODE);
/// Exit code 4: the runtime coverage sidecar is missing or did not start.
pub const RUNTIME_COVERAGE_SIDECAR: ErrorExitCode =
    ErrorExitCode(RUNTIME_COVERAGE_SIDECAR_EXIT_CODE);
/// Exit code 5: the runtime coverage sidecar rejected its input.
pub const RUNTIME_COVERAGE_INPUT: ErrorExitCode = ErrorExitCode(RUNTIME_COVERAGE_INPUT_EXIT_CODE);
/// Exit code 6: the runtime coverage sidecar failed internally.
pub const RUNTIME_COVERAGE_INTERNAL: ErrorExitCode =
    ErrorExitCode(RUNTIME_COVERAGE_INTERNAL_EXIT_CODE);
/// Exit code 7: a network request failed.
pub const NETWORK_FAILURE: ErrorExitCode = ErrorExitCode(NETWORK_EXIT_CODE);

impl ErrorExitCode {
    /// Keep an exit code that a lower layer decided, for example the code of
    /// a `crate::ProgrammaticError`, an engine error or a `clap` error.
    ///
    /// Do not give a literal here. The CLI guard test rejects one.
    #[must_use]
    pub const fn passthrough(code: u8) -> Self {
        Self(code)
    }

    /// The raw exit code, for the `exit_code` field of the error document.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

impl From<ErrorExitCode> for ExitCode {
    fn from(code: ErrorExitCode) -> Self {
        Self::from(code.0)
    }
}

/// Gate settings for one JSON analysis in the bundled CI integrations.
pub struct CiGates {
    /// Enforce the default findings gates without promotion of warnings.
    pub findings: bool,
    /// Fail when discovery did not find a source file.
    pub empty_analysis: bool,
}

static CI_GATES: std::sync::OnceLock<CiGates> = std::sync::OnceLock::new();
static CI_EXIT: std::sync::OnceLock<u8> = std::sync::OnceLock::new();

/// Set these options only on the process that runs the analysis.
pub fn set_ci_gates(gates: CiGates) {
    let _ = CI_GATES.set(gates);
}

/// CI needs the complete report to check the workspace diagnostics.
pub fn ci_gates_active() -> bool {
    CI_GATES.get().is_some()
}

/// Return the CI setting for the default findings gates.
pub fn ci_findings() -> Option<bool> {
    CI_GATES.get().map(|options| options.findings)
}

/// Return the verdict the CLI wrote to the CI report.
pub fn ci_exit() -> Option<ExitCode> {
    CI_EXIT.get().copied().map(ExitCode::from)
}

/// Compute the report exit code from typed `GateOutcomes` using the same rule
/// as `wire::report_exit_code`.
pub(crate) fn report_exit_code_from_gates(gates: Option<&crate::GateOutcomes>) -> u8 {
    let Some(gates) = gates else {
        return EXIT_OK;
    };
    GateName::ALL
        .into_iter()
        .filter(|name| {
            gates
                .get(name)
                .is_some_and(|gate| gate.enforced && gate.status == GateStatus::Fail)
        })
        .map(GateName::failure_code)
        .max()
        .unwrap_or(EXIT_OK)
}

/// Apply bundled CI gate policy and incomplete-comparison override directly to
/// typed `gate_outcomes`, returning the final report `exit_code`.
pub(crate) fn apply_ci_gates_and_exit_code(
    kind: &str,
    has_no_source_files_diag: bool,
    gate_outcomes: &mut Option<crate::GateOutcomes>,
) -> u8 {
    let mut status = report_exit_code_from_gates(gate_outcomes.as_ref());
    if let Some(policy) = CI_GATES.get()
        && matches!(
            kind,
            "dead-code"
                | "architecture"
                | "duplication"
                | "health"
                | "security"
                | "combined"
                | "audit"
        )
    {
        if policy.empty_analysis && has_no_source_files_diag {
            let gate =
                crate::GateOutcome::counted(GateStatus::Fail, !report_only(), 0.0, "source files");
            gate_outcomes
                .get_or_insert_with(crate::GateOutcomes::default)
                .insert(GateName::EmptyAnalysis, gate);
        }
        status = report_exit_code_from_gates(gate_outcomes.as_ref());
        let _ = CI_EXIT.set(status);
    }
    if run_incomplete() {
        status = EXIT_INVALID_INPUT;
    }
    status
}

pub(crate) fn apply_ci_gates(document: &mut serde_json::Value) {
    let Some(policy) = CI_GATES.get() else { return };
    if !matches!(
        document["kind"].as_str(),
        Some(
            "dead-code"
                | "architecture"
                | "duplication"
                | "health"
                | "security"
                | "combined"
                | "audit"
        )
    ) {
        return;
    }
    if policy.empty_analysis
        && document["workspace_diagnostics"]
            .as_array()
            .is_some_and(|rows| {
                rows.iter()
                    .any(|row| row["kind"] == "no-source-files-analyzed")
            })
    {
        let gate =
            crate::GateOutcome::counted(GateStatus::Fail, !report_only(), 0.0, "source files");
        document["gate_outcomes"][GateName::EmptyAnalysis.as_str()] = serde_json::json!(gate);
    }
    if let Some(root) = document.as_object_mut() {
        let status = crate::wire::report_exit_code(root);
        root.insert("exit_code".into(), status.into());
        let _ = CI_EXIT.set(status);
    }
}

static INCOMPLETE_COMPARISON: std::sync::OnceLock<()> = std::sync::OnceLock::new();

/// Record a required comparison that the host could not complete.
pub fn incomplete_comparison() {
    let _ = INCOMPLETE_COMPARISON.set(());
}

static UNWRITTEN_REPORT_FILE: std::sync::OnceLock<()> = std::sync::OnceLock::new();

/// Record a requested report file that the host could not write.
pub fn unwritten_report_file() {
    let _ = UNWRITTEN_REPORT_FILE.set(());
}

/// Whether the run did not do all that it was asked: a required comparison did
/// not complete, or a report file was not written. This gives exit code 2, and
/// it overrides the gate status even with `--report-only`.
pub fn run_incomplete() -> bool {
    INCOMPLETE_COMPARISON.get().is_some() || UNWRITTEN_REPORT_FILE.get().is_some()
}

/// All sections, including those on worker threads, share the CLI invocation's
/// enforcement policy. It applies only to analysis gates.
static REPORT_ONLY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Set the enforcement policy once at startup.
pub fn set_report_only(value: bool) {
    let _ = REPORT_ONLY.set(value);
}

/// Whether the host only reports gate failures.
pub fn report_only() -> bool {
    REPORT_ONLY.get().copied().unwrap_or(false)
}

/// `pass` or `fail` from a plain predicate.
pub const fn status_of(failed: bool) -> GateStatus {
    if failed {
        GateStatus::Fail
    } else {
        GateStatus::Pass
    }
}

/// The exit code that one gate verdict gives the process.
///
/// This is the one verdict-to-exit-code table of the analysis commands. Each
/// command decides its verdicts; this function decides what a verdict means
/// for the exit code. A failed gate exits 1, except `security --gate`, which
/// exits 8. A pass, a warning (the audit `warn` tier) and a gate that stood
/// down exit 0.
#[must_use]
pub fn gate_exit_code(gate: GateName, status: GateStatus) -> u8 {
    if report_only() {
        return EXIT_OK;
    }
    match status {
        GateStatus::Fail => gate.failure_code(),
        _ => EXIT_OK,
    }
}

/// [`gate_exit_code`] for a gate with a pass or fail verdict.
#[must_use]
pub fn gate_failed_exit_code(gate: GateName, failed: bool) -> u8 {
    gate_exit_code(gate, status_of(failed))
}

/// The process exit code for the verdicts of one run: the highest code of the
/// gates that failed, or 0.
pub fn run_exit_code(codes: impl IntoIterator<Item = u8>) -> ExitCode {
    ExitCode::from(codes.into_iter().max().unwrap_or(EXIT_OK))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_gate_exits_one_and_the_security_gate_exits_eight() {
        assert_eq!(
            gate_exit_code(GateName::ErrorSeverityFindings, GateStatus::Fail),
            1
        );
        assert_eq!(
            gate_exit_code(GateName::SecurityAdvisory, GateStatus::Fail),
            1
        );
        assert_eq!(
            gate_exit_code(GateName::Security, GateStatus::Fail),
            SECURITY_GATE_EXIT_CODE
        );
    }

    #[test]
    fn a_pass_a_warning_and_a_stand_down_exit_zero() {
        assert_eq!(gate_exit_code(GateName::AuditVerdict, GateStatus::Warn), 0);
        assert_eq!(gate_exit_code(GateName::Security, GateStatus::Pass), 0);
        assert_eq!(
            gate_exit_code(GateName::StaleBaseline, GateStatus::Skipped),
            0
        );
    }

    #[test]
    fn the_run_exits_with_the_highest_failed_code() {
        assert_eq!(run_exit_code([0, 1, 0]), exit_gate_failed());
        assert_eq!(run_exit_code([]), ExitCode::SUCCESS);
        assert_eq!(exit_invalid_input(), ExitCode::from(EXIT_INVALID_INPUT));
    }

    #[test]
    fn the_error_exit_codes_keep_their_values() {
        let codes = [
            (INVALID_INPUT, 2),
            (RESOURCE_UNAVAILABLE, 3),
            (RUNTIME_COVERAGE_SIDECAR, 4),
            (RUNTIME_COVERAGE_INPUT, 5),
            (RUNTIME_COVERAGE_INTERNAL, 6),
            (NETWORK_FAILURE, 7),
        ];
        for (code, expected) in codes {
            assert_eq!(code.get(), expected);
            assert_eq!(ExitCode::from(code), ExitCode::from(expected));
        }
    }
}
