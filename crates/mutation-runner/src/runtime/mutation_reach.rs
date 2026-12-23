//! The reach selection of a `fallow mutation` run: the probed run files, the
//! scheduler config, and the report part (see `dry_run_cache::reach`).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use fallow_config::MutationRunner;
use fallow_engine::mutation::MutationPlan;
use fallow_output::{
    MutationKeptByOutput, MutationReachSelectionMode, MutationReachSelectionOutput,
    MutationReachSelectionSource, MutationReachViolation,
};
use rustc_hash::FxHashSet;

use fallow_engine::session::AnalysisSession;

use super::mutation_runner_options::{runner_config, runner_projects};
use crate::analysis_context::AnalysisContext;
use crate::mutation::dry_run_cache::{DryRunCache, ReachFacts, shares_modules, shares_modules_key};
use crate::mutation::run_dir::RunFile;
use crate::mutation::runner_select::Runner;
use crate::mutation::scheduler::{
    KeptBy, ReachConfig, ReachLookup, ScheduleFinding, ScheduleOutcome,
};
use crate::mutation::{DryRunScope, MutationRunOptions, ReachSelectionMode, ReachSelectionSource};

/// The most entries of `kept_by` in the report.
const MAX_KEPT_BY: usize = 50;

/// The instrumented files of `plan` as the run directory takes them. A plan
/// with probes gives the probed code of each file with a mutant, and a
/// probed copy of each other script file that a test file reaches.
pub(super) fn run_files(plan: &MutationPlan) -> Vec<RunFile<'_>> {
    let probed = plan.probes.as_ref().map(|probes| &probes.files);
    let mut files: Vec<RunFile<'_>> = plan
        .files
        .iter()
        .map(|file| RunFile {
            path: &file.path,
            code: probed
                .and_then(|probed| probed.get(&file.path))
                .map_or(&file.instrumented_code, |probed| &probed.code),
        })
        .collect();
    if let Some(probed) = probed {
        let planned: FxHashSet<&str> = plan.files.iter().map(|file| file.path.as_str()).collect();
        files.extend(
            probed
                .iter()
                .filter(|(path, _)| !planned.contains(path.as_str()))
                .map(|(path, file)| RunFile {
                    path,
                    code: &file.code,
                }),
        );
        files.sort_by(|left, right| left.path.cmp(right.path));
    }
    files
}

/// True when the plan of the run may need probes. The selection needs the
/// dry-run cache, and a kill matrix target needs a dry run of each target
/// file. The default mode applies to Vitest only, so a configured runner
/// other than Vitest needs no probes. With `auto`, the runner is known only
/// after the first plan, and [`keeps_probes`] decides before the probe step.
pub(super) fn enabled(options: &MutationRunOptions, configured: MutationRunner) -> bool {
    options.dry_run_scope == DryRunScope::StaticReach
        && options.reach_selection != ReachSelectionMode::Off
        && !options.analysis.no_cache
        && options.kill_matrix_targets.is_empty()
        && (options.reach_selection_source != ReachSelectionSource::Default
            || matches!(configured, MutationRunner::Auto | MutationRunner::Vitest))
}

/// True when the default mode gives way to the facts of a test run at the
/// commit of `root`. The facts replace the dry run, so the selection has
/// nothing to narrow, and the probes would only cost time.
pub(super) fn yields_to_test_run(
    options: &MutationRunOptions,
    cache_dir: &Path,
    root: &Path,
) -> bool {
    options.reach_selection_source == ReachSelectionSource::Default
        && super::mutation_test_run_facts::planned_at_head(&cache_dir.join("mutation"), root)
}

/// True when the default mode covers a run of `runner`: the evidence that
/// the selection is sound exists for Vitest only.
fn default_covers(options: &MutationRunOptions, runner: Runner) -> bool {
    options.reach_selection_source == ReachSelectionSource::Default && runner == Runner::Vitest
}

/// True when a plan that asked for probes keeps them, once the runner is
/// known. An explicit mode keeps them for each runner. The default mode
/// keeps them for Vitest, unless an earlier run learned that the workers of
/// this project keep the modules of one test file for the next one
/// (`shares_modules`): no record of such a project is complete.
fn keeps_probes(
    options: &MutationRunOptions,
    runner: Runner,
    shares_modules: impl FnOnce() -> bool,
) -> bool {
    options.reach_selection_source != ReachSelectionSource::Default
        || default_covers(options, runner) && !shares_modules()
}

/// The probe choice of a plan of `runner`, when the request asked for
/// probes (`requested`), and the [`shares_modules_key`] that a default mode
/// run of Vitest reads to make the choice.
pub(super) fn plan_probes(
    requested: bool,
    options: &MutationRunOptions,
    runner: Runner,
    context: (&AnalysisSession, (&AnalysisContext, &Path)),
    plan: &MutationPlan,
) -> (bool, Option<String>) {
    let (session, (resolved, cache_dir)) = context;
    let mut key = None;
    let probes = requested
        && keeps_probes(options, runner, || {
            let shares = shares_key(options, session, (resolved, cache_dir), plan);
            let known = shares_modules(&cache_dir.join("mutation"), &shares);
            key = Some(shares);
            known
        });
    (probes, key)
}

/// The [`shares_modules_key`] of a Vitest run of `plan`. An invalid runner
/// config or project selection fails the run after the plan, so the key
/// leaves them out here.
fn shares_key(
    options: &MutationRunOptions,
    session: &AnalysisSession,
    (resolved, cache_dir): (&AnalysisContext, &Path),
    plan: &MutationPlan,
) -> String {
    let root = resolved.root();
    let mut config_files = plan.config_support_files.clone();
    if let Ok(Some(selected)) = runner_config(options, session, root, Runner::Vitest)
        && !config_files.contains(&selected)
    {
        config_files.push(selected);
    }
    let projects = runner_projects(options, session, Runner::Vitest).unwrap_or_default();
    shares_modules_key(
        &cache_dir.join("mutation"),
        root,
        Runner::Vitest.name(),
        (config_files, projects),
    )
}

/// The dry-run cache with the reach facts of `plan`, when the run selects by
/// reach.
pub(super) fn with_facts(cache: DryRunCache, root: &Path, plan: &MutationPlan) -> DryRunCache {
    if plan.probes.is_some() {
        cache.with_reach(ReachFacts::new(root, plan))
    } else {
        cache
    }
}

/// The scheduler config of the reach selection.
pub(super) fn schedule_config(
    options: &crate::mutation::MutationRunOptions,
    plan: &MutationPlan,
    dry_cache: Option<&Arc<DryRunCache>>,
) -> Option<ReachConfig> {
    plan.probes.as_ref()?;
    let lookup = Arc::clone(dry_cache?) as Arc<dyn ReachLookup>;
    Some(ReachConfig {
        lookup,
        check: options.reach_selection == ReachSelectionMode::Check,
        probe_only: probe_only_files(plan).into_iter().collect(),
    })
}

/// The probed files of `plan` with no mutant, in sorted order.
pub(super) fn probe_only_files(plan: &MutationPlan) -> Vec<String> {
    let Some(probes) = &plan.probes else {
        return Vec::new();
    };
    let planned: FxHashSet<&str> = plan.files.iter().map(|file| file.path.as_str()).collect();
    probes
        .files
        .keys()
        .filter(|path| !planned.contains(path.as_str()))
        .cloned()
        .collect()
}

/// The reach selection that the caller asked for, and why the run does not
/// select by reach when the run turns it off.
#[derive(Debug, Clone, Copy)]
pub(super) struct ReachRequest {
    pub mode: ReachSelectionMode,
    pub source: ReachSelectionSource,
    pub disabled: Option<&'static str>,
}

impl ReachRequest {
    /// The request of a run. In the default mode, a run that the default
    /// does not cover gives no report part, as a run with `off`.
    pub(super) fn new(options: &MutationRunOptions) -> Self {
        let mode = options.reach_selection;
        let explicit = options.reach_selection_source != ReachSelectionSource::Default;
        let disabled = (mode != ReachSelectionMode::Off
            && explicit
            && !options.kill_matrix_targets.is_empty())
        .then_some("kill-matrix-targets");
        Self {
            mode,
            source: options.reach_selection_source,
            disabled,
        }
    }
}

const fn source_output(source: ReachSelectionSource) -> MutationReachSelectionSource {
    match source {
        ReachSelectionSource::Flag => MutationReachSelectionSource::Flag,
        ReachSelectionSource::Config => MutationReachSelectionSource::Config,
        ReachSelectionSource::Default => MutationReachSelectionSource::Default,
    }
}

/// Records the probes of the dry run, and gives the report part. In a check
/// run, each mutant that a dropped test file covers is a violation, and the
/// run gets a `reach-selection-violation` finding.
pub(super) fn finish(
    request: ReachRequest,
    dry_cache: Option<&DryRunCache>,
    outcome: &mut ScheduleOutcome,
) -> Option<MutationReachSelectionOutput> {
    let mode = match request.mode {
        ReachSelectionMode::Off => return None,
        ReachSelectionMode::On => MutationReachSelectionMode::On,
        ReachSelectionMode::Check => MutationReachSelectionMode::Check,
    };
    let source = source_output(request.source);
    let Some(reach) = outcome.reach.as_ref() else {
        return request.disabled.map(|reason| MutationReachSelectionOutput {
            mode,
            source,
            disabled: Some(reason.to_owned()),
            dropped: 0,
            dropped_files: Vec::new(),
            kept: std::collections::BTreeMap::new(),
            kept_by: Vec::new(),
            kept_by_omitted: 0,
            recorded: 0,
            violations: Vec::new(),
        });
    };
    let recorded = match (dry_cache, &outcome.ready) {
        (Some(cache), Some(ready)) => cache.record_reach(ready, &reach.shares),
        _ => 0,
    };
    let violations = if reach.check {
        violations(reach.selection.dropped.as_slice(), outcome)
    } else {
        Vec::new()
    };
    let (kept_by, kept_by_omitted) = kept_by_output(&reach.selection.kept_by);
    let output = MutationReachSelectionOutput {
        mode,
        source,
        disabled: reach.selection.disabled.map(str::to_owned),
        dropped: reach.selection.dropped.len(),
        dropped_files: reach.selection.dropped.clone(),
        kept: reach.selection.kept.clone(),
        kept_by,
        kept_by_omitted,
        recorded,
        violations,
    };
    if let Some(first) = output.violations.first() {
        outcome.findings.push(ScheduleFinding {
            code: "reach-selection-violation",
            message: format!(
                "the reach record drops {} although a test of it covers mutant {}, and {} more such pairs. Report it at https://github.com/fallow-rs/fallow/issues with the `cache.reach_selection` object of the JSON report",
                first.test_file,
                first.mutant_id,
                output.violations.len() - 1
            ),
            mutant_id: Some(first.mutant_id.clone()),
            stderr_tail: None,
        });
    }
    Some(output)
}

/// The first [`MAX_KEPT_BY`] causes of the sorted `kept_by`, and the count
/// of test files of the other causes.
fn kept_by_output(kept_by: &[(KeptBy, usize)]) -> (Vec<MutationKeptByOutput>, usize) {
    let omitted = kept_by
        .iter()
        .skip(MAX_KEPT_BY)
        .map(|(_, count)| count)
        .sum();
    let listed = kept_by
        .iter()
        .take(MAX_KEPT_BY)
        .map(|(item, count)| MutationKeptByOutput {
            reason: item.reason.to_owned(),
            file: item.file.clone(),
            name: item.name.clone(),
            via: item.via.clone(),
            rule: item.rule.map(str::to_owned),
            mutant_id: item.mutant_id.clone(),
            count: *count,
        })
        .collect();
    (listed, omitted)
}

/// Each mutant that a test of a `dropped` file covers, sorted. For a static
/// mutant, each mutant that a test of a `dropped` file kills.
fn violations(dropped: &[String], outcome: &ScheduleOutcome) -> Vec<MutationReachViolation> {
    let dropped: FxHashSet<&str> = dropped.iter().map(String::as_str).collect();
    let mut violations: Vec<MutationReachViolation> = outcome
        .results
        .iter()
        .flat_map(|(mutant_id, result)| {
            // A static mutant runs in each test file that loads its module.
            // A dropped file covers it then, but only a kill shows that the
            // file can observe it.
            let tests: Vec<&String> = if result
                .flags
                .contains(crate::mutation::scheduler::MutantOutcomeFlags::STATIC_MUTANT)
            {
                result
                    .killed_by()
                    .into_iter()
                    .chain(result.killing_tests())
                    .collect()
            } else {
                result.covering_tests.iter().collect()
            };
            tests.into_iter().filter_map(|test| {
                let file = outcome.test_files.get(test)?;
                dropped
                    .contains(file.as_str())
                    .then(|| MutationReachViolation {
                        test_file: file.clone(),
                        mutant_id: mutant_id.clone(),
                    })
            })
        })
        .collect();
    violations.sort_by(|left, right| {
        (&left.test_file, &left.mutant_id).cmp(&(&right.test_file, &right.mutant_id))
    });
    violations.dedup();
    violations
}

#[cfg(test)]
mod kept_by_tests {
    use super::*;

    #[test]
    fn the_report_lists_the_first_causes_and_counts_the_files_of_the_rest() {
        let kept_by: Vec<(KeptBy, usize)> = (0..MAX_KEPT_BY + 2)
            .map(|index| {
                let item = KeptBy {
                    reason: "changed-skeleton",
                    file: format!("src/f{index:03}.ts"),
                    ..KeptBy::default()
                };
                (item, if index < MAX_KEPT_BY { 3 } else { 2 })
            })
            .collect();
        let (listed, omitted) = kept_by_output(&kept_by);
        assert_eq!(listed.len(), MAX_KEPT_BY);
        assert_eq!(listed[0].file, "src/f000.ts");
        assert_eq!(omitted, 4);
        let total: usize = kept_by.iter().map(|(_, count)| count).sum();
        assert_eq!(
            listed.iter().map(|entry| entry.count).sum::<usize>() + omitted,
            total
        );
        assert_eq!(kept_by_output(&kept_by[..3]).1, 0);
    }
}

/// The test files whose static reach holds each instrumented source file of
/// `plan`.
pub(super) fn reaching_test_files(plan: &MutationPlan) -> BTreeMap<String, Vec<String>> {
    let sources: FxHashSet<&str> = plan.files.iter().map(|file| file.path.as_str()).collect();
    let mut reaching: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (test_file, reach) in &plan.test_file_reach {
        let paths = reach
            .iter()
            .filter_map(|&index| plan.reach_files.get(index as usize));
        for path in paths.filter(|path| sources.contains(path.as_str())) {
            reaching
                .entry(path.clone())
                .or_default()
                .push(test_file.clone());
        }
    }
    reaching
}

/// Keep the audit even if no test ran. Each mutant gets at most one note.
pub(super) fn take_audit(
    options: &MutationRunOptions,
    execution: &mut super::mutation::Execution,
    results: &mut [fallow_output::MutantResult],
) -> Option<fallow_output::MutationReachAudit> {
    if options.dry_run_scope == DryRunScope::StaticReach {
        return None;
    }
    let audit = execution
        .outcome
        .as_mut()
        .and_then(|outcome| outcome.reach_audit.take())
        .unwrap_or_default();
    let ids: FxHashSet<&str> = audit
        .unplanned_edges
        .iter()
        .flat_map(|edge| edge.mutants.iter().map(String::as_str))
        .collect();
    for result in results {
        if ids.contains(result.location.mutant_id.as_str()) {
            result.reliability_notes.push("unplanned-reach".to_owned());
        }
    }
    Some(audit)
}

#[cfg(test)]
#[path = "mutation_reach_tests.rs"]
mod tests;
