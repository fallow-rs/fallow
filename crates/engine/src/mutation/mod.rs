//! The static half of mutation testing: select, map, prune and rank mutants.
//!
//! The plan reads only facts that the dead-code analysis already has: the
//! module graph with its test reachability (including the `vi.mock`
//! replacement masks), the dead-code results, the function complexity of each
//! module, and the captured security sink sites. It reads the source text of
//! each selected file one time to instrument it, and it holds the
//! instrumented code in memory. It never writes a file and never runs user
//! code.
//!
//! Each mutant gets one disposition:
//!
//! - `planned`: a test file reaches the file, and no static rule prunes the
//!   mutant. The runner executes these mutants in rank order.
//! - `pending`: a planned mutant after the `max_mutants` limit.
//! - `no-coverage`: no test file reaches the file in the graph. A test that
//!   replaces the module with `vi.mock` does not reach it.
//! - `pruned`: a static rule removes the mutant (see [`PruneReason`](crate::mutation::PruneReason)).

mod authored;
mod build_tool;
mod child_roots;
mod constant_condition;
mod content_files;
mod database_write;
mod end_to_end;
mod function_scope;
mod layout;
mod manifest_import;
mod plan;
mod probes;
mod reach;
mod revert_sinks;
mod sampling;
mod server_fn;
mod side_effect_calls;
mod side_effect_origins;
mod sink_regions;
mod skipped_tests;
#[cfg(test)]
mod tests;
mod unmatched;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::Serialize;

pub use authored::{
    AuthoredBinding, AuthoredOutcome, AuthoredOverlay, AuthoredRejection, AuthoredRequest,
    instrument_authored, unique_match,
};
pub use fallow_mutation::{
    FunctionRef, IdEpoch, MEMBER_CALL, Mutant, MutantChange, MutantId, MutantPolicy, MutationError,
    MutationOptions, Operator, OperatorTier, Outline, OutlineBody, RESERVED_PREFIX,
    RevertSkipReason, ServerFnBinding, SkipReason as EquivalentReason, SourceKind, function_probe,
    module_probe, outline, probe_key,
};
pub use fallow_output::DiffIndex;
pub use layout::{export_containing, instrument_source, is_component_file};
pub use probes::{PlanProbes, ProbedFile, code_digest, outline_source};
pub use skipped_tests::{SkipKind, SkippedTest};

use crate::EngineError;
use crate::module_graph::{ExportTestReach, RetainedModuleGraph};
use crate::session::AnalysisSession;
use crate::source::ModuleInfo;
use fallow_types::results::AnalysisResults;

/// The runner config modules at the project root. Each test run loads them,
/// so they and the files that they reach through static imports are in
/// [`MutationPlan::support_files`].
pub const RUNNER_CONFIG_MODULES: [&str; 18] = [
    "vitest.config.ts",
    "vitest.config.mts",
    "vitest.config.cts",
    "vitest.config.js",
    "vitest.config.mjs",
    "vitest.config.cjs",
    "vite.config.ts",
    "vite.config.mts",
    "vite.config.cts",
    "vite.config.js",
    "vite.config.mjs",
    "vite.config.cjs",
    "vitest.workspace.ts",
    "vitest.workspace.mts",
    "vitest.workspace.cts",
    "vitest.workspace.js",
    "vitest.workspace.mjs",
    "vitest.workspace.cjs",
];

/// The files and lines that a plan mutates.
#[derive(Debug, Clone)]
pub enum MutationScope {
    /// The added lines of a diff against the base ref. Build the index with
    /// the mutation diff machinery (`changed_files::try_get_mutation_diff`,
    /// `DiffIndex::from_unified_diff` and `diff_source::place_diff`). Only
    /// mutants that overlap an added line are kept.
    ChangedSinceBase(DiffIndex),
    /// Each source file of the project.
    All,
    /// The files at these paths, or below these directories. A relative path
    /// is relative to the project root.
    Paths(Vec<PathBuf>),
}

fallow_types::flag_set! {
    /// Flags for [`MutationPlanRequest`].
    pub struct MutationPlanRequestFlags {
        /// Keep the mutants in functions that call a file system, child process,
        /// network or database sink. The default prunes them, because a mutant
        /// can turn a guarded side effect into an unguarded one.
        ALLOW_SIDE_EFFECTS,
        /// Widen each changed line of [`MutationScope::ChangedSinceBase`] to the
        /// whole innermost function that holds it, so that a change to a
        /// parameter or a signature selects the mutants of the function. The
        /// other scopes ignore it.
        FUNCTION_SCOPE,
        /// Leave each Vue, Svelte and Astro component file out of the plan,
        /// with the skip reason [`SkipReason::RunnerCannotLoad`]. Set it when
        /// the test runner has no loader for a component file.
        SKIP_COMPONENT_FILES,
        /// Wrap each exported function that holds a planned mutant, so that a
        /// recording dry run can record its arguments.
        RECORD_EXPORTS,
        /// Give each pure expression site an observer that compares the value
        /// of the original code with the value of each mutant of the site. Only
        /// the survivor cause pass loads a plan with observers.
        OBSERVE,
        /// Add entry probes to the instrumented files and give a probed copy of
        /// each other script file that a test file reaches (see
        /// [`MutationPlan::probes`]).
        PROBES,
        /// Fill [`MutationPlan::content_files`]. Only the cache keys of
        /// `mutation.cacheKey` set to `code` read it.
        CONTENT_FILES,
    }
}

/// What to plan.
#[derive(Debug, Clone)]
pub struct MutationPlanRequest {
    /// The files and lines to mutate.
    pub scope: MutationScope,
    /// The operators to use. `None` uses the default set
    /// (`Operator::DEFAULT`).
    pub operators: Option<Vec<Operator>>,
    /// Mutation scope and side effect policy.
    pub flags: MutationPlanRequestFlags,
    /// The maximum number of planned mutants. The mutants after this limit,
    /// in rank order, become `pending`.
    pub max_mutants: Option<usize>,
    /// The maximum number of planned mutants on one source line. The plan
    /// keeps the most productive mutants of the line and marks the others
    /// [`MutantDisposition::SampledOut`]. `None` keeps each mutant.
    pub mutants_per_line: Option<usize>,
    /// Run only the mutants with these ids. Each other mutant is pruned with
    /// [`PruneReason::NotSelected`]. It stays in the plan, because the
    /// instrumented file still holds its switch. `None` selects each mutant.
    pub mutant_ids: Option<BTreeSet<String>>,
    /// Keep switches for mutants with no static test path in a reach audit.
    pub dry_run_scope: crate::programmatic::mutation::DryRunScope,
    /// The text at the base ref of each changed source file, by
    /// root-relative path. With [`Operator::RevertedChange`], each changed
    /// function of these files gets a mutant that replaces its body with the
    /// base body, also when the diff adds no line in the file. Empty gives no
    /// such mutant.
    pub base_sources: std::sync::Arc<BTreeMap<String, std::sync::Arc<str>>>,
    /// Authored edits to apply as mutants with the operator
    /// [`Operator::Authored`]. The scope, the operators, the
    /// `mutants_per_line` limit and the `max_mutants` limit do not filter
    /// them. [`MutationPlan::authored`] holds the outcome of each edit.
    pub authored: Vec<AuthoredRequest>,
    /// Root-relative path of an explicit runner config file (`--runner-config`
    /// or `mutation.runnerConfig`), when set. Included in support and config
    /// support files alongside the default root runner config filenames.
    pub runner_config: Option<String>,
}

impl MutationPlanRequest {
    /// A request with the default options for `scope`.
    #[must_use]
    pub fn new(scope: MutationScope) -> Self {
        Self {
            scope,
            operators: None,
            flags: MutationPlanRequestFlags::empty(),
            max_mutants: None,
            mutants_per_line: None,
            mutant_ids: None,
            dry_run_scope: crate::programmatic::mutation::DryRunScope::StaticReach,
            base_sources: std::sync::Arc::new(BTreeMap::new()),
            authored: Vec::new(),
            runner_config: None,
        }
    }
}

/// Framework config exports, by root-relative file path.
///
/// A framework plugin marks some exports as used by the framework, for
/// example `export const revalidate = 60` in a Next.js page. A mutant in such
/// an export changes framework config, not tested logic, so the plan prunes
/// it. Mutants inside a function in the export are not pruned.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FrameworkConfigExports {
    files: BTreeMap<String, BTreeSet<String>>,
    config_files: BTreeSet<String>,
}

impl FrameworkConfigExports {
    /// Records that the framework uses `export` of the root-relative `file`.
    pub fn insert(&mut self, file: impl Into<String>, export: impl Into<String>) {
        self.files
            .entry(file.into())
            .or_default()
            .insert(export.into());
    }

    /// Records that the root-relative `file` is a tool config file. The tool
    /// reads its default export, and a top-level `module.exports = ...`
    /// statement counts as that default export.
    fn insert_config_file(&mut self, file: impl Into<String>) {
        let file = file.into();
        self.insert(file.clone(), DEFAULT_EXPORT);
        self.config_files.insert(file);
    }

    /// True when [`Self::insert_config_file`] recorded the root-relative
    /// `file`.
    #[must_use]
    fn is_config_file(&self, file: &str) -> bool {
        self.config_files.contains(file)
    }

    /// The framework config export names of one root-relative file.
    #[must_use]
    fn exports_for(&self, file: &str) -> Option<&BTreeSet<String>> {
        self.files.get(file)
    }
}

/// The analysis facts that a plan reads.
#[derive(Clone, Copy)]
pub struct MutationPlanInputs<'a> {
    /// The project root.
    pub root: &'a Path,
    /// The module graph of the analysis.
    pub graph: &'a RetainedModuleGraph,
    /// The parsed modules, with complexity.
    pub modules: &'a [ModuleInfo],
    /// The dead-code results of the analysis.
    pub results: &'a AnalysisResults,
    /// The framework config exports. `None` when the caller has no plugin
    /// facts. The plan then prunes no `framework-config` and no
    /// `build-tool-only` mutants and sets
    /// [`MutationPlan::framework_config_checked`] to false.
    pub framework_config_exports: Option<&'a FrameworkConfigExports>,
    /// The setup files of the test runner config, absolute or relative to
    /// the root, with or without an extension. They fill
    /// [`MutationPlan::support_files`], with the runner config modules at the
    /// root.
    pub setup_files: &'a [PathBuf],
    /// The ignore globs of the config. They give the reason of an unmatched
    /// path. `None` when the caller has no config.
    pub ignore_patterns: Option<&'a fallow_config::IgnorePatternSet>,
    /// The ignored workspaces of the config, used alongside `ignore_patterns`
    /// to classify unmatched paths inside ignored workspaces.
    pub ignore_workspaces: Option<&'a fallow_config::IgnoreWorkspacesMatcher>,
    /// Compiled `mutation.include` globs from the config, when non-empty.
    /// `None` selects all non-ignored source files.
    pub mutation_include: Option<&'a globset::GlobSet>,
    /// Compiled `mutation.ignore` globs from the config, when non-empty.
    pub mutation_ignore: Option<&'a globset::GlobSet>,
    /// The test entry patterns that a test runner reads. A file below
    /// `__tests__` without a test-file marker is a test only when one of
    /// them selects it. `None` when the caller has no plugin facts. The plan
    /// then counts such a file as a test unless another module imports it.
    pub test_includes: Option<&'a crate::core_backend::BackendTestIncludes>,
}

/// Why a static rule removes a mutant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PruneReason {
    /// The file is unused: no entry point reaches it.
    DeadCode,
    /// The file is generated code.
    Generated,
    /// The outermost function around the mutant calls a sink that writes to
    /// the file system, starts or stops a process, or reaches the network or a
    /// database. The call can be in a nested function. A call that only reads
    /// a file does not count. A mutant outside each
    /// function gets this reason when the module calls such a sink outside
    /// each function, because that sink runs on each import of the module.
    /// A sink that only shapes a response or a navigation (a redirect, a
    /// header, a cookie, a CORS policy) does not count.
    SideEffectSink,
    /// The mutant is in an export that a framework reads as config.
    FrameworkConfig,
    /// Only tool config files reach the file, for example a Vite plugin
    /// module that only `vite.config.ts` imports. The code runs in the dev
    /// server or the build, and no test or application entry reaches it.
    BuildToolOnly,
    /// The request selects other mutants by id
    /// ([`MutationPlanRequest::mutant_ids`]).
    NotSelected,
}

/// The status of a mutant in a plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(tag = "status", content = "reason", rename_all = "kebab-case")]
pub enum MutantDisposition {
    /// The runner executes the mutant.
    Planned,
    /// A planned mutant after the `max_mutants` limit.
    Pending,
    /// A planned mutant that the `mutants_per_line` limit left out. It has
    /// no rank, and the scheduler never runs it.
    SampledOut,
    /// No test file reaches the file of the mutant.
    NoCoverage,
    /// A static rule removes the mutant.
    Pruned(PruneReason),
}

/// The facts of the function that contains a mutant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FunctionFacts {
    /// The function name. The complexity name wins over the syntax name, so
    /// that the name is the same as in `health` output.
    pub name: Option<String>,
    /// The byte span of the function.
    pub span: (u32, u32),
    /// The 1-based first line of the function.
    pub line: u32,
    /// The 1-based last line of the function.
    pub end_line: u32,
    /// The cyclomatic complexity, when the analysis measured the function.
    pub cyclomatic: Option<u16>,
    /// True when an added line of the diff is in the function.
    pub in_diff: bool,
}

/// One mutant of the plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlannedMutant {
    /// The mutant.
    pub mutant: Mutant,
    /// The root-relative path of the file, with forward slashes.
    pub file: String,
    /// The 1-based execution rank of a planned or pending mutant.
    pub rank: Option<u32>,
    /// The status of the mutant.
    pub disposition: MutantDisposition,
    /// The function that contains the mutant.
    pub function: Option<FunctionFacts>,
    /// How tests reach the code of the mutant in the module graph. `None`
    /// for a pruned mutant.
    pub test_reach: Option<MutantTestReach>,
    /// True for a `negate-condition` mutant that sets a parameter test to
    /// the value that each visible call gives it. A survivor gets the
    /// `constant-parameter` hint. The plan document does not hold it.
    #[serde(skip)]
    pub constant_parameter: bool,
    /// True when the mutant span overlaps an added line of the diff.
    /// The plan document does not hold it.
    #[serde(skip)]
    pub in_diff: bool,
}

/// How tests reach the code of one mutant, from the module graph.
///
/// A mutant in the top-level statement that declares a value export gets the
/// class of that export. A mutant outside each such statement gets the class
/// of its file: `none-file` when no test loads the file, `mocked-only` when no
/// test loads the file and a mock explains an export of the file, and `none`
/// when a test loads the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MutantTestReach {
    /// The reach class.
    pub reach: ExportTestReach,
    /// The export whose declaration holds the mutant. `None` for a mutant
    /// outside each value export declaration.
    pub export_name: Option<String>,
    /// The test files that name the export, sorted: the covered test
    /// references for `direct`, the test references that a mock removed for
    /// `mocked-only`. Empty for the other classes.
    pub tests: Vec<String>,
    /// For `mocked-only`: the mocked modules on the reference paths, sorted.
    pub mocked_targets: Vec<String>,
}

/// One file that the runner loads in its instrumented form.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlannedFile {
    /// The root-relative path, with forward slashes.
    pub path: String,
    /// The SHA-256 digest of the file bytes, as lowercase hex.
    pub source_sha256: String,
    /// The instrumented source text.
    pub instrumented_code: String,
    /// The test files that reach the file through imports, sorted. A test
    /// that replaces the file, or a module on each import path to it, with
    /// `vi.mock` is not in the list.
    pub static_test_files: Vec<String>,
}

/// Why the plan did not instrument a selected file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SkipReason {
    /// The file could not be read.
    Unreadable,
    /// The file changed after the analysis parsed it.
    Stale,
    /// The file does not parse.
    Parse,
    /// The file declares a name that the instrumentation reserves.
    ReservedName,
    /// The file is larger than 4 GiB.
    TooLarge,
    /// The module graph has the file, but the analysis kept no module facts
    /// for it, for example because extraction could not read it.
    NotAnalyzed,
    /// The test runner cannot load the file: a component file under a runner
    /// with no component loader.
    RunnerCannotLoad,
}

/// Why a path of a `Paths` scope selects no source file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum UnmatchedReason {
    /// The path does not exist.
    NotFound,
    /// The `ignorePatterns` of the config, or a built-in ignore, exclude the
    /// path or a file under it.
    Ignored,
    /// The `mutation.ignore` globs of the config exclude the path or a file
    /// under it.
    MutationIgnored,
    /// The path exists, but it holds only test code, declaration files or
    /// files outside the module graph.
    NoSourceFile,
}

/// A path of a `Paths` scope that selects no source file.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct UnmatchedPath {
    /// The path as given, with forward slashes.
    pub path: String,
    /// Why the path selects no source file.
    pub reason: UnmatchedReason,
}

/// A changed function that has no `reverted-change` mutant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RevertSkip {
    /// The root-relative path, with forward slashes.
    pub file: String,
    /// The function name, when the syntax gives one.
    pub function: Option<String>,
    /// The 1-based line of the function start.
    pub line: u32,
    /// Why the function has no mutant.
    pub reason: RevertSkipReason,
}

/// A selected file that the plan did not instrument.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SkippedFile {
    /// The root-relative path, with forward slashes.
    pub path: String,
    /// Why the plan skipped the file.
    pub reason: SkipReason,
}

/// The number of pruned mutants for each reason.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct PruneCounts {
    /// Mutants in unused files.
    pub dead_code: usize,
    /// Mutants in generated files.
    pub generated: usize,
    /// Mutants in functions that call a side-effect sink, and top-level
    /// mutants of a module with a top-level side-effect sink.
    pub side_effect_sink: usize,
    /// Mutants in framework config exports.
    pub framework_config: usize,
    /// Mutants in files that only tool config files reach.
    pub build_tool_only: usize,
    /// Mutants that the request did not select by id. A plan document never
    /// selects by id, so its output has no such count.
    #[serde(skip)]
    pub not_selected: usize,
}

/// The number of mutants for each disposition.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct MutationPlanCounts {
    /// Each mutant of the plan.
    pub total: usize,
    /// Planned mutants.
    pub planned: usize,
    /// Planned mutants after the `max_mutants` limit.
    pub pending: usize,
    /// Planned mutants that the `mutants_per_line` limit left out. They are
    /// not part of `pending`.
    pub sampled_out: usize,
    /// Mutants that no test file reaches.
    pub no_coverage: usize,
    /// Pruned mutants, by reason.
    pub pruned: PruneCounts,
}

/// A mutant that the plan leaves out, because a syntactic rule proves it
/// equivalent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EquivalentMutant {
    /// The root-relative path of the file.
    pub file: String,
    /// The mutant.
    pub mutant: Mutant,
    /// The rule.
    pub reason: EquivalentReason,
}

/// The static mutation plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MutationPlan {
    /// The version of the mutant IDs in the plan.
    pub id_epoch: u32,
    /// The instrumented files, sorted by path. A reach audit also includes
    /// files with only statically uncovered mutants.
    pub files: Vec<PlannedFile>,
    /// Each mutant. Ranked mutants come first in rank order, then the other
    /// mutants by file, span and id.
    pub mutants: Vec<PlannedMutant>,
    /// The equivalent mutants of the selected files, by file and span. They
    /// are not in `mutants` and not in `counts`.
    #[serde(skip)]
    pub equivalents: Vec<EquivalentMutant>,
    /// The union of the static test files of `files`, sorted.
    pub test_files: Vec<String>,
    /// The skipped and todo tests in the runner test files that the diff of a
    /// changed-code scope changes, sorted by file and line. A test file
    /// counts when the diff adds, removes or changes a line in it, also when
    /// it reaches no changed source. A scan of the syntax tree finds the
    /// tests, so no runner starts. Empty for the other scopes.
    #[serde(skip)]
    pub skipped_tests: Vec<SkippedTest>,
    /// The runner test files that the diff of a changed-code scope adds or
    /// changes, sorted by root-relative path. A deleted file is not on disk,
    /// so it is not listed. Empty for the other scopes.
    #[serde(skip)]
    pub changed_test_files: Vec<String>,
    /// The files that the test files reach through static imports, sorted.
    /// [`MutationPlan::test_file_reach`] indexes into this list.
    #[serde(skip)]
    pub reach_files: Vec<String>,
    /// The files that each test file of `test_files` reaches through static
    /// imports, as sorted indices into `reach_files`. The list leaves out the
    /// test file itself and ignores `vi.mock`, so it is a superset of the
    /// files that the test loads. The result cache of a run keys on the
    /// content of these files.
    #[serde(skip)]
    pub test_file_reach: BTreeMap<String, Vec<u32>>,
    /// The setup files of the test runner, the runner config modules at the
    /// root ([`RUNNER_CONFIG_MODULES`]), and the files that they reach through
    /// static imports, sorted. Each test loads them, so the result cache keys
    /// on their content for each mutant.
    #[serde(skip)]
    pub support_files: Vec<String>,
    /// The number of mutants for each disposition.
    pub counts: MutationPlanCounts,
    /// True when the project has no test files. Each mutant is then
    /// `no-coverage`, and a report shows this one fact instead of one line
    /// for each mutant.
    pub no_test_files: bool,
    /// True when the plan applied the `framework-config` and
    /// `build-tool-only` prune rules. False when the caller gave no framework
    /// config exports, so that a mutant in such an export or in a module that
    /// only a tool config file imports can be `planned`.
    pub framework_config_checked: bool,
    /// The probed files, when the request asked for probes. A file with a
    /// mutant gets its probed instrumented code here, and each other script
    /// file of `reach_files` and of `support_files` a copy with only the
    /// probes, except the files of `config_support_files`.
    #[serde(skip)]
    pub probes: Option<PlanProbes>,
    /// The runner config modules at the root and the files that they load
    /// through static imports, sorted: the part of `support_files` that the
    /// runner loads in its main process, outside each test worker. A file
    /// that the config reaches only through an `import type` or
    /// `export type` declaration is not in the list, because the transform
    /// removes such an import. Filled only when the request asked for probes.
    #[serde(skip)]
    pub config_support_files: Vec<String>,
    /// The worker setup files and the files that they reach through static
    /// imports, sorted. Does not include runner config modules or files that
    /// a runner config reaches only through `import type`.
    #[serde(skip)]
    pub setup_support_files: Vec<String>,
    /// True when a test file, a file that it reaches, or a support file
    /// imports the root `package.json`. The result cache key then hashes
    /// the full manifest, not only the fields that a test run reads.
    #[serde(skip)]
    pub imports_root_manifest: bool,
    /// The files of the test reach that keep their content in a cache key
    /// without comments and layout, sorted: each file that a test runner
    /// executes, also when it is not in `test_files`, and each file that an
    /// importer can read as text, bytes or a path. Filled only when the
    /// request asked for it.
    #[serde(skip)]
    pub content_files: Vec<String>,
    /// The selected files that the plan did not instrument, sorted by path.
    pub skipped_files: Vec<SkippedFile>,
    /// The paths of a `Paths` scope that select no source file, sorted by
    /// path, each with the reason.
    pub unmatched_paths: Vec<UnmatchedPath>,
    /// The changed functions that have no `reverted-change` mutant, sorted
    /// by file and line. Empty unless the request selects that operator and
    /// gives base sources.
    pub reverts_skipped: Vec<RevertSkip>,
    /// The outcome of each authored edit of the request, sorted by key.
    #[serde(skip)]
    pub authored: Vec<AuthoredOutcome>,
    /// The BOM-stripped source text of each file that holds at least one
    /// [`AuthoredBinding::Overlay`] edit, keyed by root-relative path. Empty
    /// when no edit bound as an overlay.
    #[serde(skip)]
    pub overlay_sources: BTreeMap<String, std::sync::Arc<str>>,
    /// Static test files reaching each file with at least one selected
    /// [`AuthoredBinding::Overlay`] edit, kept separate from `files` and
    /// `test_files` so overlay-only files never alter the switch baseline.
    #[serde(skip)]
    pub overlay_file_test_files: BTreeMap<String, Vec<String>>,
    /// Cross-file TanStack Start server-function bindings imported by each
    /// candidate file, keyed by root-relative path and then `(specifier, local)`.
    /// Replay reuses these bindings so re-instrumenting one file keeps its
    /// builder chains static.
    #[serde(skip)]
    pub server_fn_imports: BTreeMap<String, BTreeMap<(String, String), ServerFnBinding>>,
}

#[cfg(test)]
impl MutationPlan {
    /// The files that `test_file` reaches through static imports, sorted.
    /// Empty for a file that is not a test file of the plan.
    fn test_file_reach_paths<'a>(&'a self, test_file: &str) -> impl Iterator<Item = &'a str> {
        self.test_file_reach
            .get(test_file)
            .into_iter()
            .flatten()
            .filter_map(|&index| self.reach_files.get(index as usize))
            .map(String::as_str)
    }
}

/// An error from [`plan_mutations_for_session`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MutationPlanError {
    /// Two mutants in the plan have the same ID.
    IdCollision(MutantId),
    /// The analysis failed.
    Analysis(EngineError),
    /// The analysis did not keep an artifact that the plan reads.
    MissingArtifact(&'static str),
    /// The plugin stage failed, so the plan cannot read the framework config
    /// exports.
    Plugins(String),
    /// A mutation config field failed validation or compilation.
    InvalidConfig {
        /// Config field name (for example `mutation.include`).
        field: &'static str,
        /// Underlying failure message.
        message: String,
    },
}

impl std::fmt::Display for MutationPlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::IdCollision(id) => write!(f, "two mutants in the plan have ID `{id}`"),
            Self::Analysis(error) => write!(f, "the analysis failed: {error}"),
            Self::MissingArtifact(name) => {
                write!(
                    f,
                    "the analysis did not keep the {name} for the mutation plan"
                )
            }
            Self::Plugins(message) => write!(f, "the plugin stage failed: {message}"),
            Self::InvalidConfig { field, message } => write!(f, "{field}: {message}"),
        }
    }
}

impl std::error::Error for MutationPlanError {}

impl From<EngineError> for MutationPlanError {
    fn from(error: EngineError) -> Self {
        Self::Analysis(error)
    }
}

/// Builds the mutation plan from the facts of one analysis.
fn plan_mutations(
    inputs: &MutationPlanInputs<'_>,
    request: &MutationPlanRequest,
) -> Result<MutationPlan, MutationPlanError> {
    plan::build(inputs, request)
}

/// Runs the dead-code analysis of `session` with complexity and the graph,
/// then builds the mutation plan.
///
/// The framework config exports come from the plugin used-export rules of
/// the session, the same rules that the unused-export analysis reads. The
/// plugin stage runs one more time for them.
///
/// # Errors
///
/// Returns an error if analysis or plugin setup fails, or if two mutants share an ID.
pub fn plan_mutations_for_session(
    session: &AnalysisSession,
    request: &MutationPlanRequest,
) -> Result<MutationPlan, MutationPlanError> {
    plan_mutations_for_session_with(session, request, |_| PlanChoice {
        skip_component_files: false,
        probes: true,
    })
}

/// The decision of the caller of [`plan_mutations_for_session_with`] after
/// it read the first plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlanChoice {
    /// Remove the component files from the plan. When the first plan has a
    /// component mutant, the plan is built again from the same analysis with
    /// [`MutationPlanRequestFlags::SKIP_COMPONENT_FILES`] set.
    pub skip_component_files: bool,
    /// Keep the probes that the request asked for. False gives the plan of
    /// a request without probes.
    pub probes: bool,
}

/// Like [`plan_mutations_for_session`], but `decide` reads the first plan
/// before its probe step and gives a [`PlanChoice`]. The test runner can
/// depend on the test files of the plan, so the caller decides after the
/// first plan. The plan that `decide` reads has no probes yet, so a run that
/// declines them pays no probe work.
///
/// # Errors
///
/// Returns an error if analysis or plugin setup fails, or if two mutants share an ID.
pub fn plan_mutations_for_session_with(
    session: &AnalysisSession,
    request: &MutationPlanRequest,
    decide: impl FnOnce(&MutationPlan) -> PlanChoice,
) -> Result<MutationPlan, MutationPlanError> {
    debug_assert!(
        session.config().reads_security_facts(),
        "a mutation plan reads the sink sites and needs `security_facts_requested` before the session parses"
    );
    let artifacts = session.analyze_dead_code_with_artifacts(true, true)?;
    let graph = artifacts
        .graph
        .as_ref()
        .ok_or(MutationPlanError::MissingArtifact("module graph"))?;
    let modules = artifacts
        .modules
        .as_deref()
        .ok_or(MutationPlanError::MissingArtifact("parsed modules"))?;
    let inventory = crate::list_inventory::collect_listing_inventory(session, false)
        .map_err(|error| MutationPlanError::Plugins(error.message().to_owned()))?;
    let framework_config_exports = framework_config_exports(session, graph, &inventory);
    let mut setup_files = inventory.plugins.backend().setup_files();
    // An alias target can change the result of a test, as a setup file can.
    setup_files.extend(inventory.plugins.backend().test_alias_files());
    setup_files.extend(crate::core_backend::bun_preload_files(session.root()));
    let test_includes = inventory.plugins.backend().test_includes();
    let mutation_include =
        build_mutation_glob_set(&session.config().mutation.include, "mutation.include")?;
    let mutation_ignore =
        build_mutation_glob_set(&session.config().mutation.ignore, "mutation.ignore")?;
    let inputs = MutationPlanInputs {
        root: session.root(),
        graph,
        modules,
        results: &artifacts.results,
        framework_config_exports: Some(&framework_config_exports),
        setup_files: &setup_files,
        ignore_patterns: Some(&session.config().ignore_patterns),
        ignore_workspaces: Some(&session.config().ignore_workspaces),
        mutation_include: mutation_include.as_ref(),
        mutation_ignore: mutation_ignore.as_ref(),
        test_includes: Some(&test_includes),
    };
    let staged = plan::build_staged(&inputs, request)?;
    let choice = decide(&staged.plan);
    let has_component = staged
        .plan
        .mutants
        .iter()
        .any(|mutant| is_component_file(&mutant.file));
    if request
        .flags
        .contains(MutationPlanRequestFlags::SKIP_COMPONENT_FILES)
        || !has_component
        || !choice.skip_component_files
    {
        return Ok(staged.finish(inputs.root, choice.probes));
    }
    let request = MutationPlanRequest {
        flags: request
            .flags
            .with(MutationPlanRequestFlags::SKIP_COMPONENT_FILES)
            .with_value(
                MutationPlanRequestFlags::PROBES,
                request.flags.contains(MutationPlanRequestFlags::PROBES) && choice.probes,
            ),
        ..request.clone()
    };
    plan_mutations(&inputs, &request)
}

/// The plugin used-export names of each module of the graph. A tool reads
/// the default export of its config file, so the default export of each file
/// that a tool config glob of an active plugin matches is framework config
/// too.
fn framework_config_exports(
    session: &AnalysisSession,
    graph: &RetainedModuleGraph,
    inventory: &crate::list_inventory::ListingInventory,
) -> FrameworkConfigExports {
    let backend = inventory.plugins.backend();
    let names = backend.used_export_names();
    let active = backend.active_plugins();
    let external = session
        .config()
        .external_plugins
        .iter()
        .filter(|plugin| active.contains(&plugin.name))
        .flat_map(|plugin| {
            plugin
                .config_patterns
                .iter()
                .chain(&plugin.always_used)
                .cloned()
        });
    // Some plugins list their config file as always used, not as a config
    // glob. The tool config name filter keeps the other always-used files
    // out.
    let patterns: Vec<String> = backend
        .config_patterns()
        .into_iter()
        .chain(backend.always_used_patterns())
        .chain(external)
        .collect();
    let config_files = config_file_globs(&patterns);
    let mut exports = FrameworkConfigExports::default();
    for node in graph.as_graph().modules() {
        let rel = crate::module_graph::relative_key_path(&node.path, session.root());
        for name in names.names_for(&rel) {
            exports.insert(rel.clone(), name);
        }
        if config_files.is_match(&rel) {
            exports.insert_config_file(rel);
        }
    }
    exports
}

/// The export name of `export default` and of `module.exports = ...`.
const DEFAULT_EXPORT: &str = "default";

/// The word in a file name that marks a tool config file, as in
/// `vite.config.ts`, `stryker.conf.js` or `tsconfig.json`.
const CONFIG_NAME_MARKERS: [&str; 2] = ["config", ".conf."];

/// True when the file name part of a plugin config glob names a tool config
/// file: it holds `config` or `.conf.`, or an `rc` suffix as in
/// `.eslintrc.js`. Some plugins also list application files as config, for
/// example `codegen*.ts`, `src/module.ts` or `app/routes.ts`. Tests can load
/// those files, so their default export stays in the plan.
fn is_tool_config_glob(pattern: &str) -> bool {
    let name = pattern
        .rsplit('/')
        .next()
        .unwrap_or(pattern)
        .to_ascii_lowercase();
    if CONFIG_NAME_MARKERS
        .iter()
        .any(|marker| name.contains(marker))
    {
        return true;
    }
    let stem = name.split(['.', '{']).find(|part| !part.is_empty());
    stem.is_some_and(|stem| stem.ends_with("rc"))
}

/// Compile a non-empty mutation scope glob list (`mutation.include` or
/// `mutation.ignore`) using the shared path glob rules.
///
/// Fails loud if any pattern or the combined glob set cannot compile so a
/// broken config never silently widens scope or drops exclusions.
fn build_mutation_glob_set(
    patterns: &[String],
    field: &'static str,
) -> Result<Option<globset::GlobSet>, MutationPlanError> {
    if patterns.is_empty() {
        return Ok(None);
    }
    let mut builder = globset::GlobSetBuilder::new();
    for pattern in patterns {
        let glob = fallow_config::compile_path_glob(pattern).map_err(|error| {
            MutationPlanError::InvalidConfig {
                field,
                message: format!("invalid glob '{pattern}': {error}"),
            }
        })?;
        builder.add(glob);
    }
    builder
        .build()
        .map(Some)
        .map_err(|error| MutationPlanError::InvalidConfig {
            field,
            message: format!("glob patterns cannot be compiled together: {error}"),
        })
}

/// The tool config globs, each also tried under `**/`, because a glob is
/// relative to the directory that the plugin searches, for example a
/// workspace package.
fn config_file_globs(patterns: &[String]) -> globset::GlobSet {
    let mut builder = globset::GlobSetBuilder::new();
    for pattern in patterns
        .iter()
        .filter(|pattern| is_tool_config_glob(pattern))
    {
        let anywhere = if pattern.starts_with("**/") {
            pattern.clone()
        } else {
            format!("**/{pattern}")
        };
        for candidate in [pattern.as_str(), anywhere.as_str()] {
            if let Ok(glob) = globset::Glob::new(candidate) {
                builder.add(glob);
            }
        }
    }
    builder
        .build()
        .unwrap_or_else(|_| globset::GlobSet::empty())
}
