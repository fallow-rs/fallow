//! Prune a saved baseline to the entries that still match a current finding.
//!
//! Each function keeps exactly the entries that `--baseline` matches for the
//! same findings, in the old file order. A pruned file therefore hides the same
//! findings as before, and `--fail-on-stale-baseline` finds no stale entry in
//! it. Prune never adds an entry: a new finding stays outside the baseline, and
//! the normal gates report it.

use rustc_hash::FxHashMap;
use std::path::Path;

use fallow_output::BaselineMode;
use fallow_types::identity::IdentityPaths;

use super::{
    BaselineFile, BaselineKind, BaselineSettings, HEALTH_FINDING_DIMENSIONS,
    HEALTH_FINDING_SEVERITIES, HealthBaselineCount, HealthBaselineMode, HealthFindingCategory,
    HealthFindingCountMap, HealthMatch, canonical_keys, clone_group_fingerprint_key,
    consume_baseline_key, health_finding_counts, match_health_baseline,
    severity_counts_for_dimension, severity_index, severity_tightenings,
};
use crate::duplication::{CloneFingerprintSet, DuplicationReport};

/// One baseline entry that matched no current finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrunedEntry {
    /// The baseline field that held the entry, for example `unused_exports`.
    /// A health count names the bucket field and the category, for example
    /// `finding_counts.complexity_high`.
    pub category: String,
    /// The entry key as the file stores it.
    pub key: String,
    /// The number of occurrences removed under this key.
    pub count: usize,
}

/// One health baseline slot whose severity bucket tightened to match a lower
/// current finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TightenedEntry {
    /// The entry key as the file stores it.
    pub key: String,
    /// The saved severity category before tightening, for example `complexity_high`.
    pub from: String,
    /// The tightened severity category, for example `complexity_moderate`.
    pub to: String,
    /// The number of slots tightened from `from` to `to` under this key.
    pub count: usize,
}

/// The result of pruning one baseline file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaselinePrune {
    /// Entries in the file before the prune, counted as `--baseline` counts
    /// them for the stale-baseline check.
    pub entries_before: usize,
    /// Entries left after the prune.
    pub entries_after: usize,
    /// The removed entries, in file order.
    pub removed: Vec<PrunedEntry>,
    /// Health only: the slots tightened to a lower severity bucket, in file order.
    pub tightened: Vec<TightenedEntry>,
    /// The new file content. `None` when nothing was removed or tightened, so
    /// the caller leaves the file as it is.
    pub content: Option<String>,
}

/// Why a baseline file cannot be pruned. The file stays as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BaselinePruneRefusal {
    /// The file is not valid JSON or not a valid baseline of this kind.
    Parse(String),
    /// The saved analysis settings differ from those used for this run.
    SettingsMismatch(String),
    /// The file was saved with another analysis identity, for example a
    /// type-aware run. The fields that differ are listed.
    IncompatibleIdentity(Vec<&'static str>),
    /// The file and the run differ in a mode that decides which findings exist.
    /// A prune would remove entries that are valid in the mode of the file.
    ScopeMismatch {
        /// The channels the file records and this run does not use.
        saved_only: BaselineMode,
        /// The channels this run uses and the file does not record. A file
        /// saved before the file recorded its scope reads the same as a file
        /// saved without the channel.
        run_only: BaselineMode,
    },
}

impl BaselinePruneRefusal {
    /// A stable token for machine output.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Parse(_) => "parse-error",
            Self::SettingsMismatch(_) => "settings-mismatch",
            Self::IncompatibleIdentity(_) => "incompatible-identity",
            Self::ScopeMismatch { .. } => "scope-mismatch",
        }
    }

    /// A one-sentence reason for people.
    #[must_use]
    pub fn reason(&self) -> String {
        match self {
            Self::Parse(error) => format!("the file is not a valid baseline: {error}"),
            Self::SettingsMismatch(reason) => reason.clone(),
            Self::IncompatibleIdentity(fields) => format!(
                "the file was saved with another analysis mode ({}).{}",
                fields.join(", "),
                fallow_types::semantic::incompatible_identity_advice(fields),
            ),
            Self::ScopeMismatch {
                saved_only,
                run_only,
            } => {
                let mut facts = Vec::new();
                if !saved_only.is_empty() {
                    facts.push(format!(
                        "the file was saved with {} and this run does not use it",
                        saved_only.flags_prose()
                    ));
                }
                if !run_only.is_empty() {
                    facts.push(format!(
                        "the file does not record {} and this run uses it",
                        run_only.unrecorded_prose()
                    ));
                }
                format!(
                    "{}, so a prune would remove valid entries. Pass `--only-analyses <kind>` to prune only matching baseline kinds",
                    facts.join(", and ")
                )
            }
        }
    }
}

/// Refuse a file with entries when the file and the run differ in a mode. A file
/// with no entries has nothing to lose.
fn check_saved_mode(
    content: &str,
    entries: usize,
    run: BaselineMode,
) -> Result<(), BaselinePruneRefusal> {
    if entries == 0 {
        return Ok(());
    }
    let saved = BaselineMode::from_saved_names(&super::saved_scope_reasons(content));
    if saved == run {
        return Ok(());
    }
    Err(BaselinePruneRefusal::ScopeMismatch {
        saved_only: saved.minus(run),
        run_only: run.minus(saved),
    })
}

fn parse(content: &str) -> Result<BaselineFile, BaselinePruneRefusal> {
    BaselineFile::parse(content).map_err(BaselinePruneRefusal::Parse)
}

fn absent(kind: BaselineKind) -> BaselinePruneRefusal {
    BaselinePruneRefusal::Parse(BaselineFile::missing(kind))
}

fn serialize<T: serde::Serialize>(
    baseline: &T,
    trailing_newline: bool,
) -> Result<String, BaselinePruneRefusal> {
    let mut json = serde_json::to_string_pretty(baseline)
        .map_err(|error| BaselinePruneRefusal::Parse(error.to_string()))?;
    if trailing_newline {
        json.push('\n');
    }
    Ok(json)
}

/// Keep the saved keys that a current key matches, one saved occurrence for
/// each current occurrence, and record the rest.
fn retain_matched(
    saved: &mut Vec<String>,
    current: &[String],
    category: &str,
    removed: &mut Vec<PrunedEntry>,
) {
    let mut remaining: FxHashMap<&str, usize> = FxHashMap::default();
    for key in current {
        *remaining.entry(key.as_str()).or_default() += 1;
    }
    saved.retain(|key| {
        if consume_baseline_key(&mut remaining, key) {
            return true;
        }
        removed.push(PrunedEntry {
            category: category.to_owned(),
            key: key.clone(),
            count: 1,
        });
        false
    });
}

/// Prune a dead-code baseline (the format `fallow dead-code --save-baseline`
/// writes) against the results of a whole-project run.
///
/// # Errors
///
/// Returns [`BaselinePruneRefusal`] when the file is not a canonical dead-code
/// baseline of the same analysis identity, or when `mode` differs from the mode
/// the file records.
pub fn prune_dead_code_baseline(
    content: &str,
    results: &crate::results::AnalysisResults,
    root: &Path,
    identity: &fallow_types::semantic::SemanticAnalysisIdentity,
    mode: BaselineMode,
) -> Result<BaselinePrune, BaselinePruneRefusal> {
    let mut file = parse(content)?;
    let baseline = file
        .dead_code
        .as_mut()
        .ok_or_else(|| absent(BaselineKind::DeadCode))?;
    let saved_identity = baseline.analysis_identity();
    let mut incompatible = saved_identity.incompatible_option_fields(identity);
    // A run that is less complete than the saved run can miss findings, for
    // example a stale suppression of a type-aware kind. A prune would then
    // remove entries that are still valid (#6344).
    if identity
        .completeness
        .is_less_complete_than(saved_identity.completeness)
    {
        incompatible.push("completeness");
    }
    if !incompatible.is_empty() {
        return Err(BaselinePruneRefusal::IncompatibleIdentity(incompatible));
    }

    let entries_before = baseline.total_entries();
    check_saved_mode(content, entries_before, mode)?;
    let paths = IdentityPaths::new(root);
    // A finding that the cascade filter hid still exists, so its entry stays.
    let hidden = results.cascade.hidden.to_results();
    let mut removed = Vec::new();
    macro_rules! prune {
        ($($field:ident),* $(,)?) => {
            $({
                let mut current = canonical_keys(&results.$field, &paths);
                current.extend(canonical_keys(&hidden.$field, &paths));
                retain_matched(
                    &mut baseline.$field,
                    &current,
                    stringify!($field),
                    &mut removed,
                );
            })*
        };
    }
    with_baseline_fields!(prune);

    let entries_after = baseline.total_entries();
    let content = if removed.is_empty() {
        None
    } else {
        Some(serialize(&file, true)?)
    };
    Ok(BaselinePrune {
        entries_before,
        entries_after,
        removed,
        tightened: Vec::new(),
        content,
    })
}

/// Prune a duplication baseline against the report of a whole-project run.
///
/// # Errors
///
/// Returns [`BaselinePruneRefusal`] when the file is not a duplication baseline
/// with normalized keys, when it holds the shared clone keys of issue #3290, or
/// when `production` differs from the mode the file records.
pub fn prune_duplication_baseline(
    content: &str,
    report: &DuplicationReport,
    settings: &BaselineSettings,
) -> Result<BaselinePrune, BaselinePruneRefusal> {
    let mut file = parse(content)?;
    let baseline = file
        .duplication
        .as_mut()
        .ok_or_else(|| absent(BaselineKind::Duplication))?;
    check_production(&baseline.settings, settings)?;
    let entries_before = baseline.entry_count();
    let fingerprints = CloneFingerprintSet::from_groups(&report.clone_groups);
    let current: Vec<String> = report
        .clone_groups
        .iter()
        .map(|group| clone_group_fingerprint_key(group, &fingerprints))
        .collect();
    let mut removed = Vec::new();
    retain_matched(
        &mut baseline.normalized_clone_fingerprints,
        &current,
        "normalized_clone_fingerprints",
        &mut removed,
    );
    Ok(BaselinePrune {
        entries_before,
        entries_after: baseline.entry_count(),
        content: if removed.is_empty() {
            None
        } else {
            Some(serialize(&file, true)?)
        },
        removed,
        tightened: Vec::new(),
    })
}

fn check_production(
    saved: &BaselineSettings,
    run: &BaselineSettings,
) -> Result<(), BaselinePruneRefusal> {
    if saved.production() != run.production() {
        let mode = |production| BaselineMode {
            production,
            include_entry_exports: false,
        };
        return Err(BaselinePruneRefusal::ScopeMismatch {
            saved_only: mode(saved.production()),
            run_only: mode(run.production()),
        });
    }
    saved
        .check(run)
        .map_err(BaselinePruneRefusal::SettingsMismatch)
}

/// Prune a health baseline against the findings of a whole-project run.
///
/// Keep runtime coverage and refactoring targets, which this run does not compute.
///
/// # Errors
///
/// Returns [`BaselinePruneRefusal`] when the file is not a health baseline with
/// count buckets.
pub fn prune_health_baseline(
    content: &str,
    findings: &[fallow_output::ComplexityViolation],
    root: &Path,
    settings: &BaselineSettings,
) -> Result<BaselinePrune, BaselinePruneRefusal> {
    let mut file = parse(content)?;
    let baseline = file
        .health
        .as_mut()
        .ok_or_else(|| absent(BaselineKind::Health))?;
    check_production(&baseline.settings, settings)?;
    let entries_before = baseline.finding_entry_count();
    let mut removed = Vec::new();
    let mut tightened = Vec::new();
    let mut anchors_changed = false;
    if !baseline.identity_finding_counts.is_empty() {
        let current_identity = health_finding_counts(findings, root, HealthBaselineMode::Identity);
        anchors_changed = baseline.lower_anchors(findings, &current_identity, root);
        let matched = match_health_baseline(
            &baseline.identity_finding_counts,
            &current_identity,
            HealthBaselineMode::Identity,
            root,
        );
        prune_count_buckets(
            &mut baseline.identity_finding_counts,
            &matched,
            "identity_finding_counts",
            &mut removed,
            &mut tightened,
        );
        // A saved identity key that the run also reports is never a move
        // candidate. Dropping its emptied bucket would make it one, and a
        // second candidate with the same function name stops another bucket
        // from following its move. So the key stays, with no slots.
        // A moved function can still have an anchor after a severity
        // change consumes the last slot. Its key must still follow moves.
        baseline.identity_finding_counts.retain(|key, counts| {
            !counts.is_empty()
                || current_identity.contains_key(key)
                || baseline.anchors.contains_key(key)
        });
    }

    let entries_after = baseline.finding_entry_count();
    let content = if !anchors_changed && removed.is_empty() && tightened.is_empty() {
        None
    } else {
        Some(serialize(&file, true)?)
    };
    Ok(BaselinePrune {
        entries_before,
        entries_after,
        removed,
        tightened,
        content,
    })
}

struct PruneLedger<'a> {
    field: &'a str,
    removed: &'a mut Vec<PrunedEntry>,
    tightened: &'a mut Vec<TightenedEntry>,
}

/// Reduce each saved bucket to the tightened slots that the `--baseline` match
/// uses, recording unmatched slots in `removed` and downgraded severities in
/// `tightened`.
fn prune_count_buckets(
    saved: &mut HealthFindingCountMap,
    matched: &HealthMatch,
    field: &str,
    removed: &mut Vec<PrunedEntry>,
    tightened: &mut Vec<TightenedEntry>,
) {
    let mut ledger = PruneLedger {
        field,
        removed,
        tightened,
    };
    for (bucket, saved_counts) in saved.iter_mut() {
        for dimension in HEALTH_FINDING_DIMENSIONS {
            prune_bucket_dimension(bucket, saved_counts, dimension, matched, &mut ledger);
        }
    }
}

fn prune_bucket_dimension(
    bucket: &str,
    saved_counts: &mut std::collections::BTreeMap<String, HealthBaselineCount>,
    dimension: super::HealthFindingDimension,
    matched: &HealthMatch,
    ledger: &mut PruneLedger<'_>,
) {
    let baseline = severity_counts_for_dimension(Some(saved_counts), dimension);
    let used = matched.used_for_dimension(bucket, dimension);
    let covered = matched.covered_for_dimension(bucket, dimension);
    for severity in HEALTH_FINDING_SEVERITIES {
        let index = severity_index(severity);
        if used[index] == baseline[index] {
            continue;
        }
        let category = HealthFindingCategory {
            dimension,
            severity,
        }
        .key();
        ledger.removed.push(PrunedEntry {
            category: format!("{}.{category}", ledger.field),
            key: bucket.to_owned(),
            count: baseline[index] - used[index],
        });
    }
    for (from_idx, to_idx, count) in severity_tightenings(used, covered) {
        if count == 0 {
            continue;
        }
        let from = HealthFindingCategory {
            dimension,
            severity: HEALTH_FINDING_SEVERITIES[from_idx],
        }
        .key();
        let to = HealthFindingCategory {
            dimension,
            severity: HEALTH_FINDING_SEVERITIES[to_idx],
        }
        .key();
        ledger.tightened.push(TightenedEntry {
            key: bucket.to_owned(),
            from: from.to_owned(),
            to: to.to_owned(),
            count,
        });
    }
    if covered != baseline {
        rewrite_dimension_counts(saved_counts, dimension, covered);
    }
}

fn rewrite_dimension_counts(
    saved_counts: &mut std::collections::BTreeMap<String, HealthBaselineCount>,
    dimension: super::HealthFindingDimension,
    covered: [usize; 3],
) {
    for severity in HEALTH_FINDING_SEVERITIES {
        let index = severity_index(severity);
        let category = HealthFindingCategory {
            dimension,
            severity,
        }
        .key();
        if covered[index] == 0 {
            saved_counts.remove(category);
        } else {
            saved_counts.insert(
                category.to_owned(),
                HealthBaselineCount {
                    count: covered[index],
                },
            );
        }
    }
}

#[cfg(test)]
mod tests;
