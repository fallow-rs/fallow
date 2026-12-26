//! Common envelope header fields of standard analysis JSON reports.

use serde::{Deserialize, Serialize};

/// Common header fields of standard analysis JSON report envelopes.
///
/// Commands that emit specialized envelopes (such as `fix`, `trace`, and
/// `review-envelope`) omit fields like `version` or `elapsed_ms` and do not
/// use this struct.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ReportHeader {
    /// Shared fallow report protocol version.
    pub protocol_version: u32,
    /// Schema version of the specific report envelope.
    pub schema_version: u32,
    /// Report kind discriminator, such as `"dead-code"` or `"health"`.
    pub kind: String,
    /// Version of the tool that generated the report.
    pub version: String,
    /// Wall-clock analysis duration in milliseconds.
    pub elapsed_ms: u64,
}

impl ReportHeader {
    /// Build a report header with [`crate::REPORT_PROTOCOL_VERSION`].
    #[must_use]
    pub fn new(
        kind: impl Into<String>,
        schema_version: u32,
        version: impl Into<String>,
        elapsed_ms: u64,
    ) -> Self {
        Self {
            protocol_version: crate::REPORT_PROTOCOL_VERSION,
            schema_version,
            kind: kind.into(),
            version: version.into(),
            elapsed_ms,
        }
    }
}
