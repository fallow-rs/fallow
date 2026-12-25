//! Duplication statistics for a report or a group of files.

use fallow_types::duplication::{CloneGroup, CloneInstance, DuplicationStats};
use rustc_hash::FxHashMap;
use std::path::Path;

/// A clone group that a `duplication.ignoredClones` entry hid from the report.
///
/// The audit reads these groups, so an accepted clone stays accepted when a
/// change edits it or pastes it again.
#[derive(Debug, Clone)]
pub struct IgnoredCloneGroup {
    /// The `ignoredClones` entry that matched the group.
    pub key: String,
    /// The hidden group.
    pub group: CloneGroup,
}

/// Size of the corpus that a duplication run measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CorpusTotals {
    /// Number of files in the corpus.
    pub files: usize,
    /// Number of source lines in the corpus.
    pub lines: usize,
    /// Number of tokens in the corpus.
    pub tokens: usize,
}

impl CorpusTotals {
    /// The totals that `stats` records.
    #[must_use]
    pub const fn of(stats: &DuplicationStats) -> Self {
        Self {
            files: stats.total_files,
            lines: stats.total_lines,
            tokens: stats.total_tokens,
        }
    }
}

/// Counters that a statistics computation copies and does not derive from
/// the clone groups.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CarriedCounters {
    /// Number of clone families of the report.
    pub clone_families: usize,
    /// Number of clone groups that the `minOccurrences` filter hid.
    pub clone_groups_below_min_occurrences: usize,
    /// Number of `test` clone groups that `duplication.tests` hid.
    pub clone_groups_below_test_minimum: usize,
    /// Number of clone groups that `ignoredClones` hid.
    pub clone_groups_ignored: usize,
    /// Number of near-clone candidates that the work bound skipped.
    pub near_candidates_skipped: usize,
}

/// Accumulates the clone groups of one scope into duplication statistics.
///
/// Covered lines are the union of the line ranges of each file, so
/// overlapping clone instances do not count a line two times.
#[derive(Debug, Default)]
pub struct CloneCoverage<'a> {
    ranges_by_file: FxHashMap<&'a Path, Vec<(usize, usize)>>,
    duplicated_tokens: usize,
    clone_groups: usize,
    clone_instances: usize,
}

impl<'a> CloneCoverage<'a> {
    /// Add one clone group.
    ///
    /// `instances` are the instances that this scope counts. Each instance
    /// after the first adds `token_count` redundant tokens.
    pub fn add_group(
        &mut self,
        instances: impl IntoIterator<Item = &'a CloneInstance>,
        token_count: usize,
    ) {
        self.clone_groups += 1;
        let mut count = 0usize;
        for instance in instances {
            count += 1;
            let ranges = self
                .ranges_by_file
                .entry(instance.file.as_path())
                .or_default();
            if instance.start_line <= instance.end_line {
                ranges.push((instance.start_line, instance.end_line));
            }
        }
        self.clone_instances += count;
        self.duplicated_tokens = self
            .duplicated_tokens
            .saturating_add(token_count.saturating_mul(count.saturating_sub(1)));
    }

    /// Build the statistics against `totals`.
    ///
    /// `duplication_percentage` divides by `totals.lines`, and
    /// `duplicated_tokens` does not exceed `totals.tokens`.
    #[must_use]
    pub fn into_stats(
        mut self,
        totals: CorpusTotals,
        carried: CarriedCounters,
    ) -> DuplicationStats {
        let duplicated_lines: usize = self
            .ranges_by_file
            .values_mut()
            .map(|ranges| count_covered_lines(ranges))
            .sum();
        DuplicationStats {
            total_files: totals.files,
            files_with_clones: self.ranges_by_file.len(),
            total_lines: totals.lines,
            duplicated_lines,
            total_tokens: totals.tokens,
            duplicated_tokens: self.duplicated_tokens.min(totals.tokens),
            clone_groups: self.clone_groups,
            clone_families: carried.clone_families,
            clone_instances: self.clone_instances,
            duplication_percentage: if totals.lines > 0 {
                (duplicated_lines as f64 / totals.lines as f64) * 100.0
            } else {
                0.0
            },
            clone_groups_below_min_occurrences: carried.clone_groups_below_min_occurrences,
            clone_groups_below_test_minimum: carried.clone_groups_below_test_minimum,
            clone_groups_ignored: carried.clone_groups_ignored,
            near_candidates_skipped: carried.near_candidates_skipped,
        }
    }
}

/// Number of lines that the inclusive ranges cover. Sorts `ranges`.
fn count_covered_lines(ranges: &mut [(usize, usize)]) -> usize {
    ranges.sort_unstable();
    let Some(&(mut current_start, mut current_end)) = ranges.first() else {
        return 0;
    };

    let mut covered = 0usize;
    for &(start, end) in &ranges[1..] {
        if start <= current_end.saturating_add(1) {
            current_end = current_end.max(end);
            continue;
        }

        covered += current_end - current_start + 1;
        (current_start, current_end) = (start, end);
    }

    covered + current_end - current_start + 1
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn instance(file: &str, start_line: usize, end_line: usize) -> CloneInstance {
        CloneInstance {
            is_symlink: false,
            file: PathBuf::from(file),
            start_line,
            end_line,
            start_col: 0,
            end_col: 0,
            fragment: String::new(),
            added: None,
            token_end: None,
        }
    }

    #[test]
    fn clone_coverage_counts_only_the_instances_it_receives() {
        let instances = [instance("src/a.ts", 1, 10), instance("src/b.ts", 20, 40)];
        let mut coverage = CloneCoverage::default();
        coverage.add_group(instances.iter().take(1), 50);

        let stats = coverage.into_stats(
            CorpusTotals {
                files: 2,
                lines: 100,
                tokens: 1_000,
            },
            CarriedCounters::default(),
        );

        assert_eq!(stats.clone_groups, 1);
        assert_eq!(stats.clone_instances, 1);
        assert_eq!(stats.duplicated_tokens, 0);
        assert_eq!(stats.duplicated_lines, 10);
    }
}
