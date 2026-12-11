//! The human section of the authored mutants of `fallow mutation --mutants`.

use std::fmt::Write as _;

use fallow_output::{AuthoredMutantMode, AuthoredMutantStatus, MutationAuthoredOutput};

use crate::mutation_authored_saved::printable;

const fn status_label(status: AuthoredMutantStatus) -> &'static str {
    match status {
        AuthoredMutantStatus::DoesNotApply => "does not apply",
        AuthoredMutantStatus::Killed => "killed",
        AuthoredMutantStatus::Timeout => "timeout",
        AuthoredMutantStatus::Survived => "survived",
        AuthoredMutantStatus::NoCoverage => "no coverage",
        AuthoredMutantStatus::RuntimeError => "runtime error",
        AuthoredMutantStatus::Flaky => "flaky",
        AuthoredMutantStatus::Pruned => "pruned",
        AuthoredMutantStatus::Pending => "pending",
        AuthoredMutantStatus::Equivalent => "equivalent",
        AuthoredMutantStatus::NotKilledByTarget => "not killed by target",
    }
}

/// The section text: the counts, then one line for each entry. The authored
/// mutants do not count in the score above it.
pub fn render(section: &MutationAuthoredOutput) -> String {
    let counts = &section.counts;
    let mut text = String::from("\nAuthored mutants (not in the score)\n");
    let _ = writeln!(
        text,
        "  {} detected, {} survived, {} do not apply, {} other",
        counts.detected, counts.survived, counts.does_not_apply, counts.other
    );
    for mutant in &section.mutants {
        let location = mutant.result.as_ref().map_or_else(
            || printable(&mutant.file),
            |result| format!("{}:{}", printable(&mutant.file), result.line),
        );
        let reason = mutant
            .reason
            .and_then(|reason| serde_json::to_value(reason).ok())
            .and_then(|value| value.as_str().map(|reason| format!(" ({reason})")))
            .unwrap_or_default();
        let mode = mutant
            .result
            .as_ref()
            .and_then(|result| result.mode)
            .map(|mode| match mode {
                AuthoredMutantMode::Overlay => "  whole file",
            })
            .unwrap_or_default();
        let _ = writeln!(
            text,
            "  {}  {location}  {}{reason}{mode}  {}",
            printable(&mutant.id),
            status_label(mutant.status),
            printable(&mutant.intent)
        );
    }
    text
}
