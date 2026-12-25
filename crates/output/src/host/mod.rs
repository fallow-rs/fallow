//! Shared command host settings and report helpers.

use std::path::PathBuf;

use crate::OutputFormat;
use serde::{Deserialize, Serialize};

#[cfg(feature = "host-color")]
pub mod colorize;
pub mod error_emit;
mod format_bytes;
pub mod json_style;
pub mod run_facts;
pub mod sink;
pub use run_facts::RunFacts;

#[cfg(feature = "host-color")]
pub use colorize::Colorize;
pub use format_bytes::{format_bytes, format_entry_weight_bytes};
pub use json_style::{JsonStyle, LeanStyle};

/// Non-secret settings for a signed extension. Send credentials separately
/// through the process environment allowlist.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "The JSON format defines separate fields for these values"
)]
pub struct HostContext {
    /// Host protocol version (1).
    pub protocol: u32,
    /// The extension must match this version exactly.
    pub core_version: String,
    /// Absolute path to the host executable.
    pub core_path: PathBuf,
    /// Absolute project root.
    pub root: PathBuf,
    /// Explicit configuration file, if supplied.
    pub config_path: Option<PathBuf>,
    /// Requested report format.
    pub output: OutputFormat,
    /// Presentation for JSON reports.
    pub json_style: JsonStyle,
    /// Suppress progress messages.
    pub quiet: bool,
    /// Bypass the analysis cache.
    pub no_cache: bool,
    /// Resolved worker count.
    pub threads: usize,
    /// Include explanations.
    pub explain: bool,
    /// Git reference for change detection.
    pub changed_since: Option<String>,
    /// Permit remote configuration inheritance.
    pub allow_remote_extends: bool,
    /// Explicit report destination.
    pub output_file: Option<PathBuf>,
}

/// Serialize one JSON report to the active host sink.
pub fn emit_report_json(
    value: serde_json::Value,
    kind: &str,
    style: JsonStyle,
) -> std::process::ExitCode {
    match style.serialize_report(value) {
        Ok(json) => {
            sink::outln!("{json}");
            std::process::ExitCode::SUCCESS
        }
        Err(e) => error_emit::emit_input_error_with_style(
            &format!("failed to serialize {kind} output: {e}"),
            OutputFormat::Json,
            style,
        ),
    }
}

/// Serialize one JSON report that carries `exit_code`, and return that code
/// for the process.
///
/// Use it when the gate entries of the report do not decide the exit code.
pub fn emit_report_json_with_exit(
    mut value: serde_json::Value,
    kind: &str,
    style: JsonStyle,
    exit_code: u8,
) -> std::process::ExitCode {
    value["exit_code"] = exit_code.into();
    let emitted = emit_report_json(value, kind, style);
    if emitted == std::process::ExitCode::SUCCESS {
        std::process::ExitCode::from(exit_code)
    } else {
        emitted
    }
}

/// Serialize one typed report with its `kind` and `exit_code`, and return that
/// code for the process.
pub fn emit_kind_json<T: Serialize>(
    report: &T,
    kind: &'static str,
    style: JsonStyle,
    exit_code: u8,
) -> std::process::ExitCode {
    match crate::root_envelopes::render_model(report, kind) {
        Ok(value) => emit_report_json_with_exit(value, kind, style, exit_code),
        Err(e) => error_emit::emit_input_error_with_style(
            &format!("failed to serialize {kind} output: {e}"),
            OutputFormat::Json,
            style,
        ),
    }
}

/// Random local correlation handle for an analysis report.
#[must_use]
pub fn new_analysis_run_id() -> String {
    use std::hash::{BuildHasher as _, Hasher as _, RandomState};
    format!("run_{:016x}", RandomState::new().build_hasher().finish())
}

/// The shared middle of every refusal message, after the link path.
pub const OUTSIDE_LINK: &str = "is a symlink that dangles or resolves outside the project root or into a .git or node_modules directory, and fallow does not write, back up or delete through it";

/// The shared remedy of every refusal message.
pub const OUTSIDE_LINK_REMEDY: &str = "replace it with a regular file or a link inside the project";

/// The error text for a command that refuses to change `path` because of
/// `link`. Both are display paths.
pub fn refusal_message(path: &str, link: &str) -> String {
    format!("Refusing to change {path}: {link} {OUTSIDE_LINK}; {OUTSIDE_LINK_REMEDY}.")
}

static TELEMETRY_ANALYSIS_RUN_ID: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
/// Set the correlation ID for this command.
pub fn set_telemetry_analysis_run_id(run_id: Option<String>) {
    if let Ok(mut current) = TELEMETRY_ANALYSIS_RUN_ID.lock() {
        *current = run_id;
    }
}

#[must_use]
/// Read the correlation ID for this command.
pub fn telemetry_analysis_run_id() -> Option<String> {
    TELEMETRY_ANALYSIS_RUN_ID
        .lock()
        .ok()
        .and_then(|id| id.clone())
}
