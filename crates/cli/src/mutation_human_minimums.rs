//! The lines of the minimum score and the minimum coverage of a run.

use std::fmt::Write as _;

use fallow_mutation_runner::mutation::gate_measurements;
use fallow_output::{GateAdjustment, GateAdjustmentReason, MutationReport, gate_adjustment_text};

use super::{RunReportOptions, percent_against, plural};
use crate::report::colorize::Colorize as _;
use crate::report::{HumanStatus, human_status_line};

/// Writes one threshold status line (`met`, `missed`, or `not measured`).
fn write_minimum_line(out: &mut String, label: &str, measured: Option<f64>, minimum: f64) {
    let minimum = if minimum == 0.0 { 0.0 } else { minimum };
    let line = match measured {
        Some(fraction) if fraction * 100.0 < minimum => {
            human_status_line(HumanStatus::Failure, format!("{label} {minimum}%: missed"))
                .red()
                .bold()
                .to_string()
        }
        Some(_) => human_status_line(HumanStatus::Ok, format!("{label} {minimum}%: met"))
            .green()
            .to_string(),
        None => human_status_line(
            HumanStatus::Inactive,
            format!("{label} {minimum}%: not measured"),
        )
        .dimmed()
        .to_string(),
    };
    let _ = writeln!(out, "{line}");
}

/// Writes the result of each minimum. Under the minimum score it states what
/// its value counts in another way than the score line, and which mutants it
/// leaves out.
pub(super) fn write_minimums(
    out: &mut String,
    report: &MutationReport,
    options: &RunReportOptions<'_>,
) {
    let measured = gate_measurements(report);
    if let Some(minimum) = options.min_score {
        write_minimum_line(out, "Minimum score", measured.score, minimum);
        if measured.unproven_kills > 0 {
            let _ = writeln!(
                out,
                "  The minimum compares {}: {}.",
                percent_against(measured.score, options.min_score),
                gate_adjustment_text(GateAdjustment {
                    reason: GateAdjustmentReason::UnprovenKill,
                    count: measured.unproven_kills,
                })
            );
        }
        let pending = report.summary.counts.pending;
        if measured.score.is_some() && pending > 0 {
            let _ = writeln!(
                out,
                "  The minimum does not count {pending} pending {}, because {} no result.",
                plural(pending, "mutant", "mutants"),
                plural(pending, "it has", "they have")
            );
        }
    }
    if let Some(minimum) = options.min_coverage {
        write_minimum_line(out, "Minimum coverage", measured.coverage, minimum);
    }
}
