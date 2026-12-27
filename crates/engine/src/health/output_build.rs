//! Health output context, grouping, timings, and report assembly.

use crate::health::HealthExecutionFlags;
use crate::health::grouping::HealthGroupingInputFlags;
use std::time::Instant;

use fallow_config::{ResolvedConfig, WorkspaceInfo};
use fallow_output::{
    ComplexityViolation, FileHealthScore, HealthTimings, HotspotEntry, HotspotSummary,
    RefactoringTarget,
};

use super::actions::build_health_action_context;
use super::analysis_data::HealthAnalysisData;
use super::assembly::{HealthReportAssembly, assemble_health_report};
use super::findings_pipeline::HealthFindingsData;
use super::framework_health::build_framework_health_diagnostics;
use super::pipeline::{HealthPipelineTimings, HealthScope, HealthTimingBaseInput};
use super::result::HealthOutputParts;
use super::timings::{HealthTimingInput, build_health_timings};
use super::vital_data::{HealthSnapshotSaveInput, maybe_save_health_snapshot};
use super::{
    HealthDerivedSections, HealthError, HealthOptions, HealthVitalData, grouping,
    health_file_scores_slice, scoring,
};

pub(super) struct HealthOutputContextInput<'a, R> {
    pub(super) config: &'a ResolvedConfig,
    pub(super) modules: &'a [crate::source::ModuleInfo],
    pub(super) scope: &'a HealthScope<'a, R>,
    pub(super) needs_file_scores: bool,
    pub(super) report_coverage_gaps: bool,
    pub(super) has_istanbul_coverage: bool,
    pub(super) findings_data: HealthFindingsData,
    pub(super) analysis_data: HealthAnalysisData,
    pub(super) derived_sections: HealthDerivedSections,
    pub(super) vital_data: HealthVitalData,
    pub(super) timings: HealthPipelineTimings,
    pub(super) workspaces: &'a [WorkspaceInfo],
    pub(super) start: &'a Instant,
}

pub(super) struct HealthOutputContext<'a, R> {
    pub(super) build: HealthOutputBuildInput<'a, R>,
    pub(super) sections: HealthOutputSectionInput,
}

pub(super) struct HealthOutputBuildInput<'a, R> {
    config: &'a ResolvedConfig,
    modules: &'a [crate::source::ModuleInfo],
    file_paths: &'a rustc_hash::FxHashMap<crate::discover::FileId, &'a std::path::PathBuf>,
    diff_index: Option<&'a fallow_output::DiffIndex>,
    group_resolver: Option<&'a R>,
    needs_file_scores: bool,
    report_coverage_gaps: bool,
    has_istanbul_coverage: bool,
    threshold_overrides: super::threshold_overrides::ThresholdOverrideRows,
    max_cyclomatic: u16,
    max_cognitive: u16,
    max_crap: f64,
    max_file_lines: u32,
    workspaces: &'a [WorkspaceInfo],
    files_analyzed: usize,
    total_functions: usize,
    total_above_threshold: usize,
    sev_critical: usize,
    sev_high: usize,
    sev_moderate: usize,
    findings_gate: crate::results::HealthFindingsGate,
    baseline_staleness: Option<fallow_output::BaselineStaleness>,
    timing_base: HealthTimingBaseInput,
    start: &'a Instant,
}

pub(super) struct HealthOutputSectionInput {
    analysis_data: HealthAnalysisData,
    derived_sections: HealthDerivedSections,
    vital_data: HealthVitalData,
    findings: Vec<ComplexityViolation>,
    /// The findings before `--top`, when a grouped run truncated them.
    group_findings: Option<Vec<ComplexityViolation>>,
    /// The report's `crap_unmatched` list.
    crap_unmatched: Option<Vec<fallow_output::CrapUnmatchedFunction>>,
}

struct HealthOutputSupportingParts {
    grouping: Option<grouping::BuiltHealthGrouping>,
    timings: Option<fallow_output::HealthTimings>,
}

pub(super) fn prepare_health_output_context<R>(
    input: HealthOutputContextInput<'_, R>,
) -> HealthOutputContext<'_, R> {
    let HealthFindingsData {
        findings,
        threshold_overrides,
        files_analyzed,
        total_functions,
        complexity_ms,
        total_above_threshold,
        sev_critical,
        sev_high,
        sev_moderate,
        findings_gate,
        loaded_baseline: _,
        baseline_staleness,
        group_findings,
        crap_unmatched,
    } = input.findings_data;

    HealthOutputContext {
        build: HealthOutputBuildInput {
            config: input.config,
            modules: input.modules,
            file_paths: &input.scope.file_paths,
            diff_index: input.scope.diff_index,
            group_resolver: input.scope.group_resolver.as_ref(),
            needs_file_scores: input.needs_file_scores,
            report_coverage_gaps: input.report_coverage_gaps,
            has_istanbul_coverage: input.has_istanbul_coverage,
            threshold_overrides,
            max_cyclomatic: input.scope.max_cyclomatic,
            max_cognitive: input.scope.max_cognitive,
            max_crap: input.scope.max_crap,
            max_file_lines: input.scope.max_file_lines,
            workspaces: input.workspaces,
            files_analyzed,
            total_functions,
            total_above_threshold,
            sev_critical,
            sev_high,
            sev_moderate,
            findings_gate,
            baseline_staleness,
            timing_base: input.timings.into_base_input(complexity_ms),
            start: input.start,
        },
        sections: HealthOutputSectionInput {
            analysis_data: input.analysis_data,
            derived_sections: input.derived_sections,
            vital_data: input.vital_data,
            findings,
            group_findings,
            crap_unmatched,
        },
    }
}

/// Build the report, the grouping and the timings, then save the snapshot.
///
/// The snapshot is saved here, after grouping, so a grouped run stores its
/// group data in the same file.
pub(super) fn build_health_output_parts<R: super::HealthGroupResolver>(
    opts: &HealthOptions<'_>,
    build: &HealthOutputBuildInput<'_, R>,
    sections: HealthOutputSectionInput,
) -> Result<HealthOutputParts, HealthError> {
    let HealthOutputSectionInput {
        analysis_data,
        derived_sections,
        vital_data,
        findings,
        group_findings,
        crap_unmatched,
    } = sections;
    let fail_on_findings = opts
        .gates
        .flags
        .contains(crate::health::HealthGateFlags::FAIL_ON_FINDINGS);
    let coverage_gaps_has_findings =
        health_coverage_gaps_has_findings(analysis_data.score_output.as_ref());
    let coverage_gaps_has_error_findings = health_coverage_gaps_has_error_findings(
        analysis_data.score_output.as_ref(),
        build.config,
        fail_on_findings,
    );
    let action_ctx = build_health_action_context(
        opts,
        build.config,
        build.max_cyclomatic,
        build.max_cognitive,
        build.max_crap,
    );

    let HealthOutputSupportingParts {
        mut grouping,
        timings,
    } = build_health_supporting_parts(HealthSupportingPartsInput {
        opts,
        build,
        analysis_data: &analysis_data,
        derived_sections: &derived_sections,
        vital_data: &vital_data,
        findings: group_findings.as_deref().unwrap_or(&findings),
        action_ctx: &action_ctx,
    });
    if let (Some(built), Some(baseline)) = (grouping.as_mut(), vital_data.trend_baseline.as_ref()) {
        grouping::apply_group_trends(
            built,
            baseline,
            build.config,
            opts.flags.contains(HealthExecutionFlags::QUIET),
        );
    }
    maybe_save_health_snapshot(&HealthSnapshotSaveInput {
        opts,
        vital_signs: &vital_data.vital_signs,
        counts: &vital_data.counts,
        health_score: vital_data.health_score.as_ref(),
        hotspot_summary: derived_sections.hotspot_summary.as_ref(),
        has_istanbul_coverage: build.has_istanbul_coverage,
        groups: grouping.as_ref().map(grouping::snapshot_grouping),
    })?;
    let mut grouping = grouping.map(|built| built.grouping);

    let framework_health = build_framework_health_diagnostics(
        build.config,
        build.workspaces,
        analysis_data.framework_health_facts,
    );

    // Read before the report drops the rows under `--score`, so the
    // stale-threshold-override gate judges the same rows on every section mix.
    // Copied only when the gate is armed.
    let judged_threshold_overrides = (build.threshold_overrides.judged
        && opts
            .gates
            .stale_threshold_override_level(&build.config.health)
            .is_some())
    .then(|| build.threshold_overrides.config.clone());
    let unmeasured_score_points =
        unmeasured_score_points(opts, build, &derived_sections, &vital_data);

    let mut report = build_health_report_from_pipeline(
        opts,
        &action_ctx,
        build_health_report_pipeline_input(
            build,
            analysis_data,
            vital_data,
            derived_sections,
            findings,
            framework_health,
        ),
    );
    set_threshold_summary(&mut report, opts, build);
    report.crap_unmatched = crap_unmatched;
    split_report_thresholds(
        &mut report,
        grouping.as_mut(),
        build.config,
        &action_ctx,
        fail_on_findings,
    );

    Ok(HealthOutputParts {
        report,
        grouping,
        timings,
        coverage_gaps_has_findings,
        coverage_gaps_has_error_findings,
        judged_threshold_overrides,
        findings_gate: build.findings_gate,
        unmeasured_score_points,
    })
}

fn unmeasured_score_points<R>(
    opts: &HealthOptions<'_>,
    build: &HealthOutputBuildInput<'_, R>,
    derived_sections: &HealthDerivedSections,
    vital_data: &HealthVitalData,
) -> f64 {
    let has_in_scope_file = match build.diff_index {
        Some(diff_index) => derived_sections
            .candidate_paths
            .iter()
            .any(|path| super::filters::diff_keeps_path(diff_index, path, &build.config.root)),
        None => !derived_sections.candidate_paths.is_empty(),
    };
    if !has_in_scope_file {
        return 0.0;
    }
    let hotspots_asked = opts.flags.contains(HealthExecutionFlags::HOTSPOTS)
        || opts.flags.contains(HealthExecutionFlags::TARGETS);
    crate::vital_signs::unmeasured_hotspot_points(
        hotspots_asked,
        derived_sections.hotspot_summary.as_ref(),
        vital_data.health_score.as_ref(),
    )
}

fn set_threshold_summary<R>(
    report: &mut fallow_output::HealthReport,
    opts: &HealthOptions<'_>,
    build: &HealthOutputBuildInput<'_, R>,
) {
    let cyclomatic_policy = build.config.health.cyclomatic_policy;
    report.summary.cyclomatic_policy =
        (!cyclomatic_policy.is_standard()).then_some(cyclomatic_policy);
    report.summary.max_file_lines_threshold =
        (build.max_file_lines > 0).then_some(build.max_file_lines);
    let measured_only = opts
        .coverage_inputs
        .crap_coverage
        .resolve(build.config.health.crap_coverage)
        == fallow_config::CrapCoverage::Measured;
    report.summary.crap_coverage = (measured_only && build.has_istanbul_coverage)
        .then_some(fallow_config::CrapCoverage::Measured);
}

fn build_health_report_pipeline_input<R>(
    build: &HealthOutputBuildInput<'_, R>,
    analysis_data: HealthAnalysisData,
    vital_data: HealthVitalData,
    derived_sections: HealthDerivedSections,
    findings: Vec<ComplexityViolation>,
    framework_health: Option<fallow_output::FrameworkHealthDiagnostics>,
) -> HealthReportPipelineInput {
    HealthReportPipelineInput {
        report_coverage_gaps: build.report_coverage_gaps,
        findings,
        threshold_overrides: build.threshold_overrides.clone(),
        files_analyzed: build.files_analyzed,
        total_functions: build.total_functions,
        total_above_threshold: build.total_above_threshold,
        max_cyclomatic: build.max_cyclomatic,
        max_cognitive: build.max_cognitive,
        max_crap: build.max_crap,
        max_unit_size: build.config.health.max_unit_size,
        analysis_data,
        vital_data,
        hotspots: derived_sections.hotspots,
        hotspot_summary: derived_sections.hotspot_summary,
        change_coupling: derived_sections.change_coupling,
        targets: derived_sections.targets,
        target_thresholds: derived_sections.target_thresholds,
        has_istanbul_coverage: build.has_istanbul_coverage,
        framework_health,
        sev_critical: build.sev_critical,
        sev_high: build.sev_high,
        sev_moderate: build.sev_moderate,
        baseline_staleness: build.baseline_staleness,
    }
}

#[derive(Clone, Copy)]
struct HealthSupportingPartsInput<'a, R> {
    opts: &'a HealthOptions<'a>,
    build: &'a HealthOutputBuildInput<'a, R>,
    analysis_data: &'a HealthAnalysisData,
    derived_sections: &'a HealthDerivedSections,
    vital_data: &'a HealthVitalData,
    findings: &'a [ComplexityViolation],
    action_ctx: &'a fallow_output::HealthActionContext,
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "input is a Copy struct; by-value matches the original CLI signature"
)]
fn build_health_supporting_parts<R: super::HealthGroupResolver>(
    input: HealthSupportingPartsInput<'_, R>,
) -> HealthOutputSupportingParts {
    let grouping = build_health_output_grouping(&input);
    let timings = build_health_timings_from_pipeline(
        input.opts,
        input.build.start,
        input.analysis_data,
        input.derived_sections,
        &input.build.timing_base,
    );

    HealthOutputSupportingParts { grouping, timings }
}

fn build_health_output_grouping<R: super::HealthGroupResolver>(
    input: &HealthSupportingPartsInput<'_, R>,
) -> Option<grouping::BuiltHealthGrouping> {
    let file_scores = health_file_scores_slice(input.analysis_data.score_output.as_ref());
    build_health_grouping_from_context(HealthGroupingContextInput {
        opts: input.opts,
        config: input.build.config,
        group_resolver: input.build.group_resolver,
        candidate_paths: &input.derived_sections.candidate_paths,
        modules: input.build.modules,
        file_paths: input.build.file_paths,
        score_output: input.analysis_data.score_output.as_ref(),
        file_scores,
        findings: input.findings,
        threshold_findings: &input.build.threshold_overrides.threshold_findings,
        hotspots: input.derived_sections.hotspot_summary.as_ref().map(|_| {
            input
                .derived_sections
                .group_lists
                .hotspots
                .as_deref()
                .unwrap_or(&input.derived_sections.hotspots)
        }),
        vital_data: input.vital_data,
        targets: input
            .derived_sections
            .group_lists
            .targets
            .as_deref()
            .unwrap_or(&input.derived_sections.targets),
        duplication_report: input.derived_sections.duplication_report.as_deref(),
        needs_file_scores: input.build.needs_file_scores,
        action_ctx: input.action_ctx,
    })
}

struct HealthReportPipelineInput {
    report_coverage_gaps: bool,
    findings: Vec<ComplexityViolation>,
    threshold_overrides: super::threshold_overrides::ThresholdOverrideRows,
    files_analyzed: usize,
    total_functions: usize,
    total_above_threshold: usize,
    max_cyclomatic: u16,
    max_cognitive: u16,
    max_crap: f64,
    max_unit_size: u32,
    analysis_data: HealthAnalysisData,
    vital_data: HealthVitalData,
    hotspots: Vec<HotspotEntry>,
    hotspot_summary: Option<HotspotSummary>,
    change_coupling: Option<fallow_output::ChangeCouplingReport>,
    targets: Vec<RefactoringTarget>,
    target_thresholds: Option<fallow_output::TargetThresholds>,
    has_istanbul_coverage: bool,
    framework_health: Option<fallow_output::FrameworkHealthDiagnostics>,
    sev_critical: usize,
    sev_high: usize,
    sev_moderate: usize,
    baseline_staleness: Option<fallow_output::BaselineStaleness>,
}

fn build_health_report_from_pipeline(
    opts: &HealthOptions<'_>,
    action_ctx: &fallow_output::HealthActionContext,
    input: HealthReportPipelineInput,
) -> fallow_output::HealthReport {
    assemble_health_report(
        opts,
        action_ctx,
        HealthReportAssembly {
            report_coverage_gaps: input.report_coverage_gaps,
            findings: input.findings,
            threshold_overrides: input.threshold_overrides,
            files_analyzed: input.files_analyzed,
            total_functions: input.total_functions,
            total_above_threshold: input.total_above_threshold,
            max_cyclomatic: input.max_cyclomatic,
            max_cognitive: input.max_cognitive,
            max_crap: input.max_crap,
            max_unit_size: input.max_unit_size,
            files_scored: input.analysis_data.files_scored,
            average_maintainability: input.analysis_data.average_maintainability,
            vital_signs: input.vital_data.vital_signs,
            health_score: input.vital_data.health_score,
            score_output: input.analysis_data.score_output,
            hotspots: input.hotspots,
            hotspot_summary: input.hotspot_summary,
            change_coupling: input.change_coupling,
            targets: input.targets,
            target_thresholds: input.target_thresholds,
            health_trend: input.vital_data.health_trend,
            has_istanbul_coverage: input.has_istanbul_coverage,
            runtime_coverage: input.analysis_data.runtime_coverage,
            framework_health: input.framework_health,
            large_functions: input.vital_data.large_functions,
            sev_critical: input.sev_critical,
            sev_high: input.sev_high,
            sev_moderate: input.sev_moderate,
            baseline_staleness: input.baseline_staleness,
        },
    )
}

#[derive(Clone, Copy)]
struct HealthGroupingContextInput<'a, R> {
    opts: &'a HealthOptions<'a>,
    config: &'a ResolvedConfig,
    group_resolver: Option<&'a R>,
    candidate_paths: &'a rustc_hash::FxHashSet<std::path::PathBuf>,
    modules: &'a [crate::source::ModuleInfo],
    file_paths: &'a rustc_hash::FxHashMap<crate::discover::FileId, &'a std::path::PathBuf>,
    score_output: Option<&'a scoring::FileScoreOutput>,
    file_scores: &'a [FileHealthScore],
    findings: &'a [ComplexityViolation],
    threshold_findings: &'a [fallow_output::InvalidThresholdOverrideFinding],
    hotspots: Option<&'a [HotspotEntry]>,
    vital_data: &'a HealthVitalData,
    targets: &'a [RefactoringTarget],
    duplication_report: Option<&'a crate::duplication::DuplicationReport>,
    needs_file_scores: bool,
    action_ctx: &'a fallow_output::HealthActionContext,
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "input is a Copy struct; by-value matches the original CLI signature"
)]
fn build_health_grouping_from_context<R: super::HealthGroupResolver>(
    input: HealthGroupingContextInput<'_, R>,
) -> Option<grouping::BuiltHealthGrouping> {
    build_optional_health_grouping_opt(
        input.group_resolver,
        &input.config.root,
        input.candidate_paths,
        &grouping::HealthGroupingInput {
            modules: input.modules,
            file_paths: input.file_paths,
            score_output: input.score_output,
            file_scores: input.file_scores,
            findings: input.findings,
            threshold_findings: input.threshold_findings,
            hotspots: input.hotspots,
            large_functions: &input.vital_data.large_functions,
            targets: input.targets,
            flags: fallow_types::flag_set!(HealthGroupingInputFlags {
                SCORE_REQUESTED: input.opts.flags.contains(HealthExecutionFlags::SCORE),
                NEEDS_FILE_SCORES: input.needs_file_scores,
                SHOW_VITAL_SIGNS: !input
                    .opts
                    .flags
                    .contains(HealthExecutionFlags::SCORE_ONLY_OUTPUT),
            }),
            duplication_report: input
                .opts
                .flags
                .contains(HealthExecutionFlags::SCORE)
                .then_some(input.duplication_report)
                .flatten(),
            action_ctx: input.action_ctx,
            group_filter: input.opts.group_filter,
            top: input.opts.top,
            lists: grouping::GroupListSections::from_options(input.opts),
        },
    )
}

// Baselines, ranking and group truncation count functions. The report counts rules.
fn split_report_thresholds(
    report: &mut fallow_output::HealthReport,
    grouping: Option<&mut fallow_output::HealthGrouping>,
    config: &ResolvedConfig,
    actions: &fallow_output::HealthActionContext,
    fail_on_findings: bool,
) {
    split_thresholds(&mut report.findings, config, actions, fail_on_findings);
    if let Some(grouping) = grouping {
        for group in &mut grouping.groups {
            split_thresholds(&mut group.findings, config, actions, fail_on_findings);
        }
    }
}

fn split_thresholds(
    rows: &mut Vec<fallow_output::HealthFinding>,
    config: &ResolvedConfig,
    actions: &fallow_output::HealthActionContext,
    fail_on_findings: bool,
) {
    let mut split = Vec::with_capacity(rows.len());
    for mut row in rows.drain(..) {
        let original = row.violation.exceeded;
        let mut reuse_effective = None;
        crate::results::for_each_split_dimension(
            &row.violation,
            config,
            fail_on_findings,
            |exceeded, effective| {
                if reuse_effective.is_none() && exceeded == original {
                    reuse_effective = Some(effective);
                } else {
                    let mut violation = row.violation.clone();
                    violation.exceeded = exceeded;
                    violation.effective_severity = Some(effective);
                    split.push(fallow_output::HealthFinding::with_actions(
                        violation, actions,
                    ));
                }
            },
        );
        if let Some(effective) = reuse_effective {
            row.violation.effective_severity = Some(effective);
            split.push(row);
        }
    }
    *rows = split;
}

fn health_coverage_gaps_has_findings(score_output: Option<&scoring::FileScoreOutput>) -> bool {
    score_output.is_some_and(|output| !output.coverage.report.is_empty())
}

/// Whether a coverage gap resolves to `error` for its path, with the
/// `--fail-on-findings` promotion applied.
fn health_coverage_gaps_has_error_findings(
    score_output: Option<&scoring::FileScoreOutput>,
    config: &fallow_config::ResolvedConfig,
    fail_on_findings: bool,
) -> bool {
    let is_error = |path, export| {
        super::coverage_settings::coverage_gap_gate_severity(config, path, export, fail_on_findings)
            == fallow_config::Severity::Error
    };
    score_output.is_some_and(|output| {
        let report = &output.coverage.report;
        report
            .files
            .iter()
            .any(|item| is_error(&item.file.path, false))
            || report
                .exports
                .iter()
                .any(|item| is_error(&item.export.path, true))
    })
}

fn build_health_timings_from_pipeline(
    opts: &HealthOptions<'_>,
    start: &Instant,
    analysis_data: &HealthAnalysisData,
    sections: &HealthDerivedSections,
    input: &HealthTimingBaseInput,
) -> Option<HealthTimings> {
    build_health_timings(
        opts,
        start,
        &HealthTimingInput {
            config_ms: input.config_ms,
            discover_ms: input.discover_ms,
            parse_ms: input.parse_ms,
            parse_cpu_ms: input.parse_cpu_ms,
            complexity_ms: input.complexity_ms,
            coverage_ms: analysis_data.coverage_ms,
            file_scores_ms: analysis_data.file_scores_ms,
            git_churn_ms: analysis_data.git_churn_ms,
            git_churn_cache_hit: analysis_data.git_churn_cache_hit,
            git_log_bytes: analysis_data.git_log_bytes,
            hotspots_ms: sections.hotspots_ms,
            duplication_ms: sections.duplication_ms,
            targets_ms: sections.targets_ms,
            shared_parse: input.shared_parse,
        },
    )
}

fn build_optional_health_grouping_opt<R: super::HealthGroupResolver>(
    resolver: Option<&R>,
    project_root: &std::path::Path,
    candidate_paths: &rustc_hash::FxHashSet<std::path::PathBuf>,
    input: &grouping::HealthGroupingInput<'_>,
) -> Option<grouping::BuiltHealthGrouping> {
    let resolver = resolver?;
    Some(grouping::build_health_grouping(
        resolver as &dyn super::HealthGroupResolver,
        project_root,
        candidate_paths,
        input,
    ))
}

#[cfg(test)]
mod tests {
    use super::split_thresholds;
    use crate::results::HealthFindingsGate;
    use fallow_config::{FallowConfig, RulesConfig, Severity};
    use fallow_output::{
        ComplexityViolation, ExceededThreshold as Limit, FindingSeverity, HealthActionContext,
        HealthActionOptions, HealthFinding,
    };
    use std::path::PathBuf;

    fn sample_violations() -> Vec<ComplexityViolation> {
        let limits = [
            Limit::Cyclomatic,
            Limit::Cognitive,
            Limit::Crap,
            Limit::Both,
            Limit::CyclomaticCrap,
            Limit::CognitiveCrap,
            Limit::All,
            Limit::FileLines,
        ];
        let paths = [
            PathBuf::from("/project/src/a.ts"),
            PathBuf::from("/project/src/override-off/b.ts"),
            PathBuf::from("/project/src/override-on/c.ts"),
        ];
        let mut out = Vec::with_capacity(limits.len() * paths.len());
        for (path_idx, path) in paths.into_iter().enumerate() {
            for (idx, limit) in limits.into_iter().enumerate() {
                let severity = match (idx + path_idx) % 3 {
                    0 => FindingSeverity::Moderate,
                    1 => FindingSeverity::High,
                    _ => FindingSeverity::Critical,
                };
                out.push(ComplexityViolation {
                    path: path.clone(),
                    name: format!("fn_{path_idx}_{idx}"),
                    line: 1,
                    col: 0,
                    cyclomatic: 30,
                    standard_cyclomatic: None,
                    cognitive: 25,
                    line_count: 100,
                    param_count: 0,
                    react_hook_count: 0,
                    react_jsx_max_depth: 0,
                    react_prop_count: 0,
                    react_hook_profile: None,
                    exceeded: limit,
                    effective_severity: None,
                    severity,
                    crap: Some(40.0),
                    mutation: None,
                    coverage_pct: None,
                    coverage_tier: None,
                    coverage_source: None,
                    inherited_from: None,
                    component_rollup: None,
                    contributions: Vec::new(),
                    effective_thresholds: None,
                    threshold_source: None,
                    override_comment_line: None,
                    max_file_lines: None,
                });
            }
        }
        out
    }

    fn assert_gate_matches_split(
        config: &fallow_config::ResolvedConfig,
        template: &[ComplexityViolation],
        actions: &HealthActionContext,
        fail_on_findings: bool,
        all_top_off: bool,
        label: &str,
    ) {
        let pre_split = HealthFindingsGate::from_violations(template, config, fail_on_findings);
        let mut rows: Vec<HealthFinding> = template
            .iter()
            .cloned()
            .map(|v| HealthFinding::with_actions(v, actions))
            .collect();
        split_thresholds(&mut rows, config, actions, fail_on_findings);
        let post_split = HealthFindingsGate::from_findings(rows.iter());
        assert_eq!(pre_split, post_split, "{label}");
        assert!(
            !rows
                .iter()
                .any(|r| r.path.ends_with("src/override-off/b.ts")),
            "written off override leaked under {label}"
        );
        if all_top_off {
            assert!(
                !rows.iter().any(|r| r.path.ends_with("src/a.ts")),
                "written off top-level rule leaked under {label}"
            );
        }
    }

    #[test]
    fn findings_gate_from_violations_matches_split_thresholds() {
        let levels = [Severity::Error, Severity::Warn, Severity::Off];
        let actions = HealthActionContext {
            opts: HealthActionOptions::default(),
            max_cyclomatic_threshold: 20,
            max_cognitive_threshold: 15,
            max_crap_threshold: 30.0,
            crap_refactor_band: 50,
        };
        let template = sample_violations();

        for cyc in levels {
            for cog in levels {
                for crap in levels {
                    for file_lines in levels {
                        let config = FallowConfig {
                            rules: RulesConfig {
                                complexity_cyclomatic: cyc,
                                complexity_cognitive: cog,
                                complexity_crap: crap,
                                complexity_file_lines: file_lines,
                                ..RulesConfig::default()
                            },
                            overrides: vec![
                                fallow_config::ConfigOverride {
                                    files: vec!["src/override-off/**".to_owned()],
                                    rules: fallow_config::PartialRulesConfig {
                                        complexity_cyclomatic: Some(Severity::Off),
                                        complexity_cognitive: Some(Severity::Off),
                                        complexity_crap: Some(Severity::Off),
                                        complexity_file_lines: Some(Severity::Off),
                                        ..fallow_config::PartialRulesConfig::default()
                                    },
                                },
                                fallow_config::ConfigOverride {
                                    files: vec!["src/override-on/**".to_owned()],
                                    rules: fallow_config::PartialRulesConfig {
                                        complexity_cyclomatic: Some(Severity::Warn),
                                        complexity_cognitive: Some(Severity::Error),
                                        complexity_crap: Some(Severity::Off),
                                        ..fallow_config::PartialRulesConfig::default()
                                    },
                                },
                            ],
                            ..FallowConfig::default()
                        }
                        .resolve(
                            PathBuf::from("/project"),
                            fallow_config::OutputFormat::Json,
                            1,
                            true,
                            true,
                            None,
                        );
                        let all_top_off = cyc == Severity::Off
                            && cog == Severity::Off
                            && crap == Severity::Off
                            && file_lines == Severity::Off;
                        for fail_on_findings in [false, true] {
                            let label = format!(
                                "cyc={cyc:?} cog={cog:?} crap={crap:?} file_lines={file_lines:?} fail_on_findings={fail_on_findings}"
                            );
                            assert_gate_matches_split(
                                &config,
                                &template,
                                &actions,
                                fail_on_findings,
                                all_top_off,
                                &label,
                            );
                        }
                    }
                }
            }
        }
    }
}
