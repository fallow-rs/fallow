//! The `gate` object of a mutation compare: the verdict of
//! `fallow mutation --compare <report> --fail-on-regression`.

use serde::Serialize;

/// Whether this run still detects the mutants that the saved report detects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MutationCompareVerdict {
    /// This run detects each mutant that the saved report detects.
    Pass,
    /// This run no longer detects at least one of these mutants. `regressed`
    /// of the compare is their number.
    Fail,
    /// The two runs do not support a verdict. `reasons` says why.
    Incomplete,
}

/// Why a compare gives no verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum MutationCompareGateReason {
    /// The saved report detects no mutant, so there is no protection to
    /// compare.
    NoDetectedMutant,
    /// The content of a mutated file differs from the saved report.
    ProductionChanged,
    /// This run did not mutate a file of the saved report.
    FileNotInRun,
    /// One of the two reports has no digest for a mutated file, so the
    /// compare cannot see if the file changed.
    NoDigest,
    /// The saved report detects a mutant that this run does not have.
    MutantNotInRun,
    /// A mutant that the saved report detects has no test result in this run,
    /// for example `compile_error`, `equivalent` or `pruned`. A mutant without
    /// a test result in the saved report, for example `pending` or
    /// `not_killed_by_target`, has this reason when it is now undetected.
    NoTestResult,
    /// A mutant that the saved report detects is now `flaky`, a `flaky` mutant
    /// is now undetected, or each named killing test of a mutant is flaky: its
    /// kill of a retried mutant did not repeat. The named tests are those of
    /// this run, or those of the saved report for a lost mutant.
    Flaky,
    /// The saved report detects a lost mutant only by a wall clock timeout.
    /// Host load can cause such a timeout.
    ClockTimeout,
}

/// One reason with the files or the mutants that it applies to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationCompareGateBlocker {
    /// Why the compare gives no verdict.
    pub reason: MutationCompareGateReason,
    /// The project-root-relative paths of the files, sorted. Absent when the
    /// reason applies to mutants.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// The ids of the mutants, sorted. Absent when the reason applies to
    /// files.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mutants: Vec<String>,
}

/// The verdict of `--fail-on-regression`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationCompareGate {
    /// The verdict.
    pub verdict: MutationCompareVerdict,
    /// The number of mutants that the saved report detects.
    pub previously_detected: usize,
    /// Why the verdict is `incomplete`. Empty for each other verdict.
    pub reasons: Vec<MutationCompareGateBlocker>,
}
