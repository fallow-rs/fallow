//! Report-only, non-gating test-harness duplication profile.
//!
//! When `duplication.tests.profile` is `report-only`, test-only clone groups
//! (`location == CloneLocation::Test`) are separated from production clone
//! groups into `DuplicationReport::test_harness_profile`. Production statistics
//! and gates (`duplication.threshold`, `code-duplication`, `--fail-on-findings`)
//! measure only non-test files and non-test clone groups, while test-harness
//! statistics measure test files and test-only clone groups.

use std::path::Path;

use fallow_config::DuplicationConfig;
use fallow_output::{CarriedCounters, CloneCoverage, CorpusTotals};
use fallow_types::duplication::{
    CloneGroup, CloneLocation, DuplicationReport, TestHarnessDuplicationProfile,
};

use super::{TokenizedFile, location};

/// Measure total files, lines, and tokens belonging to test files in `files`.
#[must_use]
pub(super) fn measure_test_totals(
    files: &[TokenizedFile],
    root: &Path,
    config: &DuplicationConfig,
) -> CorpusTotals {
    let matcher = location::TestFileMatcher::new(root, config);
    let mut totals = CorpusTotals {
        files: 0,
        lines: 0,
        tokens: 0,
    };
    for file in files {
        if !file.file_suppressed && matcher.is_test(&file.path) {
            totals.files += 1;
            totals.lines += file.file_tokens.line_count;
            totals.tokens += file.hashed_tokens.len();
        }
    }
    totals
}

/// Partition `CloneLocation::Test` groups out of `report` into
/// `report.test_harness_profile` and recompute both production and test-harness
/// statistics against their own corpus totals.
///
/// Mixed groups stay in `report.clone_groups`, but only their non-test
/// instances contribute to production coverage so production
/// `duplication_percentage` and `files_with_clones` never include test files.
pub(super) fn split_test_harness_profile(
    report: &mut DuplicationReport,
    test_totals: CorpusTotals,
    root: &Path,
    config: &DuplicationConfig,
) {
    let matcher = location::TestFileMatcher::new(root, config);
    let (test_groups, prod_groups): (Vec<CloneGroup>, Vec<CloneGroup>) =
        std::mem::take(&mut report.clone_groups)
            .into_iter()
            .partition(|group| group.location == CloneLocation::Test);
    let (test_near_groups, prod_near_groups): (Vec<CloneGroup>, Vec<CloneGroup>) =
        std::mem::take(&mut report.near_clone_groups)
            .into_iter()
            .partition(|group| group.location == CloneLocation::Test);

    let mut mixed_test_files: Vec<std::path::PathBuf> = prod_groups
        .iter()
        .chain(&prod_near_groups)
        .filter(|group| group.location == CloneLocation::Mixed)
        .flat_map(|group| &group.instances)
        .filter(|instance| matcher.is_test(&instance.file))
        .map(|instance| instance.file.clone())
        .collect();
    mixed_test_files.sort();
    mixed_test_files.dedup();

    let below_test_min = report.stats.clone_groups_below_test_minimum;
    let combined_totals = CorpusTotals::of(&report.stats);
    let prod_totals = CorpusTotals {
        files: combined_totals.files.saturating_sub(test_totals.files),
        lines: combined_totals.lines.saturating_sub(test_totals.lines),
        tokens: combined_totals.tokens.saturating_sub(test_totals.tokens),
    };

    report.clone_groups = prod_groups;
    report.near_clone_groups = prod_near_groups;

    let mut test_coverage = CloneCoverage::default();
    for group in &test_groups {
        test_coverage.add_group(&group.instances, group.token_count);
    }
    let test_stats = test_coverage.into_stats(
        test_totals,
        CarriedCounters {
            clone_families: 0,
            clone_groups_below_min_occurrences: 0,
            clone_groups_below_test_minimum: below_test_min,
            clone_groups_ignored: 0,
            near_candidates_skipped: 0,
        },
    );

    report.test_harness_profile = Some(Box::new(TestHarnessDuplicationProfile {
        report_only: true,
        clone_groups: test_groups,
        near_clone_groups: test_near_groups,
        stats: test_stats,
        mixed_test_files,
    }));

    let mut prod_coverage = CloneCoverage::default();
    for group in &report.clone_groups {
        prod_coverage.add_group(
            group
                .instances
                .iter()
                .filter(|instance| !report.is_excluded_from_production_coverage(&instance.file)),
            group.token_count,
        );
    }
    report.stats = prod_coverage.into_stats(
        prod_totals,
        CarriedCounters {
            clone_families: 0,
            clone_groups_below_min_occurrences: report.stats.clone_groups_below_min_occurrences,
            clone_groups_below_test_minimum: 0,
            clone_groups_ignored: report.stats.clone_groups_ignored,
            near_candidates_skipped: report.stats.near_candidates_skipped,
        },
    );
}

#[cfg(test)]
mod tests {
    use fallow_config::{DuplicationConfig, DuplicationTestsConfig, TestDuplicationProfile};
    use fallow_types::discover::{DiscoveredFile, FileId};

    #[test]
    fn report_only_profile_separates_test_clones_and_preserves_production_stats() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir_all(dir.path().join("src")).expect("create src");
        std::fs::create_dir_all(dir.path().join("tests")).expect("create tests");

        let prod_source = "\
export function computeTotal(values: number[]): number {
  let sum = 0;
  for (const value of values) {
    sum += value * 2;
  }
  return sum;
}
";
        let test_harness = "\
export function createTestHarness(seed: number): { id: number; label: string } {
  const base = seed * 10;
  const shifted = base + 5;
  const label = \"fixture-\" + String(shifted);
  return { id: shifted, label };
}
";
        let prod_path = dir.path().join("src/calc.ts");
        let test_a = dir.path().join("tests/a.test.ts");
        let test_b = dir.path().join("tests/b.test.ts");
        std::fs::write(&prod_path, prod_source).expect("write prod");
        std::fs::write(&test_a, test_harness).expect("write test a");
        std::fs::write(&test_b, test_harness).expect("write test b");

        let files = vec![
            DiscoveredFile {
                id: FileId(0),
                path: prod_path,
                size_bytes: prod_source.len() as u64,
            },
            DiscoveredFile {
                id: FileId(1),
                path: test_a,
                size_bytes: test_harness.len() as u64,
            },
            DiscoveredFile {
                id: FileId(2),
                path: test_b,
                size_bytes: test_harness.len() as u64,
            },
        ];

        let config = DuplicationConfig {
            min_tokens: 15,
            min_lines: 3,
            tests: DuplicationTestsConfig {
                profile: TestDuplicationProfile::ReportOnly,
                ..DuplicationTestsConfig::default()
            },
            ..DuplicationConfig::default()
        };

        let report = super::super::find_duplication(dir.path(), &files, &config);
        assert!(report.clone_groups.is_empty());
        assert_eq!(report.stats.total_files, 1);
        assert_eq!(report.stats.clone_groups, 0);
        assert!(report.stats.duplication_percentage.abs() < f64::EPSILON);

        let profile = report
            .test_harness_profile
            .expect("test_harness_profile present");
        assert!(profile.report_only);
        assert_eq!(profile.clone_groups.len(), 1);
        assert_eq!(profile.stats.total_files, 2);
        assert_eq!(profile.stats.clone_groups, 1);
        assert!(profile.stats.duplication_percentage > 0.0);
    }

    #[test]
    fn mixed_group_counts_only_production_instances_in_production_stats() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir_all(dir.path().join("src")).expect("create src");
        std::fs::create_dir_all(dir.path().join("tests")).expect("create tests");

        let shared = "\
export function buildOrderSummary(items: number[], rate: number): number {
  let total = 0;
  for (const item of items) {
    total += item * rate;
  }
  return Math.round(total * 100) / 100;
}
";
        let prod_path = dir.path().join("src/order.ts");
        let test_a = dir.path().join("tests/order_a.test.ts");
        let test_b = dir.path().join("tests/order_b.test.ts");
        std::fs::write(&prod_path, shared).expect("write prod");
        std::fs::write(&test_a, shared).expect("write test a");
        std::fs::write(&test_b, shared).expect("write test b");

        let files = vec![
            DiscoveredFile {
                id: FileId(0),
                path: prod_path,
                size_bytes: shared.len() as u64,
            },
            DiscoveredFile {
                id: FileId(1),
                path: test_a,
                size_bytes: shared.len() as u64,
            },
            DiscoveredFile {
                id: FileId(2),
                path: test_b,
                size_bytes: shared.len() as u64,
            },
        ];

        let config = DuplicationConfig {
            min_tokens: 15,
            min_lines: 3,
            tests: DuplicationTestsConfig {
                profile: TestDuplicationProfile::ReportOnly,
                ..DuplicationTestsConfig::default()
            },
            ..DuplicationConfig::default()
        };

        let report = super::super::find_duplication(dir.path(), &files, &config);
        assert_eq!(report.clone_groups.len(), 1);
        assert_eq!(report.clone_groups[0].instances.len(), 3);
        assert_eq!(report.stats.total_files, 1);
        assert_eq!(report.stats.files_with_clones, 1);
        assert!(
            report.stats.duplication_percentage <= 100.0,
            "mixed group must not push production percentage above 100%: {}",
            report.stats.duplication_percentage
        );

        let recomputed = crate::duplication::recompute_stats(&report);
        assert_eq!(recomputed.files_with_clones, 1);
        assert_eq!(recomputed.duplicated_lines, report.stats.duplicated_lines);
        assert!(recomputed.duplication_percentage <= 100.0);
    }

    #[test]
    fn focused_streaming_matches_full_totals_with_report_only_profile() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir_all(dir.path().join("src")).expect("create src");
        std::fs::create_dir_all(dir.path().join("tests")).expect("create tests");

        let shared_prod = "\
export function computeSummary(items: number[], scale: number): number {
  let total = 0;
  for (let i = 0; i < items.length; i += 1) {
    const value = items[i] * scale;
    total += value > 0 ? value : -value;
  }
  return total;
}
";
        let prod_a = dir.path().join("src/a.ts");
        let prod_b = dir.path().join("src/b.ts");
        std::fs::write(&prod_a, shared_prod).expect("write prod a");
        std::fs::write(&prod_b, shared_prod).expect("write prod b");

        let mut files = vec![
            DiscoveredFile {
                id: FileId(0),
                path: prod_a.clone(),
                size_bytes: shared_prod.len() as u64,
            },
            DiscoveredFile {
                id: FileId(1),
                path: prod_b,
                size_bytes: shared_prod.len() as u64,
            },
        ];

        // Add unmatched test files that focused streaming drops from `file_data`.
        for idx in 0..8_u32 {
            let path = dir.path().join(format!("tests/unrelated_{idx}.test.ts"));
            let src = format!(
                "export function fixture{idx}(v: number): number {{\n  const x{idx} = v + {idx};\n  const y{idx} = x{idx} * {};\n  const z{idx} = y{idx} - {};\n  return x{idx} + y{idx} + z{idx};\n}}\n",
                idx + 3,
                idx + 7
            );
            std::fs::write(&path, &src).expect("write unrelated test");
            files.push(DiscoveredFile {
                id: FileId(idx + 2),
                path,
                size_bytes: src.len() as u64,
            });
        }

        let focus: rustc_hash::FxHashSet<std::path::PathBuf> = std::iter::once(prod_a).collect();
        let streaming_config = DuplicationConfig {
            min_tokens: 15,
            min_lines: 3,
            min_corpus_size_for_shingle_filter: 4,
            tests: DuplicationTestsConfig {
                profile: TestDuplicationProfile::ReportOnly,
                ..DuplicationTestsConfig::default()
            },
            ..DuplicationConfig::default()
        };
        let full_config = DuplicationConfig {
            min_corpus_size_for_shingle_filter: usize::MAX,
            ..streaming_config.clone()
        };

        let streamed = super::super::detect_duplication(
            dir.path(),
            &files,
            &streaming_config,
            Some(&focus),
            None,
        )
        .report;
        let full =
            super::super::detect_duplication(dir.path(), &files, &full_config, Some(&focus), None)
                .report;

        assert_eq!(streamed.stats.total_files, full.stats.total_files);
        assert_eq!(streamed.stats.total_lines, full.stats.total_lines);
        assert_eq!(streamed.stats.total_tokens, full.stats.total_tokens);
        assert!(
            (streamed.stats.duplication_percentage - full.stats.duplication_percentage).abs()
                < f64::EPSILON
        );
        let streamed_test = streamed
            .test_harness_profile
            .expect("streamed test profile");
        let full_test = full.test_harness_profile.expect("full test profile");
        assert_eq!(streamed_test.stats.total_files, full_test.stats.total_files);
        assert_eq!(streamed_test.stats.total_lines, full_test.stats.total_lines);
    }
}
