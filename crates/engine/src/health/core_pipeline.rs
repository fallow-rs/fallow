//! Health core pipeline preparation.

use crate::health::HealthExecutionFlags;
use crate::health::analysis_data::HealthAnalysisDataInputFlags;
use fallow_config::ResolvedConfig;

use crate::{duplication::DuplicationReport, results::DeadCodeAnalysisArtifacts};

use super::analysis_data::{
    HealthAnalysisData, HealthAnalysisDataInput, prepare_health_analysis_data,
};
use super::coverage_settings::{HealthCoverageSettings, prepare_health_coverage_settings};
use super::findings_pipeline::{HealthFindingsData, HealthFindingsInput, prepare_health_findings};
use super::pipeline::HealthScope;
use super::runtime_sections::{
    HealthRuntimeSections, HealthRuntimeSectionsInput, prepare_health_runtime_sections,
};
use super::threshold_overrides::{GlobalHealthThresholds, ThresholdOverrideResolver};
use super::{
    HealthDerivedSections, HealthError, HealthOptions, HealthSeams, HealthVitalData, scoring,
};

pub(super) struct HealthCoreSectionsInput<'a, R> {
    pub(super) opts: &'a HealthOptions<'a>,
    pub(super) config: &'a ResolvedConfig,
    pub(super) workspaces: &'a [fallow_config::WorkspaceInfo],
    pub(super) files: &'a [fallow_types::discover::DiscoveredFile],
    pub(super) modules: &'a [crate::source::ModuleInfo],
    pub(super) scope: &'a HealthScope<'a, R>,
    pub(super) pre_computed_analysis: Option<DeadCodeAnalysisArtifacts>,
    pub(super) pre_computed_duplication: Option<std::sync::Arc<DuplicationReport>>,
    pub(super) seams: &'a HealthSeams<'a>,
    pub(super) source_overrides: Option<&'a rustc_hash::FxHashMap<std::path::PathBuf, String>>,
}

type FileScores = rustc_hash::FxHashMap<(u32, u32), (f64, f64)>;

/// Measured scores for functions with findings, including scores below the CRAP limit.
#[derive(Default)]
pub(super) struct MeasuredScores(rustc_hash::FxHashMap<std::path::PathBuf, FileScores>);

impl MeasuredScores {
    fn collect(data: &HealthAnalysisData, findings: &[fallow_output::ComplexityViolation]) -> Self {
        let mut scores = Self::default();
        if let Some(output) = &data.score_output {
            for finding in findings {
                if let Some(functions) = output.per_function_crap.get(&finding.path)
                    && !scores.0.contains_key(&finding.path)
                {
                    let measured = functions
                        .iter()
                        .filter_map(|row| {
                            Some(((row.line, row.col), (row.crap, row.coverage_pct?)))
                        })
                        .collect();
                    scores.0.insert(finding.path.clone(), measured);
                }
            }
        }
        scores
    }

    // A measured score below the threshold belongs in the baseline
    // without adding a CRAP rule to the report.
    fn for_save(
        &self,
        findings: &[fallow_output::ComplexityViolation],
    ) -> Vec<fallow_output::ComplexityViolation> {
        findings
            .iter()
            .map(|finding| finding.with_measured_crap(self.get(finding)))
            .collect()
    }

    pub(super) fn annotate(
        &self,
        findings: &mut [fallow_output::HealthFinding],
        baseline: Option<&crate::baseline::HealthBaselineData>,
        config: &ResolvedConfig,
        flags: super::HealthExecutionFlags,
    ) {
        if !self.0.is_empty() {
            for row in &mut *findings {
                row.audit_measured_crap = self.get(row);
            }
        }
        if flags.contains(super::HealthExecutionFlags::AUDIT_NEW_ONLY)
            && let Some(baseline) = baseline
        {
            baseline.attach_anchors(findings, config);
        }
    }

    fn get(&self, row: &fallow_output::ComplexityViolation) -> Option<(f64, f64)> {
        if row.exceeded.is_file_lines() {
            return None;
        }
        self.0.get(&row.path)?.get(&(row.line, row.col)).copied()
    }
}

struct HealthAnalysisPreludeInput<'a, R> {
    opts: &'a HealthOptions<'a>,
    config: &'a ResolvedConfig,
    workspaces: &'a [fallow_config::WorkspaceInfo],
    modules: &'a [crate::source::ModuleInfo],
    scope: &'a HealthScope<'a, R>,
    pre_computed_analysis: Option<DeadCodeAnalysisArtifacts>,
    seams: &'a HealthSeams<'a>,
    threshold_resolver: &'a ThresholdOverrideResolver,
}

struct HealthScopedFindingsInput<'a, R> {
    opts: &'a HealthOptions<'a>,
    config: &'a ResolvedConfig,
    files: &'a [fallow_types::discover::DiscoveredFile],
    modules: &'a [crate::source::ModuleInfo],
    scope: &'a HealthScope<'a, R>,
    score_output: Option<&'a scoring::FileScoreOutput>,
    has_istanbul_coverage: bool,
    threshold_resolver: &'a ThresholdOverrideResolver,
    source_overrides: Option<&'a rustc_hash::FxHashMap<std::path::PathBuf, String>>,
}

fallow_types::flag_set! {
    /// Flags for [`HealthAnalysisPrelude`].
    struct HealthAnalysisPreludeFlags {
        REPORT_COVERAGE_GAPS,
        ENFORCE_COVERAGE_GAPS,
        HAS_ISTANBUL_COVERAGE,
        NEEDS_FILE_SCORES,
    }
}

struct HealthAnalysisPrelude {
    analysis_data: HealthAnalysisData,
    flags: HealthAnalysisPreludeFlags,
}

fallow_types::flag_set! {
    /// Flags for [`HealthPreparedCore`].
    pub(super) struct HealthPreparedCoreFlags {
        REPORT_COVERAGE_GAPS,
        ENFORCE_COVERAGE_GAPS,
        HAS_ISTANBUL_COVERAGE,
        NEEDS_FILE_SCORES,
    }
}

pub(super) struct HealthPreparedCore {
    pub(super) measured: MeasuredScores,
    pub(super) findings_data: HealthFindingsData,
    pub(super) analysis_data: HealthAnalysisData,
    pub(super) derived_sections: HealthDerivedSections,
    pub(super) vital_data: HealthVitalData,
    pub(super) flags: HealthPreparedCoreFlags,
}

pub(super) fn prepare_health_core_sections<R>(
    input: HealthCoreSectionsInput<'_, R>,
) -> Result<HealthPreparedCore, HealthError> {
    let HealthCoreSectionsInput {
        opts,
        config,
        workspaces,
        files,
        modules,
        scope,
        pre_computed_analysis,
        pre_computed_duplication,
        seams,
        source_overrides,
    } = input;

    let threshold_resolver = build_threshold_resolver(config, scope, modules);

    let HealthAnalysisPrelude {
        analysis_data,
        flags,
    } = prepare_health_analysis_prelude(HealthAnalysisPreludeInput {
        opts,
        config,
        workspaces,
        modules,
        scope,
        pre_computed_analysis,
        seams,
        threshold_resolver: &threshold_resolver,
    })?;
    let report_coverage_gaps = flags.contains(HealthAnalysisPreludeFlags::REPORT_COVERAGE_GAPS);
    let enforce_coverage_gaps = flags.contains(HealthAnalysisPreludeFlags::ENFORCE_COVERAGE_GAPS);
    let has_istanbul_coverage = flags.contains(HealthAnalysisPreludeFlags::HAS_ISTANBUL_COVERAGE);
    let needs_file_scores = flags.contains(HealthAnalysisPreludeFlags::NEEDS_FILE_SCORES);

    let findings_data = prepare_health_scoped_findings(&HealthScopedFindingsInput {
        opts,
        config,
        files,
        modules,
        scope,
        score_output: analysis_data.score_output.as_ref(),
        has_istanbul_coverage,
        threshold_resolver: &threshold_resolver,
        source_overrides,
    })?;

    let measured = if has_istanbul_coverage {
        MeasuredScores::collect(&analysis_data, &findings_data.findings)
    } else {
        MeasuredScores::default()
    };
    let saved = (opts.save_baseline.is_some() && has_istanbul_coverage)
        .then(|| measured.for_save(&findings_data.findings));
    let HealthRuntimeSections {
        analysis_data,
        derived_sections,
        vital_data,
    } = prepare_health_runtime_sections(
        opts,
        HealthRuntimeSectionsInput {
            config,
            files,
            modules,
            file_paths: &scope.file_paths,
            ignore_set: &scope.ignore_set,
            changed_files: scope.changed_files.as_ref(),
            ws_roots: scope.ws_roots.as_ref(),
            diff_index: scope.diff_index,
            loaded_baseline: findings_data.loaded_baseline.as_ref(),
            findings: saved.as_deref().unwrap_or(&findings_data.findings),
            analysis_data,
            pre_computed_duplication,
            needs_file_scores,
            max_crap: scope.max_crap,
            threshold_resolver: &threshold_resolver,
        },
    )?;

    Ok(HealthPreparedCore {
        measured,
        findings_data,
        analysis_data,
        derived_sections,
        vital_data,
        flags: fallow_types::flag_set!(HealthPreparedCoreFlags {
            REPORT_COVERAGE_GAPS: report_coverage_gaps,
            ENFORCE_COVERAGE_GAPS: enforce_coverage_gaps,
            HAS_ISTANBUL_COVERAGE: has_istanbul_coverage,
            NEEDS_FILE_SCORES: needs_file_scores,
        }),
    })
}

fn build_threshold_resolver<R>(
    config: &ResolvedConfig,
    scope: &HealthScope<'_, R>,
    modules: &[crate::source::ModuleInfo],
) -> ThresholdOverrideResolver {
    // Constructed once for the whole run so file scoring, findings, and the
    // large-function list resolve the same effective ceilings from the same
    // flag-resolved globals (issue #2228).
    ThresholdOverrideResolver::new(
        &config.health.threshold_overrides,
        GlobalHealthThresholds {
            cyclomatic: scope.max_cyclomatic,
            cognitive: scope.max_cognitive,
            crap: scope.max_crap,
            unit_size: config.health.max_unit_size,
        },
    )
    .with_cyclomatic_policy(config.health.cyclomatic_policy)
    .with_max_file_lines(scope.max_file_lines)
    .with_inline_overrides(
        config.health.inline_threshold_overrides,
        modules,
        &scope.file_paths,
        &config.root,
    )
}

fn prepare_health_analysis_prelude<R>(
    input: HealthAnalysisPreludeInput<'_, R>,
) -> Result<HealthAnalysisPrelude, HealthError> {
    let HealthCoverageSettings {
        report_coverage_gaps,
        enforce_coverage_gaps,
        istanbul_coverage,
        coverage_ms,
    } = prepare_health_coverage_settings(input.opts, input.config, &input.scope.file_paths)?;

    let needs_file_scores = needs_health_file_scores(
        input.opts,
        report_coverage_gaps,
        enforce_coverage_gaps,
        input.scope.enforce_crap,
    );
    let changed_crap_only = input.scope.changed_files.is_some()
        && !input.opts.flags.contains(HealthExecutionFlags::FILE_SCORES)
        && !input.opts.flags.contains(HealthExecutionFlags::HOTSPOTS)
        && !input.opts.flags.contains(HealthExecutionFlags::TARGETS)
        && !report_coverage_gaps
        && !enforce_coverage_gaps
        && !input
            .opts
            .flags
            .contains(HealthExecutionFlags::SHALLOW_DIRECTORIES)
        && !input.opts.flags.contains(HealthExecutionFlags::FORCE_FULL)
        && !input.opts.flags.contains(HealthExecutionFlags::SCORE)
        && !input.opts.flags.contains(HealthExecutionFlags::TREND)
        && input.opts.trend_from.is_none()
        && input.opts.save_snapshot.is_none()
        && istanbul_coverage.is_none()
        && input.opts.group_by.is_none()
        && input.opts.group_filter.is_none()
        && input.opts.runtime_coverage.is_none();
    let analysis_data = prepare_health_analysis_data(HealthAnalysisDataInput {
        opts: input.opts,
        config: input.config,
        workspaces: input.workspaces,
        modules: input.modules,
        file_paths: &input.scope.file_paths,
        ignore_set: &input.scope.ignore_set,
        changed_files: input.scope.changed_files.as_ref(),
        ws_roots: input.scope.ws_roots.as_ref(),
        istanbul_coverage: istanbul_coverage.as_ref(),
        coverage_ms,
        pre_computed_analysis: input.pre_computed_analysis,
        flags: fallow_types::flag_set!(HealthAnalysisDataInputFlags {
            NEEDS_FILE_SCORES: needs_file_scores,
            ENFORCE_CRAP: input.scope.enforce_crap,
            CHANGED_CRAP_ONLY: changed_crap_only,
            MOCKED_SEAMS: report_coverage_gaps,
        }),
        seams: input.seams,
        threshold_resolver: input.threshold_resolver,
    })?;

    Ok(HealthAnalysisPrelude {
        analysis_data,
        flags: fallow_types::flag_set!(HealthAnalysisPreludeFlags {
            REPORT_COVERAGE_GAPS: report_coverage_gaps,
            ENFORCE_COVERAGE_GAPS: enforce_coverage_gaps,
            HAS_ISTANBUL_COVERAGE: istanbul_coverage.is_some(),
            NEEDS_FILE_SCORES: needs_file_scores,
        }),
    })
}

fn prepare_health_scoped_findings<R>(
    input: &HealthScopedFindingsInput<'_, R>,
) -> Result<HealthFindingsData, HealthError> {
    prepare_health_findings(HealthFindingsInput {
        opts: input.opts,
        config: input.config,
        files: input.files,
        modules: input.modules,
        file_paths: &input.scope.file_paths,
        ignore_set: &input.scope.ignore_set,
        changed_files: input.scope.changed_files.as_ref(),
        ws_roots: input.scope.ws_roots.as_ref(),
        diff_index: input.scope.diff_index,
        enforce_crap: input.scope.enforce_crap,
        threshold_resolver: input.threshold_resolver,
        score_output: input.score_output,
        has_istanbul_coverage: input.has_istanbul_coverage,
        source_overrides: input.source_overrides,
    })
}

fn needs_health_file_scores(
    opts: &HealthOptions<'_>,
    report_coverage_gaps: bool,
    enforce_coverage_gaps: bool,
    enforce_crap: bool,
) -> bool {
    opts.flags.contains(HealthExecutionFlags::FILE_SCORES)
        || report_coverage_gaps
        || enforce_coverage_gaps
        || opts
            .flags
            .contains(HealthExecutionFlags::SHALLOW_DIRECTORIES)
        || opts.flags.contains(HealthExecutionFlags::HOTSPOTS)
        || opts.flags.contains(HealthExecutionFlags::TARGETS)
        || opts.flags.contains(HealthExecutionFlags::FORCE_FULL)
        || enforce_crap
}
