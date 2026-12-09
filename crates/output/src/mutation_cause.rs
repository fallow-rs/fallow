//! The survivor causes of `fallow mutation --survivor-causes`.

use serde::{Deserialize, Serialize};

use crate::mutation::{MutantResult, MutantStatus};

/// Why no test detected a `survived` mutant, from the observe pass. The
/// cause is advisory: it never changes the status, the score or the exit
/// code, and it does not say that the code has a defect.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutantCause {
    /// The class of the cause.
    pub kind: MutantCauseKind,
    /// What a test needs to detect the mutant.
    pub wanted: MutantCauseWanted,
    /// For `not-infected`: up to 3 observed operand pairs `[left, right]` of
    /// the changed expression where the mutant gave the original value,
    /// sorted. Only numbers, booleans, `null`, `undefined` and big integers
    /// (with the suffix `n`) count, so a string operand gives no pair.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub operands: Vec<[String; 2]>,
    /// For `not-observed`: up to 3 test ids, sorted, where the mutant gave
    /// another value than the original code. Empty when only the module
    /// load outside each test gave another value.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub infected_by: Vec<String>,
}

/// The class of a survivor cause.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum MutantCauseKind {
    /// The mutant replaces a boolean expression, such as a condition or a
    /// comparison, with `true` or `false`, and the expression had that value
    /// at each evaluation: no test took the other branch.
    BranchNeverTaken,
    /// The changed expression gave the original value at each evaluation.
    NotInfected,
    /// The changed expression gave another value, or threw, in a test, and
    /// the test still passed: no assertion saw the change.
    NotObserved,
}

/// What a test needs to detect a survivor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum MutantCauseWanted {
    /// A test where the condition is `true`.
    TrueCondition,
    /// A test where the condition is `false`.
    FalseCondition,
    /// A test with inputs where the original and the changed expression
    /// give different values.
    DifferentValue,
    /// An assertion on a result that the changed value reaches, in one of
    /// the `infected_by` tests.
    Assertion,
}

/// The observe pass of `--survivor-causes`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationSurvivorCausesOutput {
    /// The `survived` mutants that got a `cause`.
    pub classified: usize,
    /// The `survived` mutants with no `cause`: the site is not pure, or the
    /// observe pass did not evaluate it.
    pub unclassified: usize,
    /// Why the observe pass gave no observation, for example the end of the
    /// time budget. Absent when the pass ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl MutationSurvivorCausesOutput {
    /// The counts of `results`. A step that changes a status after the run,
    /// such as a verdict or a recheck merge, counts again with this.
    #[must_use]
    pub fn count(results: &[MutantResult], error: Option<String>) -> Self {
        // A `reverted-change` mutant has its own section and no observer.
        let survivors = results.iter().filter(|result| {
            result.status == MutantStatus::Survived
                && !crate::mutation_revert::is_reverted_change(result)
        });
        let (classified, unclassified) =
            survivors.fold((0, 0), |(with, without), result| match result.cause {
                Some(_) => (with + 1, without),
                None => (with, without + 1),
            });
        Self {
            classified,
            unclassified,
            error,
        }
    }

    /// Counts `results` again and keeps the error of the pass.
    pub fn recount(this: &mut Option<Self>, results: &[MutantResult]) {
        if let Some(output) = this.take() {
            *this = Some(Self::count(results, output.error));
        }
    }
}
