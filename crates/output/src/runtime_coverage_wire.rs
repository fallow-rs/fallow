//! Data shared by the engine and the coverage extension.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Maximum request or response size in bytes.
pub const MAX_STREAM_BYTES: u64 = 256 * 1024 * 1024;
/// Local runtime analysis.
pub const RUNTIME_COVERAGE_CAPABILITY: &str = "runtime-coverage/1";
/// Production evidence for one file.
pub const CLOUD_INSPECT_CAPABILITY: &str = "cloud-inspect/1";

/// A capture and the scoped static inventory to join with it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeCoverageRequest {
    /// Absolute analysis root.
    pub root: PathBuf,
    /// Root for the selected workspace or the full project.
    pub project_root: PathBuf,
    /// Local capture file or directory.
    pub path: PathBuf,
    /// Minimum call count for a hot path.
    pub min_invocations_hot: u64,
    /// Minimum trace count for high confidence.
    pub min_observation_volume: Option<u32>,
    /// Fraction below which a function has low traffic.
    pub low_traffic_threshold: Option<f64>,
    /// Maximum rows to return per section.
    pub top: Option<usize>,
    /// Suppress progress on stderr.
    pub quiet: bool,
    /// Eligible modules in analysis order.
    pub files: Vec<RuntimeStaticFile>,
}

/// Functions in one eligible module.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeStaticFile {
    /// Slash-separated project-relative path.
    pub path: String,
    /// Functions in source order.
    pub functions: Vec<RuntimeStaticFunction>,
}

/// Static facts before the provider assigns a protocol identity.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeStaticFunction {
    /// Name used to match the capture.
    pub name: String,
    /// One-based source line.
    pub start_line: u32,
    /// Function length in lines.
    pub line_count: u32,
    /// Cyclomatic complexity.
    pub cyclomatic: u16,
    /// Cognitive complexity.
    pub cognitive: u16,
    /// Whether static analysis finds a use.
    pub static_used: bool,
    /// Whether a test reaches this function.
    pub test_covered: bool,
    /// Number of production importers.
    pub caller_count: u32,
    /// Number of code owners when available.
    pub owner_count: Option<u32>,
    /// Hash of the function source when available.
    pub source_hash: Option<String>,
}

/// A diagnostic for the host to render once.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeCoverageFailure {
    /// Diagnostic text.
    pub message: String,
    /// Process exit status.
    pub exit_code: u8,
    /// Optional structured error code from the provider or extension transport.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

impl RuntimeCoverageFailure {
    /// Create a diagnostic with a structured provider error code derived from `exit_code`.
    #[must_use]
    pub fn from_exit_code(message: impl Into<String>, exit_code: u8) -> Self {
        let code = match exit_code {
            crate::exit_code::RESOURCE_UNAVAILABLE_EXIT_CODE => {
                Some("FALLOW_RUNTIME_COVERAGE_LICENSE")
            }
            crate::exit_code::RUNTIME_COVERAGE_SIDECAR_EXIT_CODE => {
                Some("FALLOW_RUNTIME_COVERAGE_SIDECAR")
            }
            crate::exit_code::RUNTIME_COVERAGE_INPUT_EXIT_CODE => {
                Some("FALLOW_RUNTIME_COVERAGE_INPUT")
            }
            crate::exit_code::RUNTIME_COVERAGE_INTERNAL_EXIT_CODE => {
                Some("FALLOW_RUNTIME_COVERAGE_INTERNAL")
            }
            _ => None,
        };
        Self {
            message: message.into(),
            exit_code,
            code: code.map(str::to_owned),
        }
    }
}

/// The outcome of local analysis.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeCoverageReply {
    /// Report or diagnostic from the provider.
    pub result: Result<crate::RuntimeCoverageReport, RuntimeCoverageFailure>,
}

/// A request for the production evidence of one file.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloudInspectRequest {
    /// Absolute analysis root.
    pub root: PathBuf,
    /// Project-relative file to inspect.
    pub file: String,
    /// Explicit repository if supplied.
    pub repo: Option<String>,
}

/// Cloud evidence, including the status of an unavailable read.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloudInspectReply {
    /// Production evidence for the requested file.
    pub evidence: crate::InspectCloudEvidence,
}
