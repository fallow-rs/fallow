//! The `location` of clone groups (`source`, `test` or `mixed`) and the size
//! minimum of `test` groups (`duplication.tests`).

use std::path::{Path, PathBuf};

use fallow_config::DuplicationConfig;
use fallow_types::duplication::CloneLocation;
use globset::{GlobSet, GlobSetBuilder};
use rustc_hash::FxHashMap;

use crate::duplication::DuplicationReport;

pub(super) fn add_test_patterns(builder: &mut GlobSetBuilder, config: &DuplicationConfig) {
    let mut add = |pattern: &str| {
        if let Ok(glob) = fallow_config::compile_path_glob(pattern) {
            builder.add(glob);
        }
    };
    crate::core_backend::test_file_patterns().for_each(&mut add);
    for pattern in &config.tests.patterns {
        add(pattern);
    }
}

/// Decides which files are test files: the built-in test patterns and the
/// `duplication.tests.patterns` globs.
pub(super) struct TestFileMatcher<'a> {
    root: &'a Path,
    globs: GlobSet,
}

impl<'a> TestFileMatcher<'a> {
    pub(super) fn new(root: &'a Path, config: &DuplicationConfig) -> Self {
        let mut builder = GlobSetBuilder::new();
        add_test_patterns(&mut builder, config);
        Self {
            root,
            globs: builder.build().unwrap_or_else(|_| GlobSet::empty()),
        }
    }

    /// A file outside the root is not a test file: the built-in patterns
    /// would match a `test` directory above the root.
    pub(super) fn is_test(&self, path: &Path) -> bool {
        path.strip_prefix(self.root)
            .is_ok_and(|relative| self.globs.is_match(relative))
    }
}

/// Set the `location` of each clone group of `report`.
pub(super) fn tag_locations(
    report: &mut DuplicationReport,
    root: &Path,
    config: &DuplicationConfig,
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

/// Whether `minOccurrences` and the `duplication.tests` minimums keep `group`.
pub(super) fn meets_minimums(
    group: &fallow_types::duplication::CloneGroup,
    config: &DuplicationConfig,
) -> bool {
    group.instances.len() >= config.min_occurrences && meets_test_minimums(group, config)
}

/// Whether the `duplication.tests` minimums keep `group`.
fn meets_test_minimums(
    group: &fallow_types::duplication::CloneGroup,
    config: &DuplicationConfig,
) -> bool {
    group.location != CloneLocation::Test
        || (group.token_count >= config.tests.min_tokens.unwrap_or(0)
            && group.line_count >= config.tests.min_lines.unwrap_or(0))
}

/// Drop each `test` clone group below the `duplication.tests` minimums, and
/// count the dropped groups in `stats.clone_groups_below_test_minimum`.
/// Returns whether a group was dropped.
pub(super) fn apply_test_minimums(
    report: &mut DuplicationReport,
    config: &DuplicationConfig,
) -> bool {
    let min_tokens = config.tests.min_tokens.unwrap_or(0);
    let min_lines = config.tests.min_lines.unwrap_or(0);
    if min_tokens <= config.min_tokens && min_lines <= config.min_lines {
        return false;
    }
    let before = report.clone_groups.len();
    report
        .clone_groups
        .retain(|group| meets_test_minimums(group, config));
    let hidden = before - report.clone_groups.len();
    report.stats.clone_groups_below_test_minimum = hidden;
    hidden > 0
}

#[cfg(test)]
mod tests {
    use fallow_types::duplication::{CloneGroup, CloneInstance};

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
            ..Default::default()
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
        let config = DuplicationConfig {
            tests: fallow_config::DuplicationTestsConfig {
                patterns: vec!["src/**/*.test-prop.ts".to_owned()],
                ..fallow_config::DuplicationTestsConfig::default()
            },
            ..DuplicationConfig::default()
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
            &DuplicationConfig::default(),
        );
        assert_eq!(report.clone_groups[0].location, CloneLocation::Source);
    }

    #[test]
    fn a_file_outside_the_root_is_not_a_test_file() {
        let mut report = report(vec![group(&["a.ts", "b.ts"], 60, 6)]);
        tag_locations(
            &mut report,
            Path::new("/elsewhere"),
            &DuplicationConfig::default(),
        );
        assert_eq!(report.clone_groups[0].location, CloneLocation::Source);
        let mut report = report_in_test_dir();
        tag_locations(
            &mut report,
            Path::new("/tests/project"),
            &DuplicationConfig::default(),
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
        let config = DuplicationConfig {
            tests: fallow_config::DuplicationTestsConfig {
                min_tokens: Some(100),
                min_lines: Some(10),
                ..fallow_config::DuplicationTestsConfig::default()
            },
            ..DuplicationConfig::default()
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
        let config = DuplicationConfig {
            tests: fallow_config::DuplicationTestsConfig {
                min_tokens: Some(10),
                min_lines: Some(5),
                ..fallow_config::DuplicationTestsConfig::default()
            },
            ..DuplicationConfig::default()
        };
        let mut report = report(vec![group(&["test/a.ts", "test/b.ts"], 20, 2)]);
        tag_locations(&mut report, Path::new("/project"), &config);
        assert!(!apply_test_minimums(&mut report, &config));
        assert_eq!(report.clone_groups.len(), 1);
    }
}
