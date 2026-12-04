//! The `location` of clone groups (`source`, `test` or `mixed`) and the size
//! minimum of `test` groups (`duplicates.tests`).

use std::path::{Path, PathBuf};

use fallow_config::DuplicatesConfig;
use fallow_types::duplicates::CloneLocation;
use globset::{GlobSet, GlobSetBuilder};
use rustc_hash::FxHashMap;

use crate::duplicates::DuplicationReport;

/// Decides which files are test files: the built-in test patterns and the
/// `duplicates.tests.patterns` globs.
struct TestFileMatcher<'a> {
    root: &'a Path,
    globs: GlobSet,
}

impl<'a> TestFileMatcher<'a> {
    fn new(root: &'a Path, config: &DuplicatesConfig) -> Self {
        let mut builder = GlobSetBuilder::new();
        // Config load validates the user patterns, and a unit test of
        // fallow-core compiles each built-in pattern.
        let mut add = |pattern: &str| {
            if let Ok(glob) = fallow_config::compile_path_glob(pattern) {
                builder.add(glob);
            }
        };
        crate::core_backend::test_file_patterns().for_each(&mut add);
        config
            .tests
            .patterns
            .iter()
            .for_each(|pattern| add(pattern));
        Self {
            root,
            globs: builder.build().unwrap_or_else(|_| GlobSet::empty()),
        }
    }

    /// A file outside the root is not a test file: the built-in patterns
    /// would match a `test` directory above the root.
    fn is_test(&self, path: &Path) -> bool {
        path.strip_prefix(self.root)
            .is_ok_and(|relative| self.globs.is_match(relative))
    }
}

/// Set the `location` of each clone group of `report`.
pub(super) fn tag_locations(
    report: &mut DuplicationReport,
    root: &Path,
    config: &DuplicatesConfig,
) {
    if report.clone_groups.is_empty() {
        return;
    }
    let matcher = TestFileMatcher::new(root, config);
    let mut is_test_by_file: FxHashMap<PathBuf, bool> = FxHashMap::default();
    for group in &mut report.clone_groups {
        let location = CloneLocation::from_test_states(group.instances.iter().map(|instance| {
            if let Some(&is_test) = is_test_by_file.get(&instance.file) {
                return is_test;
            }
            let is_test = matcher.is_test(&instance.file);
            is_test_by_file.insert(instance.file.clone(), is_test);
            is_test
        }));
        group.location = location;
    }
}

/// Drop each `test` clone group below the `duplicates.tests` minimums, and
/// count the dropped groups in `stats.clone_groups_below_test_minimum`.
/// Returns whether a group was dropped.
pub(super) fn apply_test_minimums(
    report: &mut DuplicationReport,
    config: &DuplicatesConfig,
) -> bool {
    let min_tokens = config.tests.min_tokens.unwrap_or(0);
    let min_lines = config.tests.min_lines.unwrap_or(0);
    if min_tokens <= config.min_tokens && min_lines <= config.min_lines {
        return false;
    }
    let before = report.clone_groups.len();
    report.clone_groups.retain(|group| {
        group.location != CloneLocation::Test
            || (group.token_count >= min_tokens && group.line_count >= min_lines)
    });
    let hidden = before - report.clone_groups.len();
    report.stats.clone_groups_below_test_minimum = hidden;
    hidden > 0
}

#[cfg(test)]
mod tests {
    use fallow_types::duplicates::{CloneGroup, CloneInstance};

    use super::*;

    fn group(files: &[&str], token_count: usize, line_count: usize) -> CloneGroup {
        CloneGroup {
            instances: files
                .iter()
                .map(|file| CloneInstance {
                    file: PathBuf::from("/project").join(file),
                    start_line: 1,
                    end_line: line_count,
                    ..CloneInstance::default()
                })
                .collect(),
            token_count,
            line_count,
            similarity: None,
            location: CloneLocation::Source,
        }
    }

    fn report(groups: Vec<CloneGroup>) -> DuplicationReport {
        DuplicationReport {
            clone_groups: groups,
            ..DuplicationReport::default()
        }
    }

    #[test]
    fn tags_source_test_and_mixed_groups() {
        let config = DuplicatesConfig {
            tests: fallow_config::DuplicatesTestsConfig {
                patterns: vec!["src/**/*.test-prop.ts".to_owned()],
                ..fallow_config::DuplicatesTestsConfig::default()
            },
            ..DuplicatesConfig::default()
        };
        let mut report = report(vec![
            group(&["src/a.ts", "src/b.ts"], 60, 6),
            group(&["test/a.ts", "src/drop.test-prop.ts"], 60, 6),
            group(&["src/a.ts", "tests/b.ts"], 60, 6),
        ]);
        tag_locations(&mut report, Path::new("/project"), &config);
        let locations = report
            .clone_groups
            .iter()
            .map(|group| group.location)
            .collect::<Vec<_>>();
        assert_eq!(
            locations,
            [
                CloneLocation::Source,
                CloneLocation::Test,
                CloneLocation::Mixed
            ]
        );
    }

    #[test]
    fn a_test_pattern_is_relative_to_the_root() {
        let mut report = report(vec![group(&["src/a.ts", "src/b.ts"], 60, 6)]);
        tag_locations(
            &mut report,
            Path::new("/project/src"),
            &DuplicatesConfig::default(),
        );
        assert_eq!(report.clone_groups[0].location, CloneLocation::Source);
    }

    #[test]
    fn a_file_outside_the_root_is_not_a_test_file() {
        let mut report = report(vec![group(&["a.ts", "b.ts"], 60, 6)]);
        tag_locations(
            &mut report,
            Path::new("/elsewhere"),
            &DuplicatesConfig::default(),
        );
        assert_eq!(report.clone_groups[0].location, CloneLocation::Source);
        let mut report = report_in_test_dir();
        tag_locations(
            &mut report,
            Path::new("/tests/project"),
            &DuplicatesConfig::default(),
        );
        assert_eq!(report.clone_groups[0].location, CloneLocation::Source);
    }

    fn report_in_test_dir() -> DuplicationReport {
        let mut group = group(&["a.ts", "b.ts"], 60, 6);
        for instance in &mut group.instances {
            instance.file =
                PathBuf::from("/tests/elsewhere").join(instance.file.file_name().unwrap());
        }
        report(vec![group])
    }

    #[test]
    fn test_minimums_drop_only_small_test_groups() {
        let config = DuplicatesConfig {
            tests: fallow_config::DuplicatesTestsConfig {
                min_tokens: Some(100),
                min_lines: Some(10),
                ..fallow_config::DuplicatesTestsConfig::default()
            },
            ..DuplicatesConfig::default()
        };
        let mut report = report(vec![
            group(&["src/a.ts", "src/b.ts"], 60, 6),
            group(&["test/a.ts", "test/b.ts"], 60, 6),
            group(&["test/c.ts", "test/d.ts"], 120, 6),
            group(&["test/e.ts", "test/f.ts"], 120, 12),
            group(&["src/c.ts", "test/g.ts"], 60, 6),
        ]);
        tag_locations(&mut report, Path::new("/project"), &config);
        assert!(apply_test_minimums(&mut report, &config));
        assert_eq!(report.stats.clone_groups_below_test_minimum, 2);
        let kept = report
            .clone_groups
            .iter()
            .map(|group| group.instances[0].file.clone())
            .collect::<Vec<_>>();
        assert_eq!(
            kept,
            [
                PathBuf::from("/project/src/a.ts"),
                PathBuf::from("/project/test/e.ts"),
                PathBuf::from("/project/src/c.ts"),
            ]
        );
    }

    #[test]
    fn test_minimums_at_or_below_the_global_minimums_drop_nothing() {
        let config = DuplicatesConfig {
            tests: fallow_config::DuplicatesTestsConfig {
                min_tokens: Some(10),
                min_lines: Some(5),
                ..fallow_config::DuplicatesTestsConfig::default()
            },
            ..DuplicatesConfig::default()
        };
        let mut report = report(vec![group(&["test/a.ts", "test/b.ts"], 20, 2)]);
        tag_locations(&mut report, Path::new("/project"), &config);
        assert!(!apply_test_minimums(&mut report, &config));
        assert_eq!(report.clone_groups.len(), 1);
    }
}
