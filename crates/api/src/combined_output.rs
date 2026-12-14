//! Combined report contracts with engine clone metadata.

use std::path::Path;

use crate::DupesReportPayload;
use crate::dupes_output::EngineCloneMetadata;

pub use fallow_output::combined_output::{
    CombinedCheckJsonSection, serialize_combined_health_json,
};

/// Inputs for a combined JSON report.
pub type CombinedJsonOutputInput<'a> =
    fallow_output::combined_output::CombinedJsonOutputInput<'a, EngineCloneMetadata>;

/// Build and serialize bare combined JSON through the API output boundary.
///
/// # Errors
///
/// Returns a serde error when any typed section cannot be converted to JSON.
pub fn serialize_combined_json(
    input: CombinedJsonOutputInput<'_>,
) -> Result<serde_json::Value, serde_json::Error> {
    fallow_output::combined_output::serialize_combined_json(input)
}

/// Build a combined duplication section without adding a nested root envelope.
///
/// # Errors
///
/// Returns a serde error when the typed duplication payload cannot be
/// serialized.
pub fn serialize_combined_dupes_json(
    dupes: Option<&DupesReportPayload>,
    root: &Path,
) -> Result<Option<serde_json::Value>, serde_json::Error> {
    fallow_output::combined_output::serialize_combined_dupes_json(dupes, root)
}
