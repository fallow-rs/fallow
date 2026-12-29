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

use fallow_config::WorkspaceInfo;
use fallow_graph::graph::ModuleGraph;
use fallow_output::{
    AffectedTestOutput, AffectedTestsListing, AffectedTestsWorkspace, FullRunReasonOutput,
    UntestedChangeOutput, UntestedChangeReason,
};
use fallow_types::discover::{EntryPoint, EntryPointSource, FileId};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::session::AnalysisSession;

#[path = "affected_tests_content.rs"]
mod content;

#[path = "affected_tests_support.rs"]
mod support;

use support::{ChangedFile, RunnerSupport};

/// The inputs of [`affected_tests_listing`].
struct AffectedTestsInput<'a> {
    /// The project root.
    root: &'a Path,
    /// The size limit of a source file. `None` is no limit.
    max_file_size_bytes: Option<u64>,
    /// The module graph of the analysis.
    graph: &'a ModuleGraph,
    /// Every entry point of the analysis, with the source that declared it.
    entry_points: &'a [EntryPoint],
    /// Absolute paths of the changed files.
    changed: &'a [PathBuf],
    /// The setup and preload files of the test runners, absolute or relative
    /// to `root`, with or without an extension.
    setup_files: &'a [PathBuf],
    /// The active runners and their file rules.
    plugins: &'a crate::core_backend::BackendAggregatedPluginResult,
    /// The source files that a test runner alias names as its replacement, in
    /// the same form as `setup_files`.
    test_alias_files: &'a [PathBuf],
    /// The import specifiers of each module, when the analysis kept the
    /// parsed modules.
    imports: &'a FxHashMap<FileId, Vec<String>>,
    /// Files that hold an import that does not resolve.
    unresolved_import_files: &'a FxHashSet<PathBuf>,
    /// The test entry patterns that a test runner reads, when the plugin
    /// stage ran.
    test_includes: Option<&'a crate::core_backend::BackendTestIncludes>,
    /// The `--base` ref, as the user gave it.
    base: &'a str,
    /// The workspace packages of the project.
    workspaces: &'a [WorkspaceInfo],
    /// The `--workspace` package. `None` keeps the tests of every package.
    workspace: Option<&'a WorkspaceInfo>,
}

/// The selection of a session, with the full test list for a full run.
pub struct AffectedTests {
    /// The advisory selection.
    pub listing: AffectedTestsListing,
    /// Every test file that a test runner runs, sorted by root-relative
    /// path, when `listing.full_run_required` is true. Empty otherwise.
    /// With a workspace, only the test files of that package.
    pub full_run_tests: Vec<String>,
}

/// The options of [`affected_tests_for_session`].
pub struct AffectedTestsRequest<'a> {
    /// Absolute paths of the changed files.
    pub changed: &'a [PathBuf],
    /// The `--base` ref, as the user gave it.
    pub base: &'a str,
    /// The `--workspace` package. `None` keeps the tests of every package.
    pub workspace: Option<&'a WorkspaceInfo>,
}

/// Build the advisory test selection of a session for a set of changed files.
///
/// # Errors
///
/// Returns an error when the analysis or the plugin stage fails.
pub fn affected_tests_for_session(
    session: &AnalysisSession,
    request: &AffectedTestsRequest<'_>,
) -> crate::EngineResult<AffectedTests> {
    let artifacts = session.analyze_dead_code_with_shared_artifacts(false, true)?;
    let graph = artifacts
        .graph
        .as_ref()
        .ok_or_else(|| crate::EngineError::new("affected tests require a retained module graph"))?;
    let inventory = crate::list_inventory::collect_listing_inventory(session, true)
        .map_err(|error| crate::EngineError::new(error.message()))?;
    let plugins = inventory.plugins.backend();
    let mut setup_files = plugins.setup_files();
    setup_files.extend(crate::core_backend::bun_preload_files(session.root()));
    for workspace in session.workspaces() {
        setup_files.extend(crate::core_backend::bun_preload_files(&workspace.root));
    }
    let imports: FxHashMap<FileId, Vec<String>> = artifacts
        .modules
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(|module| {
            (
                module.file_id,
                module
                    .imports
                    .iter()
                    .map(|import| import.source.clone())
                    .collect(),
            )
        })
        .collect();
    let test_includes = plugins.test_includes();
    let unresolved_import_files: FxHashSet<PathBuf> = artifacts
        .results
        .unresolved_imports
        .iter()
        .map(|finding| finding.import.path.clone())
        .collect();
    // Module paths are canonical, and a declared workspace root can be a
    // symlink. Ownership compares canonical roots.
    let canonical = |workspace: &WorkspaceInfo| WorkspaceInfo {
        root: dunce::canonicalize(&workspace.root).unwrap_or_else(|_| workspace.root.clone()),
        ..workspace.clone()
    };
    let workspaces: Vec<WorkspaceInfo> = session.workspaces().iter().map(canonical).collect();
    let selected = request.workspace.map(canonical);
    Ok(affected_tests_listing(&AffectedTestsInput {
        root: session.root(),
        max_file_size_bytes: session.config().max_file_size_bytes,
        graph: graph.as_graph(),
        entry_points: inventory.entry_points.as_deref().unwrap_or_default(),
        changed: request.changed,
        setup_files: &setup_files,
        plugins,
        test_alias_files: &plugins.test_alias_files(),
        imports: &imports,
        unresolved_import_files: &unresolved_import_files,
        test_includes: Some(&test_includes),
        base: request.base,
        workspaces: &workspaces,
        workspace: selected.as_ref(),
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
    let mut entries = runner_tests(input);
    let support = RunnerSupport::collect(input, &ids_by_path, &entries);
    let runner_tests = &mut entries.tests;
    runner_tests.retain(|id| entries.root_hooks.contains(id) || !support.covers(*id));

    // A changed file outside the root, such as a sibling package of the git
    // repository, is not part of this project.
    let mut changed: Vec<&PathBuf> = input
        .changed
        .iter()
        .filter(|path| path.starts_with(input.root))
        .collect();
    changed.sort();
    let mut full_run_reasons = Vec::new();
    let mut changed_modules: Vec<FileId> = Vec::new();
    let mut not_in_graph: Vec<&PathBuf> = Vec::new();
    for path in changed {
        let module = ids_by_path.get(path.as_path()).copied();
        let changed_file = ChangedFile {
            path,
            module,
            unresolved_import: input.unresolved_import_files.contains(path.as_path()),
        };
        if let Some(reason) = support::full_run_reason(input, &support, &changed_file) {
            full_run_reasons.push(FullRunReasonOutput {
                path: relative(path, input.root),
                reason,
            });
        }
        match module {
            Some(id) => changed_modules.push(id),
            None => not_in_graph.push(path),
        }
    }

    let mut tests = selected_tests(input, &sources, runner_tests, &changed_modules);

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
    // The workspace filter applies after the coverage check: a change that
    // only the tests of another package reach is still tested.
    if input.workspace.is_some() {
        tests.retain(|test| in_selected_workspace(input, &input.root.join(&test.path)));
    }

    let full_run_required = !full_run_reasons.is_empty();
    let mut full_run_tests: Vec<String> = if full_run_required {
        runner_tests
            .iter()
            .filter_map(|&id| graph.module(id))
            .filter(|module| in_selected_workspace(input, &module.path))
            .map(|module| relative(&module.path, input.root))
            .collect()
    } else {
        Vec::new()
    };
    full_run_tests.sort();
    AffectedTests {
        listing: AffectedTestsListing {
            base: input.base.to_string(),
            workspace: input.workspace.map(|workspace| AffectedTestsWorkspace {
                name: workspace.name.clone(),
                path: relative(&workspace.root, input.root),
            }),
            full_run_required,
            full_run_reasons,
            test_count: tests.len(),
            tests,
            untested_changes,
            e2e_spec_count: entries.e2e_spec_count,
        },
        full_run_tests,
    }
}

#[derive(Default)]
struct RunnerEntries {
    tests: FxHashSet<FileId>,
    root_hooks: FxHashSet<FileId>,
    excluded: FxHashSet<FileId>,
    e2e_spec_count: usize,
}

/// Collect the unit tests before the listing removes setup files and their imports.
/// Count end-to-end tests separately.
fn runner_tests(input: &AffectedTestsInput<'_>) -> RunnerEntries {
    let graph = input.graph;
    let mut entries_by_path: FxHashMap<&Path, Vec<&EntryPoint>> = FxHashMap::default();
    for entry in input.entry_points {
        entries_by_path
            .entry(entry.path.as_path())
            .or_default()
            .push(entry);
    }
    let mut entries = RunnerEntries::default();
    let mut registrations = FxHashMap::default();
    for &entry in &graph.test_entry_points {
        let Some(module) = graph.module(entry) else {
            continue;
        };
        let declared = entries_by_path
            .get(module.path.as_path())
            .map_or(&[][..], Vec::as_slice);
        if support::is_e2e_spec(
            declared,
            &module.path,
            input.imports.get(&entry).map(Vec::as_slice),
        ) {
            entries.e2e_spec_count += 1;
            continue;
        }
        if !crate::runner_entry::runner_runs_test_entry(
            graph,
            input.root,
            input.test_includes,
            entry,
        ) {
            continue;
        }
        let role = entry_role(input, &module.path, declared);
        match role {
            EntryRole::Marked => {
                entries.tests.insert(entry);
                continue;
            }
            EntryRole::Excluded => {
                entries.excluded.insert(entry);
                continue;
            }
            EntryRole::Unmarked | EntryRole::Mocha | EntryRole::MochaExports => {}
        }
        let facts = content::read(input, &module.path, role == EntryRole::MochaExports);
        if facts.root_hook && matches!(role, EntryRole::Mocha | EntryRole::MochaExports) {
            entries.root_hooks.insert(entry);
        }
        registrations.insert(entry, facts);
    }
    entries
        .tests
        .extend(content::test_files(graph, &registrations));
    entries
}

#[derive(PartialEq)]
enum EntryRole {
    Marked,
    Unmarked,
    Mocha,
    MochaExports,
    Excluded,
}

fn entry_role(input: &AffectedTestsInput<'_>, path: &Path, declared: &[&EntryPoint]) -> EntryRole {
    let mocha = input.plugins.mocha_files();
    let ordered = mocha
        .iter()
        .any(|files| files.ordered.iter().any(|file| file == path));
    if !ordered && support::has_test_marker(path) {
        return EntryRole::Marked;
    }
    let is_mocha = |entry: &&EntryPoint| matches!(&entry.source, EntryPointSource::Plugin { name } if name == "mocha");
    if !ordered && !declared.iter().any(is_mocha) && !mocha_script(input, path, declared) {
        return if declared.iter().any(|entry| support::is_runner_entry(entry)) {
            EntryRole::Unmarked
        } else {
            EntryRole::Marked
        };
    }
    // A Mocha config cannot exclude a file that another runner selects.
    let mut role = None;
    for files in mocha {
        match files.selects(path) {
            Some(true) if files.exports => return EntryRole::MochaExports,
            Some(true) => role = Some(EntryRole::Mocha),
            Some(false) if role.is_none() && declared.iter().all(is_mocha) => {
                role = Some(EntryRole::Excluded);
            }
            _ => {}
        }
    }
    role.unwrap_or(EntryRole::Mocha)
}

/// A script can select a test outside the default test directory.
fn mocha_script(input: &AffectedTestsInput<'_>, path: &Path, declared: &[&EntryPoint]) -> bool {
    if !declared.iter().any(|entry| {
        matches!(&entry.source,
            EntryPointSource::Plugin { name } if name == "scripts" || name == "script-tests"
        )
    }) {
        return false;
    }
    let package = owning_workspace(input.workspaces, path).map_or_else(String::new, |workspace| {
        relative(&workspace.root, input.root)
    });
    input.plugins.mocha_in_package(&package)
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
    let masks = input.graph.test_entry_point_masks();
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
            let blocked: FxHashSet<FileId> = masks
                .get(&test)
                .map_or_default(|targets| targets.iter().copied().collect());
            affected_test(input, sources, test, &changed_ids, &blocked)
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

/// One row of the selection: the test, the changed files that it reaches,
/// and the shortest import chain to one of them.
fn affected_test(
    input: &AffectedTestsInput<'_>,
    sources: &FxHashMap<&Path, String>,
    test: FileId,
    changed_ids: &[FileId],
    blocked: &FxHashSet<FileId>,
) -> Option<AffectedTestOutput> {
    let graph = input.graph;
    let module = graph.module(test)?;
    // The chain never enters a module that the test replaces with a mock,
    // the same rule as the selection.
    let targets: FxHashSet<FileId> = changed_ids.iter().copied().collect();
    let mut chain = vec![test];
    if let Some((_, hops)) = graph.shortest_import_path_to_any(test, &targets, blocked) {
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
        workspace: owning_workspace(input.workspaces, &module.path)
            .map(|workspace| workspace.name.clone()),
        source: sources
            .get(module.path.as_path())
            .cloned()
            .unwrap_or_else(|| EntryPointSource::TestFile.to_string()),
        changed_files,
        chain,
    })
}

/// The workspace package with the deepest root that holds `path`. A
/// package nested in another package owns its own files.
fn owning_workspace<'a>(workspaces: &'a [WorkspaceInfo], path: &Path) -> Option<&'a WorkspaceInfo> {
    workspaces
        .iter()
        .filter(|workspace| path.starts_with(&workspace.root))
        .max_by_key(|workspace| workspace.root.components().count())
}

/// Whether the `--workspace` package owns `path`. True for every path
/// without a selected package.
fn in_selected_workspace(input: &AffectedTestsInput<'_>, path: &Path) -> bool {
    input.workspace.is_none_or(|workspace| {
        owning_workspace(input.workspaces, path).is_some_and(|owner| owner.root == workspace.root)
    })
}

/// The root-relative path with `/` separators. A backslash in a file name
/// on Unix stays, because it is part of the name.
fn relative(path: &Path, root: &Path) -> String {
    let Ok(relative) = path.strip_prefix(root) else {
        return path.to_string_lossy().into_owned();
    };
    let segments: Vec<String> = relative
        .components()
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .collect();
    segments.join("/")
}
