//! The skipped section of `fallow mutation --plan --skipped`.

use std::fmt::Write as _;

use fallow_output::{MutationPlanSkipped, MutationSkipReason, MutationSkippedByReason};

use crate::report::{Level, build_section_header, format_path};

/// The most skipped mutants that the plan output lists.
const MAX_SKIPPED_SHOWN: usize = 20;

/// Writes the count of each reason, then the first records.
pub fn write_skipped(out: &mut String, skipped: &[MutationPlanSkipped]) {
    if skipped.is_empty() {
        out.push_str("\nNo mutant is skipped as equivalent.\n");
        return;
    }
    let _ = writeln!(
        out,
        "\n{}",
        build_section_header("Skipped as equivalent", skipped.len(), Level::Info)
    );
    let counts = MutationSkippedByReason::of(skipped);
    let rows = MutationSkipReason::ALL
        .into_iter()
        .map(|reason| (reason, counts.get(reason)))
        .filter(|&(_, count)| count > 0);
    for (reason, count) in rows {
        let _ = writeln!(out, "  {:<18}{count:>6}", reason.as_str());
    }
    out.push('\n');
    for record in skipped.iter().take(MAX_SKIPPED_SHOWN) {
        let location = &record.location;
        let _ = writeln!(
            out,
            "  {}:{}:{}  {}  {}  {}",
            format_path(&location.file),
            location.line,
            location.column,
            record.operator,
            record.reason.as_str(),
            record.mutant_id
        );
    }
    let hidden = skipped.len().saturating_sub(MAX_SKIPPED_SHOWN);
    if hidden > 0 {
        let noun = if hidden == 1 { "mutant" } else { "mutants" };
        let _ = writeln!(out, "  and {hidden} more {noun} (see --format json)");
    }
}

#[cfg(test)]
mod tests {
    use fallow_output::{MutantChange, MutationSkippedLocation};

    use super::*;

    fn record(line: u32, reason: MutationSkipReason) -> MutationPlanSkipped {
        MutationPlanSkipped {
            mutant_id: format!("s{line}"),
            operator: "arithmetic-operator".to_owned(),
            reason,
            location: MutationSkippedLocation {
                file: "src/a.ts".to_owned(),
                line,
                column: 3,
                span: (0, 1),
            },
            change: MutantChange {
                from: "*".to_owned(),
                to: "/".to_owned(),
            },
        }
    }

    #[test]
    fn the_section_counts_each_reason_and_lists_twenty_records() {
        colored::control::set_override(false);
        let mut skipped = vec![record(1, MutationSkipReason::LiteralTruth)];
        skipped.extend((2..=22).map(|line| record(line, MutationSkipReason::IdentityOperand)));
        let mut out = String::new();
        write_skipped(&mut out, &skipped);
        assert!(out.contains("Skipped as equivalent (22)\n"), "{out}");
        assert!(
            out.contains("  identity-operand      21\n  literal-truth          1\n\n"),
            "{out}"
        );
        assert!(
            out.contains("  src/a.ts:20:3  arithmetic-operator  identity-operand  s20\n  and 2 more mutants (see --format json)\n"),
            "{out}"
        );
    }
}
