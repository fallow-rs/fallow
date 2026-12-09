//! The `reverted_changes` section of a mutation report: the results of the
//! opt-in `reverted-change` operator.
//!
//! A `reverted-change` mutant replaces the body of a changed function with
//! its body at the base ref. It checks whether a test detects the behavior
//! change of the function, not whether the code is correct. A surviving
//! mutant reports an unprotected change, never a defect. The section stays
//! outside the mutation score: the summary, the per-function results and the
//! `mutation-min-score` gate leave these mutants out.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::mutation::{MutantResult, MutantStatus};
use crate::mutation_replay::{MutationReplayVerdict, MutationWitnessSide};

/// The operator name of the mutants of this section.
pub const REVERTED_CHANGE_OPERATOR: &str = "reverted-change";

/// True when `result` is a `reverted-change` mutant.
#[must_use]
pub fn is_reverted_change(result: &MutantResult) -> bool {
    result.location.operator == REVERTED_CHANGE_OPERATOR
}

/// What the result of one `reverted-change` mutant says about the change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MutationRevertOutcome {
    /// A test failed or timed out with the base body. A test detects the
    /// change.
    Detected,
    /// Each covering test passed with the base body, and a recorded input
    /// gives a different result on the base body and on the head body. No
    /// test detects this behavior change. `witness` of the mutant holds the
    /// input reference.
    Unprotected,
    /// Each covering test passed with the base body, and each recorded input
    /// gave the same result on both bodies. The change can be a refactor
    /// that keeps the behavior. Another input can still show a difference.
    NoDifferenceFound,
    /// Each covering test passed with the base body, and no replay of
    /// recorded inputs decided the change. Run with `--record-args values`
    /// to replay the recorded inputs.
    Survived,
    /// The base body does not type-check in the head file (`--typecheck`).
    /// A name or a type that the base body uses changed.
    CompileError,
    /// No test file reaches the function.
    NoCoverage,
    /// The mutant has no final result, for example `runtime_error`, `flaky`,
    /// `pending` or `pruned`.
    Inconclusive,
}

impl MutationRevertOutcome {
    /// The outcome of `result`.
    #[must_use]
    pub fn of(result: &MutantResult) -> Self {
        match result.status {
            MutantStatus::Killed | MutantStatus::Timeout => Self::Detected,
            MutantStatus::Survived => match &result.witness {
                Some(witness) if witness.verdict == MutationReplayVerdict::Witness => {
                    Self::Unprotected
                }
                Some(witness)
                    if witness.verdict == MutationReplayVerdict::NoWitnessFound
                        && witness.inputs_checked > 0 =>
                {
                    Self::NoDifferenceFound
                }
                _ => Self::Survived,
            },
            MutantStatus::CompileError => Self::CompileError,
            MutantStatus::NoCoverage => Self::NoCoverage,
            MutantStatus::RuntimeError
            | MutantStatus::Flaky
            | MutantStatus::Pruned
            | MutantStatus::Pending
            | MutantStatus::Equivalent
            | MutantStatus::NotKilledByTarget => Self::Inconclusive,
        }
    }
}

/// One changed function with a `reverted-change` mutant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationRevertedChange {
    /// The mutant id. The mutant is also in `mutants`.
    pub mutant_id: String,
    /// The root-relative file.
    pub file: String,
    /// The function name, when the syntax gives one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub function: Option<String>,
    /// The 1-based line of the function start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub function_line: Option<u32>,
    /// The status of the mutant.
    pub status: MutantStatus,
    /// What the status says about the change.
    pub outcome: MutationRevertOutcome,
    /// The recorded inputs that the witness replay ran. Absent when no replay
    /// ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inputs_checked: Option<u32>,
    /// The replay of each recorded input on the base body and on the head
    /// body (`--divergences`). Absent when the run did not ask for it, or
    /// when not every recorded input of the function ran.
    #[serde(flatten)]
    pub replay: Option<MutationRevertReplay>,
}

/// One recorded input that gives a different result on the base body and on
/// the head body. A divergence is a behavior change, never a defect: an
/// intended change diverges too.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationDivergence {
    /// The id of the recorded input.
    pub input_id: String,
    /// The export that the replay called.
    pub export: String,
    /// The result with the base body. Each call of this side gave this result.
    pub base: MutationWitnessSide,
    /// The result with the head body. Each call of this side gave this result.
    pub head: MutationWitnessSide,
}

/// The base and head replay of the recorded inputs of one changed function.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationRevertReplay {
    /// The recorded inputs with a different result on each side, by input id.
    pub divergences: Vec<MutationDivergence>,
    /// The recorded inputs that ran on both bodies.
    pub inputs_replayed: u32,
    /// The recorded inputs without a comparable result: the calls of one side
    /// gave different results, a call did not end before its timeout, the
    /// module load threw or the export is not a function, or the base body
    /// threw a `ReferenceError` because it reads a name that the head file no
    /// longer declares. Such an input is never a divergence.
    pub inputs_unstable: u32,
}

/// A changed function that has no `reverted-change` mutant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationRevertSkipOutput {
    /// The root-relative file.
    pub file: String,
    /// The function name, when the syntax gives one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub function: Option<String>,
    /// The 1-based line of the function start.
    pub line: u32,
    /// Why the function has no mutant: `signature-changed`, `kind-changed`,
    /// `body-form-changed`, `directives-changed`, `empty-body`,
    /// `hoisting-changed` or `base-does-not-fit`.
    pub reason: String,
}

/// The number of changed functions for each outcome.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationRevertCounts {
    /// The changed functions with a mutant.
    pub total: usize,
    /// See [`MutationRevertOutcome::Detected`].
    pub detected: usize,
    /// See [`MutationRevertOutcome::Unprotected`].
    pub unprotected: usize,
    /// See [`MutationRevertOutcome::NoDifferenceFound`].
    pub no_difference_found: usize,
    /// See [`MutationRevertOutcome::Survived`].
    pub survived: usize,
    /// See [`MutationRevertOutcome::CompileError`].
    pub compile_error: usize,
    /// See [`MutationRevertOutcome::NoCoverage`].
    pub no_coverage: usize,
    /// See [`MutationRevertOutcome::Inconclusive`].
    pub inconclusive: usize,
}

impl MutationRevertCounts {
    const fn add(&mut self, outcome: MutationRevertOutcome) {
        self.total += 1;
        match outcome {
            MutationRevertOutcome::Detected => self.detected += 1,
            MutationRevertOutcome::Unprotected => self.unprotected += 1,
            MutationRevertOutcome::NoDifferenceFound => self.no_difference_found += 1,
            MutationRevertOutcome::Survived => self.survived += 1,
            MutationRevertOutcome::CompileError => self.compile_error += 1,
            MutationRevertOutcome::NoCoverage => self.no_coverage += 1,
            MutationRevertOutcome::Inconclusive => self.inconclusive += 1,
        }
    }
}

/// The `reverted-change` results of a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationRevertedChanges {
    /// The number of changed functions for each outcome.
    pub counts: MutationRevertCounts,
    /// Each changed function with a mutant, by file and line.
    pub changes: Vec<MutationRevertedChange>,
    /// The changed functions without a mutant, by file and line.
    pub skipped: Vec<MutationRevertSkipOutput>,
    /// Why the run has no `reverted-change` mutant at all, for example a
    /// scope without a git base ref. Absent when the run had a base.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl MutationRevertedChanges {
    /// The section of the `reverted-change` mutants of `results`.
    #[must_use]
    pub fn from_results(
        results: &[MutantResult],
        skipped: Vec<MutationRevertSkipOutput>,
        note: Option<String>,
    ) -> Self {
        let mut counts = MutationRevertCounts::default();
        let mut changes: Vec<MutationRevertedChange> = results
            .iter()
            .filter(|result| is_reverted_change(result))
            .map(|result| {
                let outcome = MutationRevertOutcome::of(result);
                counts.add(outcome);
                MutationRevertedChange {
                    mutant_id: result.location.mutant_id.clone(),
                    file: result.location.file.clone(),
                    function: result.location.function.clone(),
                    function_line: result.location.function_line,
                    status: result.status,
                    outcome,
                    inputs_checked: result
                        .witness
                        .as_ref()
                        .map(|witness| witness.inputs_checked),
                    replay: None,
                }
            })
            .collect();
        changes.sort_by(|left, right| {
            (&left.file, left.function_line, &left.mutant_id).cmp(&(
                &right.file,
                right.function_line,
                &right.mutant_id,
            ))
        });
        Self {
            counts,
            changes,
            skipped,
            note,
        }
    }

    /// The replay of each change that has one, by mutant id.
    #[must_use]
    pub fn replays(&self) -> BTreeMap<String, MutationRevertReplay> {
        self.changes
            .iter()
            .filter_map(|change| {
                let replay = change.replay.clone()?;
                Some((change.mutant_id.clone(), replay))
            })
            .collect()
    }

    /// Sets the replay of each change from `replays`, by mutant id.
    #[must_use]
    pub fn with_replays(mut self, mut replays: BTreeMap<String, MutationRevertReplay>) -> Self {
        for change in &mut self.changes {
            change.replay = replays.remove(&change.mutant_id);
        }
        self
    }
}
