//! JSON serializers with engine clone metadata.

use crate::DupesReportPayload;
use crate::dupes_output::EngineCloneMetadata;

pub use fallow_output::json_output::{
    CheckJsonExtraOutputs, CheckJsonOutputInput, CheckJsonPayloadInput, DuplicationJsonOutputInput,
    GroupedCheckJsonOutputInput, render_check_json, serialize_check_json,
    serialize_check_json_payload, serialize_grouped_check_json,
};

/// Inputs for a grouped duplication report.
pub type GroupedDuplicationJsonOutputInput<'a> =
    fallow_output::json_output::GroupedDuplicationJsonOutputInput<'a, EngineCloneMetadata>;

/// Build and serialize duplication JSON through the API-owned output boundary.
///
/// # Errors
///
/// Returns a serde error when the typed envelope cannot be converted to JSON.
pub fn serialize_duplication_json(
    input: DuplicationJsonOutputInput<'_>,
) -> Result<serde_json::Value, serde_json::Error> {
    let payload =
        DupesReportPayload::from_report_with_fragments(input.report, input.include_fragments);
    serialize_duplication_json_with_payload(input, payload)
}

/// Build and serialize grouped duplication JSON through the API output boundary.
///
/// # Errors
///
/// Returns a serde error when the typed envelope cannot be converted to JSON.
pub fn serialize_grouped_duplication_json(
    input: GroupedDuplicationJsonOutputInput<'_>,
) -> Result<serde_json::Value, serde_json::Error> {
    let payload =
        DupesReportPayload::from_report_with_fragments(input.report, input.include_fragments);
    serialize_grouped_duplication_json_with_payload(input, payload)
}

/// Serialize duplication JSON from a prebuilt [`DupesReportPayload`].
///
/// Avoids rebuilding the payload when the caller already constructed it to
/// derive next-step suggestions.
///
/// # Errors
///
/// Returns a serde error when the typed envelope cannot be converted to JSON.
pub fn serialize_duplication_json_with_payload(
    input: DuplicationJsonOutputInput<'_>,
    payload: DupesReportPayload,
) -> Result<serde_json::Value, serde_json::Error> {
    fallow_output::json_output::serialize_duplication_json_with_payload(input, payload)
}

/// Stream duplication JSON from a prebuilt [`DupesReportPayload`] directly to
/// `writer` while stripping the project-root prefix in flight.
///
/// # Errors
///
/// Returns a serde error when serialization or writing to `writer` fails.
pub fn write_duplication_json_with_payload<W: std::io::Write>(
    mut writer: W,
    input: DuplicationJsonOutputInput<'_>,
    payload: DupesReportPayload,
    pretty: bool,
) -> Result<(), serde_json::Error> {
    fallow_output::json_output::write_duplication_json_with_payload(
        &mut writer as &mut dyn std::io::Write,
        input,
        payload,
        pretty,
    )
}

/// Serialize grouped duplication JSON from a prebuilt [`DupesReportPayload`].
///
/// # Errors
///
/// Returns a serde error when the typed envelope cannot be converted to JSON.
pub fn serialize_grouped_duplication_json_with_payload(
    input: GroupedDuplicationJsonOutputInput<'_>,
    payload: DupesReportPayload,
) -> Result<serde_json::Value, serde_json::Error> {
    fallow_output::json_output::serialize_grouped_duplication_json_with_payload(input, payload)
}
