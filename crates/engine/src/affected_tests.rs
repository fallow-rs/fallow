//! Advisory test selection for a diff: the test files that reach a changed
//! file through imports.
//!
//! The selection reads the same per-test reachability as the mutation plan
//! ([`fallow_graph::graph::ModuleGraph::test_entry_points_reaching`]), so a
//! test that replaces a module with `vi.mock` does not reach it. Some
//! changes can affect any test in a way that the import graph does not show,
//! for example a lockfile or a runner config. The listing then sets
//! `full_run_required`.

use std::path::{Path, PathBuf};

use fallow_graph::graph::ModuleGraph;
use fallow_output::{
    AffectedTestOutput, AffectedTestsListing, FullRunReason, FullRunReasonOutput,
    UntestedChangeOutput, UntestedChangeReason,
};
use fallow_types::discover::{EntryPoint, EntryPointSource, FileId};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::session::AnalysisSession;

/// Plugins whose test entry points are end-to-end specs. They test the app
/// through a browser or a server, so an import path to a changed file says
/// little about them.
const E2E_PLUGINS: &[&str] = &["cypress", "playwright", "webdriverio"];

/// File names of package manager lockfiles.
const LOCKFILE_NAMES: &[&str] = &[
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
];

/// File-name stems of test runner and bundler configs. A file whose name is
/// one of these stems followed by an extension is a runner config.
const RUNNER_CONFIG_STEMS: &[&str] = &[
    "vitest.config",
    "vitest.workspace",
    "vitest.projects",
    "vite.config",
    "jest.config",
    "babel.config",
];

/// Exact file names of runner configs.
const RUNNER_CONFIG_NAMES: &[&str] = &["bunfig.toml", ".babelrc", ".swcrc"];

/// Extensions of the source files that the module graph reads.
const SOURCE_EXTENSIONS: &[&str] = &[
    "js", "jsx", "mjs", "cjs", "ts", "tsx", "mts", "cts", "vue", "svelte", "astro",
];

/// The inputs of [`affected_tests_listing`].
struct AffectedTestsInput<'a> {
    /// The project root.
    root: &'a Path,
    /// The module graph of the analysis.
    graph: &'a ModuleGraph,
    /// Every entry point of the analysis, with the source that declared it.
    entry_points: &'a [EntryPoint],
    /// Absolute paths of the changed files.
    changed: &'a [PathBuf],
    /// The setup files of the test runner configs, absolute or relative to
    /// `root`, with or without an extension.
    setup_files: &'a [PathBuf],
    /// Files that hold an import that does not resolve.
    unresolved_import_files: &'a FxHashSet<PathBuf>,
    /// The test entry patterns that a test runner reads, when the plugin
    /// stage ran.
    test_includes: Option<&'a crate::core_backend::BackendTestIncludes>,
    /// The `--base` ref, as the user gave it.
    base: &'a str,
}

/// The selection of a session, with the full test list for a full run.
pub struct AffectedTests {
    /// The advisory selection.
    pub listing: AffectedTestsListing,
    /// Every test file that a test runner runs, sorted by root-relative
    /// path, when `listing.full_run_required` is true. Empty otherwise.
    pub full_run_tests: Vec<String>,
}

/// Build the advisory test selection of a session for a set of changed files.
///
/// # Errors
///
/// Returns an error when the analysis or the plugin stage fails.
pub fn affected_tests_for_session(
    session: &AnalysisSession,
    changed: &[PathBuf],
    base: &str,
) -> crate::EngineResult<AffectedTests> {
    let artifacts = session.analyze_dead_code_with_shared_artifacts(false, true)?;
    let graph = artifacts
        .graph
        .as_ref()
        .ok_or_else(|| crate::EngineError::new("affected tests require a retained module graph"))?;
    let inventory = crate::list_inventory::collect_listing_inventory(session, true)
        .map_err(|error| crate::EngineError::new(error.message()))?;
    let mut setup_files = inventory.plugins.backend().setup_files();
    setup_files.extend(crate::core_backend::bun_preload_files(session.root()));
    let test_includes = inventory.plugins.backend().test_includes();
    let unresolved_import_files: FxHashSet<PathBuf> = artifacts
        .results
        .unresolved_imports
        .iter()
        .map(|finding| finding.import.path.clone())
        .collect();
    Ok(affected_tests_listing(&AffectedTestsInput {
        root: session.root(),
        graph: graph.as_graph(),
        entry_points: inventory.entry_points.as_deref().unwrap_or_default(),
        changed,
        setup_files: &setup_files,
        unresolved_import_files: &unresolved_import_files,
        test_includes: Some(&test_includes),
        base,
    }))
}

/// Build the advisory test selection from the parts of an analysis.
#[must_use]
fn affected_tests_listing(input: &AffectedTestsInput<'_>) -> AffectedTests {
    let graph = input.graph;
    let ids_by_path: FxHashMap<&Path, FileId> = graph
        .modules()
        .iter()
        .map(|module| (module.path.as_path(), module.file_id))
        .collect();
    let sources = entry_sources(input.entry_points);
    let (runner_tests, e2e_spec_count) = runner_tests(input, &ids_by_path);

    let mut changed: Vec<&PathBuf> = input.changed.iter().collect();
    changed.sort();
    let mut full_run_reasons = Vec::new();
    let mut changed_modules: Vec<FileId> = Vec::new();
    let mut not_in_graph: Vec<&PathBuf> = Vec::new();
    for path in changed {
        if let Some(reason) = full_run_reason(input, path) {
            full_run_reasons.push(FullRunReasonOutput {
                path: relative(path, input.root),
                reason,
            });
        }
        match ids_by_path.get(path.as_path()) {
            Some(&id) => changed_modules.push(id),
            None => not_in_graph.push(path),
        }
    }

    let tests = selected_tests(input, &sources, &runner_tests, &changed_modules);

    let covered: FxHashSet<&str> = tests
        .iter()
        .flat_map(|test| test.changed_files.iter().map(String::as_str))
        .collect();
    let mut untested_changes: Vec<UntestedChangeOutput> = changed_modules
        .iter()
        .filter_map(|&id| graph.module(id))
        .map(|module| relative(&module.path, input.root))
        .filter(|path| !covered.contains(path.as_str()))
        .map(|path| UntestedChangeOutput {
            path,
            reason: UntestedChangeReason::NoTestReaches,
        })
        .chain(not_in_graph.into_iter().map(|path| UntestedChangeOutput {
            path: relative(path, input.root),
            reason: UntestedChangeReason::NotInGraph,
        }))
        .collect();
    untested_changes.sort_by(|a, b| a.path.cmp(&b.path));

    let full_run_required = !full_run_reasons.is_empty();
    let mut full_run_tests: Vec<String> = if full_run_required {
        runner_tests
            .iter()
            .filter_map(|&id| graph.module(id))
            .map(|module| relative(&module.path, input.root))
            .collect()
    } else {
        Vec::new()
    };
    full_run_tests.sort();
    AffectedTests {
        listing: AffectedTestsListing {
            base: input.base.to_string(),
            full_run_required,
            full_run_reasons,
            test_count: tests.len(),
            tests,
            untested_changes,
            e2e_spec_count,
        },
        full_run_tests,
    }
}

/// The test entry points that a test runner runs, without end-to-end specs,
/// and the number of end-to-end specs.
fn runner_tests(
    input: &AffectedTestsInput<'_>,
    ids_by_path: &FxHashMap<&Path, FileId>,
) -> (FxHashSet<FileId>, usize) {
    let graph = input.graph;
    // An E2E plugin also seeds its config file as an entry point, so only
    // its test entry points are specs.
    let e2e: FxHashSet<&Path> = input
        .entry_points
        .iter()
        .filter(|entry| is_e2e_source(&entry.source))
        .map(|entry| entry.path.as_path())
        .filter(|path| {
            ids_by_path
                .get(path)
                .is_some_and(|id| graph.test_entry_points.contains(id))
        })
        .collect();
    let runner_tests: FxHashSet<FileId> = graph
        .test_entry_points
        .iter()
        .copied()
        .filter(|&entry| {
            graph
                .module(entry)
                .is_some_and(|module| !e2e.contains(module.path.as_path()))
                && crate::mutation::runner_runs_test_entry(
                    graph,
                    input.root,
                    input.test_includes,
                    entry,
                )
        })
        .collect();
    (runner_tests, e2e.len())
}

/// The runner tests that reach a changed module, sorted by path. A changed
/// runner test selects itself.
fn selected_tests(
    input: &AffectedTestsInput<'_>,
    sources: &FxHashMap<&Path, String>,
    runner_tests: &FxHashSet<FileId>,
    changed_modules: &[FileId],
) -> Vec<AffectedTestOutput> {
    let reaching = input.graph.test_entry_points_reaching(changed_modules);
    let mut changed_by_test: FxHashMap<FileId, Vec<FileId>> = FxHashMap::default();
    for &changed_id in changed_modules {
        if runner_tests.contains(&changed_id) {
            changed_by_test
                .entry(changed_id)
                .or_default()
                .push(changed_id);
        }
        for &test in reaching.get(&changed_id).map_or(&[][..], Vec::as_slice) {
            if runner_tests.contains(&test) {
                changed_by_test.entry(test).or_default().push(changed_id);
            }
        }
    }

    let mut tests: Vec<AffectedTestOutput> = changed_by_test
        .into_iter()
        .filter_map(|(test, mut changed_ids)| {
            changed_ids.sort_unstable_by_key(|id| id.0);
            changed_ids.dedup();
            affected_test(input, sources, test, &changed_ids)
        })
        .collect();
    tests.sort_by(|a, b| a.path.cmp(&b.path));
    tests
}

/// The declaring source of each entry point path. A path with more than one
/// source keeps a plugin source over a generic one.
fn entry_sources(entry_points: &[EntryPoint]) -> FxHashMap<&Path, String> {
    let mut sources: FxHashMap<&Path, String> = FxHashMap::default();
    for entry in entry_points {
        let is_plugin = matches!(entry.source, EntryPointSource::Plugin { .. });
        sources
            .entry(entry.path.as_path())
            .and_modify(|source| {
                if is_plugin {
                    *source = entry.source.to_string();
                }
            })
            .or_insert_with(|| entry.source.to_string());
    }
    sources
}

fn is_e2e_source(source: &EntryPointSource) -> bool {
    matches!(source, EntryPointSource::Plugin { name } if E2E_PLUGINS.contains(&name.as_str()))
}

/// One row of the selection: the test, the changed files that it reaches,
/// and the shortest import chain to one of them.
fn affected_test(
    input: &AffectedTestsInput<'_>,
    sources: &FxHashMap<&Path, String>,
    test: FileId,
    changed_ids: &[FileId],
) -> Option<AffectedTestOutput> {
    let graph = input.graph;
    let module = graph.module(test)?;
    // The import chain ignores `vi.mock` masks, so it can name a route that
    // a mock replaces. The selection itself honours the masks.
    let mut chain = vec![test];
    if let Some((_, hops)) = graph.shortest_import_path_to_any(test, changed_ids) {
        chain.extend(hops.iter().map(|hop| hop.to));
    }
    let chain = chain
        .into_iter()
        .filter_map(|id| graph.module(id))
        .map(|node| relative(&node.path, input.root))
        .collect();
    let mut changed_files: Vec<String> = changed_ids
        .iter()
        .filter_map(|&id| graph.module(id))
        .map(|node| relative(&node.path, input.root))
        .collect();
    changed_files.sort();
    Some(AffectedTestOutput {
        path: relative(&module.path, input.root),
        source: sources
            .get(module.path.as_path())
            .cloned()
            .unwrap_or_else(|| EntryPointSource::TestFile.to_string()),
        changed_files,
        chain,
    })
}

/// Why a changed file requires the full suite, if it does.
fn full_run_reason(input: &AffectedTestsInput<'_>, path: &Path) -> Option<FullRunReason> {
    let name = path.file_name()?.to_str()?;
    let lower = name.to_ascii_lowercase();
    if LOCKFILE_NAMES.contains(&lower.as_str()) {
        return Some(FullRunReason::Lockfile);
    }
    if lower == "package.json" {
        return Some(FullRunReason::PackageManifest);
    }
    if lower == ".env" || lower.starts_with(".env.") {
        return Some(FullRunReason::EnvFile);
    }
    if is_runner_config_name(&lower) {
        return Some(FullRunReason::RunnerConfig);
    }
    if is_setup_file(input, path) {
        return Some(FullRunReason::SetupFile);
    }
    let is_source = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| SOURCE_EXTENSIONS.contains(&extension));
    if is_source && !path.exists() {
        return Some(FullRunReason::DeletedSource);
    }
    if input.unresolved_import_files.contains(path) {
        return Some(FullRunReason::UnresolvedImport);
    }
    None
}

fn is_runner_config_name(lower: &str) -> bool {
    if RUNNER_CONFIG_NAMES.contains(&lower) {
        return true;
    }
    if lower.starts_with("tsconfig")
        && Path::new(lower)
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
    {
        return true;
    }
    RUNNER_CONFIG_STEMS.iter().any(|stem| {
        lower
            .strip_prefix(stem)
            .is_some_and(|rest| rest.starts_with('.') && !rest[1..].contains('/'))
    })
}

/// True when `path` is a setup file of a test runner config. A setup file
/// can be listed without its extension.
fn is_setup_file(input: &AffectedTestsInput<'_>, path: &Path) -> bool {
    let without_extension = path.with_extension("");
    input.setup_files.iter().any(|setup| {
        let setup = if setup.is_absolute() {
            setup.clone()
        } else {
            input.root.join(setup)
        };
        let setup = normalize(&setup);
        setup == path || setup == without_extension || setup.with_extension("") == without_extension
    })
}

/// Remove `.` segments, so `root/./setup.ts` matches `root/setup.ts`.
fn normalize(path: &Path) -> PathBuf {
    path.components()
        .filter(|component| !matches!(component, std::path::Component::CurDir))
        .collect()
}

fn relative(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::is_runner_config_name;

    #[test]
    fn runner_config_names() {
        for name in [
            "vitest.config.ts",
            "vitest.config.mts",
            "vite.config.js",
            "jest.config.cjs",
            "vitest.workspace.ts",
            "bunfig.toml",
            "tsconfig.json",
            "tsconfig.build.json",
        ] {
            assert!(is_runner_config_name(name), "{name}");
        }
        for name in ["vitest.ts", "config.ts", "vite.configs", "tsconfig.ts"] {
            assert!(!is_runner_config_name(name), "{name}");
        }
    }
}
