//! The human section of the `reverted-change` results.

use std::fmt::Write as _;

use fallow_output::{
    MutationReplayOutcome, MutationRevertOutcome, MutationRevertReplay, MutationRevertedChange,
    MutationRevertedChanges, MutationWitnessSide,
};

use crate::report::colorize::Colorize as _;
use crate::report::{Level, build_section_header, format_path};

/// The most changed functions that the section lists.
const MAX_CHANGES_SHOWN: usize = 20;
/// The most divergences that the section lists below one change.
const MAX_DIVERGENCES_SHOWN: usize = 3;

const fn outcome_text(outcome: MutationRevertOutcome) -> &'static str {
    match outcome {
        MutationRevertOutcome::Detected => "detected",
        MutationRevertOutcome::Unprotected => "unprotected: a recorded input shows the change",
        MutationRevertOutcome::NoDifferenceFound => "no difference found: likely a refactor",
        MutationRevertOutcome::Survived => "survived: no recorded input decided it",
        MutationRevertOutcome::CompileError => "base body does not type-check",
        MutationRevertOutcome::NoCoverage => "no test reaches it",
        MutationRevertOutcome::Inconclusive => "inconclusive",
    }
}

/// The order of the section: the outcomes that need a look first.
const fn outcome_rank(outcome: MutationRevertOutcome) -> u8 {
    match outcome {
        MutationRevertOutcome::Unprotected => 0,
        MutationRevertOutcome::Survived => 1,
        MutationRevertOutcome::NoDifferenceFound => 2,
        MutationRevertOutcome::NoCoverage => 3,
        MutationRevertOutcome::Inconclusive => 4,
        MutationRevertOutcome::CompileError => 5,
        MutationRevertOutcome::Detected => 6,
    }
}

fn change_line(change: &MutationRevertedChange) -> String {
    let function = change.function.as_deref().unwrap_or("<anonymous>");
    let line = change
        .function_line
        .map_or_else(String::new, |line| format!(":{line}"));
    let mut text = format!(
        "{}{line} {function}  {}",
        format_path(&change.file),
        outcome_text(change.outcome)
    );
    if change.outcome == MutationRevertOutcome::NoDifferenceFound
        && let Some(inputs) = change.inputs_checked
    {
        let _ = write!(
            text,
            " ({inputs} {})",
            if inputs == 1 { "input" } else { "inputs" }
        );
    }
    text
}

/// Writes the divergences of one change: the base and head result of each
/// recorded input whose results differ.
fn render_divergences(out: &mut String, replay: &MutationRevertReplay) {
    for divergence in replay.divergences.iter().take(MAX_DIVERGENCES_SHOWN) {
        let _ = writeln!(
            out,
            "    divergence on input {}: base {}, head {}",
            divergence.input_id,
            side_text(&divergence.base),
            side_text(&divergence.head)
        );
    }
    if replay.divergences.len() > MAX_DIVERGENCES_SHOWN {
        let hidden = replay.divergences.len() - MAX_DIVERGENCES_SHOWN;
        let _ = writeln!(
            out,
            "    {}",
            format!("... and {hidden} more divergences in the JSON report").dimmed()
        );
    }
    let compared = replay
        .inputs_replayed
        .saturating_sub(replay.inputs_unstable);
    if replay.divergences.is_empty() && compared > 0 {
        let _ = writeln!(
            out,
            "    {}",
            format!("no divergence on {compared} recorded {}", inputs(compared)).dimmed()
        );
    }
    if replay.inputs_unstable > 0 {
        let _ = writeln!(
            out,
            "    {}",
            format!(
                "{} recorded {} without a comparable result",
                replay.inputs_unstable,
                inputs(replay.inputs_unstable)
            )
            .dimmed()
        );
    }
}

const fn inputs(count: u32) -> &'static str {
    if count == 1 { "input" } else { "inputs" }
}

fn side_text(side: &MutationWitnessSide) -> String {
    match side.outcome {
        MutationReplayOutcome::Returned => format!("returned {}", side.text),
        MutationReplayOutcome::Threw => format!("threw {}", side.text),
        MutationReplayOutcome::TimedOut => "timed out".to_owned(),
        MutationReplayOutcome::NotCallable => "not callable".to_owned(),
    }
}

/// Writes the section. It stays outside the score, so its header names the
/// changed functions, not the mutants.
pub fn render_reverted_changes(out: &mut String, section: &MutationRevertedChanges) {
    let counts = &section.counts;
    let open = counts.unprotected + counts.survived;
    let level = if counts.unprotected > 0 {
        Level::Warn
    } else {
        Level::Info
    };
    let _ = writeln!(
        out,
        "\n{}",
        build_section_header("Reverted changes", counts.total, level)
    );
    let _ = writeln!(
        out,
        "  {}",
        format!(
            "Each changed function ran with its body at the base ref; outside the score. {} detected, {open} not detected, {} with no difference found",
            counts.detected, counts.no_difference_found
        )
        .dimmed()
    );
    if let Some(note) = &section.note {
        let _ = writeln!(out, "  {}", note.dimmed());
    }
    let mut changes: Vec<&MutationRevertedChange> = section.changes.iter().collect();
    changes.sort_by_key(|change| {
        (
            outcome_rank(change.outcome),
            change.file.as_str(),
            change.function_line,
        )
    });
    for change in changes.iter().take(MAX_CHANGES_SHOWN) {
        let _ = writeln!(out, "  {}", change_line(change));
        if change.outcome != MutationRevertOutcome::Detected {
            let _ = writeln!(out, "    {}", format!("id {}", change.mutant_id).dimmed());
        }
        if let Some(replay) = &change.replay {
            render_divergences(out, replay);
        }
    }
    if changes.len() > MAX_CHANGES_SHOWN {
        let hidden = changes.len() - MAX_CHANGES_SHOWN;
        let _ = writeln!(
            out,
            "  {}",
            format!("... and {hidden} more in the JSON report").dimmed()
        );
    }
    if !section.skipped.is_empty() {
        let _ = writeln!(
            out,
            "  {}",
            format!(
                "{} changed {} no reverted-change mutant; see reverted_changes.skipped for the reasons",
                section.skipped.len(),
                if section.skipped.len() == 1 {
                    "function has"
                } else {
                    "functions have"
                }
            )
            .dimmed()
        );
    }
}

#[cfg(test)]
mod tests {
    use fallow_output::{MutantStatus, MutationRevertCounts, MutationRevertSkipOutput};

    use super::*;

    fn change(function: &str, line: u32, outcome: MutationRevertOutcome) -> MutationRevertedChange {
        MutationRevertedChange {
            mutant_id: format!("id-{function}"),
            file: "src/a.ts".to_owned(),
            function: Some(function.to_owned()),
            function_line: Some(line),
            status: MutantStatus::Survived,
            outcome,
            inputs_checked: (outcome == MutationRevertOutcome::NoDifferenceFound).then_some(2),
            replay: None,
        }
    }

    fn side(value: i64) -> MutationWitnessSide {
        MutationWitnessSide {
            outcome: MutationReplayOutcome::Returned,
            value: serde_json::json!(value),
            text: value.to_string(),
        }
    }

    #[test]
    fn each_divergence_shows_its_input_and_both_results() {
        colored::control::set_override(false);
        let mut detected = change("add", 1, MutationRevertOutcome::Detected);
        detected.replay = Some(MutationRevertReplay {
            divergences: vec![fallow_output::MutationDivergence {
                input_id: "in-1".to_owned(),
                export: "add".to_owned(),
                base: side(-1),
                head: side(5),
            }],
            inputs_replayed: 2,
            inputs_unstable: 1,
        });
        let mut unclear = change("unclear", 7, MutationRevertOutcome::Detected);
        unclear.replay = Some(MutationRevertReplay {
            inputs_replayed: 1,
            inputs_unstable: 1,
            ..MutationRevertReplay::default()
        });
        let mut same = change("same", 5, MutationRevertOutcome::NoDifferenceFound);
        same.replay = Some(MutationRevertReplay {
            inputs_replayed: 2,
            ..MutationRevertReplay::default()
        });
        let section = MutationRevertedChanges {
            counts: MutationRevertCounts::default(),
            changes: vec![detected, same, unclear],
            skipped: Vec::new(),
            note: None,
        };
        let mut out = String::new();
        render_reverted_changes(&mut out, &section);
        let lines: Vec<&str> = out.lines().skip(3).map(str::trim_end).collect();
        assert_eq!(
            lines,
            vec![
                "  src/a.ts:5 same  no difference found: likely a refactor (2 inputs)",
                "    id id-same",
                "    no divergence on 2 recorded inputs",
                "  src/a.ts:1 add  detected",
                "    divergence on input in-1: base returned -1, head returned 5",
                "    1 recorded input without a comparable result",
                "  src/a.ts:7 unclear  detected",
                "    1 recorded input without a comparable result",
            ]
        );
    }

    #[test]
    fn the_section_lists_the_unprotected_changes_first() {
        colored::control::set_override(false);
        let section = MutationRevertedChanges {
            counts: MutationRevertCounts {
                total: 3,
                detected: 1,
                unprotected: 1,
                no_difference_found: 1,
                ..MutationRevertCounts::default()
            },
            changes: vec![
                change("add", 1, MutationRevertOutcome::Detected),
                change("same", 5, MutationRevertOutcome::NoDifferenceFound),
                change("double", 9, MutationRevertOutcome::Unprotected),
            ],
            skipped: vec![MutationRevertSkipOutput {
                file: "src/a.ts".to_owned(),
                function: Some("sig".to_owned()),
                line: 12,
                reason: "signature-changed".to_owned(),
            }],
            note: None,
        };
        let mut out = String::new();
        render_reverted_changes(&mut out, &section);
        let lines: Vec<&str> = out.lines().map(str::trim_end).collect();
        assert_eq!(
            lines,
            vec![
                "",
                "\u{25cf} Reverted changes (3)",
                "  Each changed function ran with its body at the base ref; outside the score. 1 detected, 1 not detected, 1 with no difference found",
                "  src/a.ts:9 double  unprotected: a recorded input shows the change",
                "    id id-double",
                "  src/a.ts:5 same  no difference found: likely a refactor (2 inputs)",
                "    id id-same",
                "  src/a.ts:1 add  detected",
                "  1 changed function has no reverted-change mutant; see reverted_changes.skipped for the reasons",
            ]
        );
    }
}
