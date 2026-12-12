//! Report low-signal tests in test-side files (issue #6089).

use std::collections::VecDeque;
use std::path::Path;

use fallow_config::{ResolvedConfig, Severity};
use fallow_types::output_dead_code::LowSignalTestFinding;
use fallow_types::results::{LowSignalTest, LowSignalTestCategory, LowSignalTestId};
use globset::{GlobSet, GlobSetBuilder};
use rayon::prelude::*;
use rustc_hash::FxHashSet;

use crate::discover::FileId;
use crate::graph::ModuleGraph;
use crate::suppress::IssueKind;
use crate::test_side::TestSideMatcher;

use super::DeadCodeDetectorInput;
use super::low_signal_test_classifier::{CategorySet, RawLowSignalTest, classify};

/// Run the `low-signal-test` detector across test files.
///
/// Does no file reads or parsing when the rule is `off` for every path or when
/// running in production mode.
pub(super) fn run_low_signal_test_detector(
    input: DeadCodeDetectorInput<'_>,
) -> Vec<LowSignalTestFinding> {
    let config = input.config;
    if config.production {
        return Vec::new();
    }
    if config.rules.low_signal_tests == Severity::Off
        && !config.overrides.iter().any(|override_config| {
            override_config
                .rules
                .low_signal_tests
                .is_some_and(|severity| severity != Severity::Off)
        })
    {
        return Vec::new();
    }

    let categories = resolve_categories(config);
    if categories.is_empty() {
        return Vec::new();
    }

    let kept_files = compute_kept_files(input.graph, config);
    let test_matcher = TestSideMatcher::with_support_reach(config, input.graph);

    let candidate_files: Vec<(FileId, &Path)> = input
        .graph
        .modules()
        .iter()
        .filter(|module| {
            test_matcher.is_test_side(module)
                && is_js_or_ts_file(&module.path)
                && !kept_files.contains(&module.file_id)
                && is_enabled_for_path(config, &module.path)
        })
        .map(|module| (module.file_id, module.path.as_path()))
        .collect();

    let per_file: Vec<(FileId, &Path, Vec<RawLowSignalTest>)> = candidate_files
        .into_par_iter()
        .filter_map(|(file_id, path)| {
            let source = std::fs::read_to_string(path).ok()?;
            let raw = classify(&source, path, categories);
            if raw.is_empty() {
                None
            } else {
                Some((file_id, path, raw))
            }
        })
        .collect();

    let mut findings = Vec::new();
    for (file_id, path, raw_list) in per_file {
        for raw in raw_list {
            if input
                .suppressions
                .is_suppressed(file_id, raw.line, IssueKind::LowSignalTest)
            {
                continue;
            }
            let test_id =
                raw.test_name
                    .zip(test_id_file(&config.root, path))
                    .map(|(name, file)| LowSignalTestId {
                        id: format!("{file}::{}", name.name),
                        exact: name.exact,
                    });
            findings.push(LowSignalTestFinding::with_actions(LowSignalTest {
                path: path.to_path_buf(),
                line: raw.line,
                col: raw.col,
                category: raw.category,
                evidence: raw.evidence,
                title_path: raw.title_path,
                test_id,
                table_row: raw.table_row,
            }));
        }
    }

    findings.sort_by(|a, b| {
        (
            &a.test.path,
            a.test.line,
            a.test.col,
            a.test.category,
            &a.test.evidence,
        )
            .cmp(&(
                &b.test.path,
                b.test.line,
                b.test.col,
                b.test.category,
                &b.test.evidence,
            ))
    });
    findings
}

/// The file part of a test ID: the path relative to the project root, with
/// its components joined by `/`, as the mutation runner companion writes it.
/// `None` for a file outside the root.
fn test_id_file(root: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(root).ok()?;
    let parts: Vec<_> = relative
        .components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect();
    Some(parts.join("/"))
}

fn resolve_categories(config: &ResolvedConfig) -> CategorySet {
    let Some(list) = &config.low_signal_tests.categories else {
        return CategorySet::all();
    };
    let mut set = CategorySet::empty();
    for raw in list {
        if let Some(cat) = LowSignalTestCategory::parse(raw) {
            set.insert(cat);
        }
    }
    set
}

fn is_enabled_for_path(config: &ResolvedConfig, path: &Path) -> bool {
    config.resolve_rules_for_path(path).low_signal_tests != Severity::Off
}

fn is_js_or_ts_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext,
                "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs"
            )
        })
}

/// Return all files whose static import reach includes a file matching any
/// `lowSignalTests.keep` glob. Empty when `keep` is empty. The reach follows
/// the edges that run code in a test, so a type-only import does not count.
fn compute_kept_files(graph: &ModuleGraph, config: &ResolvedConfig) -> FxHashSet<FileId> {
    if config.low_signal_tests.keep.is_empty() {
        return FxHashSet::default();
    }
    let Some(keep_set) = build_glob_set(&config.low_signal_tests.keep) else {
        return FxHashSet::default();
    };

    let mut kept = FxHashSet::default();
    let mut queue = VecDeque::new();
    for module in graph.modules() {
        let relative = module
            .path
            .strip_prefix(&config.root)
            .unwrap_or(&module.path);
        if keep_set.is_match(relative) && kept.insert(module.file_id) {
            queue.push_back(module.file_id);
        }
    }

    while let Some(target) = queue.pop_front() {
        for importer in graph.test_reach_importers_of(target) {
            if kept.insert(importer) {
                queue.push_back(importer);
            }
        }
    }

    kept
}

fn build_glob_set(patterns: &[String]) -> Option<GlobSet> {
    let mut builder = GlobSetBuilder::new();
    for pattern in patterns {
        let normalized = pattern.trim_start_matches("./");
        if let Ok(glob) = fallow_config::compile_path_glob(normalized) {
            builder.add(glob);
        }
    }
    builder.build().ok()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::test_id_file;

    #[test]
    fn the_file_part_is_relative_to_the_root() {
        assert_eq!(
            test_id_file(Path::new("/repo"), Path::new("/repo/src/a.test.ts")).as_deref(),
            Some("src/a.test.ts")
        );
        assert_eq!(
            test_id_file(Path::new("/repo"), Path::new("/shared/a.test.ts")),
            None
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_backslash_in_a_unix_file_name_stays() {
        assert_eq!(
            test_id_file(Path::new("/repo"), Path::new("/repo/odd\\name.test.ts")).as_deref(),
            Some("odd\\name.test.ts")
        );
    }
}
