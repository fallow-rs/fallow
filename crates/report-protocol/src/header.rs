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

    /// Check that this version of the crate can read the report.
    ///
    /// # Errors
    ///
    /// Returns the reason when the protocol version is not
    /// [`crate::REPORT_PROTOCOL_VERSION`] or the schema version is zero.
    pub fn validate_protocol(&self) -> Result<(), String> {
        if self.protocol_version != crate::REPORT_PROTOCOL_VERSION {
            return Err(format!(
                "unsupported protocol_version {}, expected {}",
                self.protocol_version,
                crate::REPORT_PROTOCOL_VERSION
            ));
        }
        if self.schema_version == 0 {
            return Err("schema_version must not be 0".to_owned());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_header_of_another_protocol_or_without_a_schema_is_not_valid() {
        let header = ReportHeader::new("dead-code", 7, "4.3.0", 12);
        assert_eq!(header.validate_protocol(), Ok(()));
        let mut other = header.clone();
        other.protocol_version += 1;
        assert!(other.validate_protocol().is_err());
        let mut unversioned = header;
        unversioned.schema_version = 0;
        assert!(unversioned.validate_protocol().is_err());
    }
}
