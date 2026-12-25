//! Audit weakening-signal output contracts.

use serde::Serialize;

pub use fallow_config::WeakeningKind;

/// One weakening signal: a category, the file it was detected in, and a short
/// human-readable evidence string. The review brief never gates on it. The
/// opt-in `guardrail-weakening` gate of `fallow audit` counts it.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WeakeningSignal {
    /// What kind of guardrail was weakened.
    pub kind: WeakeningKind,
    /// Root-relative path of the changed file the signal was detected in.
    pub file: String,
    /// Short evidence string (e.g. the offending token or the threshold delta).
    pub evidence: String,
}
