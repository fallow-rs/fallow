//! The match of a saved health baseline against the current findings.
//!
//! A saved slot covers one current finding of the same or a lower severity
//! in the same bucket and dimension. The filter, the staleness counts and
//! the prune read one result of this match.

use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::health_categories::{
    HEALTH_FINDING_DIMENSIONS, HEALTH_FINDING_SEVERITIES as SEVERITIES, HealthFindingCategory,
    HealthFindingDimension, health_finding_categories, health_finding_counts,
    severity_counts_for_dimension, severity_index,
};
use super::identity_counts::{match_severity_slots, severity_tightenings};
use super::{
    HealthBaselineCount, HealthBaselineData, HealthBaselineMode, HealthFindingCountMap,
    health_bucket_key, moved_identity_bucket_remaps,
};

/// The match of all saved buckets against all current buckets.
pub(super) struct HealthMatch {
    /// Per current bucket: the categories with more findings than slots.
    overflow: FxHashMap<String, FxHashSet<&'static str>>,
    /// Per saved bucket, under the key that the file stores: the slots per
    /// category that a current finding uses.
    used: HealthFindingCountMap,
    /// Per saved bucket, under the key that the file stores: the tightened
    /// severity counts of the current findings.
    covered: HealthFindingCountMap,
    /// Used slots in the buckets that matched through a followed file move.
    moved_entries: usize,
}

impl HealthMatch {
    /// `true` when the baseline does not cover every finding of `category`
    /// in the current bucket `bucket`.
    fn overflows(&self, bucket: &str, category: &str) -> bool {
        self.overflow
            .get(bucket)
            .is_some_and(|categories| categories.contains(category))
    }

    /// The slots of `category` in the saved bucket `bucket` that a current
    /// finding uses.
    #[cfg(test)]
    fn used_slots(&self, bucket: &str, category: &str) -> usize {
        self.used
            .get(bucket)
            .and_then(|counts| counts.get(category))
            .map_or(0, |entry| entry.count)
    }

    /// The used saved slots of `bucket` in `dimension`, ordered
    /// `[moderate, high, critical]`.
    pub(super) fn used_for_dimension(
        &self,
        bucket: &str,
        dimension: HealthFindingDimension,
    ) -> [usize; 3] {
        severity_counts_for_dimension(self.used.get(bucket), dimension)
    }

    /// The tightened severity slots of `bucket` in `dimension`, ordered
    /// `[moderate, high, critical]`.
    pub(super) fn covered_for_dimension(
        &self,
        bucket: &str,
        dimension: HealthFindingDimension,
    ) -> [usize; 3] {
        severity_counts_for_dimension(self.covered.get(bucket), dimension)
    }

    /// The staleness counts of this match.
    fn overlap(&self) -> HealthBaselineOverlap {
        let mut tightenable_entries = 0;
        for bucket in self.used.keys() {
            for dimension in HEALTH_FINDING_DIMENSIONS {
                let used = self.used_for_dimension(bucket, dimension);
                let covered = self.covered_for_dimension(bucket, dimension);
                tightenable_entries += severity_tightenings(used, covered)
                    .into_iter()
                    .map(|(_, _, count)| count)
                    .sum::<usize>();
            }
        }
        HealthBaselineOverlap {
            matched: self.used.values().map(slot_total).sum(),
            moved: self.moved_entries,
            tightenable: tightenable_entries,
        }
    }
}

fn slot_total(counts: &BTreeMap<String, HealthBaselineCount>) -> usize {
    counts.values().map(|entry| entry.count).sum()
}

fn add_slots(counts: &mut HealthFindingCountMap, bucket: &str, category: &str, count: usize) {
    counts
        .entry(bucket.to_owned())
        .or_default()
        .entry(category.to_owned())
        .or_insert(HealthBaselineCount { count: 0 })
        .count += count;
}

/// Match the saved slots of one count map against the current findings.
///
pub(super) fn match_health_baseline(
    saved: &HealthFindingCountMap,
    current: &HealthFindingCountMap,
    _mode: HealthBaselineMode,
    root: &Path,
) -> HealthMatch {
    let remaps = moved_identity_bucket_remaps(saved, current, root);
    let pool = slots_under_current_keys(saved, &remaps);
    let (overflow, mut used, mut covered) = match_buckets(&pool, current);
    let mut moved_entries = 0;
    for (saved_key, current_key) in remaps {
        if let Some(counts) = used.remove(&current_key) {
            moved_entries += slot_total(&counts);
            used.insert(saved_key.clone(), counts);
        }
        if let Some(counts) = covered.remove(&current_key) {
            covered.insert(saved_key, counts);
        }
    }
    HealthMatch {
        overflow,
        used,
        covered,
        moved_entries,
    }
}

/// The saved slots with each moved bucket under its current key.
fn slots_under_current_keys(
    saved: &HealthFindingCountMap,
    remaps: &[(String, String)],
) -> HealthFindingCountMap {
    let current_key: FxHashMap<&str, &str> = remaps
        .iter()
        .map(|(saved_key, current_key)| (saved_key.as_str(), current_key.as_str()))
        .collect();
    saved
        .iter()
        .map(|(key, counts)| {
            let key = current_key
                .get(key.as_str())
                .copied()
                .unwrap_or(key.as_str());
            (key.to_owned(), counts.clone())
        })
        .collect()
}

/// One greedy match per bucket and dimension: the overflow per current
/// bucket, the used slots per pool bucket, and the covered current severities
/// per pool bucket.
fn match_buckets(
    pool: &HealthFindingCountMap,
    current: &HealthFindingCountMap,
) -> (
    FxHashMap<String, FxHashSet<&'static str>>,
    HealthFindingCountMap,
    HealthFindingCountMap,
) {
    let mut overflow: FxHashMap<String, FxHashSet<&'static str>> = FxHashMap::default();
    let mut used = HealthFindingCountMap::new();
    let mut covered = HealthFindingCountMap::new();
    let buckets: BTreeSet<&String> = pool.keys().chain(current.keys()).collect();
    for bucket in buckets {
        for dimension in HEALTH_FINDING_DIMENSIONS {
            let current_slots = severity_counts_for_dimension(current.get(bucket), dimension);
            let matched = match_severity_slots(
                current_slots,
                severity_counts_for_dimension(pool.get(bucket), dimension),
            );
            let bucket_covered = matched.covered;
            for severity in SEVERITIES {
                let index = severity_index(severity);
                let category = HealthFindingCategory {
                    dimension,
                    severity,
                }
                .key();
                if matched.overflow[index] {
                    overflow.entry(bucket.clone()).or_default().insert(category);
                }
                if matched.used[index] > 0 {
                    add_slots(&mut used, bucket, category, matched.used[index]);
                }
                if bucket_covered[index] > 0 {
                    add_slots(&mut covered, bucket, category, bucket_covered[index]);
                }
            }
        }
    }
    (overflow, used, covered)
}

/// Overlap counts produced when matching a health baseline against current
/// findings.
///
/// Separates entries that matched at their saved path from entries that
/// matched only because a retired identity bucket followed a file move, so
/// callers that build `BaselineStaleness` can keep move-tolerance hits
/// observable in output rather than silently absorbed into the match count.
pub struct HealthBaselineOverlap {
    /// Entries that matched a current finding, including via followed moves.
    pub matched: usize,
    /// Entries that matched only because a retired identity bucket was
    /// re-keyed to a moved file.
    pub moved: usize,
    /// Matched entries whose saved severity bucket can tighten to a lower
    /// current severity.
    pub tightenable: usize,
}

/// The findings that a baseline does not cover, and the overlap counts of the
/// same match.
pub struct HealthBaselineComparison {
    /// The findings that the baseline does not cover.
    pub new_findings: Vec<fallow_output::ComplexityViolation>,
    /// The staleness counts of the match.
    pub overlap: HealthBaselineOverlap,
}

impl HealthBaselineData {
    pub(crate) fn finding_entry_count(&self) -> usize {
        self.identity_finding_counts.values().map(slot_total).sum()
    }

    /// Compare current findings with this baseline in one match.
    pub(crate) fn compare(
        &self,
        mut findings: Vec<fallow_output::ComplexityViolation>,
        root: &Path,
        mode: HealthBaselineMode,
        audit_new_only: bool,
    ) -> HealthBaselineComparison {
        let saved = &self.identity_finding_counts;
        let current = health_finding_counts(&findings, root, mode);
        let matched = match_health_baseline(saved, &current, mode, root);
        findings.retain(|finding| {
            // The change base decides introduction and growth. A severity
            // slot alone cannot tell whether a function exceeded its budget.
            if audit_new_only && !finding.exceeded.is_file_lines() {
                return true;
            }
            let bucket = health_bucket_key(finding, root, mode);
            health_finding_categories(finding)
                .into_iter()
                .flatten()
                .any(|category| matched.overflows(&bucket, category.key()))
        });
        HealthBaselineComparison {
            overlap: matched.overlap(),
            new_findings: findings,
        }
    }
}

/// The filter half of [`HealthBaselineData::compare`], for tests.
#[cfg(test)]
pub fn filter_new_health_findings(
    findings: Vec<fallow_output::ComplexityViolation>,
    baseline: &HealthBaselineData,
    root: &Path,
    mode: HealthBaselineMode,
) -> Vec<fallow_output::ComplexityViolation> {
    baseline.compare(findings, root, mode, false).new_findings
}

#[cfg(test)]
impl HealthBaselineData {
    /// The overlap half of [`HealthBaselineData::compare`], for tests.
    pub(crate) fn overlap_entries(
        &self,
        findings: &[fallow_output::ComplexityViolation],
        root: &Path,
        mode: HealthBaselineMode,
    ) -> HealthBaselineOverlap {
        self.compare(findings.to_vec(), root, mode, false).overlap
    }
}

#[cfg(test)]
#[path = "health_match_tests.rs"]
mod tests;
