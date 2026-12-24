//! Health findings pipeline assembly.

use crate::health::HealthExecutionFlags;
use crate::health::HealthGateFlags;
use std::time::Instant;

use fallow_config::{ResolvedConfig, Severity};
use fallow_output::{ComplexityViolation, FindingSeverity, RefactoringTarget};
use fallow_types::output_dead_code::EffectiveSeverity;

use crate::baseline::HealthBaselineData;

use super::baseline_io::{
    HealthBaselineFile, HealthBaselineSaveInput, load_health_baseline, save_health_baseline,
};
use super::component_rollup::{
    ComponentTemplateUnitScope, append_component_rollup_findings, collect_component_template_units,
};
use super::file_lines::{FileLinesInput, append_file_lines_findings};
use super::filters::filter_complexity_findings_by_diff;
use super::findings::{
    CollectFindingsInput, CrapFindingMergeInput, UnmatchedCrapCollector,
    collect_findings_with_resolver, merge_crap_findings, record_template_crap_override_rows,
};
use super::threshold_overrides::{ThresholdOverrideResolver, ThresholdOverrideStateTracker};
use super::{HealthError, HealthOptions, scoring, sort_findings};

pub(super) struct HealthFindingsData {
    pub(super) findings: Vec<ComplexityViolation>,
    pub(super) threshold_overrides: super::threshold_overrides::ThresholdOverrideRows,
    pub(super) files_analyzed: usize,
    pub(super) total_functions: usize,
    pub(super) complexity_ms: f64,
    pub(super) total_above_threshold: usize,
    pub(super) sev_critical: usize,
    pub(super) sev_high: usize,
    pub(super) sev_moderate: usize,
    /// Blocking complexity findings after the baseline and before `--top`.
    pub(super) findings_gate: crate::results::HealthFindingsGate,
    pub(super) loaded_baseline: Option<HealthBaselineData>,
    pub(super) baseline_staleness: Option<fallow_output::BaselineStaleness>,
    /// The findings before `--top`, kept only when `--group-by` is active and
    /// `--top` removed findings, so each group applies `--top` to its own list.
    pub(super) group_findings: Option<Vec<ComplexityViolation>>,
    /// The report's `crap_unmatched` list.
    pub(super) crap_unmatched: Option<Vec<fallow_output::CrapUnmatchedFunction>>,
}

struct CollectedHealthFindings {
    findings: Vec<ComplexityViolation>,
    files_analyzed: usize,
    total_functions: usize,
    complexity_ms: f64,
}

#[derive(Clone, Copy)]
pub(super) struct HealthFindingsInput<'a> {
    pub(super) opts: &'a HealthOptions<'a>,
    pub(super) config: &'a ResolvedConfig,
    pub(super) files: &'a [fallow_types::discover::DiscoveredFile],
    pub(super) modules: &'a [crate::source::ModuleInfo],
    pub(super) file_paths:
        &'a rustc_hash::FxHashMap<crate::discover::FileId, &'a std::path::PathBuf>,
    pub(super) ignore_set: &'a globset::GlobSet,
    pub(super) changed_files: Option<&'a rustc_hash::FxHashSet<std::path::PathBuf>>,
    pub(super) ws_roots: Option<&'a crate::workspace_scope::WorkspaceScope>,
    pub(super) diff_index: Option<&'a fallow_output::DiffIndex>,
    pub(super) enforce_crap: bool,
    /// Run-wide override resolver, constructed once in
    /// `prepare_health_core_sections` so file scoring and findings resolve the
    /// same effective ceilings.
    pub(super) threshold_resolver: &'a ThresholdOverrideResolver,
    pub(super) score_output: Option<&'a scoring::FileScoreOutput>,
    /// A coverage map was loaded for CRAP scoring.
    pub(super) has_istanbul_coverage: bool,
    pub(super) source_overrides: Option<&'a rustc_hash::FxHashMap<std::path::PathBuf, String>>,
}

pub(super) fn prepare_health_findings(
    input: HealthFindingsInput<'_>,
) -> Result<HealthFindingsData, HealthError> {
    let t = Instant::now();
    let threshold_resolver = input.threshold_resolver;
    let mut threshold_state_tracker = ThresholdOverrideStateTracker::default();
    let mut collected =
        collect_health_findings(input, threshold_resolver, &mut threshold_state_tracker, t);

    let mut crap_ctx = HealthCrapMergeContext {
        modules: input.modules,
        file_paths: input.file_paths,
        ignore_set: input.ignore_set,
        changed_files: input.changed_files,
        ws_roots: input.ws_roots,
        enforce_crap: input.enforce_crap,
        score_output: input.score_output,
        config_root: &input.config.root,
        threshold_resolver,
        threshold_state_tracker: &mut threshold_state_tracker,
    };
    let crap_unmatched = apply_optional_crap_findings(
        input.opts,
        &mut collected.findings,
        &mut crap_ctx,
        unmatched_crap_collector(input),
    )
    .map(|functions| unmatched_in_diff(functions, input));
    filter_suppressed_dimensions(&mut collected.findings, input);
    let HealthFindingFinalizeResult {
        total_above_threshold,
        sev_critical,
        sev_high,
        sev_moderate,
        findings_gate,
        loaded_baseline,
        baseline_staleness,
        group_findings,
    } = finalize_health_findings(
        input.opts,
        input.config,
        &mut collected.findings,
        input.diff_index,
        baseline_scope_reasons(&input),
        &mut threshold_state_tracker,
    )?;
    let whole_project = should_emit_no_match_threshold_overrides(
        input.opts,
        input.changed_files,
        input.ws_roots,
        input.diff_index,
    );
    threshold_state_tracker.record_no_match_entries(
        threshold_resolver,
        whole_project,
        input.enforce_crap && input.score_output.is_some(),
    );
    let promote = input
        .opts
        .gates
        .flags
        .contains(HealthGateFlags::FAIL_ON_FINDINGS);
    let mut threshold_overrides = threshold_state_tracker.into_rows(|path, line| {
        if input.diff_index.is_some_and(|diff| {
            !super::filters::unit_overlaps_diff(diff, &input.config.root, (path, line, 1))
        }) {
            return None;
        }
        let rules = input.config.resolve_rules_for_path(path);
        effective_severity(rules.invalid_threshold_override, promote)
    });
    // Production mode drops test, story and dev files before analysis, so an
    // entry for such a file reads `no_match` on a project where it is in use.
    threshold_overrides.judged = whole_project && !input.config.production();

    Ok(HealthFindingsData {
        findings: collected.findings,
        threshold_overrides,
        files_analyzed: collected.files_analyzed,
        total_functions: collected.total_functions,
        complexity_ms: collected.complexity_ms,
        total_above_threshold,
        sev_critical,
        sev_high,
        sev_moderate,
        findings_gate,
        loaded_baseline,
        baseline_staleness,
        group_findings,
        crap_unmatched,
    })
}

/// Keep the unmatched functions that the diff touches, the same rule as for
/// the complexity findings. Without a diff, keep every function.
fn unmatched_in_diff(
    functions: Vec<(fallow_output::CrapUnmatchedFunction, u32)>,
    input: HealthFindingsInput<'_>,
) -> Vec<fallow_output::CrapUnmatchedFunction> {
    functions
        .into_iter()
        .filter(|(function, line_count)| {
            input.diff_index.is_none_or(|diff_index| {
                super::filters::unit_overlaps_diff(
                    diff_index,
                    &input.config.root,
                    (&function.path, function.line, *line_count),
                )
            })
        })
        .map(|(function, _)| function)
        .collect()
}

/// Build the collector for functions that a loaded coverage map does not
/// match. Inactive without a map: every CRAP score is then an estimate, and
/// `health.crapCoverage` has no effect.
fn unmatched_crap_collector(input: HealthFindingsInput<'_>) -> UnmatchedCrapCollector {
    if !input.has_istanbul_coverage {
        return UnmatchedCrapCollector::default();
    }
    let measured_only = input
        .opts
        .coverage_inputs
        .crap_coverage
        .resolve(input.config.health.crap_coverage)
        == fallow_config::CrapCoverage::Measured;
    let report = measured_only
        || input
            .opts
            .gates
            .flags
            .contains(HealthGateFlags::FAIL_ON_UNMATCHED_COVERAGE);
    UnmatchedCrapCollector {
        measured_only,
        functions: report.then(Vec::new),
    }
}

fn collect_health_findings(
    input: HealthFindingsInput<'_>,
    threshold_resolver: &ThresholdOverrideResolver,
    threshold_state_tracker: &mut ThresholdOverrideStateTracker,
    started_at: Instant,
) -> CollectedHealthFindings {
    let mut collect_input = CollectFindingsInput {
        modules: input.modules,
        file_paths: input.file_paths,
        config_root: &input.config.root,
        ignore_set: input.ignore_set,
        changed_files: input.changed_files,
        ws_roots: input.ws_roots,
        threshold_resolver,
        threshold_state_tracker,
        complexity_breakdown: input
            .opts
            .flags
            .contains(HealthExecutionFlags::COMPLEXITY_BREAKDOWN),
    };
    let (mut findings, files_analyzed, total_functions) =
        collect_findings_with_resolver(&mut collect_input);
    append_file_lines_findings(
        &FileLinesInput {
            files: input.files,
            modules: input.modules,
            file_paths: input.file_paths,
            config_root: &input.config.root,
            ignore_set: input.ignore_set,
            changed_files: input.changed_files,
            ws_roots: input.ws_roots,
            threshold_resolver,
            source_overrides: input.source_overrides,
        },
        threshold_state_tracker,
        &mut findings,
    );

    CollectedHealthFindings {
        findings,
        files_analyzed,
        total_functions,
        complexity_ms: started_at.elapsed().as_secs_f64() * 1000.0,
    }
}

struct HealthCrapMergeContext<'a> {
    modules: &'a [crate::source::ModuleInfo],
    file_paths: &'a rustc_hash::FxHashMap<crate::discover::FileId, &'a std::path::PathBuf>,
    ignore_set: &'a globset::GlobSet,
    changed_files: Option<&'a rustc_hash::FxHashSet<std::path::PathBuf>>,
    ws_roots: Option<&'a crate::workspace_scope::WorkspaceScope>,
    enforce_crap: bool,
    score_output: Option<&'a scoring::FileScoreOutput>,
    config_root: &'a std::path::Path,
    threshold_resolver: &'a ThresholdOverrideResolver,
    threshold_state_tracker: &'a mut ThresholdOverrideStateTracker,
}

/// Merge the CRAP findings and the component rollups into `findings`.
/// Returns the report's `crap_unmatched` list.
fn apply_optional_crap_findings(
    opts: &HealthOptions<'_>,
    findings: &mut Vec<ComplexityViolation>,
    ctx: &mut HealthCrapMergeContext<'_>,
    unmatched: UnmatchedCrapCollector,
) -> Option<Vec<(fallow_output::CrapUnmatchedFunction, u32)>> {
    let crap_unmatched = if ctx.enforce_crap
        && let Some(score_out) = ctx.score_output
    {
        let mut input = CrapFindingMergeInput {
            modules: ctx.modules,
            file_paths: ctx.file_paths,
            config_root: ctx.config_root,
            ignore_set: ctx.ignore_set,
            changed_files: ctx.changed_files,
            ws_roots: ctx.ws_roots,
            per_function_crap: &score_out.per_function_crap,
            template_inherit_provenance: &score_out.template_inherit_provenance,
            complexity_breakdown: opts
                .flags
                .contains(HealthExecutionFlags::COMPLEXITY_BREAKDOWN),
            threshold_resolver: ctx.threshold_resolver,
            threshold_state_tracker: ctx.threshold_state_tracker,
            unmatched,
        };
        merge_crap_findings(findings, &mut input);
        record_template_crap_override_rows(&mut input);
        input.unmatched.functions
    } else {
        unmatched.functions
    };
    let template_units = collect_component_template_units(
        ctx.modules,
        ctx.file_paths,
        ctx.score_output
            .map(|output| &output.template_inherit_provenance),
        &ComponentTemplateUnitScope {
            config_root: ctx.config_root,
            ignore_set: ctx.ignore_set,
            changed_files: ctx.changed_files,
            ws_roots: ctx.ws_roots,
        },
    );
    append_component_rollup_findings(
        findings,
        &template_units,
        ctx.threshold_resolver,
        ctx.config_root,
        ctx.threshold_state_tracker,
    );
    crap_unmatched
}

/// Complete each matched override row's `outstanding` list with every dimension
/// on which the unit still has a live finding.
///
/// The list is not filtered by what the entry configures. An override that
/// raises `maxCrap` too little, or that raises `maxCyclomatic` while the unit
/// breaches on cognitive, still leaves a live finding, and suppressing the
/// disclosure in those cases is what made issue #2163 look like a
/// threshold-resolution bug.
///
/// The finding-backed dimensions cannot be derived inside the tracker.
/// `record_complexity` runs during collection, before the CRAP merge, so at
/// record time it is unknown whether a finding survives at all, let alone on
/// which dimension. The unit-size term is the mirror image and is seeded by the
/// tracker instead, because it never produces a finding to read back here.
pub(super) fn annotate_outstanding_dimensions(
    tracker: &mut ThresholdOverrideStateTracker,
    findings: &[ComplexityViolation],
) {
    // Both sides carry the discovery path and the same `(line, col)` the
    // finding is built from, so no relativization is needed. Name and position
    // are BOTH part of the key, and neither alone is an identity: one file can
    // hold several units sharing a name, and the synthetic `<component>` rollup
    // is deliberately anchored at the worst class method's exact `(path, line,
    // col)` while that method keeps its own finding, so keying on either half
    // alone let one unit overwrite the other's `exceeded` (issue #2163).
    let mut exceeded_by_unit: rustc_hash::FxHashMap<
        (&std::path::Path, u32, u32, &str),
        fallow_output::ExceededThreshold,
    > = rustc_hash::FxHashMap::default();
    for finding in findings {
        exceeded_by_unit.insert(
            (
                finding.path.as_path(),
                finding.line,
                finding.col,
                finding.name.as_str(),
            ),
            finding.exceeded,
        );
    }

    for state in tracker.states_mut() {
        let (Some(path), Some(line), Some(col), Some(function)) = (
            state.path.as_deref(),
            state.line,
            state.col,
            state.function.as_deref(),
        ) else {
            continue;
        };
        if let Some(exceeded) = exceeded_by_unit.get(&(path, line, col, function)).copied() {
            add_outstanding(&mut state.outstanding, exceeded);
        }
    }
    for state in tracker.inline_states_mut() {
        let (Some(line), Some(col), Some(function)) =
            (state.line, state.col, state.function.as_deref())
        else {
            continue;
        };
        let key = (state.path.as_path(), line, col, function);
        if let Some(exceeded) = exceeded_by_unit.get(&key).copied() {
            add_outstanding(&mut state.outstanding, exceeded);
        }
    }
}

/// Add the dimensions that a surviving finding breaches. A recorder may
/// already have seeded `Complexity` for a surviving unit-size breach, which
/// produces no finding of its own, so each dimension goes in only one time.
fn add_outstanding(
    outstanding: &mut Vec<fallow_output::ThresholdOverrideDimension>,
    exceeded: fallow_output::ExceededThreshold,
) {
    use fallow_output::ThresholdOverrideDimension::{Complexity, Crap};
    if (exceeded.includes_cyclomatic() || exceeded.includes_cognitive())
        && !outstanding.contains(&Complexity)
    {
        outstanding.push(Complexity);
    }
    if exceeded.includes_crap() && !outstanding.contains(&Crap) {
        outstanding.push(Crap);
    }
}

/// `no_match` rows are the only feedback a user gets that an override glob
/// matched nothing, so a full-repo run must emit them. The `diff_index`
/// parameter is the RESOLVED index, so a run that actually loaded a shared diff
/// is already excluded by the `diff_index.is_none()` clause; gating on the
/// `use_shared_diff_index` request instead made the rows unreachable from every
/// CLI entry point (issue #2163).
fn should_emit_no_match_threshold_overrides(
    opts: &HealthOptions<'_>,
    changed_files: Option<&rustc_hash::FxHashSet<std::path::PathBuf>>,
    ws_roots: Option<&crate::workspace_scope::WorkspaceScope>,
    diff_index: Option<&fallow_output::DiffIndex>,
) -> bool {
    opts.changed_since.is_none()
        && opts.diff_index.is_none()
        && opts.workspace.is_none()
        && opts.changed_workspaces.is_none()
        && changed_files.is_none()
        && ws_roots.is_none()
        && diff_index.is_none()
}

/// Which channels narrowed this run below the whole project, so a loaded
/// full-repo baseline would look stale for reasons that have nothing to do
/// with rot.
///
/// Production mode counts: it drops test, story and dev files before analysis,
/// so their baseline entries match nothing on a project nobody touched. The
/// resolved config carries the effective flag whether it came from the CLI or
/// from the project config, which is the same reading `dead-code` takes in
/// `baseline_scope_reasons` and `duplication` in
/// `duplication_comparison_scope_reasons`.
///
/// Coarser than the dead-code side by construction. This runs after the flags
/// were resolved, so a changed-file set is reported as `changed-files` and
/// workspace roots as `workspace` whether they came from `--workspace` or
/// `--changed-workspaces`. `change_scoped` is derived from the returned set, so
/// the two cannot disagree.
fn baseline_scope_reasons(input: &HealthFindingsInput<'_>) -> fallow_output::BaselineScopeReasons {
    use fallow_output::ScopeReason;

    fallow_output::BaselineScopeReasons::empty()
        .insert_if(input.diff_index.is_some(), ScopeReason::Diff)
        .insert_if(input.changed_files.is_some(), ScopeReason::ChangedFiles)
        .insert_if(input.ws_roots.is_some(), ScopeReason::Workspace)
        .insert_if(input.config.production(), ScopeReason::Production)
}

struct HealthFindingFinalizeResult {
    total_above_threshold: usize,
    sev_critical: usize,
    sev_high: usize,
    sev_moderate: usize,
    findings_gate: crate::results::HealthFindingsGate,
    loaded_baseline: Option<HealthBaselineData>,
    baseline_staleness: Option<fallow_output::BaselineStaleness>,
    group_findings: Option<Vec<ComplexityViolation>>,
}

fn finalize_health_findings(
    opts: &HealthOptions<'_>,
    config: &ResolvedConfig,
    findings: &mut Vec<ComplexityViolation>,
    diff_index: Option<&fallow_output::DiffIndex>,
    scope_reasons: fallow_output::BaselineScopeReasons,
    threshold_state_tracker: &mut ThresholdOverrideStateTracker,
) -> Result<HealthFindingFinalizeResult, HealthError> {
    // Runs before every downstream narrowing. The override rows were recorded
    // over the whole collection pass, while the `complexity-*` rules,
    // `--diff-file`/`--diff-stdin`, `--baseline` and `--top` all narrow the
    // findings list, so annotating after any of them leaves an `insufficient`
    // row with an empty `outstanding`: the one contradiction a CI gate cannot
    // detect. A rule set to `off` hides a finding but does not make the
    // override high enough, so the row keeps the dimension.
    annotate_outstanding_dimensions(threshold_state_tracker, findings);
    // The rules drop the findings whose kinds are all `off` before the counts,
    // the baseline and `--top`.
    apply_complexity_rules(
        findings,
        config,
        opts.gates.flags.contains(HealthGateFlags::FAIL_ON_FINDINGS),
    );
    if let Some(diff_index) = diff_index {
        filter_complexity_findings_by_diff(findings, diff_index, &config.root);
    }
    sort_findings(findings, opts.sort);
    let total_above_threshold = findings.len();
    let (sev_critical, sev_high, sev_moderate) = count_finding_severities(findings);
    let (loaded_baseline, baseline_staleness) =
        apply_health_baseline(opts, config, findings, scope_reasons)?;
    // The gate counts every finding that the baseline does not accept.
    // `--top` only limits the listed rows, so it runs after the count.
    let findings_gate = crate::results::HealthFindingsGate::from_violations(
        findings.iter(),
        config,
        opts.gates.flags.contains(HealthGateFlags::FAIL_ON_FINDINGS),
    );
    let group_findings = super::grouping::untruncated_for_groups(opts, findings);
    if let Some(top) = opts.top {
        findings.truncate(top);
    }
    Ok(HealthFindingFinalizeResult {
        total_above_threshold,
        sev_critical,
        sev_high,
        sev_moderate,
        findings_gate,
        loaded_baseline,
        baseline_staleness,
        group_findings,
    })
}

fn filter_suppressed_dimensions(
    findings: &mut Vec<ComplexityViolation>,
    input: HealthFindingsInput<'_>,
) {
    let by_path: rustc_hash::FxHashMap<_, _> = input
        .modules
        .iter()
        .filter(|m| !m.suppressions.is_empty())
        .filter_map(|m| Some((input.file_paths.get(&m.file_id)?.as_path(), &m.suppressions)))
        .collect();
    if by_path.is_empty() {
        return;
    }
    findings.retain_mut(|finding| {
        let Some(markers) = by_path.get(finding.path.as_path()) else {
            return true;
        };
        let line = finding.line;
        retain_dimensions(finding, |rule| {
            !crate::suppress::is_suppressed(markers, line, rule)
        })
    });
}

fn retain_dimensions(
    finding: &mut ComplexityViolation,
    keep: impl Fn(fallow_types::rules::Rule) -> bool,
) -> bool {
    use fallow_types::rules::Rule;
    let exceeded = finding.exceeded;
    if exceeded.is_file_lines() {
        return keep(Rule::LongFile);
    }
    let cyc = exceeded.includes_cyclomatic() && keep(Rule::HighCyclomaticComplexity);
    let cog = exceeded.includes_cognitive() && keep(Rule::HighCognitiveComplexity);
    let crap = exceeded.includes_crap() && keep(Rule::HighCrapScore);
    if !cyc && !cog && !crap {
        return false;
    }
    finding.exceeded = fallow_output::ExceededThreshold::from_bools(cyc, cog, crap);
    true
}

/// Resolve enabled dimensions before ranking each function once.
///
/// The thresholds decide if a finding exists. The rules decide if it blocks.
/// The most severe rule of the kinds in `exceeded` gives the gate severity,
/// with `overrides[].rules` resolved for the path of the finding. A finding
/// whose contributing kinds are all `off` is dropped. `fail_on_findings`
/// raises a `warn` finding to `error`, as `--fail-on-findings` does for
/// dead-code findings.
fn apply_complexity_rules(
    findings: &mut Vec<ComplexityViolation>,
    config: &ResolvedConfig,
    fail_on_findings: bool,
) {
    findings.retain_mut(|finding| {
        let rules = config.resolve_rules_for_path(&finding.path);
        if !retain_dimensions(finding, |rule| {
            rules.severity_for_kind(rule) != Severity::Off
        }) {
            return false;
        }
        let exceeded = finding.exceeded;
        let severity = if exceeded.is_file_lines() {
            rules.complexity_file_lines
        } else {
            rules.complexity_severity(
                exceeded.includes_cyclomatic(),
                exceeded.includes_cognitive(),
                exceeded.includes_crap(),
            )
        };
        finding.effective_severity = effective_severity(severity, fail_on_findings);
        finding.effective_severity.is_some()
    });
}

fn effective_severity(severity: Severity, fail_on_findings: bool) -> Option<EffectiveSeverity> {
    match severity {
        Severity::Error => Some(EffectiveSeverity::Error),
        Severity::Warn if fail_on_findings => Some(EffectiveSeverity::Error),
        Severity::Warn => Some(EffectiveSeverity::Warn),
        Severity::Off => None,
    }
}

fn count_finding_severities(findings: &[ComplexityViolation]) -> (usize, usize, usize) {
    let (mut critical, mut high, mut moderate) = (0usize, 0usize, 0usize);
    for finding in findings {
        match finding.severity {
            FindingSeverity::Critical => critical += 1,
            FindingSeverity::High => high += 1,
            FindingSeverity::Moderate => moderate += 1,
        }
    }
    (critical, high, moderate)
}

type LoadedBaselineParts = (
    Option<HealthBaselineData>,
    Option<fallow_output::BaselineStaleness>,
);

fn baseline_settings(
    opts: &HealthOptions<'_>,
    config: &ResolvedConfig,
) -> crate::baseline::BaselineSettings {
    let mut health = config.health.clone();
    health.crap_coverage = opts
        .coverage_inputs
        .crap_coverage
        .resolve(health.crap_coverage);
    crate::baseline::BaselineSettings::health(
        &health,
        opts.thresholds,
        config.production(),
        &opts.analysis_identity,
    )
}

fn apply_health_baseline(
    opts: &HealthOptions<'_>,
    config: &ResolvedConfig,
    findings: &mut Vec<ComplexityViolation>,
    scope_reasons: fallow_output::BaselineScopeReasons,
) -> Result<LoadedBaselineParts, HealthError> {
    let (loaded_baseline, baseline_staleness) = if let Some(load_path) = opts.baseline {
        let mut settings = baseline_settings(opts, config);
        if opts.coverage_inputs.crap_coverage == super::CrapCoverageChoice::Audit {
            settings = settings.with_any_crap_coverage();
        }
        let loaded = load_health_baseline(
            &HealthBaselineFile {
                path: load_path,
                root: &config.root,
                config_path: opts.config_path.as_deref(),
            },
            findings,
            opts.flags,
            &settings,
            scope_reasons,
        )?;
        (Some(loaded.data), Some(loaded.staleness))
    } else {
        (None, None)
    };
    Ok((loaded_baseline, baseline_staleness))
}

pub(super) fn save_health_baseline_if_requested(
    opts: &HealthOptions<'_>,
    config: &ResolvedConfig,
    findings: &[ComplexityViolation],
    runtime_coverage: Option<&fallow_output::RuntimeCoverageReport>,
    targets: &[RefactoringTarget],
) -> Result<(), HealthError> {
    if let Some(save_path) = opts.save_baseline {
        save_health_baseline(&HealthBaselineSaveInput {
            save_path,
            findings,
            runtime_coverage_findings: runtime_coverage
                .map_or(&[], |report| report.findings.as_slice()),
            targets,
            config_root: &config.root,
            cache_dir: &config.cache_dir,
            quiet: opts.flags.contains(HealthExecutionFlags::QUIET),
            settings: baseline_settings(opts, config),
        })?;
    }
    Ok(())
}
