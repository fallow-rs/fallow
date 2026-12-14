//! The result of a mutation run for CI and terminal reports.

use crate::mutation::{MutationStatusCounts, MutationSummary};

/// The result to show above the details of a mutation run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MutationHeadline {
    /// No mutant contributed to a score.
    NothingCounted {
        /// A configured score gate has no value to check.
        score_gate_skipped: bool,
        /// A configured coverage gate has no value to check.
        coverage_gate_skipped: bool,
    },
    /// At least one mutant passed the tests.
    Survivors {
        /// Number of survivors.
        survived: usize,
    },
    /// No mutant survived, but some results are uncertain.
    Unsettled {
        /// Results that changed on retry.
        flaky: usize,
        /// Results lost to runner errors.
        runtime_error: usize,
    },
    /// The tests detected each scored mutant and no result is uncertain.
    AllDetected {
        /// Timeouts that depend on the wall clock.
        clock_timeouts: usize,
        /// Kills from confirmed worker crashes.
        crashes: usize,
    },
}

/// Classify the run. The renderer knows which gates the user configured.
#[must_use]
pub const fn headline(
    counts: &MutationStatusCounts,
    summary: &MutationSummary,
) -> MutationHeadline {
    if summary.score.is_none() {
        MutationHeadline::NothingCounted {
            score_gate_skipped: true,
            coverage_gate_skipped: summary.coverage.is_none(),
        }
    } else if counts.survived > 0 {
        MutationHeadline::Survivors {
            survived: counts.survived,
        }
    } else if counts.flaky > 0 || counts.runtime_error > 0 {
        MutationHeadline::Unsettled {
            flaky: counts.flaky,
            runtime_error: counts.runtime_error,
        }
    } else {
        MutationHeadline::AllDetected {
            clock_timeouts: summary.clock_timeouts,
            crashes: summary.crashes,
        }
    }
}

impl MutationHeadline {
    /// The sentence for both renderers, before formatting and gate details.
    #[must_use]
    pub fn text(self, counts: &MutationStatusCounts) -> String {
        match self {
            Self::NothingCounted { .. } => "No mutant was counted.".to_owned(),
            Self::Survivors { survived } => {
                let noun = if survived == 1 { "mutant" } else { "mutants" };
                format!("{survived} {noun} survived.")
            }
            Self::Unsettled {
                flaky,
                runtime_error,
            } => {
                let total = flaky.saturating_add(runtime_error);
                let verb = if total == 1 {
                    "result is"
                } else {
                    "results are"
                };
                let errors = if runtime_error == 1 {
                    "error"
                } else {
                    "errors"
                };
                format!(
                    "No mutant survived. {total} {verb} not settled: {flaky} flaky, {runtime_error} runner {errors}."
                )
            }
            Self::AllDetected { .. }
                if counts.compile_error > 0 || counts.not_killed_by_target > 0 =>
            {
                "The tests detected each mutant that counted toward the score.".to_owned()
            }
            Self::AllDetected { .. } => "The tests detected each mutant that ran.".to_owned(),
        }
    }
}
