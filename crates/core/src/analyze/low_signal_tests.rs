//! Report low-signal tests in test-side files (issue #6089).

use std::collections::VecDeque;
use std::path::Path;

use fallow_config::{ResolvedConfig, Severity};
use fallow_types::extract::{ModuleInfo, TestSignalFacts};
use fallow_types::output_dead_code::LowSignalTestFinding;
use fallow_types::results::{LowSignalTest, LowSignalTestCategory, LowSignalTestId};
use globset::{GlobSet, GlobSetBuilder};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::discover::FileId;
use crate::graph::{ModuleGraph, ModuleNode};
use crate::resolve::{ResolveResult, ResolvedModule};
use crate::suppress::Rule;
use crate::test_side::TestSideMatcher;

use super::DeadCodeDetectorInput;

/// The enabled categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CategorySet(u16);

impl CategorySet {
    /// Enable all default categories (every category except opt-in
    /// `unguarded-assertion-loop`).
    #[must_use]
    const fn default_enabled() -> Self {
        Self(0b0000_0000_1111_1111)
    }

    /// The categories of a project that neither sets nor selects the rule:
    /// the ones where a finding is almost always a defect of the test.
    #[must_use]
    const fn on_by_default() -> Self {
        Self(
            Self::bit(LowSignalTestCategory::EmptyTestBody)
                | Self::bit(LowSignalTestCategory::DiscardedTestResult)
                | Self::bit(LowSignalTestCategory::DuplicateTableCase),
        )
    }

    /// Empty category set.
    #[must_use]
    const fn empty() -> Self {
        Self(0)
    }

    /// Add a category to the set.
    fn insert(&mut self, category: LowSignalTestCategory) {
        self.0 |= Self::bit(category);
    }

    /// Return true when `category` is enabled.
    #[must_use]
    const fn contains(self, category: LowSignalTestCategory) -> bool {
        (self.0 & Self::bit(category)) != 0
    }

    /// Return true when no category is enabled.
    #[must_use]
    const fn is_empty(self) -> bool {
        self.0 == 0
    }

    const fn bit(category: LowSignalTestCategory) -> u16 {
        match category {
            LowSignalTestCategory::Smoke => 1 << 0,
            LowSignalTestCategory::MockCallMirror => 1 << 1,
            LowSignalTestCategory::RealTimerWait => 1 << 2,
            LowSignalTestCategory::WallClockPerf => 1 << 3,
            LowSignalTestCategory::DuplicateTableCase => 1 << 4,
            LowSignalTestCategory::EmptyTestBody => 1 << 5,
            LowSignalTestCategory::DiscardedTestResult => 1 << 6,
            LowSignalTestCategory::NoProductionReach => 1 << 7,
            LowSignalTestCategory::UnguardedAssertionLoop => 1 << 8,
        }
    }
}

/// Run the `low-signal-test` detector across test files.
///
/// The parse collects the per-test facts, and only for a run whose config
/// reads them. So the detector reads no file.
pub(super) fn run_low_signal_test_detector(
    input: DeadCodeDetectorInput<'_>,
) -> Vec<LowSignalTestFinding> {
    let config = input.config;
    if !config.reads_test_signals() {
        return Vec::new();
    }

    let listed = listed_categories(config);
    let facts_by_file: FxHashMap<FileId, &TestSignalFacts> = input
        .modules
        .iter()
        .filter_map(|module| Some((module.file_id, module.test_signals.as_deref()?)))
        .collect();
    if listed.is_some_and(CategorySet::is_empty) || facts_by_file.is_empty() {
        return Vec::new();
    }

    let kept_files = compute_kept_files(input.graph, config);
    let test_matcher = TestSideMatcher::with_support_reach(config, input.graph);
    let reaches_production = if config.low_signal_no_production_reach_enabled() {
        compute_production_reaching_files(input.graph, &test_matcher)
    } else {
        None
    };
    let exempt_reach_files = if reaches_production.is_some() {
        compute_production_reach_exempt_files(input.resolved_modules, input.modules, input.graph)
    } else {
        FxHashSet::default()
    };

    let mut findings = Vec::new();
    for module in input.graph.modules() {
        let Some(&facts) = facts_by_file.get(&module.file_id) else {
            continue;
        };
        if !test_matcher.is_test_side(module)
            || !is_js_or_ts_file(&module.path)
            || kept_files.contains(&module.file_id)
        {
            continue;
        }
        let Some(categories) = categories_for_path(config, listed, &module.path) else {
            continue;
        };
        let missing_production_reach = categories
            .contains(LowSignalTestCategory::NoProductionReach)
            && !facts.has_opaque_load
            && !facts.has_type_assertions
            && reaches_production.as_ref().is_some_and(|reaches| {
                !reaches.contains(&module.file_id)
                    && !exempt_reach_files.contains(&module.file_id)
                    && !is_excluded_from_production_reach_check(&config.root, &module.path)
            });
        collect_file_findings(
            &input,
            module,
            facts,
            categories,
            missing_production_reach,
            &mut findings,
        );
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

fn collect_file_findings(
    input: &DeadCodeDetectorInput<'_>,
    module: &ModuleNode,
    facts: &TestSignalFacts,
    categories: CategorySet,
    missing_production_reach: bool,
    findings: &mut Vec<LowSignalTestFinding>,
) {
    let config = input.config;
    let (file_id, path) = (module.file_id, module.path.as_path());
    for signal in &facts.signals {
        if !signal.is_reported(|category| categories.contains(category))
            || input
                .suppressions
                .is_suppressed(file_id, signal.line, Rule::LowSignalTest)
        {
            continue;
        }
        let test_id = signal
            .test_name
            .as_ref()
            .zip(test_id_file(&config.root, path))
            .map(|(name, file)| LowSignalTestId {
                id: format!("{file}::{}", name.name),
                exact: name.exact,
            });
        findings.push(LowSignalTestFinding::with_actions(LowSignalTest {
            path: path.to_path_buf(),
            line: signal.line,
            col: signal.col,
            category: signal.category,
            evidence: signal.evidence.clone(),
            title_path: signal.title_path.clone(),
            test_id,
            table_row: signal.table_row,
        }));
    }

    if missing_production_reach
        && let Some((line, col)) = facts.first_active_test
        && !input
            .suppressions
            .is_suppressed(file_id, line, Rule::LowSignalTest)
    {
        findings.push(LowSignalTestFinding::with_actions(LowSignalTest {
            path: path.to_path_buf(),
            line,
            col,
            category: LowSignalTestCategory::NoProductionReach,
            evidence: "test file reaches no production modules".to_string(),
            title_path: Vec::new(),
            test_id: None,
            table_row: None,
        }));
    }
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

/// The categories that `lowSignalTests.categories` lists.
fn listed_categories(config: &ResolvedConfig) -> Option<CategorySet> {
    let list = config.low_signal_tests.categories.as_ref()?;
    let mut set = CategorySet::empty();
    for raw in list {
        if let Some(cat) = LowSignalTestCategory::parse(raw) {
            set.insert(cat);
        }
    }
    Some(set)
}

/// The categories that run on `path`, or `None` when the rule is off there.
fn categories_for_path(
    config: &ResolvedConfig,
    listed: Option<CategorySet>,
    path: &Path,
) -> Option<CategorySet> {
    let rules = config.resolve_rules_for_path(path);
    if rules.low_signal_tests == Severity::Off {
        return None;
    }
    Some(listed.unwrap_or_else(|| {
        if rules.low_signal_tests_configured {
            CategorySet::default_enabled()
        } else {
            CategorySet::on_by_default()
        }
    }))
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

/// Return all files whose transitive runtime import graph reaches at least
/// one production module. Returns `None` when the graph has no production
/// modules at all, so test-only repositories are skipped.
fn compute_production_reaching_files(
    graph: &ModuleGraph,
    test_matcher: &TestSideMatcher,
) -> Option<FxHashSet<FileId>> {
    let mut reached = FxHashSet::default();
    let mut queue = VecDeque::new();
    for module in graph.modules() {
        let is_production = !test_matcher.is_test_side_path(module)
            && (module.is_runtime_reachable() || !is_test_support_file_name(&module.path));
        if is_production && reached.insert(module.file_id) {
            queue.push_back(module.file_id);
        }
    }
    if reached.is_empty() {
        return None;
    }
    while let Some(target) = queue.pop_front() {
        for importer in graph.test_reach_importers_of(target) {
            if reached.insert(importer) {
                queue.push_back(importer);
            }
        }
    }
    Some(reached)
}

/// Names of test helper, setup, and mock files that live alongside source
/// files when they are not reachable from runtime entry points.
fn is_test_support_file_name(path: &Path) -> bool {
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    let lower = stem.to_ascii_lowercase();
    lower.contains("test-helper")
        || lower.contains("test_helper")
        || lower.contains("testhelper")
        || lower.contains("test-util")
        || lower.contains("test_util")
        || lower.contains("testutil")
        || lower.contains("test-setup")
        || lower.contains("test_setup")
        || lower.contains("setuptests")
        || lower.contains("setup-tests")
        || lower.contains("setup_tests")
        || Path::new(&lower)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("mock") || ext.eq_ignore_ascii_case("stub"))
}

/// Return files that directly or transitively have an unresolved runtime
/// import or re-export, a dynamic import pattern, an opaque load
/// (`import(expr)`), or an external test harness import (`@playwright/test`,
/// `node:child_process`, `child_process`), so `no-production-reach` abstains
/// when production reach cannot be proven absent.
///
/// `function_contracts.opaque_loads` records loads whose value is used
/// (including transitively through helpers). Discarded bare `import(expr)` or
/// `require(expr)` calls in the test file itself are caught via
/// `TestSignalFacts::has_opaque_load`; a discarded bare opaque load inside a
/// separate helper file is not tracked, because `function_contracts` has no
/// entry for it.
fn compute_production_reach_exempt_files(
    resolved_modules: &[ResolvedModule],
    modules: &[ModuleInfo],
    graph: &ModuleGraph,
) -> FxHashSet<FileId> {
    let mut exempt = FxHashSet::default();
    let mut queue = VecDeque::new();
    for module in modules {
        if module
            .function_contracts
            .as_ref()
            .is_some_and(|fc| !fc.opaque_loads.is_empty())
            && exempt.insert(module.file_id)
        {
            queue.push_back(module.file_id);
        }
    }
    for module in resolved_modules {
        if module_exempts_production_reach(module) && exempt.insert(module.file_id) {
            queue.push_back(module.file_id);
        }
    }
    while let Some(target) = queue.pop_front() {
        for importer in graph.test_reach_importers_of(target) {
            if exempt.insert(importer) {
                queue.push_back(importer);
            }
        }
    }
    exempt
}

fn module_exempts_production_reach(module: &ResolvedModule) -> bool {
    if !module.resolved_dynamic_patterns.is_empty() {
        return true;
    }
    let runtime_import_exempt = module
        .resolved_imports
        .iter()
        .chain(module.resolved_dynamic_imports.iter())
        .any(|imp| {
            !imp.info.is_type_only
                && (matches!(imp.target, ResolveResult::Unresolvable(_))
                    || is_external_harness_source(&imp.info.source))
        });
    if runtime_import_exempt {
        return true;
    }
    module.re_exports.iter().any(|re| {
        !re.info.is_type_only
            && (matches!(re.target, ResolveResult::Unresolvable(_))
                || is_external_harness_source(&re.info.source))
    })
}

fn is_external_harness_source(source: &str) -> bool {
    source == "@playwright/test"
        || source.starts_with("@playwright/test/")
        || source == "playwright"
        || source.starts_with("playwright/")
        || matches!(source, "node:child_process" | "child_process")
}

/// Exclude type-only test files and E2E/browser test files from
/// `no-production-reach`. Type tests legitimately use only `import type`, and
/// E2E tests often exercise a running application over HTTP without importing
/// source modules.
fn is_excluded_from_production_reach_check(root: &Path, path: &Path) -> bool {
    let relative = path.strip_prefix(root).unwrap_or(path);
    let file_name = relative
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    if file_name.contains(".test-d.")
        || file_name.contains(".spec-d.")
        || file_name.contains(".e2e.")
        || file_name.contains(".e2e-spec.")
    {
        return true;
    }
    relative.components().any(|component| {
        matches!(
            component.as_os_str().to_str(),
            Some("test-d" | "e2e" | "cypress" | "playwright")
        )
    })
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

    #[test]
    fn playwright_and_expect_type_of_exempt_from_no_production_reach() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"app","private":true,"type":"module","main":"index.js","devDependencies":{"vitest":"4","playwright":"1"}}"#,
        )
        .expect("write package.json");
        std::fs::write(root.join("index.js"), "export const read = () => [];\n")
            .expect("write index.js");
        std::fs::write(root.join("types.ts"), "export type T = number;\n").expect("write types.ts");
        std::fs::write(
            root.join("browser.test.ts"),
            "import { it, expect } from 'vitest';\nimport { chromium } from 'playwright';\nit('browser', async () => { const b = await chromium.launch(); expect(b).toBe(b); });\n",
        )
        .expect("write browser.test.ts");
        std::fs::write(
            root.join("types.test.ts"),
            "import { it, expectTypeOf } from 'vitest';\nimport type { T } from './types';\nit('types', () => { expectTypeOf<T>().toEqualTypeOf<number>(); });\n",
        )
        .expect("write types.test.ts");

        let mut fallow_config = fallow_config::FallowConfig::default();
        fallow_config.rules.low_signal_tests = fallow_config::Severity::Warn;
        let config = fallow_config.resolve(
            root.to_path_buf(),
            fallow_config::OutputFormat::Human,
            2,
            true,
            false,
            None,
        );
        let results = crate::test_config::analyze(config);
        let no_reach: Vec<String> = results
            .low_signal_tests
            .iter()
            .filter(|f| f.test.category == super::LowSignalTestCategory::NoProductionReach)
            .map(|f| {
                f.test
                    .path
                    .strip_prefix(root)
                    .unwrap_or(&f.test.path)
                    .to_string_lossy()
                    .to_string()
            })
            .collect();
        assert!(
            no_reach.is_empty(),
            "playwright and expectTypeOf tests must not trigger no-production-reach: {no_reach:?}"
        );
    }
}
