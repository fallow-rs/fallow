use super::{HealthOptions, coverage_intelligence, scoring};
use crate::health::HealthExecutionFlags;
use fallow_output::{
    ComplexityViolation, HealthReport, HealthSummary, HotspotEntry, HotspotSummary,
    LargeFunctionEntry, RefactoringTarget, TargetThresholds,
};

pub(super) struct HealthReportAssembly {
    pub(super) report_coverage_gaps: bool,
    pub(super) findings: Vec<ComplexityViolation>,
    pub(super) threshold_overrides: super::threshold_overrides::ThresholdOverrideRows,
    pub(super) files_analyzed: usize,
    pub(super) total_functions: usize,
    pub(super) total_above_threshold: usize,
    pub(super) max_cyclomatic: u16,
    pub(super) max_cognitive: u16,
    pub(super) max_crap: f64,
    pub(super) max_unit_size: u32,
    pub(super) files_scored: Option<usize>,
    pub(super) average_maintainability: Option<f64>,
    pub(super) vital_signs: fallow_output::VitalSigns,
    pub(super) health_score: Option<fallow_output::HealthScore>,
    pub(super) score_output: Option<scoring::FileScoreOutput>,
    pub(super) hotspots: Vec<HotspotEntry>,
    pub(super) hotspot_summary: Option<HotspotSummary>,
    pub(super) change_coupling: Option<fallow_output::ChangeCouplingReport>,
    pub(super) targets: Vec<RefactoringTarget>,
    pub(super) target_thresholds: Option<TargetThresholds>,
    pub(super) health_trend: Option<fallow_output::HealthTrend>,
    pub(super) has_istanbul_coverage: bool,
    pub(super) runtime_coverage: Option<fallow_output::RuntimeCoverageReport>,
    pub(super) framework_health: Option<fallow_output::FrameworkHealthDiagnostics>,
    pub(super) large_functions: Vec<LargeFunctionEntry>,
    pub(super) sev_critical: usize,
    pub(super) sev_high: usize,
    pub(super) sev_moderate: usize,
    pub(super) baseline_staleness: Option<fallow_output::BaselineStaleness>,
}

struct HealthSummaryAssembly<'a> {
    findings: &'a [ComplexityViolation],
    files_analyzed: usize,
    total_functions: usize,
    total_above_threshold: usize,
    max_cyclomatic: u16,
    max_cognitive: u16,
    max_crap: f64,
    max_unit_size: u32,
    files_scored: Option<usize>,
    average_maintainability: Option<f64>,
    report_coverage_gaps: bool,
    has_istanbul_coverage: bool,
    istanbul_matched: usize,
    istanbul_total: usize,
    istanbul_files_matched: usize,
    istanbul_files_total: usize,
    coverage_input_format: Option<fallow_output::CoverageInputFormat>,
    sev_critical: usize,
    sev_high: usize,
    sev_moderate: usize,
    baseline_staleness: Option<fallow_output::BaselineStaleness>,
}

/// Assemble the final `HealthReport` from all computed data.
pub(super) fn assemble_health_report(
    opts: &HealthOptions<'_>,
    action_ctx: &fallow_output::HealthActionContext,
    assembly: HealthReportAssembly,
) -> HealthReport {
    // The summary reads the assembly by reference (scalars, findings, and the
    // score output) before the rest of the build consumes the owned fields.
    let summary = build_summary_from_assembly(opts, &assembly);
    build_health_report(opts, action_ctx, assembly, summary)
}

/// Compute the report summary from the assembly without consuming it.
fn build_summary_from_assembly(
    opts: &HealthOptions<'_>,
    assembly: &HealthReportAssembly,
) -> HealthSummary {
    let (ist_matched, ist_total) =
        istanbul_counts_from_score_output(assembly.score_output.as_ref());
    let (ist_files_matched, ist_files_total) =
        istanbul_file_counts_from_score_output(assembly.score_output.as_ref());
    build_health_summary(
        opts,
        &HealthSummaryAssembly {
            findings: &assembly.findings,
            files_analyzed: assembly.files_analyzed,
            total_functions: assembly.total_functions,
            total_above_threshold: assembly.total_above_threshold,
            max_cyclomatic: assembly.max_cyclomatic,
            max_cognitive: assembly.max_cognitive,
            max_crap: assembly.max_crap,
            max_unit_size: assembly.max_unit_size,
            files_scored: assembly.files_scored,
            average_maintainability: assembly.average_maintainability,
            report_coverage_gaps: assembly.report_coverage_gaps,
            has_istanbul_coverage: assembly.has_istanbul_coverage,
            istanbul_matched: ist_matched,
            istanbul_total: ist_total,
            istanbul_files_matched: ist_files_matched,
            istanbul_files_total: ist_files_total,
            coverage_input_format: assembly
                .score_output
                .as_ref()
                .and_then(|output| output.coverage_input_format),
            sev_critical: assembly.sev_critical,
            sev_high: assembly.sev_high,
            sev_moderate: assembly.sev_moderate,
            baseline_staleness: assembly.baseline_staleness,
        },
    )
}

/// Consume the assembly and the precomputed summary into the final report.
fn build_health_report(
    opts: &HealthOptions<'_>,
    action_ctx: &fallow_output::HealthActionContext,
    assembly: HealthReportAssembly,
    summary: HealthSummary,
) -> HealthReport {
    let HealthReportAssembly {
        report_coverage_gaps,
        findings,
        threshold_overrides,
        vital_signs,
        health_score,
        score_output,
        hotspots,
        hotspot_summary,
        change_coupling,
        targets,
        target_thresholds,
        health_trend,
        runtime_coverage,
        framework_health,
        large_functions,
        ..
    } = assembly;
    let prelude = compute_report_prelude(
        opts,
        score_output,
        hotspots,
        hotspot_summary,
        report_coverage_gaps,
    );
    build_health_report_struct(
        opts,
        action_ctx,
        HealthReportStructParts {
            summary,
            threshold_overrides,
            vital_signs,
            health_score,
            findings,
            file_scores: prelude.file_scores,
            coverage_gaps: prelude.coverage_gaps,
            prop_drilling_chains: prelude.prop_drilling_chains,
            report_hotspots: prelude.report_hotspots,
            report_hotspot_summary: prelude.report_hotspot_summary,
            change_coupling,
            shallow_directories: prelude.shallow_directories,
            runtime_coverage,
            large_functions,
            targets,
            target_thresholds,
            health_trend,
            framework_health,
            render_fan_in_top: prelude.render_fan_in_top,
        },
    )
}

/// Score-output-derived report sections built before the struct assembly.
struct ReportPrelude {
    coverage_gaps: Option<fallow_output::CoverageGaps>,
    prop_drilling_chains: Vec<fallow_types::output_dead_code::PropDrillingChainFinding>,
    render_fan_in_top: rustc_hash::FxHashMap<std::path::PathBuf, (String, u32)>,
    file_scores: Vec<fallow_output::FileHealthScore>,
    report_hotspots: Vec<fallow_output::HotspotEntry>,
    report_hotspot_summary: Option<fallow_output::HotspotSummary>,
    shallow_directories: Option<fallow_output::ShallowDirectoriesReport>,
}

/// Build the score-output-derived report sections, consuming `score_output`,
/// `hotspots`, and `hotspot_summary`.
fn compute_report_prelude(
    opts: &HealthOptions<'_>,
    score_output: Option<super::scoring::FileScoreOutput>,
    hotspots: Vec<fallow_output::HotspotEntry>,
    hotspot_summary: Option<fallow_output::HotspotSummary>,
    report_coverage_gaps: bool,
) -> ReportPrelude {
    // Render fan-in is a descriptive blast-radius signal. Build the per-file
    // top-component lookup before moving the owned report sections out, so the human hotspot/complexity drill-down can show `rendered in N
    // places` for the top component of a file. Empty on non-React runs. The
    // public surface stays the VitalSigns aggregate; this map is `#[serde(skip)]`.
    let render_fan_in_top = if opts.flags.contains(HealthExecutionFlags::SCORE_ONLY_OUTPUT) {
        rustc_hash::FxHashMap::default()
    } else {
        build_render_fan_in_top(score_output.as_ref())
    };
    let (coverage_gaps, prop_drilling_chains, shallow_directories, scores) = score_output
        .map_or_else(
            || (None, Vec::new(), None, Vec::new()),
            |output| {
                let coverage_gaps = (report_coverage_gaps
                    && !opts.flags.contains(HealthExecutionFlags::SCORE_ONLY_OUTPUT))
                .then_some(output.coverage.report);
                let prop_drilling_chains =
                    if opts.flags.contains(HealthExecutionFlags::SCORE_ONLY_OUTPUT) {
                        Vec::new()
                    } else {
                        output.prop_drilling_chains
                    };
                let shallow_directories = output
                    .shallow_directories
                    .filter(|_| {
                        opts.flags
                            .contains(HealthExecutionFlags::SHALLOW_DIRECTORIES)
                            && !opts.flags.contains(HealthExecutionFlags::SCORE_ONLY_OUTPUT)
                    })
                    .map(|mut report| {
                        if let Some(top) = opts.top {
                            report.directories.truncate(top);
                        }
                        report
                    });
                (
                    coverage_gaps,
                    prop_drilling_chains,
                    shallow_directories,
                    output.scores,
                )
            },
        );
    let file_scores = build_report_file_scores(opts, scores);
    let (report_hotspots, report_hotspot_summary) =
        report_hotspot_data(opts, hotspots, hotspot_summary);
    ReportPrelude {
        coverage_gaps,
        prop_drilling_chains,
        render_fan_in_top,
        file_scores,
        report_hotspots,
        report_hotspot_summary,
        shallow_directories,
    }
}

/// Pieces consumed by the `HealthReport` struct literal builder.
struct HealthReportStructParts {
    summary: HealthSummary,
    threshold_overrides: super::threshold_overrides::ThresholdOverrideRows,
    vital_signs: fallow_output::VitalSigns,
    health_score: Option<fallow_output::HealthScore>,
    findings: Vec<ComplexityViolation>,
    file_scores: Vec<fallow_output::FileHealthScore>,
    coverage_gaps: Option<fallow_output::CoverageGaps>,
    prop_drilling_chains: Vec<fallow_types::output_dead_code::PropDrillingChainFinding>,
    report_hotspots: Vec<fallow_output::HotspotEntry>,
    report_hotspot_summary: Option<fallow_output::HotspotSummary>,
    change_coupling: Option<fallow_output::ChangeCouplingReport>,
    shallow_directories: Option<fallow_output::ShallowDirectoriesReport>,
    runtime_coverage: Option<fallow_output::RuntimeCoverageReport>,
    large_functions: Vec<fallow_output::LargeFunctionEntry>,
    targets: Vec<fallow_output::RefactoringTarget>,
    target_thresholds: Option<fallow_output::TargetThresholds>,
    health_trend: Option<fallow_output::HealthTrend>,
    framework_health: Option<fallow_output::FrameworkHealthDiagnostics>,
    render_fan_in_top: rustc_hash::FxHashMap<std::path::PathBuf, (String, u32)>,
}

/// Build the `HealthReport` struct, applying the score-only output gates and
/// (unless score-only) filling `coverage_intelligence` from the built report.
fn build_health_report_struct(
    opts: &HealthOptions<'_>,
    action_ctx: &fallow_output::HealthActionContext,
    parts: HealthReportStructParts,
) -> HealthReport {
    let sections = Some(produced_sections(opts, &parts));
    let (large_functions, large_functions_omitted) =
        build_report_large_functions(opts, parts.large_functions);
    let mut report = HealthReport {
        summary: parts.summary,
        sections,
        threshold_overrides: build_report_threshold_overrides(
            opts,
            parts.threshold_overrides.config,
        ),
        inline_threshold_overrides: build_report_threshold_overrides(
            opts,
            parts.threshold_overrides.inline,
        ),
        inline_threshold_override_problems: build_report_threshold_overrides(
            opts,
            parts.threshold_overrides.inline_problems,
        ),
        // Set by the caller from the CRAP merge, which owns the list.
        crap_unmatched: None,
        vital_signs: if opts.flags.contains(HealthExecutionFlags::SCORE_ONLY_OUTPUT) {
            None
        } else {
            Some(parts.vital_signs)
        },
        health_score: parts.health_score,
        findings: build_report_findings(opts, action_ctx, parts.findings),
        file_scores: parts.file_scores,
        coverage_gaps: if opts.flags.contains(HealthExecutionFlags::SCORE_ONLY_OUTPUT) {
            None
        } else {
            parts.coverage_gaps
        },
        prop_drilling_chains: parts.prop_drilling_chains,
        hotspots: build_report_hotspots(opts, parts.report_hotspots),
        hotspot_summary: if opts.flags.contains(HealthExecutionFlags::SCORE_ONLY_OUTPUT) {
            None
        } else {
            parts.report_hotspot_summary
        },
        change_coupling: parts.change_coupling,
        shallow_directories: parts.shallow_directories,
        runtime_coverage: parts.runtime_coverage,
        mutation: None,
        coverage_intelligence: None,
        large_functions,
        large_functions_omitted,
        targets: build_report_targets(opts, parts.targets),
        target_thresholds: if opts.flags.contains(HealthExecutionFlags::SCORE_ONLY_OUTPUT) {
            None
        } else {
            parts.target_thresholds
        },
        health_trend: parts.health_trend,
        actions_meta: build_health_actions_meta(action_ctx),
        framework_health: parts.framework_health,
        css_analytics: None,
        styling_health: None,
        // Populated by the css pass in finalize_health_report_side_effects, like
        // css_analytics / styling_health above.
        styling_findings: Vec::new(),
        render_fan_in_top: parts.render_fan_in_top,
    };
    fill_coverage_intelligence(&mut report, opts);
    report
}

/// The sections that the report carries, with the same gates as
/// [`build_health_report_struct`]. Renderers read this list to tell an empty
/// section from a section that the run did not produce.
fn produced_sections(
    opts: &HealthOptions<'_>,
    parts: &HealthReportStructParts,
) -> Vec<fallow_output::HealthSection> {
    use fallow_output::HealthSection;

    let full = !opts.flags.contains(HealthExecutionFlags::SCORE_ONLY_OUTPUT);
    [
        (
            HealthSection::Complexity,
            opts.flags.contains(HealthExecutionFlags::COMPLEXITY),
        ),
        (HealthSection::VitalSigns, full),
        (HealthSection::Score, parts.health_score.is_some()),
        (
            HealthSection::FileScores,
            full && opts.flags.contains(HealthExecutionFlags::FILE_SCORES),
        ),
        (
            HealthSection::CoverageGaps,
            full && parts.coverage_gaps.is_some(),
        ),
        (
            HealthSection::Hotspots,
            opts.flags.contains(HealthExecutionFlags::HOTSPOTS),
        ),
        (
            HealthSection::ChangeCoupling,
            parts.change_coupling.is_some(),
        ),
        (
            HealthSection::Targets,
            full && opts.flags.contains(HealthExecutionFlags::TARGETS),
        ),
        (HealthSection::Trend, parts.health_trend.is_some()),
        (
            HealthSection::RuntimeCoverage,
            parts.runtime_coverage.is_some(),
        ),
        (
            HealthSection::Css,
            opts.flags.contains(HealthExecutionFlags::CSS),
        ),
        (
            HealthSection::ShallowDirectories,
            full && parts.shallow_directories.is_some(),
        ),
    ]
    .into_iter()
    .filter_map(|(section, produced)| produced.then_some(section))
    .collect()
}

/// Populate `coverage_intelligence` from the built report unless score-only.
fn fill_coverage_intelligence(report: &mut HealthReport, opts: &HealthOptions<'_>) {
    if opts.flags.contains(HealthExecutionFlags::SCORE_ONLY_OUTPUT) {
        return;
    }
    report.coverage_intelligence = coverage_intelligence::build_coverage_intelligence(
        report,
        opts.root,
        coverage_intelligence::CoverageIntelligenceContext {
            has_change_scope: opts.changed_since.is_some()
                || opts.diff_index.is_some()
                || opts
                    .flags
                    .contains(HealthExecutionFlags::USE_SHARED_DIFF_INDEX),
        },
    );
}

fn istanbul_counts_from_score_output(
    score_output: Option<&super::scoring::FileScoreOutput>,
) -> (usize, usize) {
    score_output.map_or((0, 0), |o| (o.istanbul_matched, o.istanbul_total))
}

fn istanbul_file_counts_from_score_output(
    score_output: Option<&super::scoring::FileScoreOutput>,
) -> (usize, usize) {
    score_output.map_or((0, 0), |o| {
        (o.istanbul_files_joined, o.istanbul_files_total)
    })
}

/// Build the per-file top-render-fan-in lookup for the human drill-down: maps a
/// component file's absolute path to its highest-render-SITE component
/// `(component name, render sites)`. A file with several components keeps only
/// its most-rendered one (the file's blast-radius headline). Empty on non-React
/// runs (the core metric is `None`). Descriptive only; never serialized.
fn build_render_fan_in_top(
    score_output: Option<&super::scoring::FileScoreOutput>,
) -> rustc_hash::FxHashMap<std::path::PathBuf, (String, u32)> {
    let mut top: rustc_hash::FxHashMap<std::path::PathBuf, (String, u32)> =
        rustc_hash::FxHashMap::default();
    let Some(metric) = score_output.and_then(|o| o.render_fan_in.as_ref()) else {
        return top;
    };
    for component in &metric.per_component {
        let entry = top
            .entry(component.file.clone())
            .or_insert_with(|| (component.component.clone(), component.render_sites));
        if component.render_sites > entry.1 {
            *entry = (component.component.clone(), component.render_sites);
        }
    }
    top
}

fn report_hotspot_data(
    opts: &HealthOptions<'_>,
    hotspots: Vec<fallow_output::HotspotEntry>,
    hotspot_summary: Option<fallow_output::HotspotSummary>,
) -> (
    Vec<fallow_output::HotspotEntry>,
    Option<fallow_output::HotspotSummary>,
) {
    if opts.flags.contains(HealthExecutionFlags::HOTSPOTS) {
        (hotspots, hotspot_summary)
    } else {
        (Vec::new(), None)
    }
}

fn build_health_summary(
    opts: &HealthOptions<'_>,
    input: &HealthSummaryAssembly<'_>,
) -> HealthSummary {
    let (istanbul_matched, istanbul_total) = summary_istanbul_counts(
        opts,
        input.has_istanbul_coverage,
        input.istanbul_matched,
        input.istanbul_total,
    );
    let (istanbul_files_matched, istanbul_files_total) = summary_istanbul_counts(
        opts,
        input.has_istanbul_coverage,
        input.istanbul_files_matched,
        input.istanbul_files_total,
    );
    HealthSummary {
        files_analyzed: input.files_analyzed,
        functions_analyzed: input.total_functions,
        functions_above_threshold: input.total_above_threshold,
        max_cyclomatic_threshold: input.max_cyclomatic,
        cyclomatic_policy: None,
        crap_coverage: None,
        max_cognitive_threshold: input.max_cognitive,
        max_crap_threshold: input.max_crap,
        max_unit_size_threshold: input.max_unit_size,
        max_file_lines_threshold: None,
        files_scored: summary_file_score_count(opts, input.files_scored),
        average_maintainability: summary_average_maintainability(
            opts,
            input.average_maintainability,
        ),
        coverage_model: summary_coverage_model(
            opts,
            input.report_coverage_gaps,
            input.has_istanbul_coverage,
        ),
        coverage_input_format: summary_coverage_input_format(
            opts,
            input.report_coverage_gaps,
            input.coverage_input_format,
        ),
        coverage_source_consistency: summary_coverage_source_consistency(opts, input.findings),
        istanbul_matched,
        istanbul_total,
        istanbul_files_matched,
        istanbul_files_total,
        severity_critical_count: input.sev_critical,
        severity_high_count: input.sev_high,
        severity_moderate_count: input.sev_moderate,
        baseline_staleness: input.baseline_staleness,
    }
}

fn summary_file_score_count(
    opts: &HealthOptions<'_>,
    files_scored: Option<usize>,
) -> Option<usize> {
    if opts.flags.contains(HealthExecutionFlags::SCORE_ONLY_OUTPUT)
        || !opts.flags.contains(HealthExecutionFlags::FILE_SCORES)
    {
        None
    } else {
        files_scored
    }
}

fn summary_average_maintainability(
    opts: &HealthOptions<'_>,
    average_maintainability: Option<f64>,
) -> Option<f64> {
    if opts.flags.contains(HealthExecutionFlags::SCORE_ONLY_OUTPUT)
        || !opts.flags.contains(HealthExecutionFlags::FILE_SCORES)
    {
        None
    } else {
        average_maintainability
    }
}

fn summary_coverage_source_consistency(
    opts: &HealthOptions<'_>,
    findings: &[ComplexityViolation],
) -> Option<fallow_output::CoverageSourceConsistency> {
    if opts.flags.contains(HealthExecutionFlags::SCORE_ONLY_OUTPUT)
        || !opts.flags.contains(HealthExecutionFlags::COMPLEXITY)
    {
        return None;
    }

    fallow_output::summarize_coverage_source_consistency(
        findings
            .iter()
            .filter_map(|finding| finding.coverage_source),
    )
}

fn summary_coverage_model(
    opts: &HealthOptions<'_>,
    report_coverage_gaps: bool,
    has_istanbul_coverage: bool,
) -> Option<fallow_output::CoverageModel> {
    if opts.flags.contains(HealthExecutionFlags::SCORE_ONLY_OUTPUT)
        || !(opts.flags.contains(HealthExecutionFlags::FILE_SCORES)
            || report_coverage_gaps
            || opts.flags.contains(HealthExecutionFlags::HOTSPOTS)
            || opts.flags.contains(HealthExecutionFlags::TARGETS))
    {
        return None;
    }

    Some(if has_istanbul_coverage {
        fallow_output::CoverageModel::Istanbul
    } else {
        fallow_output::CoverageModel::StaticEstimated
    })
}

/// The input format sits next to `coverage_model` and follows its gate.
fn summary_coverage_input_format(
    opts: &HealthOptions<'_>,
    report_coverage_gaps: bool,
    format: Option<fallow_output::CoverageInputFormat>,
) -> Option<fallow_output::CoverageInputFormat> {
    summary_coverage_model(opts, report_coverage_gaps, format.is_some())?;
    format
}

fn summary_istanbul_counts(
    opts: &HealthOptions<'_>,
    has_istanbul_coverage: bool,
    matched: usize,
    total: usize,
) -> (Option<usize>, Option<usize>) {
    if opts.flags.contains(HealthExecutionFlags::SCORE_ONLY_OUTPUT) || !has_istanbul_coverage {
        (None, None)
    } else {
        (Some(matched), Some(total))
    }
}

fn build_report_threshold_overrides<T>(
    opts: &HealthOptions<'_>,
    threshold_overrides: Vec<T>,
) -> Vec<T> {
    if opts.flags.contains(HealthExecutionFlags::SCORE_ONLY_OUTPUT) {
        Vec::new()
    } else {
        threshold_overrides
    }
}

/// Cut the large functions to `--top` and return the number of cut rows.
fn build_report_large_functions(
    opts: &HealthOptions<'_>,
    mut functions: Vec<fallow_output::LargeFunctionEntry>,
) -> (Vec<fallow_output::LargeFunctionEntry>, Option<usize>) {
    if opts.flags.contains(HealthExecutionFlags::SCORE_ONLY_OUTPUT) {
        return (Vec::new(), None);
    }
    let omitted = truncate_to_top(&mut functions, opts.top);
    (functions, omitted)
}

/// Keep the first `top` rows. Return the number of cut rows, or `None` when
/// no row was cut.
pub(super) fn truncate_to_top<T>(rows: &mut Vec<T>, top: Option<usize>) -> Option<usize> {
    let top = top?;
    let omitted = rows.len().checked_sub(top).filter(|cut| *cut > 0)?;
    rows.truncate(top);
    Some(omitted)
}

fn build_report_file_scores(
    opts: &HealthOptions<'_>,
    mut scores: Vec<fallow_output::FileHealthScore>,
) -> Vec<fallow_output::FileHealthScore> {
    if opts.flags.contains(HealthExecutionFlags::SCORE_ONLY_OUTPUT)
        || !opts.flags.contains(HealthExecutionFlags::FILE_SCORES)
    {
        return Vec::new();
    }

    if let Some(top) = opts.top {
        scores.truncate(top);
    }
    scores
}

fn build_report_findings(
    opts: &HealthOptions<'_>,
    action_ctx: &fallow_output::HealthActionContext,
    findings: Vec<fallow_output::ComplexityViolation>,
) -> Vec<fallow_output::HealthFinding> {
    if !opts.flags.contains(HealthExecutionFlags::COMPLEXITY) {
        return Vec::new();
    }

    findings
        .into_iter()
        .map(|v| fallow_output::HealthFinding::with_actions(v, action_ctx))
        .collect()
}

fn build_report_hotspots(
    opts: &HealthOptions<'_>,
    hotspots: Vec<fallow_output::HotspotEntry>,
) -> Vec<fallow_output::HotspotFinding> {
    hotspots
        .into_iter()
        .map(|h| fallow_output::HotspotFinding::with_actions(h, opts.root))
        .collect()
}

fn build_report_targets(
    opts: &HealthOptions<'_>,
    targets: Vec<fallow_output::RefactoringTarget>,
) -> Vec<fallow_output::RefactoringTargetFinding> {
    if opts.flags.contains(HealthExecutionFlags::SCORE_ONLY_OUTPUT) {
        return Vec::new();
    }

    targets
        .into_iter()
        .map(fallow_output::RefactoringTargetFinding::with_actions)
        .collect()
}

fn build_health_actions_meta(
    action_ctx: &fallow_output::HealthActionContext,
) -> Option<fallow_output::HealthActionsMeta> {
    if !action_ctx.opts.omit_suppress_line {
        return None;
    }

    Some(fallow_output::HealthActionsMeta {
        suppression_hints_omitted: true,
        reason: action_ctx
            .opts
            .omit_reason
            .unwrap_or("unspecified")
            .to_string(),
        scope: "health-findings".to_string(),
    })
}
