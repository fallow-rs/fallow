//! Path filters of GitHub Actions workflows that miss files which the
//! filtered code imports (`fallow project info --workflow-paths`).
//!
//! For each filter, the check reads the runtime imports of the selected
//! source files. A file that such an import loads is a dependency when the
//! pattern that selects the importer does not select it. The filter is a gap
//! when it selects most of its dependencies and misses some: its author lists
//! dependencies, and the list is not complete. A filter that misses at least as
//! many dependencies as it selects is narrow on purpose, for example
//! `apps/web/**` alone.
//!
//! Tests, test setup files, stories, tool configs and the files of a
//! `scripts` directory are not importers. A filter often selects such files,
//! but the workflow does not run each one.

use fallow_graph::graph::{ModuleGraph, ModuleNode, RuntimeImports, is_declaration_file_path};
use fallow_output::{
    MissedWorkflowFileOutput, SkippedWorkflowFilterOutput, WorkflowFilterSkipReason,
    WorkflowPathGapOutput, WorkflowPathsListing,
};
use fallow_types::discover::FileId;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::core_backend::TestSideMatcher;
use crate::session::AnalysisSession;
use fallow_types::path_util::display_relative;

#[path = "workflow_paths/filter.rs"]
mod filter;
#[path = "workflow_paths/workflow.rs"]
mod workflow;

use filter::PathFilter;
use workflow::{WorkflowFilter, workflow_filters};

/// The directory name of operational scripts.
const SCRIPTS_DIR: &str = "scripts";

/// Check the path filters of the workflows of a session.
///
/// # Errors
///
/// Returns an error when the analysis fails.
pub fn workflow_paths_for_session(
    session: &AnalysisSession,
) -> crate::EngineResult<WorkflowPathsListing> {
    let root = session.root();
    let mut listing = WorkflowPathsListing {
        filter_count: 0,
        gaps: Vec::new(),
        skipped: Vec::new(),
    };
    let mut filters: Vec<(String, WorkflowFilter)> = Vec::new();
    for (workflow, source) in crate::core_backend::read_workflow_files(root) {
        match source.as_deref().and_then(workflow_filters) {
            Some(found) => {
                filters.extend(found.into_iter().map(|filter| (workflow.clone(), filter)));
            }
            None => listing.skipped.push(SkippedWorkflowFilterOutput {
                workflow,
                events: Vec::new(),
                line: None,
                reason: WorkflowFilterSkipReason::InvalidYaml,
                covered_count: None,
                missed_count: None,
            }),
        }
    }
    listing.filter_count = filters.len();
    if !filters.is_empty() {
        let artifacts = session.analyze_dead_code_with_shared_artifacts(false, true)?;
        let graph = artifacts.graph.as_ref().ok_or_else(|| {
            crate::EngineError::new("the workflow path check requires a retained module graph")
        })?;
        let sources = SourceFiles::collect(session, graph.as_graph());
        for (workflow, filter) in filters {
            add_verdict(&mut listing, &sources, workflow, filter);
        }
    }
    listing
        .gaps
        .sort_by(|a, b| (a.workflow.as_str(), a.line).cmp(&(b.workflow.as_str(), b.line)));
    listing
        .skipped
        .sort_by(|a, b| (a.workflow.as_str(), a.line).cmp(&(b.workflow.as_str(), b.line)));
    Ok(listing)
}

/// Add the verdict of one filter to `listing`. A filter that misses no
/// import adds nothing.
fn add_verdict(
    listing: &mut WorkflowPathsListing,
    sources: &SourceFiles,
    workflow: String,
    filter: WorkflowFilter,
) {
    let (reason, covered_count, missed_count) = match filter.filter {
        Err(reason) => (reason, None, None),
        Ok(paths) => {
            let coverage = Coverage::of(sources, &paths);
            if coverage.missed.is_empty() && coverage.excluded_count == 0 {
                return;
            }
            if coverage.missed.is_empty() {
                (
                    WorkflowFilterSkipReason::ExcludedByPattern,
                    Some(coverage.covered_count),
                    Some(coverage.excluded_count),
                )
            } else if coverage.missed.len() >= coverage.covered_count {
                (
                    WorkflowFilterSkipReason::Narrow,
                    Some(coverage.covered_count),
                    Some(coverage.missed.len()),
                )
            } else {
                listing.gaps.push(WorkflowPathGapOutput {
                    workflow,
                    events: filter.events,
                    line: filter.line,
                    covered_count: coverage.covered_count,
                    missed_count: coverage.missed.len(),
                    transitive_missed_count: coverage.transitive_count(sources, &paths),
                    missed_files: coverage.missed_files(sources),
                });
                return;
            }
        }
    };
    listing.skipped.push(SkippedWorkflowFilterOutput {
        workflow,
        events: filter.events,
        line: Some(filter.line),
        reason,
        covered_count,
        missed_count,
    });
}

/// How a file takes part in the check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileRole {
    /// Runtime code. Its imports are evidence.
    Source,
    /// An operational script, or a file that a test runner or a tool starts.
    /// Code can depend on it, but its own imports are not evidence.
    Support,
    /// A test, a story, a tool config or a declaration file.
    Other,
}

/// The files of the project, by the index of their module.
struct SourceFiles {
    paths: Vec<String>,
    roles: Vec<FileRole>,
    imports: RuntimeImports,
}

impl SourceFiles {
    fn collect(session: &AnalysisSession, graph: &ModuleGraph) -> Self {
        let root = session.root();
        let tests = TestSideMatcher::for_production_safety(session.config(), graph);
        let paths: Vec<String> = graph
            .modules()
            .iter()
            .map(|module| display_relative(root, &module.path))
            .collect();
        let roles = graph
            .modules()
            .iter()
            .zip(&paths)
            .map(|(module, path)| {
                if is_declaration_file_path(&module.path)
                    || tests.is_test_side_path(module)
                    || crate::test_paths::is_test_path_str(root, path)
                    || is_tool_config(path)
                {
                    FileRole::Other
                } else if has_directory(path, |name| name == SCRIPTS_DIR)
                    || is_started_by_tests_or_tools(&tests, module)
                {
                    FileRole::Support
                } else {
                    FileRole::Source
                }
            })
            .collect();
        Self {
            paths,
            roles,
            imports: crate::core_backend::runtime_imports(graph, root),
        }
    }

    /// The indexes of the files that `file` loads at runtime, without tests,
    /// stories, tool configs and declaration files.
    fn targets(&self, file: usize) -> impl Iterator<Item = usize> + '_ {
        u32::try_from(file)
            .ok()
            .into_iter()
            .flat_map(|id| self.imports.of(FileId(id)))
            .map(|target| target.0 as usize)
            .filter(|&target| self.roles[target] != FileRole::Other)
    }
}

/// Whether a test runner or a tool starts `module` itself, for example a test
/// or a setup file. A file that only such an entry imports can still be
/// runtime code, because fallow does not know each runtime entry of a package.
fn is_started_by_tests_or_tools(tests: &TestSideMatcher, module: &ModuleNode) -> bool {
    (module.is_entry_point() || !module.is_reachable()) && tests.is_production_test_importer(module)
}

/// Whether a file configures a tool: `vite.config.ts` in any directory, or a
/// file below a hidden directory such as `.storybook`.
fn is_tool_config(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.contains(".config.") || has_directory(path, |name| name.starts_with('.'))
}

/// Whether a directory of `path` matches. The file name does not count.
fn has_directory(path: &str, matches: impl Fn(&str) -> bool) -> bool {
    path.rsplit_once('/')
        .is_some_and(|(directories, _)| directories.split('/').any(matches))
}

/// The dependencies of the code that a filter selects.
struct Coverage {
    /// Number of dependencies that the filter selects.
    covered_count: usize,
    /// The first importer, by path, of each missed file.
    missed: FxHashMap<usize, usize>,
    /// Number of missed files that a pattern excludes by name.
    excluded_count: usize,
}

impl Coverage {
    fn of(sources: &SourceFiles, filter: &PathFilter) -> Self {
        let selected: Vec<bool> = sources
            .paths
            .iter()
            .map(|path| filter.selects(path))
            .collect();
        let mut covered: FxHashSet<usize> = FxHashSet::default();
        let mut missed: FxHashMap<usize, usize> = FxHashMap::default();
        let mut excluded: FxHashSet<usize> = FxHashSet::default();
        for importer in 0..sources.paths.len() {
            if !selected[importer] || sources.roles[importer] != FileRole::Source {
                continue;
            }
            for target in sources.targets(importer) {
                if selected[target] {
                    if !covered.contains(&target)
                        && !filter.shares_pattern(&sources.paths[importer], &sources.paths[target])
                    {
                        covered.insert(target);
                    }
                } else if filter.excludes(&sources.paths[target]) {
                    excluded.insert(target);
                } else {
                    let first = missed.entry(target).or_insert(importer);
                    if sources.paths[importer] < sources.paths[*first] {
                        *first = importer;
                    }
                }
            }
        }
        Self {
            covered_count: covered.len(),
            missed,
            excluded_count: excluded.len(),
        }
    }

    fn missed_files(&self, sources: &SourceFiles) -> Vec<MissedWorkflowFileOutput> {
        let mut files: Vec<MissedWorkflowFileOutput> = self
            .missed
            .iter()
            .map(|(&target, &importer)| MissedWorkflowFileOutput {
                path: sources.paths[target].clone(),
                imported_by: sources.paths[importer].clone(),
            })
            .collect();
        files.sort_by(|a, b| a.path.cmp(&b.path));
        files
    }

    /// Number of files that the filter does not select and that load only
    /// through the missed files.
    fn transitive_count(&self, sources: &SourceFiles, filter: &PathFilter) -> usize {
        let mut seen: FxHashSet<usize> = self.missed.keys().copied().collect();
        let mut pending: Vec<usize> = seen.iter().copied().collect();
        while let Some(file) = pending.pop() {
            if sources.roles[file] != FileRole::Source {
                continue;
            }
            for target in sources.targets(file) {
                let path = &sources.paths[target];
                if !filter.selects(path) && !filter.excludes(path) && seen.insert(target) {
                    pending.push(target);
                }
            }
        }
        seen.len() - self.missed.len()
    }
}
