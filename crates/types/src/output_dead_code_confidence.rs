//! The confidence of an unused-file, unused-export or unused-type finding.
//!
//! A reason lowers the confidence only. It does not remove, filter or reorder
//! a finding, and it does not change the severity or the exit code.

use serde::{Deserialize, Serialize};

/// How sure fallow is that a finding is correct.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum FindingConfidence {
    /// No reason lowers the confidence. The output omits this value.
    High,
    /// `confidence_reasons` names at least one reason to check the finding
    /// before you act on it.
    Low,
}

impl FindingConfidence {
    /// The value for the `confidence` field: `Low` when there is a reason,
    /// and `None` (no field) when there is none.
    #[must_use]
    pub const fn from_reasons(reasons: &[ConfidenceReason]) -> Option<Self> {
        if reasons.is_empty() {
            None
        } else {
            Some(Self::Low)
        }
    }
}

/// Why a finding has low confidence.
///
/// The set is open. A newer version can write a reason that this version does
/// not know. Treat such a value as one more reason, not as an error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ConfidenceReason {
    /// The path or the header of the file marks it as generated code. A
    /// generator writes the file again, and code that the generator also
    /// writes can use it.
    GeneratedFile,
    /// The file is in a directory that tools often read without an import,
    /// for example `__mocks__`, `fixtures`, `e2e` or `examples`.
    OffGraphConsumerDir,
    /// A reason that this version does not know.
    #[serde(untagged)]
    Other(String),
}

#[cfg(test)]
mod tests {
    use super::{ConfidenceReason, FindingConfidence};

    #[test]
    fn an_unknown_reason_of_a_newer_report_survives_a_round_trip() {
        let wire = r#"["generated_file","off_graph_consumer_dir","mentioned_elsewhere"]"#;
        let reasons: Vec<ConfidenceReason> = serde_json::from_str(wire).unwrap();
        assert_eq!(
            reasons,
            [
                ConfidenceReason::GeneratedFile,
                ConfidenceReason::OffGraphConsumerDir,
                ConfidenceReason::Other("mentioned_elsewhere".to_owned()),
            ]
        );
        assert_eq!(serde_json::to_string(&reasons).unwrap(), wire);
        assert_eq!(
            FindingConfidence::from_reasons(&reasons),
            Some(FindingConfidence::Low)
        );
        assert_eq!(FindingConfidence::from_reasons(&[]), None);
    }
}
