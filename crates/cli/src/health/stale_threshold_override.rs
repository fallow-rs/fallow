//! The `stale-threshold-override` gate of `fallow health`.
//!
//! The engine records one row for each configured `thresholdOverrides` entry,
//! threshold dimension and matched unit. This gate reads the rows of a run
//! that judged every entry and names the entries that are out of date. The
//! gate entry, the exit code and the stderr lines all read [`offenders`], so
//! they cannot disagree.

use fallow_config::{HealthThresholdOverride, StaleThresholdOverrideLevel};
use fallow_output::{
    GateOutcome, GateStatus, ThresholdOverrideDimension, ThresholdOverrideState,
    ThresholdOverrideStatus,
};
use rustc_hash::FxHashMap;

/// One out-of-date `thresholdOverrides` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offender {
    /// Index of the entry in the configured array.
    pub index: usize,
    /// Why the entry is out of date.
    pub kind: OffenderKind,
}

/// Why a `thresholdOverrides` entry is out of date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OffenderKind {
    /// The entry matches no analyzed file or function.
    NoMatch,
    /// The ceilings of this dimension change no result on any of the
    /// `units` that the entry matches.
    Stale {
        dimension: ThresholdOverrideDimension,
        units: usize,
    },
}

/// The out-of-date entries at `level`, sorted by index and dimension.
///
/// At level `stale`, a dimension counts only when every matched row of that
/// dimension is `stale`. A glob entry matches many units, and one unit under
/// the global ceilings does not make the entry useless for the others. An
/// `insufficient` row never counts: the entry is in force, and the finding
/// that survives it already fails the findings gate.
pub fn offenders(
    rows: &[ThresholdOverrideState],
    level: StaleThresholdOverrideLevel,
) -> Vec<Offender> {
    let mut by_entry: FxHashMap<(usize, ThresholdOverrideDimension), (usize, usize, bool)> =
        FxHashMap::default();
    for row in rows {
        let counts = by_entry
            .entry((row.override_index, row.dimension))
            .or_insert((0, 0, false));
        counts.0 += 1;
        match row.status {
            ThresholdOverrideStatus::Stale => counts.1 += 1,
            ThresholdOverrideStatus::NoMatch => counts.2 = true,
            ThresholdOverrideStatus::Active | ThresholdOverrideStatus::Insufficient => {}
        }
    }
    let mut keys: Vec<_> = by_entry.into_iter().collect();
    keys.sort_unstable_by_key(|(key, _)| *key);

    let mut result: Vec<Offender> = Vec::new();
    for ((index, dimension), (total, stale, no_match)) in keys {
        if no_match {
            // A `no_match` entry has one row for each configured dimension.
            if !result
                .iter()
                .any(|offender| offender.index == index && offender.kind == OffenderKind::NoMatch)
            {
                result.push(Offender {
                    index,
                    kind: OffenderKind::NoMatch,
                });
            }
        } else if level == StaleThresholdOverrideLevel::Stale && stale == total {
            result.push(Offender {
                index,
                kind: OffenderKind::Stale {
                    dimension,
                    units: total,
                },
            });
        }
    }
    result
}

/// The gate entry: `None` when the gate is off, `skipped` when the run did
/// not judge every entry, else `fail` or `pass`.
///
/// `observed` is the number of out-of-date entries, `threshold` is zero and
/// `threshold_label` is the level.
pub fn outcome(
    level: Option<StaleThresholdOverrideLevel>,
    judged_rows: Option<&[ThresholdOverrideState]>,
    enforced: bool,
) -> Option<GateOutcome> {
    let level = level?;
    let Some(rows) = judged_rows else {
        return Some(GateOutcome {
            threshold_label: Some(level.as_str().to_owned()),
            ..GateOutcome::new(GateStatus::Skipped, false)
        });
    };
    let entries = entry_count(&offenders(rows, level));
    let status = if entries > 0 {
        GateStatus::Fail
    } else {
        GateStatus::Pass
    };
    #[expect(
        clippy::cast_precision_loss,
        reason = "an entry count never approaches the f64 integer limit"
    )]
    let observed = entries as f64;
    Some(GateOutcome {
        threshold: Some(0.0),
        ..GateOutcome::counted(status, enforced, observed, level.as_str())
    })
}

/// The number of distinct entries in `offenders`.
fn entry_count(offenders: &[Offender]) -> usize {
    let mut indexes: Vec<usize> = offenders.iter().map(|offender| offender.index).collect();
    indexes.dedup();
    indexes.len()
}

/// Print the stderr lines of a failed gate: one line for each out-of-date
/// entry, with its file globs, function names and reason.
pub fn print_failure(offenders: &[Offender], entries: &[HealthThresholdOverride]) {
    if offenders.is_empty() {
        return;
    }
    let count = entry_count(offenders);
    let noun = if count == 1 {
        "entry is"
    } else {
        "entries are"
    };
    eprintln!(
        "{}",
        crate::report::human_status_line(
            crate::report::HumanStatus::Failure,
            format_args!(
                "Stale-threshold-override gate failed: {count} health.thresholdOverrides {noun} out of date."
            )
        )
    );
    for offender in offenders {
        eprintln!("  {}", offender_line(offender, entries.get(offender.index)));
    }
    eprintln!("  Remove each entry, or update it to match the current code.");
}

fn offender_line(offender: &Offender, entry: Option<&HealthThresholdOverride>) -> String {
    let scope = entry.map_or_else(String::new, |entry| {
        if entry.functions.is_empty() {
            format!(" (files: {})", entry.files.join(", "))
        } else {
            format!(
                " (files: {}; functions: {})",
                entry.files.join(", "),
                entry.functions.join(", ")
            )
        }
    });
    let problem = match offender.kind {
        OffenderKind::NoMatch => " matches no analyzed file or function".to_owned(),
        OffenderKind::Stale { dimension, units } => {
            let ceilings = match dimension {
                ThresholdOverrideDimension::Complexity => "complexity ceilings",
                ThresholdOverrideDimension::Crap => "maxCrap ceiling",
            };
            let unit_noun = if units == 1 { "unit" } else { "units" };
            format!(": the {ceilings} change no result on the {units} matched {unit_noun}")
        }
    };
    let reason = entry
        .and_then(|entry| entry.reason.as_deref())
        .map_or_else(String::new, |reason| format!(" (reason: {reason})"));
    let line = format!(
        "thresholdOverrides[{}]{scope}{problem}{reason}",
        offender.index
    );
    fallow_output::display_text(&line).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(
        index: usize,
        dimension: ThresholdOverrideDimension,
        status: ThresholdOverrideStatus,
    ) -> ThresholdOverrideState {
        ThresholdOverrideState {
            status,
            override_index: index,
            dimension,
            outstanding: Vec::new(),
            path: None,
            function: None,
            line: None,
            col: None,
            configured_thresholds: fallow_output::HealthConfiguredThresholds {
                max_cyclomatic: Some(40),
                max_cognitive: None,
                max_crap: None,
                max_unit_size: None,
                max_file_lines: None,
            },
            effective_thresholds: fallow_output::HealthEffectiveThresholds {
                max_cyclomatic: 40,
                max_cognitive: 15,
                max_crap: 30.0,
                max_unit_size: 60,
            },
            metrics: None,
            reason: None,
        }
    }

    use ThresholdOverrideDimension::{Complexity, Crap};
    use ThresholdOverrideStatus::{Active, Insufficient, NoMatch, Stale};

    #[test]
    fn no_match_level_names_only_entries_that_match_nothing() {
        let rows = [
            row(0, Complexity, NoMatch),
            row(0, Crap, NoMatch),
            row(1, Complexity, Stale),
            row(1, Crap, Active),
        ];
        assert_eq!(
            offenders(&rows, StaleThresholdOverrideLevel::NoMatch),
            vec![Offender {
                index: 0,
                kind: OffenderKind::NoMatch
            }]
        );
    }

    #[test]
    fn stale_level_needs_every_matched_unit_of_a_dimension_to_be_stale() {
        let rows = [
            row(1, Complexity, Stale),
            row(1, Crap, Active),
            row(2, Complexity, Stale),
            row(2, Complexity, Active),
            row(3, Complexity, Insufficient),
            row(4, Crap, Stale),
            row(4, Crap, Stale),
        ];
        assert_eq!(
            offenders(&rows, StaleThresholdOverrideLevel::Stale),
            vec![
                Offender {
                    index: 1,
                    kind: OffenderKind::Stale {
                        dimension: Complexity,
                        units: 1
                    }
                },
                Offender {
                    index: 4,
                    kind: OffenderKind::Stale {
                        dimension: Crap,
                        units: 2
                    }
                },
            ]
        );
    }

    #[test]
    fn the_entry_counts_entries_and_skips_an_unjudged_run() {
        let rows = [
            row(0, Complexity, NoMatch),
            row(1, Complexity, Stale),
            row(1, Crap, Stale),
        ];
        let failed =
            outcome(Some(StaleThresholdOverrideLevel::Stale), Some(&rows), true).expect("armed");
        assert_eq!(failed.status, GateStatus::Fail);
        assert_eq!(failed.observed, Some(2.0));
        assert_eq!(failed.threshold, Some(0.0));
        assert_eq!(failed.threshold_label.as_deref(), Some("stale"));

        let skipped =
            outcome(Some(StaleThresholdOverrideLevel::NoMatch), None, true).expect("armed");
        assert_eq!(skipped.status, GateStatus::Skipped);
        assert!(!skipped.enforced);

        assert!(outcome(None, Some(&rows), true).is_none());
    }
}
