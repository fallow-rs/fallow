//! The mutants that a plan leaves out as equivalent (`--plan --skipped`).

use serde::{Deserialize, Serialize};

use crate::mutation::MutantChange;

/// The syntactic rule that proves a mutant equivalent. No test can detect
/// such a mutant, or another mutant of the plan gives the same program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum MutationSkipReason {
    /// `*` and `/` swap before a right operand `1` or `-1`, or `<<=` and
    /// `>>=` swap before `0`.
    IdentityOperand,
    /// The edit keeps the truth of a constant test, or repeats the flip of a
    /// kept `negate-condition` mutant.
    LiteralTruth,
    /// The edit changes only the literal operand of `void`.
    VoidOperand,
    /// The edit changes a string statement whose value nothing reads.
    BareString,
    /// Both operands of a comparison are primitive literals of one type, and
    /// the edit keeps the result.
    ProvenComparison,
    /// The left operand of `??` is never `null` or `undefined`, so its
    /// fallback never runs.
    NeverNullish,
}

impl MutationSkipReason {
    /// Each reason, in the order of the counts.
    pub const ALL: [Self; 6] = [
        Self::IdentityOperand,
        Self::LiteralTruth,
        Self::VoidOperand,
        Self::BareString,
        Self::ProvenComparison,
        Self::NeverNullish,
    ];

    /// The stable reason id, as in the JSON output.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::IdentityOperand => "identity-operand",
            Self::LiteralTruth => "literal-truth",
            Self::VoidOperand => "void-operand",
            Self::BareString => "bare-string",
            Self::ProvenComparison => "proven-comparison",
            Self::NeverNullish => "never-nullish",
        }
    }
}

/// The number of equivalent mutants for each reason. Each key is the
/// `reason` value of the records.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub struct MutationSkippedByReason {
    /// Records with the reason `identity-operand`.
    pub identity_operand: usize,
    /// Records with the reason `literal-truth`.
    pub literal_truth: usize,
    /// Records with the reason `void-operand`.
    pub void_operand: usize,
    /// Records with the reason `bare-string`.
    pub bare_string: usize,
    /// Records with the reason `proven-comparison`.
    pub proven_comparison: usize,
    /// Records with the reason `never-nullish`.
    pub never_nullish: usize,
}

impl MutationSkippedByReason {
    /// Counts the records of each reason.
    pub fn of(records: &[MutationPlanSkipped]) -> Self {
        let count = |reason| {
            records
                .iter()
                .filter(|record| record.reason == reason)
                .count()
        };
        Self {
            identity_operand: count(MutationSkipReason::IdentityOperand),
            literal_truth: count(MutationSkipReason::LiteralTruth),
            void_operand: count(MutationSkipReason::VoidOperand),
            bare_string: count(MutationSkipReason::BareString),
            proven_comparison: count(MutationSkipReason::ProvenComparison),
            never_nullish: count(MutationSkipReason::NeverNullish),
        }
    }

    /// The count of `reason`.
    pub const fn get(&self, reason: MutationSkipReason) -> usize {
        match reason {
            MutationSkipReason::IdentityOperand => self.identity_operand,
            MutationSkipReason::LiteralTruth => self.literal_truth,
            MutationSkipReason::VoidOperand => self.void_operand,
            MutationSkipReason::BareString => self.bare_string,
            MutationSkipReason::ProvenComparison => self.proven_comparison,
            MutationSkipReason::NeverNullish => self.never_nullish,
        }
    }
}

/// The source position of a skipped mutant. No source text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationSkippedLocation {
    /// The root-relative path, with forward slashes.
    pub file: String,
    /// The 1-based line.
    pub line: u32,
    /// The 1-based column.
    pub column: u32,
    /// The byte span in the original file.
    pub span: (u32, u32),
}

/// One mutant that the plan leaves out, because a syntactic rule proves it
/// equivalent. It is in no other list and no other count of the plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationPlanSkipped {
    /// The mutant id. `mutants` never has this id.
    pub mutant_id: String,
    /// The operator name, kebab-case.
    pub operator: String,
    /// The rule that proves the mutant equivalent.
    pub reason: MutationSkipReason,
    /// The source position.
    pub location: MutationSkippedLocation,
    /// The edit, without project text.
    pub change: MutantChange,
}
