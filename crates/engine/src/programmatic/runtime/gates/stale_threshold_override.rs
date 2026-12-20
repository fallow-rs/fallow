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
        /// Ceiling that has no effect.
        dimension: ThresholdOverrideDimension,
        /// Number of matching units.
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
pub fn result_verdict<R>(
    result: &crate::health::HealthAnalysisResult<R>,
    level: StaleThresholdOverrideLevel,
) -> Option<Verdict> {
    let rows = result.judged_threshold_overrides.as_deref()?;
    let degraded: Vec<String> =
        super::parse_degraded_files(&result.config.root, &result.workspace_diagnostics)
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
pub fn entry_count(offenders: &[Offender]) -> usize {
    let mut indexes: Vec<usize> = offenders.iter().map(|offender| offender.index).collect();
    indexes.dedup();
    indexes.len()
}
