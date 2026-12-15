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
    value: &serde_json::Value,
    kind: &str,
    style: JsonStyle,
) -> std::process::ExitCode {
    match style.serialize(value) {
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

/// Random local correlation handle for an analysis report.
#[must_use]
pub fn new_analysis_run_id() -> String {
    use std::hash::{BuildHasher as _, Hasher as _, RandomState};
    format!("run_{:016x}", RandomState::new().build_hasher().finish())
}
