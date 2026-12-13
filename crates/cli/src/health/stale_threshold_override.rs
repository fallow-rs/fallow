//! The `stale-threshold-override` gate of `fallow health`.
//!
//! The engine records one row for each configured `thresholdOverrides` entry,
//! threshold dimension and matched unit. This gate reads the rows of a run
//! that judged every entry and names the entries that are out of date. The
//! gate entry, the exit code and the stderr lines all read one [`Verdict`],
//! so they cannot disagree.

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

/// The verdict of the gate on a run that judged every entry.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Verdict {
    /// The out-of-date entries, sorted by index and dimension.
    pub offenders: Vec<Offender>,
    /// The entries that the gate did not judge, because a file that the
    /// entry matches did not parse cleanly.
    pub unjudged: Vec<Unjudged>,
}

/// An entry that the gate did not judge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unjudged {
    /// Index of the entry in the configured array.
    pub index: usize,
    /// A file that the entry matches and that did not parse cleanly.
    pub path: String,
}

/// Judge the rows at `level`.
///
/// A file with parse errors can lose the units that an entry names, so the
/// entry can read `no_match` or `stale` only because of the parse errors. An
/// entry whose file globs match such a file is therefore not judged.
/// `degraded_paths` are the root-relative paths of the files that did not
/// parse cleanly.
pub fn judge(
    rows: &[ThresholdOverrideState],
    level: StaleThresholdOverrideLevel,
    entries: &[HealthThresholdOverride],
    degraded_paths: &[String],
) -> Verdict {
    let mut verdict = Verdict::default();
    for offender in offenders(rows, level) {
        let degraded = entries
            .get(offender.index)
            .and_then(|entry| first_matched_path(entry, degraded_paths));
        match degraded {
            Some(path) => {
                if !verdict
                    .unjudged
                    .iter()
                    .any(|unjudged| unjudged.index == offender.index)
                {
                    verdict.unjudged.push(Unjudged {
                        index: offender.index,
                        path: path.to_owned(),
                    });
                }
            }
            None => verdict.offenders.push(offender),
        }
    }
    verdict
}

/// The verdict of a health run, `None` when the run did not judge every
/// entry.
pub fn result_verdict(
    result: &super::HealthResult,
    level: StaleThresholdOverrideLevel,
) -> Option<Verdict> {
    let rows = result.judged_threshold_overrides.as_deref()?;
    let degraded: Vec<String> =
        crate::gates::parse_degraded_files(&result.config.root, &result.workspace_diagnostics)
            .into_iter()
            .map(|file| file.path)
            .collect();
    Some(judge(
        rows,
        level,
        &result.config.health.threshold_overrides,
        &degraded,
    ))
}

/// The first of `paths` that a file glob of `entry` matches.
fn first_matched_path<'a>(entry: &HealthThresholdOverride, paths: &'a [String]) -> Option<&'a str> {
    if paths.is_empty() {
        return None;
    }
    let matchers: Vec<globset::GlobMatcher> = entry
        .files
        .iter()
        .filter_map(|pattern| fallow_config::compile_path_glob(pattern).ok())
        .map(|glob| glob.compile_matcher())
        .collect();
    paths
        .iter()
        .find(|path| {
            matchers
                .iter()
                .any(|matcher| matcher.is_match(path.as_str()))
        })
        .map(String::as_str)
}

/// The gate entry: `None` when the gate is off, `skipped` when the run did
/// not judge every entry, else `fail` or `pass`.
///
/// `observed` is the number of out-of-date entries, `threshold` is zero and
/// `threshold_label` is the level.
pub fn outcome(
    level: Option<StaleThresholdOverrideLevel>,
    verdict: Option<&Verdict>,
    enforced: bool,
) -> Option<GateOutcome> {
    let level = level?;
    let Some(verdict) = verdict else {
        return Some(GateOutcome {
            threshold_label: Some(level.as_str().to_owned()),
            ..GateOutcome::new(GateStatus::Skipped, false)
        });
    };
    let entries = entry_count(&verdict.offenders);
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

/// Print the stderr lines of the gate: a note for each entry that the gate
/// did not judge, and on a failure one line for each out-of-date entry, with
/// its file globs, function names, reason and the fix.
pub fn print_verdict(verdict: &Verdict, entries: &[HealthThresholdOverride]) {
    for unjudged in &verdict.unjudged {
        eprintln!(
            "{}",
            fallow_output::display_text(&format!(
                "Note: the stale-threshold-override gate did not judge thresholdOverrides[{}]: \
                 {} did not parse cleanly.",
                unjudged.index, unjudged.path
            ))
        );
    }
    if verdict.offenders.is_empty() {
        return;
    }
    let count = entry_count(&verdict.offenders);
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
    for offender in &verdict.offenders {
        let entry = entries.get(offender.index);
        let fix = fix_text(offender, entry, &verdict.offenders);
        eprintln!("  {}", offender_line(offender, entry, &fix));
    }
}

/// What to change in the config for `offender`. A stale dimension of an
/// entry that keeps an active dimension loses only its own keys.
fn fix_text(
    offender: &Offender,
    entry: Option<&HealthThresholdOverride>,
    offenders: &[Offender],
) -> String {
    let OffenderKind::Stale { dimension, .. } = offender.kind else {
        return "remove the entry, or fix its files and functions".to_owned();
    };
    let Some(entry) = entry else {
        return "remove the entry".to_owned();
    };
    let stale = |wanted: ThresholdOverrideDimension| {
        offenders.iter().any(|other| {
            other.index == offender.index
                && matches!(other.kind, OffenderKind::Stale { dimension, .. } if dimension == wanted)
        })
    };
    let has_complexity = entry.max_cyclomatic.is_some()
        || entry.max_cognitive.is_some()
        || entry.max_unit_size.is_some()
        || entry.max_file_lines.is_some();
    let has_crap = entry.max_crap.is_some();
    let every_dimension_stale = (!has_complexity || stale(ThresholdOverrideDimension::Complexity))
        && (!has_crap || stale(ThresholdOverrideDimension::Crap));
    if every_dimension_stale {
        return "remove the entry".to_owned();
    }
    let keys: Vec<&str> = match dimension {
        ThresholdOverrideDimension::Complexity => [
            ("maxCyclomatic", entry.max_cyclomatic.is_some()),
            ("maxCognitive", entry.max_cognitive.is_some()),
            ("maxUnitSize", entry.max_unit_size.is_some()),
            ("maxFileLines", entry.max_file_lines.is_some()),
        ]
        .into_iter()
        .filter_map(|(key, set)| set.then_some(key))
        .collect(),
        ThresholdOverrideDimension::Crap => vec!["maxCrap"],
    };
    format!("remove {} from the entry", keys.join(" and "))
}

fn offender_line(
    offender: &Offender,
    entry: Option<&HealthThresholdOverride>,
    fix: &str,
) -> String {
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
                ThresholdOverrideDimension::Complexity => "complexity ceilings change",
                ThresholdOverrideDimension::Crap => "maxCrap ceiling changes",
            };
            let unit_noun = if units == 1 { "unit" } else { "units" };
            format!(": the {ceilings} no result on the {units} matched {unit_noun}")
        }
    };
    let reason = entry
        .and_then(|entry| entry.reason.as_deref())
        .map_or_else(String::new, |reason| format!(" (reason: {reason})"));
    let line = format!(
        "thresholdOverrides[{}]{scope}{problem}{reason}. Fix: {fix}.",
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
        let verdict = judge(&rows, StaleThresholdOverrideLevel::Stale, &[], &[]);
        let failed = outcome(
            Some(StaleThresholdOverrideLevel::Stale),
            Some(&verdict),
            true,
        )
        .expect("armed");
        assert_eq!(failed.status, GateStatus::Fail);
        assert_eq!(failed.observed, Some(2.0));
        assert_eq!(failed.threshold, Some(0.0));
        assert_eq!(failed.threshold_label.as_deref(), Some("stale"));

        let skipped =
            outcome(Some(StaleThresholdOverrideLevel::NoMatch), None, true).expect("armed");
        assert_eq!(skipped.status, GateStatus::Skipped);
        assert!(!skipped.enforced);

        assert!(outcome(None, Some(&verdict), true).is_none());
    }

    fn entry(
        files: &[&str],
        max_cyclomatic: Option<u16>,
        max_crap: Option<f64>,
    ) -> HealthThresholdOverride {
        HealthThresholdOverride {
            files: files.iter().map(|file| (*file).to_owned()).collect(),
            functions: Vec::new(),
            max_cyclomatic,
            max_cognitive: None,
            max_crap,
            max_unit_size: None,
            max_file_lines: None,
            reason: None,
        }
    }

    #[test]
    fn an_entry_that_matches_a_file_with_parse_errors_is_not_judged() {
        let rows = [row(0, Complexity, NoMatch), row(1, Complexity, NoMatch)];
        let entries = [
            entry(&["src/**/*.js"], Some(40), None),
            entry(&["lib/gone.js"], Some(40), None),
        ];
        let verdict = judge(
            &rows,
            StaleThresholdOverrideLevel::NoMatch,
            &entries,
            &["src/app.js".to_owned()],
        );
        assert_eq!(
            verdict.unjudged,
            vec![Unjudged {
                index: 0,
                path: "src/app.js".to_owned()
            }]
        );
        assert_eq!(
            verdict.offenders,
            vec![Offender {
                index: 1,
                kind: OffenderKind::NoMatch
            }]
        );
    }

    #[test]
    fn the_fix_keeps_an_active_dimension() {
        let both = entry(&["src/app.js"], Some(40), Some(100.0));
        let crap_stale = Offender {
            index: 0,
            kind: OffenderKind::Stale {
                dimension: Crap,
                units: 1,
            },
        };
        assert_eq!(
            fix_text(&crap_stale, Some(&both), std::slice::from_ref(&crap_stale)),
            "remove maxCrap from the entry"
        );
        let complexity_stale = Offender {
            index: 0,
            kind: OffenderKind::Stale {
                dimension: Complexity,
                units: 1,
            },
        };
        let all = [complexity_stale, crap_stale.clone()];
        assert_eq!(fix_text(&crap_stale, Some(&both), &all), "remove the entry");
        let no_match = Offender {
            index: 0,
            kind: OffenderKind::NoMatch,
        };
        assert_eq!(
            fix_text(&no_match, Some(&both), std::slice::from_ref(&no_match)),
            "remove the entry, or fix its files and functions"
        );
    }
}
