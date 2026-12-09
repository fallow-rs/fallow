//! The runtime check of `fallow similar-code review --check-runtime`: each
//! verdict that claims behavioral equivalence, checked on the recorded
//! inputs of both functions.

use serde::{Deserialize, Serialize};

use crate::MutationReplayOutcome;

/// The result of the runtime check of one equivalence claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum SimilarCodeRuntimeCheckStatus {
    /// Both functions gave a stable result for one recorded input, and the
    /// two results differ. The check does not say which function is right.
    Contradicted,
    /// Each checked input gave the same stable result on both functions.
    /// This is no proof of equivalence.
    NoContradictionFound,
    /// A function gave different results for the same input, so the check
    /// cannot compare the two functions.
    Unstable,
    /// A call did not end before the call timeout.
    Timeout,
    /// The check did not run. `reason` says why.
    NotChecked,
}

/// How one function ended for the input of a contradiction.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SimilarCodeRuntimeSide {
    /// How the call ended.
    pub outcome: MutationReplayOutcome,
    /// A short text of the returned or thrown value, at most 200
    /// characters.
    pub text: String,
}

/// The runtime check of one candidate whose verdict claims
/// `behaviorally_equivalent: true`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SimilarCodeRuntimeCheck {
    /// The result of the check.
    pub status: SimilarCodeRuntimeCheckStatus,
    /// The recorded inputs that ran on both functions.
    pub inputs_checked: u32,
    /// The recorded input of a contradiction, an unstable result, or a
    /// timeout. The argument values stay in the gitignored cache directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_id: Option<String>,
    /// The result of the left function for `input_id`. Present only for a
    /// contradiction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<SimilarCodeRuntimeSide>,
    /// The result of the right function for `input_id`. Present only for a
    /// contradiction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right: Option<SimilarCodeRuntimeSide>,
    /// Why the check did not run or gave no comparison. Absent for a
    /// contradiction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The fixed values of the runtime check, so that a second run can repeat
/// it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SimilarCodeRuntimeCheckParameters {
    /// The calls of each function for one input. Each call starts a fresh
    /// module instance.
    pub calls_per_function: u32,
    /// The time limit of one call in milliseconds.
    pub call_timeout_ms: u64,
    /// The fixed `Date.now()` value at the start of each call.
    pub clock_ms: i64,
    /// The fixed seed of `Math.random` in each call.
    pub seed: i64,
    /// The `Date.now()` value of the second request that confirms a
    /// contradiction. A result that changes with the clock is no
    /// contradiction.
    pub confirmation_clock_ms: i64,
    /// The seed of `Math.random` in the second request that confirms a
    /// contradiction.
    pub confirmation_seed: i64,
    /// The most recorded inputs of each function that the check runs.
    pub max_inputs_per_function: u32,
    /// The most candidates that the check runs, in candidate order. The
    /// next candidates get `not-checked`.
    pub max_candidates: u32,
}
