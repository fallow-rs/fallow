//! What an audit found about the guardrails of the project: the weakening
//! signals and the baseline entries that the change adds.
//!
//! `gate_outcomes` states whether a gate failed. This object states why, and it
//! also reports a gate that is off, so a coding agent can tell its user that
//! the change weakens a check that nothing enforces.

use serde::Serialize;

use crate::{WeakeningKind, WeakeningSignal};

/// The most new keys that one baseline of [`BaselineGrowthGuardrail`] lists.
pub const MAX_LISTED_BASELINE_KEYS: usize = 50;

/// The guardrail facts of one `fallow audit` run.
#[derive(Debug, Clone, Default, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GuardrailsReport {
    /// The weakening signals of the change. Absent when no weakening gate is
    /// on and no agent gate runs the audit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weakening: Option<WeakeningGuardrail>,
    /// The baseline entries that the change adds. Absent when the baseline
    /// growth gate is off and no agent gate runs the audit, or when the run
    /// could not compare the baselines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_growth: Option<BaselineGrowthGuardrail>,
}

impl GuardrailsReport {
    /// The report, or `None` when neither part exists.
    #[must_use]
    pub fn new(
        weakening: Option<WeakeningGuardrail>,
        baseline_growth: Option<BaselineGrowthGuardrail>,
    ) -> Option<Self> {
        (weakening.is_some() || baseline_growth.is_some()).then_some(Self {
            weakening,
            baseline_growth,
        })
    }
}

/// The weakening signals of the change.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WeakeningGuardrail {
    /// The weakening kinds that fail the run. Empty when the gate is off.
    pub enforced_kinds: Vec<WeakeningKind>,
    /// Each signal of the change, ordered by file.
    pub signals: Vec<GuardrailSignal>,
    /// The checks that could not compare everything. Each one fails the run.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub incomplete: Vec<String>,
}

/// One weakening signal and whether it fails the run.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GuardrailSignal {
    /// The signal.
    #[serde(flatten)]
    pub signal: WeakeningSignal,
    /// Whether the gate enforces the kind of this signal.
    pub enforced: bool,
}

/// The baseline entries that the change adds.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BaselineGrowthGuardrail {
    /// Whether a new entry fails the run.
    pub enforced: bool,
    /// The git ref that the run compares the baselines with. Absent when the
    /// run loads no baseline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// The number of new entries in all baselines.
    pub added_entries: usize,
    /// Each baseline that the run loads.
    pub baselines: Vec<BaselineGrowthFile>,
}

/// The new entries of one baseline file.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BaselineGrowthFile {
    /// The path of the baseline, relative to the project root.
    pub path: String,
    /// The analysis that the baseline belongs to: `dead-code`, `health` or
    /// `duplication`.
    pub analysis: String,
    /// The base ref has no file at this path, so the change adds the baseline.
    /// Such a baseline has no new entry.
    pub new_file: bool,
    /// The number of entries that the base file does not have.
    pub added_entries: usize,
    /// The new entries as `<category>: <key>`, at most 50.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<String>,
}
