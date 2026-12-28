//! The plan algorithm: select files, instrument them, assign dispositions and
//! rank the planned mutants.

use crate::mutation::MutationPlanRequestFlags;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use fallow_config::EffectKind;
use fallow_mutation::{Instrumented, MutationError, MutationOptions, Operator, ServerFnBinding};
use fallow_security::ProvenanceBindings;
use fallow_types::discover::FileId;
use fallow_types::extract::{FunctionComplexity, ModuleInfo, SinkSite, byte_offset_to_line_col};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use sha2::{Digest, Sha256};

use super::content_files::content_files;
use super::layout::Layout;
use super::manifest_import::imports_root_manifest;
use super::reach::{ReachedFiles, TestReach};
use super::sampling::RankEntry;
use super::sink_regions::SinkRegions;
use super::{
    FunctionFacts, MutantDisposition, MutantTestReach, MutationPlan, MutationPlanCounts,
    MutationPlanError, MutationPlanInputs, MutationPlanRequest, MutationScope, PlannedFile,
    PlannedMutant, PruneReason, SkipReason, SkippedFile, UnmatchedPath, UnmatchedReason,
};
use crate::graph::{ModuleGraph, is_declaration_file_path};
use crate::module_graph::{
    ExportTestReach, ExportTestReachPaths, classify_export_test_reach, module_exports,
    relative_key_path,
};
use crate::source::similar_code::{SimilarCodeExtractionLimits, SimilarCodeExtractionSkipReason};

const BOM: char = '\u{feff}';

/// Catalogue effects that reach outside the process. A mutant in a function
/// with such a sink can change files, start processes or send requests.
pub(super) const SIDE_EFFECTS: [EffectKind; 4] = [
    EffectKind::Shell,
    EffectKind::Storage,
    EffectKind::Network,
    EffectKind::Database,
];

/// Callee prefixes of catalogue rows that compute values without IO. The
/// path-traversal rows list `path.join` and `path.resolve` under the storage
/// effect, but these calls only build strings.
const PURE_CALLEE_PREFIXES: [&str; 1] = ["path."];

/// Catalogue rows that carry a network or storage effect but only shape a
/// response or a navigation in the process: a redirect, a header, a cookie,
/// a CORS policy. A test runs them against a stub or a test server, so a
/// mutant there writes nothing outside the process.
pub(super) const RESPONSE_SHAPING_ROWS: [&str; 7] = [
    "header-injection",
    "insecure-cookie",
    "nextjs-open-redirect",
    "open-redirect",
    "permissive-cors",
    "react-router-open-redirect",
    "remix-open-redirect",
];

/// One file that the scope selects.
struct Candidate<'a> {
    file_id: FileId,
    path: &'a Path,
    rel: String,
    layout: Layout,
    /// `None` when the analysis kept no module facts for the file.
    module: Option<&'a ModuleInfo>,
    added_lines: Option<Vec<u64>>,
}

/// The shared facts of one plan.
struct Context<'a> {
    inputs: &'a MutationPlanInputs<'a>,
    request: &'a MutationPlanRequest,
    graph: &'a ModuleGraph,
    modules: FxHashMap<FileId, &'a ModuleInfo>,
    dead_files: FxHashSet<&'a Path>,
    options: MutationOptions,
    /// The test entry points that reach each selected test-reachable file,
    /// with the `vi.mock` replacement mask of each test applied.
    test_entries: FxHashMap<FileId, Vec<FileId>>,
    /// The test-reachable files that only entry points reach that no test
    /// runner executes: type tests, bench files and test helper modules. No
    /// runner test covers them.
    runner_unreached: FxHashSet<FileId>,
    /// The test entry points of the graph that a test runner executes.
    runner_entries: FxHashSet<FileId>,
    /// The graph modules that each runner test file names in its text, for
    /// a child process to load. See [`super::child_roots`].
    child_roots: FxHashMap<FileId, Vec<FileId>>,
    /// The files that a test reaches only through [`Context::child_roots`].
    child_covered: FxHashSet<FileId>,
    /// The files that load a database client package.
    database_files: FxHashSet<FileId>,
    /// The reach facts of the tool config files. Empty when the plan has no
    /// framework config facts.
    build_tool: super::build_tool::BuildToolReach,
    /// The parameters whose calls each pass the same literal.
    constant_parameters: super::constant_condition::ConstantParameters<'a>,
    /// The authored edits of the request, by file.
    authored: FxHashMap<&'a str, Vec<&'a super::AuthoredRequest>>,
    /// Cross-file TanStack Start server-function bindings imported by candidate files.
    server_fn_imports: FxHashMap<FileId, BTreeMap<(String, String), ServerFnBinding>>,
}

/// The input of the probe step of one planned file: the source and the
/// options of its instrumentation.
struct ProbeInput {
    source: String,
    options: MutationOptions,
}

/// The result for one file.
#[derive(Default)]
struct FileOutcome {
    /// A fault stops the plan even when the file has no runnable mutants.
    fault: Option<MutationPlanError>,
    file: Option<PlannedFile>,
    /// The input of the probe step, when the request asked for probes.
    probe: Option<ProbeInput>,
    /// The BOM-stripped source text, kept only for files with an overlay edit.
    overlay_source: Option<std::sync::Arc<str>>,
    mutants: Vec<RankEntry>,
    equivalents: Vec<super::EquivalentMutant>,
    skipped: Option<SkippedFile>,
    reverts_skipped: Vec<super::RevertSkip>,
    authored: Vec<super::AuthoredOutcome>,
}

/// Adds each runner test file to the test entries of each candidate that its
/// child roots reach through edges that run code in a test. A candidate that
/// only a child root reaches is covered.
fn add_child_entries(context: &mut Context<'_>, candidates: &[Candidate<'_>]) {
    if candidates.is_empty() {
        return;
    }
    let graph = context.graph;
    context.child_roots = super::child_roots::child_roots(
        graph,
        context.inputs.root,
        &context.runner_entries,
        &context.modules,
    );
    if context.child_roots.is_empty() {
        return;
    }
    let wanted: FxHashSet<FileId> = candidates
        .iter()
        .map(|candidate| candidate.file_id)
        .collect();
    let mut tests: Vec<(&FileId, &Vec<FileId>)> = context.child_roots.iter().collect();
    tests.sort_unstable_by_key(|(test, _)| test.0);
    let mut seen = vec![false; graph.module_count()];
    let mut touched: FxHashSet<FileId> = FxHashSet::default();
    for (&test, roots) in tests {
        let reached = super::reach::reached_through(roots, &mut seen, |file| {
            graph.test_runtime_edges_for(file)
        });
        for index in reached {
            let file = FileId(u32::try_from(index).unwrap_or(u32::MAX));
            if wanted.contains(&file) {
                context.test_entries.entry(file).or_default().push(test);
                touched.insert(file);
            }
        }
    }
    for file in touched {
        if let Some(entries) = context.test_entries.get_mut(&file) {
            entries.sort_unstable_by_key(|entry| entry.0);
            entries.dedup();
        }
        context.runner_unreached.remove(&file);
        context.child_covered.insert(file);
    }
}

/// The static test files of `files`, sorted and without duplicates.
fn plan_test_files(files: &[PlannedFile]) -> Vec<String> {
    let test_files: BTreeSet<String> = files
        .iter()
        .flat_map(|file| file.static_test_files.iter().cloned())
        .collect();
    test_files.into_iter().collect()
}

/// A plan before its probe step. The caller reads the plan, for example to
/// select the test runner, and then decides with [`StagedPlan::finish`] if
/// the plan gets probes. A run without probes then pays no probe work.
pub(super) struct StagedPlan {
    /// The plan without probes. When the request asked for probes,
    /// `config_support_files` is already filled.
    pub(super) plan: MutationPlan,
    probe_inputs: std::collections::BTreeMap<String, ProbeInput>,
    /// The files of the test reach and of the support files that get a
    /// probed copy.
    workers: Vec<String>,
    /// True when the request asked for probes.
    requested: bool,
}

impl StagedPlan {
    /// The plan, with probes when `probes` is set and the request asked for
    /// them.
    pub(super) fn finish(self, root: &Path, probes: bool) -> MutationPlan {
        let Self {
            mut plan,
            probe_inputs,
            workers,
            requested,
        } = self;
        if !(requested && probes) {
            plan.config_support_files.clear();
            return plan;
        }
        let probed = probe_inputs
            .into_par_iter()
            .filter_map(|(path, input)| {
                let probed = super::probes::probe_source(&input.source, &path, &input.options)?;
                Some((path, probed))
            })
            .collect();
        plan.probes = Some(plan_probes(
            root,
            probed,
            (&plan.files, &plan.config_support_files),
            &[&workers],
        ));
        plan
    }
}

pub(super) fn build(
    inputs: &MutationPlanInputs<'_>,
    request: &MutationPlanRequest,
) -> Result<MutationPlan, MutationPlanError> {
    Ok(build_staged(inputs, request)?.finish(
        inputs.root,
        request.flags.contains(MutationPlanRequestFlags::PROBES),
    ))
}

impl<'a> Context<'a> {
    fn new(inputs: &'a MutationPlanInputs<'a>, request: &'a MutationPlanRequest) -> Self {
        let graph = inputs.graph.as_graph();
        Self {
            inputs,
            request,
            graph,
            modules: inputs
                .modules
                .iter()
                .map(|module| (module.file_id, module))
                .collect(),
            dead_files: inputs
                .results
                .unused_files
                .iter()
                .map(|finding| finding.file.path.as_path())
                .collect(),
            options: MutationOptions {
                operators: request
                    .operators
                    .clone()
                    .unwrap_or_else(|| Operator::DEFAULT.to_vec()),
                ranges: None,
                record_exports: request
                    .flags
                    .contains(MutationPlanRequestFlags::RECORD_EXPORTS),
                observe: request.flags.contains(MutationPlanRequestFlags::OBSERVE),
                requested: request
                    .mutant_ids
                    .iter()
                    .flatten()
                    .cloned()
                    .map(super::MutantId)
                    .collect(),
                ..MutationOptions::default()
            },
            test_entries: FxHashMap::default(),
            runner_unreached: FxHashSet::default(),
            runner_entries: runner_entries(inputs),
            child_roots: FxHashMap::default(),
            child_covered: FxHashSet::default(),
            database_files: database_files(graph),
            build_tool: inputs.framework_config_exports.map_or_default(|exports| {
                super::build_tool::build_tool_reach(graph, inputs.root, exports)
            }),
            constant_parameters: super::constant_condition::ConstantParameters::new(
                &inputs.results.constant_parameters,
            ),
            authored: authored_by_file(&request.authored),
            server_fn_imports: FxHashMap::default(),
        }
    }
}

/// Drops the test entries that the test runner does not execute, and records
/// each file that then has no entry.
fn keep_runner_entries(context: &mut Context<'_>) {
    for (&file_id, entries) in &mut context.test_entries {
        let before = entries.len();
        entries.retain(|entry| context.runner_entries.contains(entry));
        if before > 0 && entries.is_empty() {
            context.runner_unreached.insert(file_id);
        }
    }
}

pub(super) fn build_staged(
    inputs: &MutationPlanInputs<'_>,
    request: &MutationPlanRequest,
) -> Result<StagedPlan, MutationPlanError> {
    let mut context = Context::new(inputs, request);
    let graph = context.graph;
    let (candidates, unmatched_paths) = select_files(&context);
    populate_server_fn_imports(&mut context, &candidates);
    let reachable: Vec<FileId> = candidates
        .iter()
        .map(|candidate| candidate.file_id)
        .filter(|&file_id| graph.is_test_reachable(file_id))
        .collect();
    context.test_entries = graph.test_entry_points_reaching(&reachable);
    keep_runner_entries(&mut context);
    add_child_entries(&mut context, &candidates);
    let mut outcomes: Vec<FileOutcome> = candidates
        .par_iter()
        .map(|candidate| plan_file(&context, candidate))
        .collect();
    let mut equivalents: Vec<_> = outcomes
        .iter_mut()
        .flat_map(|outcome| std::mem::take(&mut outcome.equivalents))
        .collect();
    equivalents.sort_by(|a, b| (&a.file, a.mutant.span).cmp(&(&b.file, b.mutant.span)));

    let (
        mut files,
        mutants,
        skipped_files,
        mut probe_inputs,
        reverts_skipped,
        authored,
        overlay_sources,
    ) = join_outcomes(outcomes)?;
    let authored = super::authored::complete(&request.authored, authored, &skipped_files);
    let mutants = select_mutants(request, mutants);

    let (overlay_sources, overlay_file_test_files) =
        collect_overlay_inputs(&authored, request, &files, overlay_sources);

    let runnable: FxHashSet<&str> = mutants
        .iter()
        .filter(|entry| {
            is_ranked(entry.disposition)
                || (request.dry_run_scope == crate::programmatic::mutation::DryRunScope::AllListed
                    && entry.disposition == MutantDisposition::NoCoverage)
        })
        .map(|entry| entry.file.as_str())
        .collect();
    files.retain(|file| runnable.contains(file.path.as_str()));
    let test_files = plan_test_files(&files);
    let reach = super::reach::test_reach(graph, inputs.root, &test_files, &context.child_roots);
    let support = super::reach::support_files(
        graph,
        inputs.root,
        inputs.setup_files,
        request.runner_config.as_deref(),
    );
    let imports_root_manifest =
        imports_root_manifest(inputs, [&reach.files, &test_files, &support.all.files]);
    probe_inputs.retain(|path, _| runnable.contains(path.as_str()));
    let (config_support_files, workers) = probe_files(request, inputs, &reach, &support.all);
    let (reach_files, test_file_reach) = merge_overlay_reach(
        graph,
        inputs.root,
        &context.child_roots,
        reach,
        &test_files,
        &overlay_file_test_files,
    );
    let server_fn_imports = server_fn_imports_by_path(&candidates, &context.server_fn_imports);
    let mut plan = MutationPlan {
        id_epoch: super::IdEpoch::CURRENT.0,
        probes: None,
        config_support_files,
        setup_support_files: support.setup,
        imports_root_manifest,
        content_files: Vec::new(),
        files,
        counts: count(&mutants),
        mutants,
        equivalents,
        reach_files,
        test_file_reach,
        support_files: support.all.files,
        test_files,
        no_test_files: context.runner_entries.is_empty(),
        framework_config_checked: inputs.framework_config_exports.is_some(),
        skipped_files,
        unmatched_paths,
        skipped_tests: skipped_tests(&context),
        changed_test_files: changed_test_files(&context),
        reverts_skipped,
        authored,
        overlay_sources,
        overlay_file_test_files,
        server_fn_imports,
    };
    plan.content_files = content_files(inputs, request, &context.runner_entries, &plan);
    Ok(StagedPlan {
        plan,
        probe_inputs,
        workers,
        requested: request.flags.contains(MutationPlanRequestFlags::PROBES),
    })
}

fn populate_server_fn_imports(context: &mut Context<'_>, candidates: &[Candidate<'_>]) {
    let candidate_ids: Vec<FileId> = candidates
        .iter()
        .map(|candidate| candidate.file_id)
        .collect();
    context.server_fn_imports =
        super::server_fn::resolve_imports(context.graph, &context.modules, &candidate_ids);
}

fn server_fn_imports_by_path(
    candidates: &[Candidate<'_>],
    resolved: &FxHashMap<FileId, BTreeMap<(String, String), ServerFnBinding>>,
) -> BTreeMap<String, BTreeMap<(String, String), ServerFnBinding>> {
    candidates
        .iter()
        .filter_map(|candidate| {
            let imports = resolved.get(&candidate.file_id)?;
            (!imports.is_empty()).then(|| (candidate.rel.clone(), imports.clone()))
        })
        .collect()
}

type OverlayInputs = (
    std::collections::BTreeMap<String, std::sync::Arc<str>>,
    std::collections::BTreeMap<String, Vec<String>>,
);

/// Retains source texts and static test files for files with a selected
/// overlay edit, keeping them separate from switch `plan.files`.
fn collect_overlay_inputs(
    authored: &[super::AuthoredOutcome],
    request: &MutationPlanRequest,
    files: &[PlannedFile],
    mut overlay_sources: std::collections::BTreeMap<String, std::sync::Arc<str>>,
) -> OverlayInputs {
    let overlay_files: FxHashSet<&str> = authored
        .iter()
        .filter_map(|outcome| match &outcome.binding {
            super::AuthoredBinding::Overlay(overlay)
                if request
                    .mutant_ids
                    .as_ref()
                    .is_none_or(|ids| ids.contains(overlay.id.as_str())) =>
            {
                Some(outcome.file.as_str())
            }
            _ => None,
        })
        .collect();
    overlay_sources.retain(|path, _| overlay_files.contains(path.as_str()));
    let overlay_file_test_files = files
        .iter()
        .filter(|file| overlay_files.contains(file.path.as_str()))
        .map(|file| (file.path.clone(), file.static_test_files.clone()))
        .collect();
    (overlay_sources, overlay_file_test_files)
}

/// Adds static reach entries for test files that only overlay edits use, so
/// the result cache can hash their reach without altering switch `test_files`
/// or probes.
fn merge_overlay_reach(
    graph: &ModuleGraph,
    root: &Path,
    child_roots: &FxHashMap<FileId, Vec<FileId>>,
    mut reach: TestReach,
    switch_test_files: &[String],
    overlay_file_test_files: &std::collections::BTreeMap<String, Vec<String>>,
) -> (Vec<String>, std::collections::BTreeMap<String, Vec<u32>>) {
    let switch_set: FxHashSet<&str> = switch_test_files.iter().map(String::as_str).collect();
    let extra_tests: Vec<String> = overlay_file_test_files
        .values()
        .flatten()
        .filter(|file| !switch_set.contains(file.as_str()))
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if extra_tests.is_empty() {
        return (reach.files, reach.reach);
    }
    let extra = super::reach::test_reach(graph, root, &extra_tests, child_roots);
    let mut index_of: FxHashMap<String, u32> = reach
        .files
        .iter()
        .enumerate()
        .filter_map(|(idx, path)| u32::try_from(idx).ok().map(|idx| (path.clone(), idx)))
        .collect();
    for (test_file, indices) in extra.reach {
        let mut mapped = Vec::with_capacity(indices.len());
        for idx in indices {
            let Some(path) = extra.files.get(idx as usize) else {
                continue;
            };
            let target = if let Some(&existing) = index_of.get(path) {
                existing
            } else {
                let Ok(next) = u32::try_from(reach.files.len()) else {
                    continue;
                };
                reach.files.push(path.clone());
                index_of.insert(path.clone(), next);
                next
            };
            mapped.push(target);
        }
        reach.reach.insert(test_file, mapped);
    }
    (reach.files, reach.reach)
}

/// The authored edits of a request, by file.
fn authored_by_file(
    requests: &[super::AuthoredRequest],
) -> FxHashMap<&str, Vec<&super::AuthoredRequest>> {
    let mut by_file: FxHashMap<&str, Vec<&super::AuthoredRequest>> = FxHashMap::default();
    for request in requests {
        by_file
            .entry(request.file.as_str())
            .or_default()
            .push(request);
    }
    by_file
}

/// The runner config modules with their reach, and the files that get a
/// probed copy, of a request with probes. A request without probes has
/// neither.
fn probe_files(
    request: &MutationPlanRequest,
    inputs: &MutationPlanInputs<'_>,
    reach: &TestReach,
    support: &ReachedFiles,
) -> (Vec<String>, Vec<String>) {
    if !request.flags.contains(MutationPlanRequestFlags::PROBES) {
        return (Vec::new(), Vec::new());
    }
    let graph = inputs.graph.as_graph();
    (
        super::reach::config_files(
            graph,
            inputs.root,
            inputs.modules,
            request.runner_config.as_deref(),
        ),
        worker_files(reach, support),
    )
}

/// The files of the test reach and of the support files that get a probed
/// copy. An external file has no graph node, so it gets no copy.
fn worker_files(reach: &TestReach, support: &ReachedFiles) -> Vec<String> {
    let external: FxHashSet<&str> = reach
        .external
        .iter()
        .chain(&support.external)
        .map(String::as_str)
        .collect();
    reach
        .files
        .iter()
        .chain(&support.files)
        .filter(|path| !external.contains(path.as_str()))
        .cloned()
        .collect()
}

type JoinedOutcomes = (
    Vec<PlannedFile>,
    Vec<RankEntry>,
    Vec<SkippedFile>,
    std::collections::BTreeMap<String, ProbeInput>,
    Vec<super::RevertSkip>,
    Vec<super::AuthoredOutcome>,
    std::collections::BTreeMap<String, std::sync::Arc<str>>,
);

/// Joins the outcomes of the files: the planned files, the mutants, the
/// skipped files, the probe input of each planned file, the skipped
/// reverts sorted by file and line, the authored outcomes, and the overlay
/// source texts.
fn join_outcomes(mut outcomes: Vec<FileOutcome>) -> Result<JoinedOutcomes, MutationPlanError> {
    check_ids(&mut outcomes);
    let mut joined: JoinedOutcomes = Default::default();
    for outcome in outcomes {
        if let Some(error) = outcome.fault {
            return Err(error);
        }
        if let Some(file) = &outcome.file {
            if let Some(probe) = outcome.probe {
                joined.3.insert(file.path.clone(), probe);
            }
            if let Some(source) = outcome.overlay_source {
                joined.6.insert(file.path.clone(), source);
            }
        }
        joined.0.extend(outcome.file);
        joined.1.extend(outcome.mutants);
        joined.2.extend(outcome.skipped);
        joined.4.extend(outcome.reverts_skipped);
        joined.5.extend(outcome.authored);
    }
    joined
        .4
        .sort_by(|left, right| (&left.file, left.line).cmp(&(&right.file, right.line)));
    Ok(joined)
}

/// Check all IDs before selection can hide a collision. Use the bindings
/// for authored edits because two edits can refer to the same switch.
fn check_ids(outcomes: &mut [FileOutcome]) {
    let mut seen = FxHashSet::default();
    for outcome in outcomes {
        let ranked = outcome
            .mutants
            .iter()
            .map(|entry| &entry.planned.mutant)
            .filter(|mutant| mutant.operator != Operator::Authored)
            .map(|mutant| &mutant.id);
        let authored = outcome
            .authored
            .iter()
            .filter_map(|entry| match &entry.binding {
                super::AuthoredBinding::Switch(id) => Some(id),
                super::AuthoredBinding::Overlay(overlay) => Some(&overlay.id),
                super::AuthoredBinding::Rejected(_) => None,
            });
        if let Some(id) = ranked.chain(authored).find(|&id| !seen.insert(id)) {
            outcome.fault = Some(MutationPlanError::IdCollision(id.clone()));
            return;
        }
    }
}

/// The probed files of a plan: `probed`, the probed code of the files with a
/// mutant, and a probed copy of each other script file of `worker_files`.
/// The files of `config` load in the main process of the runner, where no
/// probe records, so they get no copy.
fn plan_probes(
    root: &Path,
    mut probed: std::collections::BTreeMap<String, super::ProbedFile>,
    (files, config): (&[PlannedFile], &[String]),
    worker_files: &[&[String]],
) -> super::PlanProbes {
    let planned: FxHashSet<&str> = files
        .iter()
        .map(|file| file.path.as_str())
        .chain(config.iter().map(String::as_str))
        .collect();
    let worker_files: Vec<String> = worker_files
        .iter()
        .flat_map(|list| list.iter())
        .cloned()
        .collect::<BTreeSet<String>>()
        .into_iter()
        .collect();
    probed.extend(super::probes::probe_reach_files(
        root,
        &worker_files,
        &planned,
    ));
    super::PlanProbes { files: probed }
}

/// The mutants of the plan after the id selection, the sampling and the
/// `max_mutants` limit of `request`, ranked.
fn select_mutants(
    request: &MutationPlanRequest,
    mut mutants: Vec<RankEntry>,
) -> Vec<PlannedMutant> {
    if let Some(ids) = &request.mutant_ids {
        prune_unselected(&mut mutants, ids);
    }
    if let Some(per_line) = request.mutants_per_line {
        super::sampling::sample_per_line(&mut mutants, per_line);
    }
    rank(&mut mutants, request.max_mutants);
    mutants
        .into_iter()
        .map(|mut entry| {
            entry.planned.in_diff = entry.in_diff;
            entry.planned
        })
        .collect()
}

/// Prunes each mutant that is not in `ids` and that no other rule pruned.
fn prune_unselected(mutants: &mut [RankEntry], ids: &BTreeSet<String>) {
    for entry in mutants {
        if !ids.contains(entry.planned.mutant.id.as_str())
            && !matches!(entry.planned.disposition, MutantDisposition::Pruned(_))
        {
            entry.planned.disposition = MutantDisposition::Pruned(PruneReason::NotSelected);
        }
    }
}

/// The runner test entry points whose path the diff of a changed-code scope
/// changes. Empty for the other scopes.
fn changed_test_nodes<'a>(context: &Context<'a>) -> Vec<&'a fallow_graph::graph::ModuleNode> {
    let MutationScope::ChangedSinceBase(diff) = &context.request.scope else {
        return Vec::new();
    };
    let root = context.inputs.root;
    context
        .graph
        .test_entry_points
        .iter()
        .filter(|&entry| context.runner_entries.contains(entry))
        .filter_map(|&entry| context.graph.module(entry))
        .filter(|node| {
            diff.key_for(&node.path, root)
                .is_some_and(|key| diff.changes_path(&key))
        })
        .collect()
}

/// The root-relative paths of [`changed_test_nodes`], sorted.
fn changed_test_files(context: &Context<'_>) -> Vec<String> {
    let mut files: Vec<String> = changed_test_nodes(context)
        .into_iter()
        .map(|node| relative_key_path(&node.path, context.inputs.root))
        .collect();
    files.sort();
    files
}

/// The skipped and todo tests in the runner test files that the diff of a
/// changed-code scope changes. A file counts when the diff changes its path
/// (an added, modified or deleted line), also when it reaches no changed
/// source. A deleted file is not on disk, so it has no test. The other scopes
/// have none.
fn skipped_tests(context: &Context<'_>) -> Vec<super::SkippedTest> {
    let root = context.inputs.root;
    let nodes = changed_test_nodes(context);
    let mut tests: Vec<super::SkippedTest> = nodes
        .par_iter()
        .flat_map_iter(|node| {
            let rel = relative_key_path(&node.path, root);
            let found = Layout::from_path(&rel)
                .zip(std::fs::read_to_string(&node.path).ok())
                .map(|(layout, text)| {
                    let source = text.strip_prefix(BOM).unwrap_or(&text);
                    super::skipped_tests::skipped_tests_in(&rel, source, layout)
                });
            found.into_iter().flatten()
        })
        .collect();
    tests.sort();
    tests
}

fn is_mutation_ignored(context: &Context<'_>, rel: &str) -> bool {
    context
        .inputs
        .mutation_ignore
        .is_some_and(|ignore| ignore.is_match(rel))
}

fn matches_mutation_include(context: &Context<'_>, rel: &str) -> bool {
    context
        .inputs
        .mutation_include
        .is_none_or(|include| include.is_match(rel))
}

fn mark_matching_paths(file: &Path, root: &Path, paths: &[PathBuf], flags: &mut [bool]) -> bool {
    let mut selected = false;
    for (index, path) in paths.iter().enumerate() {
        if in_path(file, root, path) {
            flags[index] = true;
            selected = true;
        }
    }
    selected
}

fn collect_unmatched_paths(
    context: &Context<'_>,
    matched: &[bool],
    mutation_ignored: &[bool],
) -> Vec<UnmatchedPath> {
    let root = context.inputs.root;
    let mut unmatched: Vec<UnmatchedPath> = match &context.request.scope {
        MutationScope::Paths(paths) => paths
            .iter()
            .enumerate()
            .filter(|(index, _)| !matched[*index])
            .map(|(index, path)| UnmatchedPath {
                path: path.to_string_lossy().replace('\\', "/"),
                reason: if mutation_ignored[index] {
                    UnmatchedReason::MutationIgnored
                } else {
                    super::unmatched::reason(
                        root,
                        &root.join(path),
                        context.inputs.ignore_patterns,
                        context.inputs.ignore_workspaces,
                    )
                },
            })
            .collect(),
        _ => Vec::new(),
    };
    unmatched.sort();
    unmatched.dedup();
    unmatched
}

/// The source files in scope, sorted by root-relative path. Test code, test
/// support, declaration files and files that are not JavaScript, TypeScript,
/// Vue, Svelte or Astro are never selected.
/// Test code is a test entry point of the graph (a file that the runner
/// config makes a test) or a file that the test path rule matches.
/// `mutation.ignore` excludes matching files across every scope.
/// `mutation.include` filters `--all` and changed-code scopes; explicit
/// `Paths` entries override `mutation.include`.
/// The second value holds the `Paths` scope entries that select no file.
fn select_files<'a>(context: &Context<'a>) -> (Vec<Candidate<'a>>, Vec<UnmatchedPath>) {
    let root = context.inputs.root;
    let path_count = match &context.request.scope {
        MutationScope::Paths(paths) => paths.len(),
        _ => 0,
    };
    let mut matched = vec![false; path_count];
    let mut mutation_ignored = vec![false; path_count];
    let mut candidates: Vec<Candidate<'a>> = context
        .graph
        .modules()
        .iter()
        .filter_map(|node| {
            let rel = relative_key_path(&node.path, root);
            let layout = Layout::from_path(&rel)?;
            if is_declaration_file_path(&node.path)
                || context.graph.test_entry_points.contains(&node.file_id)
                || crate::test_paths::is_test_path_str(root, &rel)
            {
                return None;
            }
            if is_mutation_ignored(context, &rel) {
                if let MutationScope::Paths(paths) = &context.request.scope {
                    mark_matching_paths(&node.path, root, paths, &mut mutation_ignored);
                }
                return None;
            }
            let added_lines = match &context.request.scope {
                MutationScope::ChangedSinceBase(diff) => {
                    if !matches_mutation_include(context, &rel) {
                        return None;
                    }
                    let key = diff.key_for(&node.path, root)?;
                    // A file with only removed lines has no added line, and
                    // only its `reverted-change` mutants can select it.
                    let added = match diff.added_lines_in(&key) {
                        Some(added) => added.iter().copied().collect(),
                        None if context.request.base_sources.contains_key(&rel) => Vec::new(),
                        None => return None,
                    };
                    let mut lines: Vec<u64> = added;
                    lines.sort_unstable();
                    Some(lines)
                }
                MutationScope::All => {
                    if !matches_mutation_include(context, &rel) {
                        return None;
                    }
                    None
                }
                MutationScope::Paths(paths) => {
                    if !mark_matching_paths(&node.path, root, paths, &mut matched) {
                        return None;
                    }
                    None
                }
            };
            Some(Candidate {
                file_id: node.file_id,
                path: &node.path,
                rel,
                layout,
                module: context.modules.get(&node.file_id).copied(),
                added_lines,
            })
        })
        .collect();
    candidates.sort_by(|left, right| left.rel.cmp(&right.rel));
    let unmatched = collect_unmatched_paths(context, &matched, &mutation_ignored);
    (candidates, unmatched)
}

fn in_path(file: &Path, root: &Path, selected: &Path) -> bool {
    let selected: PathBuf = if selected.is_absolute() {
        selected.to_path_buf()
    } else {
        root.join(selected)
    };
    let file = dunce::simplified(file);
    file.starts_with(dunce::simplified(&selected))
}

fn plan_file(context: &Context<'_>, candidate: &Candidate<'_>) -> FileOutcome {
    let flags = context.request.flags;
    let skipped = |reason| skipped_file(&candidate.rel, reason);
    if flags.contains(MutationPlanRequestFlags::SKIP_COMPONENT_FILES)
        && matches!(candidate.layout, Layout::Component(_))
    {
        return skipped(SkipReason::RunnerCannotLoad);
    }
    let Some(module) = candidate.module else {
        return skipped(SkipReason::NotAnalyzed);
    };
    let Ok(bytes) = std::fs::read(candidate.path) else {
        return skipped(SkipReason::Unreadable);
    };
    let Ok(raw) = std::str::from_utf8(&bytes) else {
        return skipped(SkipReason::Unreadable);
    };
    let source = raw.strip_prefix(BOM).unwrap_or(raw);
    if xxhash_rust::xxh3::xxh3_64(source.as_bytes()) != module.content_hash {
        return skipped(SkipReason::Stale);
    }
    let mut options = file_mutation_options(context, candidate, source);
    let requests = context
        .authored
        .get(candidate.rel.as_str())
        .map_or(&[][..], Vec::as_slice);
    let mut authored = super::authored::FileEdits::bind(requests, candidate.layout, source, &bytes);
    let mut instrumented = match authored.instrument(
        &|options| candidate.layout.instrument(source, &candidate.rel, options),
        &mut options,
    ) {
        Ok(instrumented) => instrumented,
        Err(error) => return instrumentation_failure(&candidate.rel, error),
    };
    let reverts_skipped = instrumented
        .reverts_skipped
        .iter()
        .map(|skip| super::RevertSkip {
            file: candidate.rel.clone(),
            function: skip.function.name.clone(),
            line: skip.line,
            reason: skip.reason,
        })
        .collect();
    let covered = (context.graph.is_test_reachable(candidate.file_id)
        && !context.runner_unreached.contains(&candidate.file_id))
        || context.child_covered.contains(&candidate.file_id);
    let facts = FileFacts::new(context, candidate, module, source, covered);
    let mut mutants = assign(
        candidate,
        &facts,
        covered,
        std::mem::take(&mut instrumented.mutants),
    );
    prune_base_sinks(context, candidate, &instrumented, &mut mutants);
    let (mut instrumented, options) =
        match without_pruned(candidate, source, options, &mutants, instrumented) {
            Ok(result) => result,
            Err(error) => return instrumentation_failure(&candidate.rel, error),
        };
    let probe = flags
        .contains(MutationPlanRequestFlags::PROBES)
        .then(|| ProbeInput {
            source: source.to_owned(),
            options: options.clone(),
        });
    if !matches!(candidate.layout, Layout::Component(_)) {
        context
            .constant_parameters
            .mark(candidate.path, source, &mut mutants);
    }
    attach_test_reach(context, candidate, source, covered, &mut mutants);
    let static_test_files = if covered {
        static_test_files(context, candidate.file_id)
    } else {
        Vec::new()
    };
    FileOutcome {
        fault: None,
        probe,
        equivalents: take_equivalents(&candidate.rel, &mut instrumented),
        overlay_source: overlay_source_for(&authored.outcomes, source),
        file: Some(planned_file(
            candidate,
            &bytes,
            instrumented,
            static_test_files,
        )),
        mutants,
        skipped: None,
        reverts_skipped,
        authored: authored.outcomes,
    }
}

/// Builds per-file instrumentation options from shared plan options and
/// candidate-specific facts.
fn file_mutation_options(
    context: &Context<'_>,
    candidate: &Candidate<'_>,
    source: &str,
) -> MutationOptions {
    let mut options = context.options.clone();
    if let Some(imports) = context.server_fn_imports.get(&candidate.file_id) {
        options.server_fn_imports = imports.clone();
    }
    options.ranges = candidate
        .added_lines
        .as_deref()
        .map(|lines| added_line_ranges(source, lines));
    if context
        .request
        .flags
        .contains(MutationPlanRequestFlags::FUNCTION_SCOPE)
    {
        widen_to_functions(candidate, source, &mut options);
    }
    options.base_source = context.request.base_sources.get(&candidate.rel).cloned();
    options
}

/// Moves the equivalent mutants out of the instrumented `file`.
fn take_equivalents(file: &str, instrumented: &mut Instrumented) -> Vec<super::EquivalentMutant> {
    std::mem::take(&mut instrumented.skipped)
        .into_iter()
        .map(|entry| super::EquivalentMutant {
            file: file.to_owned(),
            mutant: entry.mutant,
            reason: entry.reason,
        })
        .collect()
}

fn overlay_source_for(
    outcomes: &[super::AuthoredOutcome],
    source: &str,
) -> Option<std::sync::Arc<str>> {
    outcomes
        .iter()
        .any(|outcome| matches!(outcome.binding, super::AuthoredBinding::Overlay(_)))
        .then(|| std::sync::Arc::<str>::from(source))
}

/// Prunes each `reverted-change` mutant whose base body calls a side-effect
/// sink, unless the run allows side effects. See `revert_sinks`.
fn prune_base_sinks(
    context: &Context<'_>,
    candidate: &Candidate<'_>,
    instrumented: &Instrumented,
    mutants: &mut [RankEntry],
) {
    if context
        .request
        .flags
        .contains(MutationPlanRequestFlags::ALLOW_SIDE_EFFECTS)
        || instrumented.revert_bases.is_empty()
    {
        return;
    }
    let Some(base) = context.request.base_sources.get(&candidate.rel) else {
        return;
    };
    let database = database_reach(context, candidate.file_id);
    let starts =
        super::revert_sinks::base_sink_starts(candidate.path, base, candidate.layout, database);
    for entry in mutants {
        let Some(&(from, to)) = instrumented.revert_bases.get(&entry.planned.mutant.id) else {
            continue;
        };
        let pruned = matches!(entry.planned.disposition, MutantDisposition::Pruned(_));
        if !pruned && starts.iter().any(|&start| from <= start && start < to) {
            entry.planned.disposition = MutantDisposition::Pruned(PruneReason::SideEffectSink);
        }
    }
}

fn instrumentation_failure(path: &str, error: MutationError) -> FileOutcome {
    let reason = match error {
        MutationError::IdCollision { id, .. } => {
            return FileOutcome {
                fault: Some(MutationPlanError::IdCollision(id)),
                ..FileOutcome::default()
            };
        }
        MutationError::Parse { .. } | MutationError::ProbePlacement => SkipReason::Parse,
        MutationError::ReservedName { .. } => SkipReason::ReservedName,
        MutationError::TooLarge => SkipReason::TooLarge,
    };
    skipped_file(path, reason)
}

fn skipped_file(path: &str, reason: SkipReason) -> FileOutcome {
    FileOutcome {
        skipped: Some(SkippedFile {
            path: path.to_owned(),
            reason,
        }),
        ..FileOutcome::default()
    }
}

/// The instrumented copy without the pruned mutants. No run activates a
/// pruned mutant, so the copy keeps its original text. A plugin of the build
/// tool can read a config value with a static parse of the copy, for example
/// the `codeSplitGroupings` of a TanStack Router route. The ids of the other
/// mutants do not change.
fn without_pruned(
    candidate: &Candidate<'_>,
    source: &str,
    mut options: MutationOptions,
    mutants: &[RankEntry],
    instrumented: Instrumented,
) -> Result<(Instrumented, MutationOptions), MutationError> {
    options.excluded = mutants
        .iter()
        .filter(|entry| matches!(entry.planned.disposition, MutantDisposition::Pruned(_)))
        .map(|entry| entry.planned.mutant.id.clone())
        .collect();
    if options.excluded.is_empty() {
        return Ok((instrumented, options));
    }
    let instrumented = candidate
        .layout
        .instrument(source, &candidate.rel, &options)?;
    Ok((instrumented, options))
}

/// Widens the changed-line ranges of `options` to the functions that hold the
/// changed lines. The function spans come from the syntax tree, so the
/// operator filter does not hide a function.
fn widen_to_functions(candidate: &Candidate<'_>, source: &str, options: &mut MutationOptions) {
    let (Some(lines), Some(ranges)) = (candidate.added_lines.as_deref(), options.ranges.take())
    else {
        return;
    };
    let functions = function_spans(source, candidate.layout);
    options.ranges = Some(super::function_scope::widened_ranges(
        source, lines, ranges, &functions,
    ));
}

fn planned_file(
    candidate: &Candidate<'_>,
    bytes: &[u8],
    instrumented: Instrumented,
    static_test_files: Vec<String>,
) -> PlannedFile {
    PlannedFile {
        path: candidate.rel.clone(),
        source_sha256: lowercase_hex(&Sha256::digest(bytes)),
        instrumented_code: instrumented.code,
        static_test_files,
    }
}

fn lowercase_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        })
}

/// The byte ranges of the added lines. A range covers the line text and its
/// line break, and adjacent lines merge into one range.
fn added_line_ranges(source: &str, lines: &[u64]) -> Vec<(u32, u32)> {
    let starts: Vec<usize> = std::iter::once(0)
        .chain(source.match_indices('\n').map(|(index, _)| index + 1))
        .collect();
    let mut ranges: Vec<(u32, u32)> = Vec::new();
    for &line in lines {
        let Some(index) = usize::try_from(line)
            .ok()
            .and_then(|line| line.checked_sub(1))
        else {
            continue;
        };
        let Some(&start) = starts.get(index) else {
            continue;
        };
        let end = starts.get(index + 1).copied().unwrap_or(source.len());
        let (Ok(start), Ok(end)) = (u32::try_from(start), u32::try_from(end)) else {
            continue;
        };
        match ranges.last_mut() {
            Some(last) if last.1 == start => last.1 = end,
            _ => ranges.push((start, end)),
        }
    }
    ranges
}

/// The per-file facts that decide a disposition.
struct FileFacts<'a> {
    file_prune: Option<PruneReason>,
    framework_regions: Vec<(u32, u32)>,
    sink_regions: SinkRegions,
    complexity: FxHashMap<(u32, u32), &'a FunctionComplexity>,
    line_offsets: &'a [u32],
    added_lines: Option<&'a [u64]>,
}

impl<'a> FileFacts<'a> {
    fn new(
        context: &Context<'_>,
        candidate: &'a Candidate<'a>,
        module: &'a ModuleInfo,
        source: &str,
        covered: bool,
    ) -> Self {
        let file_prune = file_prune(context, candidate, source, covered);
        let framework_regions = context
            .inputs
            .framework_config_exports
            .and_then(|exports| {
                let names = exports.exports_for(&candidate.rel)?;
                let config_file = exports.is_config_file(&candidate.rel);
                Some(framework_regions(
                    module,
                    names,
                    config_file,
                    source,
                    candidate.layout,
                ))
            })
            .unwrap_or_default();
        // A sink in a component template does not run when the module
        // loads, so only the sinks in the script blocks count.
        let script_spans = candidate.layout.script_spans(source);
        let in_script = |start: u32| {
            script_spans
                .as_ref()
                .is_none_or(|spans| spans.iter().any(|&(from, to)| from <= start && start < to))
        };
        let sink_starts = if context
            .request
            .flags
            .contains(MutationPlanRequestFlags::ALLOW_SIDE_EFFECTS)
        {
            Vec::new()
        } else {
            let database = database_reach(context, candidate.file_id);
            let mut starts =
                super::side_effect_calls::sink_starts(module, source, candidate.layout, database);
            starts.retain(|&start| in_script(start));
            starts
        };
        let sink_regions = SinkRegions::new(&sink_starts, source, candidate.layout);
        Self {
            file_prune,
            framework_regions,
            sink_regions,
            complexity: module
                .complexity
                .iter()
                .map(|function| ((function.line, function.col), function))
                .collect(),
            line_offsets: &module.line_offsets,
            added_lines: candidate.added_lines.as_deref(),
        }
    }

    fn function(&self, function: &fallow_mutation::FunctionRef) -> FunctionFacts {
        let (line, col) = byte_offset_to_line_col(self.line_offsets, function.span.0);
        let end = function.span.1.saturating_sub(1).max(function.span.0);
        let end_line = byte_offset_to_line_col(self.line_offsets, end).0;
        let measured = self.complexity.get(&(line, col));
        let in_diff = self.span_in_diff(function.span);
        FunctionFacts {
            name: measured
                .map(|function| function.name.clone())
                .or_else(|| function.name.clone()),
            span: function.span,
            line,
            end_line,
            cyclomatic: measured.map(|function| function.cyclomatic),
            in_diff,
        }
    }

    /// Whether the byte span is on an added line of the diff. The check does
    /// not need an enclosing function, so a top-level mutant on an added line
    /// is in the diff too.
    fn span_in_diff(&self, span: (u32, u32)) -> bool {
        let Some(lines) = self.added_lines else {
            return false;
        };
        let first = byte_offset_to_line_col(self.line_offsets, span.0).0;
        let end = span.1.saturating_sub(1).max(span.0);
        let last = byte_offset_to_line_col(self.line_offsets, end).0;
        has_line_between(lines, first, last)
    }

    fn disposition(&self, mutant: &fallow_mutation::Mutant, covered: bool) -> MutantDisposition {
        if let Some(reason) = self.file_prune {
            return MutantDisposition::Pruned(reason);
        }
        let function = mutant
            .enclosing_function
            .as_ref()
            .map(|function| function.span);
        let in_config = self.framework_regions.iter().any(|&region| {
            contains(region, mutant.span) && function.is_none_or(|span| !contains(region, span))
        });
        if in_config {
            return MutantDisposition::Pruned(PruneReason::FrameworkConfig);
        }
        if self.sink_regions.holds(mutant.span, function.is_some()) {
            return MutantDisposition::Pruned(PruneReason::SideEffectSink);
        }
        if covered {
            MutantDisposition::Planned
        } else {
            MutantDisposition::NoCoverage
        }
    }
}

/// The prune reason that holds for each mutant of the file, if any. A tool
/// config file that only the build tool loads gets the `framework-config`
/// reason for each mutant, also in a plugin hook. A tool config file that a
/// runner test or an application entry reaches keeps its function mutants,
/// because that code can run outside the build tool.
fn file_prune(
    context: &Context<'_>,
    candidate: &Candidate<'_>,
    source: &str,
    covered: bool,
) -> Option<PruneReason> {
    if is_generated(candidate.path, source) {
        return Some(PruneReason::Generated);
    }
    if context.dead_files.contains(candidate.path) {
        return Some(PruneReason::DeadCode);
    }
    let config_file = context
        .inputs
        .framework_config_exports
        .is_some_and(|exports| exports.is_config_file(&candidate.rel));
    let shared = context
        .build_tool
        .shared_configs
        .contains(&candidate.file_id);
    if config_file && !covered && !shared {
        return Some(PruneReason::FrameworkConfig);
    }
    if context.build_tool.only.contains(&candidate.file_id) {
        return Some(PruneReason::BuildToolOnly);
    }
    None
}

/// Whether the sorted `lines` hold a line from `first` to `last`, both
/// included.
pub(super) fn has_line_between(lines: &[u64], first: u32, last: u32) -> bool {
    let index = lines.partition_point(|&line| line < u64::from(first));
    lines
        .get(index)
        .is_some_and(|&line| line <= u64::from(last))
}

const fn contains(outer: (u32, u32), inner: (u32, u32)) -> bool {
    outer.0 <= inner.0 && inner.1 <= outer.1
}

fn assign(
    candidate: &Candidate<'_>,
    facts: &FileFacts<'_>,
    covered: bool,
    mutants: Vec<fallow_mutation::Mutant>,
) -> Vec<RankEntry> {
    mutants
        .into_iter()
        .map(|mutant| {
            let in_diff = facts.span_in_diff(mutant.span);
            RankEntry {
                in_diff,
                planned: PlannedMutant {
                    disposition: facts.disposition(&mutant, covered),
                    function: mutant
                        .enclosing_function
                        .as_ref()
                        .map(|function| facts.function(function)),
                    file: candidate.rel.clone(),
                    rank: None,
                    test_reach: None,
                    constant_parameter: false,
                    in_diff,
                    mutant,
                },
            }
        })
        .collect()
}

/// Sets the test reach of each mutant that no static rule prunes. The value
/// exports of the file are classified once, with the same test-file rule as
/// the test reach of `audit`.
fn attach_test_reach(
    context: &Context<'_>,
    candidate: &Candidate<'_>,
    source: &str,
    covered: bool,
    mutants: &mut [RankEntry],
) {
    if mutants
        .iter()
        .all(|entry| matches!(entry.planned.disposition, MutantDisposition::Pruned(_)))
    {
        return;
    }
    // No test that runs loads a file that only type tests reach.
    if context.runner_unreached.contains(&candidate.file_id) {
        for entry in mutants
            .iter_mut()
            .filter(|entry| !matches!(entry.planned.disposition, MutantDisposition::Pruned(_)))
        {
            entry.planned.test_reach = Some(MutantTestReach {
                reach: ExportTestReach::NoneFile,
                export_name: None,
                tests: Vec::new(),
                mocked_targets: Vec::new(),
            });
        }
        return;
    }
    let graph = context.graph;
    let root = context.inputs.root;
    let mut is_test_file = |file_id: FileId| -> bool {
        graph.test_entry_points.contains(&file_id)
            || graph.module(file_id).is_some_and(|node| {
                crate::test_paths::is_test_code_path_str(root, &relative_key_path(&node.path, root))
            })
    };
    let exports: Vec<ExportTestReachPaths> = module_exports(graph, root, candidate.file_id, source)
        .iter()
        .filter_map(|export| classify_export_test_reach(graph, root, export, &mut is_test_file))
        .collect();
    let file_reach = file_test_reach(graph, covered, &exports);
    for entry in mutants
        .iter_mut()
        .filter(|entry| !matches!(entry.planned.disposition, MutantDisposition::Pruned(_)))
    {
        let line = entry.planned.mutant.line;
        let reach = exports
            .iter()
            .find(|export| {
                let (first, last) = export.declaration_lines;
                first <= line && line <= last
            })
            .map_or_else(
                || file_reach.clone(),
                |export| MutantTestReach {
                    reach: export.reach,
                    export_name: Some(export.export_name.clone()),
                    tests: export.tests.clone(),
                    mocked_targets: mocked_only_files(export.reach, &export.mocked_targets),
                },
            );
        entry.planned.test_reach = Some(reach);
    }
}

/// The test reach of the code outside each value export declaration.
fn file_test_reach(
    graph: &ModuleGraph,
    covered: bool,
    exports: &[ExportTestReachPaths],
) -> MutantTestReach {
    let mut reach = MutantTestReach {
        reach: ExportTestReach::NoneFile,
        export_name: None,
        tests: Vec::new(),
        mocked_targets: Vec::new(),
    };
    if graph.test_entry_points.is_empty() {
        return reach;
    }
    if covered {
        reach.reach = ExportTestReach::None;
        return reach;
    }
    let mut tests = BTreeSet::new();
    let mut mocked_targets = BTreeSet::new();
    for export in exports
        .iter()
        .filter(|export| export.reach == ExportTestReach::MockedOnly)
    {
        reach.reach = ExportTestReach::MockedOnly;
        tests.extend(export.tests.iter().cloned());
        mocked_targets.extend(export.mocked_targets.iter().cloned());
    }
    reach.tests = tests.into_iter().collect();
    reach.mocked_targets = mocked_targets.into_iter().collect();
    reach
}

/// The files of a `mocked-only` class. The other classes list no files.
fn mocked_only_files(reach: ExportTestReach, files: &[String]) -> Vec<String> {
    if reach == ExportTestReach::MockedOnly {
        files.to_vec()
    } else {
        Vec::new()
    }
}

/// Generated code, by the same path and header rule that similar-code
/// extraction applies. The extraction returns before it parses a generated
/// source, so only a non-generated file pays for a parse.
fn is_generated(path: &Path, source: &str) -> bool {
    let limits = SimilarCodeExtractionLimits {
        max_functions: 0,
        max_source_bytes_per_function: 0,
        max_total_source_bytes: 0,
    };
    crate::source::similar_code::extract(path, source, limits)
        .skipped
        .iter()
        .any(|skip| skip.reason == SimilarCodeExtractionSkipReason::GeneratedSource)
}

/// A captured sink site that matches a catalogue row with an IO effect.
///
/// A row with an import provenance matches only when the module can import
/// that source, so a local `get(object, key)` does not match the `https.get`
/// row. The modules are released, so an identifier that no ES import and no
/// export binds still matches: it can be a `require()` binding.
///
/// The catalogue misses calls on purpose. [`super::side_effect_calls`] holds
/// the whole rule.
pub(super) fn is_side_effect_sink(module: &ModuleInfo, site: &SinkSite) -> bool {
    if PURE_CALLEE_PREFIXES
        .iter()
        .any(|prefix| site.callee_path.starts_with(prefix))
    {
        return false;
    }
    let written_callee = fallow_security::WrittenCallee::of_sink(site);
    let alias = fallow_security::AliasedCallee::find(module, written_callee);
    fallow_security::catalogue()
        .matchers()
        .iter()
        .any(|matcher| {
            matcher.admits_sink_shape(site.sink_shape)
                && SIDE_EFFECTS.contains(&matcher.effect)
                && !RESPONSE_SHAPING_ROWS.contains(&matcher.id.as_str())
                && matcher.admits_callee(
                    site.sink_shape,
                    matcher.pattern_callee_path(&site.callee_path, alias.as_ref()),
                )
                && !matcher.is_imported_callee_excluded(module, written_callee)
                && matcher.provenance_satisfied(
                    module,
                    written_callee,
                    ProvenanceBindings::ReleasedModule,
                )
        })
}

/// `Some(true)` when the module loads a database client package, and
/// `Some(false)` when it loads a project module that loads one. One hop covers
/// the common layout where a `db` module creates the client and the other
/// modules import it. A type-only import counts too: a function that takes the
/// client as a parameter often imports only its type.
fn database_reach(context: &Context<'_>, file_id: FileId) -> Option<bool> {
    if context.database_files.contains(&file_id) {
        return Some(true);
    }
    context
        .graph
        .edges_for(file_id)
        .iter()
        .any(|target| context.database_files.contains(target))
        .then_some(false)
}

/// The files that load a database client package with an ES import, a
/// `require()` call or an `import()` call. The graph keeps these facts after
/// the release of the module payload, which drains `require_calls` and
/// `dynamic_imports`.
fn database_files(graph: &ModuleGraph) -> FxHashSet<FileId> {
    graph
        .package_usage
        .iter()
        .filter(|(package, _)| {
            crate::runner_entry::DATABASE_PACKAGES
                .iter()
                .any(|database| fallow_security::import_source_matches(package, database))
        })
        .flat_map(|(_, users)| users.iter().copied())
        .collect()
}

/// The byte spans of each function, method and arrow function in the script
/// code of the file, read from the syntax tree. A function with no mutant is
/// part of the result. A file that does not parse gives no span.
pub(super) fn function_spans(source: &str, layout: Layout) -> Vec<(u32, u32)> {
    use oxc_ast::ast::{ArrowFunctionExpression, Function};
    use oxc_ast_visit::Visit;
    use oxc_syntax::scope::ScopeFlags;

    #[derive(Default)]
    struct Spans(Vec<(u32, u32)>);
    impl<'a> Visit<'a> for Spans {
        fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
            self.0.push((it.span.start, it.span.end));
            oxc_ast_visit::walk::walk_function(self, it, flags);
        }
        fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
            self.0.push((it.span.start, it.span.end));
            oxc_ast_visit::walk::walk_arrow_function_expression(self, it);
        }
    }

    let (text, kind) = layout.parse_view(source);
    fallow_extract::parse_bounded_or_default(&text, kind.source_type(), |parsed| {
        let mut spans = Spans::default();
        spans.visit_program(&parsed.program);
        spans.0
    })
}

/// The top-level statements that declare one of the framework config
/// exports of the module. In a tool config file, a top-level
/// `module.exports = ...` statement is one of them too.
fn framework_regions(
    module: &ModuleInfo,
    names: &BTreeSet<String>,
    config_file: bool,
    source: &str,
    layout: Layout,
) -> Vec<(u32, u32)> {
    use oxc_span::GetSpan;

    let starts: Vec<u32> = module
        .exports
        .iter()
        .filter(|export| {
            names
                .iter()
                .any(|name| name == "*" || export.name.matches_str(name))
        })
        .map(|export| export.span.start)
        .collect();
    let commonjs_default = config_file && module.has_cjs_exports();
    if starts.is_empty() && !commonjs_default {
        return Vec::new();
    }
    let (text, kind) = layout.parse_view(source);
    fallow_extract::parse_bounded_or_default(&text, kind.source_type(), |parsed| {
        parsed
            .program
            .body
            .iter()
            .filter(|statement| {
                let span = statement.span();
                starts
                    .iter()
                    .any(|&offset| span.start <= offset && offset < span.end)
                    || (commonjs_default && assigns_module_exports(statement))
            })
            .map(|statement| {
                let span = statement.span();
                (span.start, span.end)
            })
            .collect()
    })
}

/// True for a top-level `module.exports = ...` statement. A CommonJS config
/// file sets its config this way, so it counts as the default export.
fn assigns_module_exports(statement: &oxc_ast::ast::Statement<'_>) -> bool {
    use oxc_ast::ast::{AssignmentTarget, Expression, Statement};

    let Statement::ExpressionStatement(statement) = statement else {
        return false;
    };
    let Expression::AssignmentExpression(assignment) = &statement.expression else {
        return false;
    };
    let AssignmentTarget::StaticMemberExpression(member) = &assignment.left else {
        return false;
    };
    member.property.name == "exports"
        && matches!(&member.object, Expression::Identifier(object) if object.name == "module")
}

/// The test entry points that reach the file, sorted by root-relative path.
/// A test that replaces the file, or a module on each import path to it, with
/// `vi.mock` does not reach it.
fn static_test_files(context: &Context<'_>, file_id: FileId) -> Vec<String> {
    let graph = context.graph;
    let tests: BTreeSet<String> = context
        .test_entries
        .get(&file_id)
        .into_iter()
        .flatten()
        .filter_map(|&entry| graph.module(entry))
        .map(|node| relative_key_path(&node.path, context.inputs.root))
        .collect();
    tests.into_iter().collect()
}

/// The test entry points of the graph that a unit test runner executes. An
/// end-to-end spec is an entry point of the module graph, but `vitest run`,
/// `node --test` and `bun test` do not run it, so it never covers a mutant.
fn runner_entries(inputs: &MutationPlanInputs<'_>) -> FxHashSet<FileId> {
    let graph = inputs.graph.as_graph();
    let end_to_end = inputs
        .test_includes
        .map(|includes| super::end_to_end::EndToEndSpecs::new(graph, inputs.root, includes));
    graph
        .test_entry_points
        .par_iter()
        .copied()
        .filter(|&entry| is_runner_test_entry(inputs, entry))
        .filter(|&entry| {
            !end_to_end
                .as_ref()
                .is_some_and(|specs| specs.contains(entry))
        })
        .collect()
}

/// True when a test runner executes the test entry point. A type test, a
/// bench file and a test helper module are entry points of the module graph,
/// but `vitest run`, `node --test` and `bun test` do not run them, so they
/// never cover a mutant and the runner never lists them.
fn is_runner_test_entry(inputs: &MutationPlanInputs<'_>, entry: FileId) -> bool {
    crate::runner_entry::runner_runs_test_entry(
        inputs.graph.as_graph(),
        inputs.root,
        inputs.test_includes,
        entry,
    )
}

const fn is_ranked(disposition: MutantDisposition) -> bool {
    matches!(
        disposition,
        MutantDisposition::Planned | MutantDisposition::Pending
    )
}

/// Orders the mutants and gives each planned mutant its rank. The order is
/// diff membership of the mutant first, then its operator priority tier
/// (behavioral operators ahead of literals, string literals, and structured
/// logger call noise), then the cyclomatic complexity of the function, then
/// file, span and id. The operator policy determines which mutants
/// count toward `max_mutants`.
/// Unranked mutants follow in file, span and id order.
pub(super) fn rank(mutants: &mut [RankEntry], max_mutants: Option<usize>) {
    mutants.sort_by(|left, right| {
        let key = |entry: &RankEntry| {
            let function = entry.planned.function.as_ref();
            (
                !is_ranked(entry.planned.disposition),
                !entry.in_diff,
                entry.planned.mutant.priority_tier(),
                Reverse(
                    function
                        .and_then(|function| function.cyclomatic)
                        .unwrap_or(0),
                ),
            )
        };
        let order = key(left).cmp(&key(right));
        let (left, right) = (&left.planned, &right.planned);
        order
            .then_with(|| left.file.cmp(&right.file))
            .then_with(|| left.mutant.span.cmp(&right.mutant.span))
            .then_with(|| left.mutant.id.cmp(&right.mutant.id))
    });
    let limit = max_mutants.unwrap_or(usize::MAX);
    let mut counted = 0usize;
    for (index, entry) in mutants
        .iter_mut()
        .map(|entry| &mut entry.planned)
        .take_while(|entry| is_ranked(entry.disposition))
        .enumerate()
    {
        entry.rank = u32::try_from(index + 1).ok();
        if entry.mutant.operator.policy() != fallow_mutation::MutantPolicy::Standard {
            continue;
        }
        if counted >= limit {
            entry.disposition = MutantDisposition::Pending;
        }
        counted += 1;
    }
}

fn count(mutants: &[PlannedMutant]) -> MutationPlanCounts {
    let mut counts = MutationPlanCounts {
        total: mutants.len(),
        ..MutationPlanCounts::default()
    };
    for entry in mutants {
        match entry.disposition {
            MutantDisposition::Planned => counts.planned += 1,
            MutantDisposition::Pending => counts.pending += 1,
            MutantDisposition::SampledOut => counts.sampled_out += 1,
            MutantDisposition::NoCoverage => counts.no_coverage += 1,
            MutantDisposition::Pruned(PruneReason::DeadCode) => counts.pruned.dead_code += 1,
            MutantDisposition::Pruned(PruneReason::Generated) => counts.pruned.generated += 1,
            MutantDisposition::Pruned(PruneReason::SideEffectSink) => {
                counts.pruned.side_effect_sink += 1;
            }
            MutantDisposition::Pruned(PruneReason::FrameworkConfig) => {
                counts.pruned.framework_config += 1;
            }
            MutantDisposition::Pruned(PruneReason::BuildToolOnly) => {
                counts.pruned.build_tool_only += 1;
            }
            MutantDisposition::Pruned(PruneReason::NotSelected) => counts.pruned.not_selected += 1,
        }
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_duplicate_id_across_files_stops_the_plan() {
        use super::super::tests::{fixture, plan_all};

        let mut plan = plan_all(&fixture("mutation-plan"));
        let first = plan.mutants.pop().expect("a planned mutant");
        let mut other = first.clone();
        other.file = "another.ts".to_owned();
        let id = first.mutant.id.clone();
        let outcomes = [first, other].map(|planned| FileOutcome {
            mutants: vec![RankEntry {
                planned,
                in_diff: false,
            }],
            ..FileOutcome::default()
        });
        assert!(
            matches!(join_outcomes(Vec::from(outcomes)), Err(MutationPlanError::IdCollision(found)) if found == id)
        );
    }

    fn call_site(callee_path: &str) -> SinkSite {
        SinkSite {
            sink_shape: fallow_types::extract::SinkShape::Call,
            callee_path: callee_path.to_owned(),
            arg_index: 0,
            arg_is_non_literal: true,
            arg_kind: fallow_types::extract::SinkArgKind::Other,
            arg_literal: None,
            regex_pattern: None,
            object_properties: Vec::new(),
            object_property_keys: Vec::new(),
            object_property_keys_complete: false,
            arg_idents: Vec::new(),
            arg_source_paths: Vec::new(),
            arg_reads_only_identifiers: false,
            span_start: 0,
            span_end: 1,
            url_arg_literal: None,
            url_shape: None,
            call_options: None,
            callee_root_local: false,
        }
    }

    fn aliased_import(
        source: &str,
        imported: &str,
        local: &str,
    ) -> fallow_types::extract::ImportInfo {
        fallow_types::extract::ImportInfo::new(
            source.to_owned(),
            fallow_types::extract::ImportedName::Named(imported.to_owned()),
            local.to_owned(),
        )
    }

    #[test]
    fn a_side_effect_sink_matches_through_an_aliased_import() {
        // `import { axios as http } from "axios"` (#5597): the `axios` row
        // matches the exported name, not the local alias.
        let module = ModuleInfo {
            imports: vec![
                aliased_import("axios", "axios", "http"),
                aliased_import("axios", "isAxiosError", "axios"),
            ],
            ..ModuleInfo::empty(FileId(0))
        };
        assert!(is_side_effect_sink(&module, &call_site("http")));
        assert!(!is_side_effect_sink(&module, &call_site("axios")));
    }

    /// `(line, top_level, in_diff)` for each mutant of the source when line 1
    /// is the only added line.
    fn diff_membership(source: &str) -> Vec<(u32, bool, bool)> {
        let path = Path::new("/project/src/limit.ts");
        let layout = Layout::from_path("src/limit.ts").expect("a TypeScript path");
        let instrumented = layout
            .instrument(source, "src/limit.ts", &MutationOptions::default())
            .expect("the source parses");
        let line_offsets = fallow_types::extract::compute_line_offsets(source);
        let added_lines = vec![1];
        let candidate = Candidate {
            file_id: FileId(0),
            path,
            rel: "src/limit.ts".to_owned(),
            layout,
            module: None,
            added_lines: Some(added_lines.clone()),
        };
        let facts = FileFacts {
            file_prune: None,
            framework_regions: Vec::new(),
            sink_regions: SinkRegions::default(),
            complexity: FxHashMap::default(),
            line_offsets: &line_offsets,
            added_lines: Some(&added_lines),
        };
        assign(&candidate, &facts, true, instrumented.mutants)
            .into_iter()
            .map(|entry| {
                (
                    entry.planned.mutant.line,
                    entry.planned.function.is_none(),
                    entry.in_diff,
                )
            })
            .collect()
    }

    #[test]
    fn a_top_level_mutant_on_an_added_line_is_in_the_diff() {
        let entries = diff_membership(
            "export const limit = 60 * 5;\n\
             export function clamp(value: number): number {\n\
             \x20 return value > limit ? limit : value;\n\
             }\n",
        );
        let top_level_on_added: Vec<bool> = entries
            .iter()
            .filter(|&&(line, top_level, _)| line == 1 && top_level)
            .map(|&(_, _, in_diff)| in_diff)
            .collect();
        assert!(!top_level_on_added.is_empty(), "{entries:?}");
        assert!(
            top_level_on_added.iter().all(|&in_diff| in_diff),
            "{entries:?}"
        );
        let in_function_off_diff: Vec<bool> = entries
            .iter()
            .filter(|&&(line, top_level, _)| line == 3 && !top_level)
            .map(|&(_, _, in_diff)| in_diff)
            .collect();
        assert!(!in_function_off_diff.is_empty(), "{entries:?}");
        assert!(
            in_function_off_diff.iter().all(|&in_diff| !in_diff),
            "{entries:?}"
        );
    }
}
