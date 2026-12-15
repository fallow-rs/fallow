//! Typed envelope wrapper for low-signal test findings.

use super::*;
use crate::results::LowSignalTest;

/// Wire-shape envelope for a [`LowSignalTest`] finding under the
/// `low_signal_tests` key.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LowSignalTestFinding {
    /// The underlying dead-code entry.
    #[serde(flatten)]
    pub test: LowSignalTest,
    /// Stable id of this finding: `dc1:<rule>:<16 hex digits>`, with a
    /// `~<k>` suffix when several findings of one type share an identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finding_id: Option<String>,
    /// Suggested next steps. Always emitted (possibly empty for
    /// forward-compat).
    pub actions: Vec<FindingAction>,
    /// Set by the audit pass when this finding is introduced relative to
    /// the merge-base.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub introduced: Option<AuditIntroduced>,
    /// Gate severity of this finding after `rules` and `overrides[].rules`
    /// resolve for its path.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_effective_severity"
    )]
    pub effective_severity: Option<EffectiveSeverity>,
}

impl LowSignalTestFinding {
    /// Build the wrapper with a line-level suppress action.
    #[must_use]
    pub fn with_actions(test: LowSignalTest) -> Self {
        let actions = vec![suppress_line("// fallow-ignore-next-line low-signal-test")];
        Self {
            test,
            finding_id: None,
            actions,
            introduced: None,
            effective_severity: None,
        }
    }
}

impl_gated_finding!(LowSignalTestFinding);
